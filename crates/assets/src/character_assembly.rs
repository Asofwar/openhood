use std::{
    collections::{BTreeMap, BTreeSet},
    mem::size_of,
    ops::Range,
    sync::Arc,
};

use anyhow::{ensure, Context, Result};
use oh_dbpf::Tgi;
use oh_formats::{casp, geom, objd, rcol, types};
use oh_vfs::Vfs;

use crate::{
    cas_catalog,
    character::{CharacterSpec, PartSelection},
    AssetRef, AssetServer, AssetState, Handle, LoadedAsset,
};

/// Registers the reusable part decoder on the asset server.
pub fn register(server: &mut AssetServer) -> Result<()> {
    server.register(decode_part)
}

/// Queues the selected parts. Each worker resolves a part without waiting on other workers.
pub fn request(server: &AssetServer, spec: &CharacterSpec, lod: u8) -> Result<CharacterRequest> {
    request_parts(server, spec, Some(lod), false)
}

/// Queues an installed outfit at the highest available detail per part.
pub fn request_installed(server: &AssetServer, spec: &CharacterSpec) -> Result<CharacterRequest> {
    request_parts(server, spec, None, true)
}

/// Use the installed category and overlay rules at a requested level of detail.
pub fn request_builder(
    server: &AssetServer,
    spec: &CharacterSpec,
    lod: u8,
) -> Result<CharacterRequest> {
    request_parts(server, spec, Some(lod), true)
}

fn request_parts(
    server: &AssetServer,
    spec: &CharacterSpec,
    lod: Option<u8>,
    installed: bool,
) -> Result<CharacterRequest> {
    spec.validate()?;
    Ok(CharacterRequest {
        installed,
        lod,
        parts: spec
            .parts
            .iter()
            .map(|part| (part.clone(), server.load(part.key)))
            .collect(),
    })
}

/// An in-flight request that pins the shared parts to the cache.
pub struct CharacterRequest {
    installed: bool,
    lod: Option<u8>,
    parts: Vec<(PartSelection, Handle<Part>)>,
}

impl CharacterRequest {
    /// True while at least one part has not yet reached a terminal state.
    /// A failed load is complete even when it will yield a scene issue.
    pub fn is_pending(&self) -> bool {
        self.parts
            .iter()
            .any(|(_, part)| matches!(part.state(), AssetState::Loading))
    }

    /// Combines decoded parts once all requests finish. Polling never blocks on a decoder.
    pub fn scene(&self) -> Option<CharacterScene> {
        let mut candidates = Vec::new();
        let mut issues = Vec::new();
        for (selection, handle) in &self.parts {
            match handle.state() {
                AssetState::Loading => return None,
                AssetState::Failed(reason) => issues.push(AssemblyIssue::PartUnavailable {
                    part: selection.key,
                    reason,
                }),
                AssetState::Ready(part) => {
                    if let Some(candidate) =
                        select(selection, part, self.lod, self.installed, &mut issues)
                    {
                        candidates.push(candidate);
                    }
                }
            }
        }
        Some(combine(candidates, issues, !self.installed))
    }
}

/// Axis-aligned bounds in source coordinates.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Bounds {
    pub min: [f32; 3],
    pub max: [f32; 3],
}

impl Bounds {
    fn include(&mut self, point: [f32; 3]) {
        for (axis, value) in point.into_iter().enumerate() {
            self.min[axis] = self.min[axis].min(value);
            self.max[axis] = self.max[axis].max(value);
        }
    }

    fn from_positions(positions: &[[f32; 3]]) -> Option<Self> {
        let (&first, rest) = positions.split_first()?;
        let mut bounds = Self {
            min: first,
            max: first,
        };
        for &point in rest {
            bounds.include(point);
        }
        Some(bounds)
    }
}

/// Texture bindings and shader data from the geometry's local material.
pub struct MeshMaterial {
    pub shader: u32,
    pub textures: Vec<rcol::TextureBinding>,
    pub parameters: Vec<u8>,
}

/// Source triangle data with mesh-local indices and preserved vertex identifiers.
pub struct CharacterMesh {
    pub key: Tgi,
    pub positions: Vec<[f32; 3]>,
    pub normals: Option<Vec<[f32; 3]>>,
    pub uv_channels: Vec<Vec<[f32; 2]>>,
    pub vertex_ids: Option<Vec<u32>>,
    pub bone_hashes: Vec<u32>,
    pub bone_indices: Option<Vec<[u8; 4]>>,
    pub bone_weights: Option<Vec<[f32; 4]>>,
    pub indices: Vec<u32>,
    pub material: Option<MeshMaterial>,
    pub bounds: Bounds,
    pub merge_group: u32,
    pub sort_order: u32,
    pub skin_controller: Option<Tgi>,
}

/// One selected part in the scene's draw order.
pub struct ScenePart {
    pub key: Tgi,
    pub category: casp::Category,
    pub applicability: u32,
    pub lod: Option<u8>,
    pub material_variant: Option<u16>,
    /// Range within the scene if the separate vertex buffers are concatenated.
    pub vertex_range: Range<usize>,
    /// Range within the scene if the separate index buffers are concatenated.
    pub index_range: Range<usize>,
    data: AssetRef<Part>,
    mesh_indices: Vec<usize>,
}

impl ScenePart {
    /// Iterates the selected meshes in draw order, without copying their buffers.
    pub fn meshes(&self) -> impl Iterator<Item = &CharacterMesh> {
        self.mesh_indices
            .iter()
            .map(|&index| &self.data.meshes[index])
    }

    /// Returns the selected UTF-16LE preset payload, when present.
    pub fn material_preset(&self) -> Option<&[u8]> {
        let index = usize::from(self.material_variant.unwrap_or(0));
        self.data.presets.get(index).map(Vec::as_slice)
    }

    /// Returns the nonempty material links declared on the CASP.
    pub fn material_links(&self) -> &[casp::Link] {
        &self.data.material_links
    }

    /// Returns the nonempty deformation references declared on the CASP.
    pub fn morph_links(&self) -> &[casp::Link] {
        &self.data.morph_links
    }
}

/// Entries that affect the outcome of a character assembly.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AssemblyIssue {
    PartUnavailable {
        part: Tgi,
        reason: Arc<str>,
    },
    ResourceUnavailable {
        part: Tgi,
        resource: Tgi,
        reason: Arc<str>,
    },
    UnsupportedCategory {
        part: Tgi,
        category: casp::Category,
    },
    Conflict {
        part: Tgi,
        selected: Tgi,
    },
    LodFallback {
        part: Tgi,
        requested: u8,
        selected: Option<u8>,
    },
    MaterialFallback {
        part: Tgi,
        requested: u16,
    },
    MissingRequired {
        category: casp::Category,
    },
}

/// Static geometry, ordered ranges, and the outcome of required-slot checks.
pub struct CharacterScene {
    pub parts: Vec<ScenePart>,
    pub bounds: Option<Bounds>,
    pub issues: Vec<AssemblyIssue>,
    pub usable: bool,
}

struct Part {
    category: casp::Category,
    applicability: u32,
    overlay_priority: u32,
    sort_priority: f32,
    presets: Vec<Vec<u8>>,
    material_links: Vec<casp::Link>,
    morph_links: Vec<casp::Link>,
    meshes: Vec<CharacterMesh>,
    levels: BTreeMap<Option<u8>, Vec<Option<usize>>>,
    issues: Vec<AssemblyIssue>,
}

fn decode_part(vfs: &Vfs, key: Tgi) -> Result<LoadedAsset<Part>> {
    let resource = vfs
        .find(&key)
        .with_context(|| format!("missing CASP {key}"))?;
    let bytes = vfs.read(&resource)?;
    let source = cas_catalog::load(vfs, key, &bytes)?;
    let mut part = Part {
        category: source.category,
        applicability: source.applicability,
        overlay_priority: source.overlay_priority,
        sort_priority: source.sort_priority,
        presets: source
            .presets
            .iter()
            .map(|preset| preset.xml_utf16le.to_vec())
            .collect(),
        material_links: source
            .links
            .iter()
            .copied()
            .filter(|link| {
                matches!(
                    link.role,
                    casp::Role::Diffuse
                        | casp::Role::Specular
                        | casp::Role::SecondaryDiffuse
                        | casp::Role::SecondarySpecular
                ) && link.target.is_some()
            })
            .collect(),
        morph_links: source
            .links
            .iter()
            .copied()
            .filter(|link| {
                link.target.is_some()
                    && matches!(
                        link.role,
                        casp::Role::Fat | casp::Role::Fit | casp::Role::Thin | casp::Role::Special
                    )
            })
            .collect(),
        meshes: Vec::new(),
        levels: BTreeMap::new(),
        issues: Vec::new(),
    };
    let mut loaded = BTreeMap::new();
    let mut references = BTreeSet::new();
    let mut retained = size_of::<Part>();
    for link in source
        .links
        .iter()
        .filter(|link| link.role == casp::Role::Visual)
    {
        let Some(target) = link.target else { continue };
        let visuals = match target.type_id {
            types::GEOM => vec![objd::VisualReference {
                level: None,
                key: target,
            }],
            types::VPXY => match read_proxy(vfs, target) {
                Ok(references) => references,
                Err(error) => {
                    part.issues.push(resource_issue(key, target, error));
                    continue;
                }
            },
            _ => {
                part.issues.push(resource_issue(
                    key,
                    target,
                    anyhow::anyhow!("unsupported visual resource type"),
                ));
                continue;
            }
        };
        for visual in visuals {
            if visual.key.type_id != types::GEOM || !references.insert((visual.level, visual.key)) {
                continue;
            }
            let index =
                *loaded
                    .entry(visual.key)
                    .or_insert_with(|| match decode_mesh(vfs, visual.key) {
                        Ok((mesh, bytes)) => {
                            retained += bytes;
                            let index = part.meshes.len();
                            part.meshes.push(mesh);
                            Some(index)
                        }
                        Err(error) => {
                            part.issues.push(resource_issue(key, visual.key, error));
                            None
                        }
                    });
            part.levels.entry(visual.level).or_default().push(index);
        }
    }
    retained += part.metadata_bytes();
    Ok(LoadedAsset::new(part, retained))
}

impl Part {
    fn metadata_bytes(&self) -> usize {
        (self.meshes.capacity() - self.meshes.len()) * size_of::<CharacterMesh>()
            + self.presets.capacity() * size_of::<Vec<u8>>()
            + self.presets.iter().map(Vec::capacity).sum::<usize>()
            + self.material_links.capacity() * size_of::<casp::Link>()
            + self.morph_links.capacity() * size_of::<casp::Link>()
            + self
                .levels
                .values()
                .map(|indices| {
                    size_of::<(Option<u8>, Vec<Option<usize>>)>()
                        + indices.capacity() * size_of::<Option<usize>>()
                })
                .sum::<usize>()
            + self.issues.capacity() * size_of::<AssemblyIssue>()
            + self
                .issues
                .iter()
                .filter_map(|issue| match issue {
                    AssemblyIssue::ResourceUnavailable { reason, .. } => Some(reason.len()),
                    _ => None,
                })
                .sum::<usize>()
    }
}

fn resource_issue(part: Tgi, resource: Tgi, error: anyhow::Error) -> AssemblyIssue {
    AssemblyIssue::ResourceUnavailable {
        part,
        resource,
        reason: format!("{error:#}").into(),
    }
}

fn read_proxy(vfs: &Vfs, key: Tgi) -> Result<Vec<objd::VisualReference>> {
    let resource = vfs.find(&key).context("missing VPXY")?;
    Ok(objd::parse_vpxy_references(&vfs.read(&resource)?)?)
}

fn decode_mesh(vfs: &Vfs, key: Tgi) -> Result<(CharacterMesh, usize)> {
    let resource = vfs.find(&key).context("missing GEOM")?;
    let bytes = vfs.read(&resource)?;
    let source = geom::parse(&bytes)?;
    ensure!(!source.indices.is_empty(), "GEOM has no triangles");
    let positions = source.positions.context("GEOM has no positions")?;
    let bounds = Bounds::from_positions(&positions).context("GEOM has no vertices")?;
    let material = source.material.map(|material| MeshMaterial {
        shader: material.shader,
        textures: material.textures,
        parameters: material.parameters.to_vec(),
    });
    let retained = size_of::<CharacterMesh>()
        + positions.capacity() * size_of::<[f32; 3]>()
        + source
            .normals
            .as_ref()
            .map_or(0, |v| v.capacity() * size_of::<[f32; 3]>())
        + source.uv_channels.capacity() * size_of::<Vec<[f32; 2]>>()
        + source
            .uv_channels
            .iter()
            .map(|v| v.capacity() * size_of::<[f32; 2]>())
            .sum::<usize>()
        + source
            .vertex_ids
            .as_ref()
            .map_or(0, |v| v.capacity() * size_of::<u32>())
        + source.indices.capacity() * size_of::<u32>()
        + source.bone_hashes.capacity() * size_of::<u32>()
        + source
            .bone_indices
            .as_ref()
            .map_or(0, |v| v.capacity() * size_of::<[u8; 4]>())
        + source
            .bone_weights
            .as_ref()
            .map_or(0, |v| v.capacity() * size_of::<[f32; 4]>())
        + material.as_ref().map_or(0, |m| {
            m.parameters.capacity() + m.textures.capacity() * size_of::<rcol::TextureBinding>()
        });
    Ok((
        CharacterMesh {
            key,
            positions,
            normals: source.normals,
            uv_channels: source.uv_channels,
            vertex_ids: source.vertex_ids,
            bone_hashes: source.bone_hashes,
            bone_indices: source.bone_indices,
            bone_weights: source.bone_weights,
            indices: source.indices,
            material,
            bounds,
            merge_group: source.merge_group,
            sort_order: source.sort_order,
            skin_controller: source.skin_controller,
        },
        retained,
    ))
}

const FACE: casp::Category = casp::Category(3);
const BODY: casp::Category = casp::Category(4);
const TOP: casp::Category = casp::Category(5);
const BOTTOM: casp::Category = casp::Category(6);

fn draw_layer(category: casp::Category) -> Option<u8> {
    match category.0 {
        4 | 5 => Some(0),                                // Body or top.
        6 => Some(1),                                    // Bottom.
        3 => Some(2),                                    // Face.
        7 => Some(3),                                    // Shoes.
        2 => Some(4),                                    // Scalp.
        1 => Some(5),                                    // Hair.
        8..=16 | 24 | 25 | 31..=33 | 36..=37 => Some(6), // Optional accessories.
        _ => None,
    }
}

fn select(
    selection: &PartSelection,
    part: AssetRef<Part>,
    requested: Option<u8>,
    installed: bool,
    issues: &mut Vec<AssemblyIssue>,
) -> Option<ScenePart> {
    let key = selection.key;
    issues.extend(part.issues.iter().cloned());
    if !(if installed {
        part.category.name().is_some()
    } else {
        draw_layer(part.category).is_some()
    }) {
        issues.push(AssemblyIssue::UnsupportedCategory {
            part: key,
            category: part.category,
        });
        return None;
    }
    let complete = |indices: &[Option<usize>]| indices.iter().all(Option::is_some);
    let common = part.levels.get(&None).map_or(&[][..], Vec::as_slice);
    let tagged = part.levels.iter().filter_map(|(&level, indices)| {
        let level = level?;
        complete(indices).then_some((level, indices.as_slice()))
    });
    let nearest = tagged.min_by_key(|(level, _)| {
        requested.map_or((0, *level), |requested| {
            (level.abs_diff(requested), u8::MAX - level)
        })
    });
    let (lod, specific) =
        nearest.map_or((None, &[][..]), |(level, indices)| (Some(level), indices));
    // Installed overlay parts can reference a VPXY with no GEOM entries.
    // A failed proxy or mesh still records a resource error above.
    let material_only = installed && part.levels.is_empty() && part.issues.is_empty();
    if !complete(common) || (!material_only && common.is_empty() && specific.is_empty()) {
        issues.push(AssemblyIssue::PartUnavailable {
            part: key,
            reason: "no complete drawable detail level".into(),
        });
        return None;
    }
    if let Some(requested) = requested {
        if lod != Some(requested) && part.levels.keys().any(Option::is_some) {
            issues.push(AssemblyIssue::LodFallback {
                part: key,
                requested,
                selected: lod,
            });
        }
    }
    let mut seen = BTreeSet::new();
    let mut mesh_indices: Vec<_> = common
        .iter()
        .chain(specific)
        .flatten()
        .copied()
        .filter(|index| seen.insert(*index))
        .collect();
    mesh_indices.sort_by_key(|&index| part.meshes[index].sort_order);
    let material_variant = selection.material_variant.filter(|&index| {
        if usize::from(index) < part.presets.len() {
            true
        } else {
            issues.push(AssemblyIssue::MaterialFallback {
                part: key,
                requested: index,
            });
            false
        }
    });
    Some(ScenePart {
        key,
        category: part.category,
        applicability: part.applicability,
        lod,
        material_variant,
        vertex_range: 0..0,
        index_range: 0..0,
        data: part,
        mesh_indices,
    })
}

fn combine(
    mut parts: Vec<ScenePart>,
    mut issues: Vec<AssemblyIssue>,
    authored: bool,
) -> CharacterScene {
    let mut winners = BTreeMap::new();
    // Exclusive slots use the last valid selection. Accessories may be layered.
    for part in &parts {
        if part.category.0 < 8 {
            winners.insert(part.category, part.key);
        }
    }
    if let Some(&body) = winners.get(&BODY) {
        winners.insert(TOP, body);
        winners.insert(BOTTOM, body);
    }
    parts.retain(|part| match winners.get(&part.category) {
        Some(&selected) if selected != part.key => {
            issues.push(AssemblyIssue::Conflict {
                part: part.key,
                selected,
            });
            false
        }
        _ => true,
    });
    parts.sort_by(|left, right| {
        (
            draw_layer(left.category).unwrap_or(7),
            left.data.overlay_priority,
        )
            .cmp(&(
                draw_layer(right.category).unwrap_or(7),
                right.data.overlay_priority,
            ))
            .then_with(|| left.data.sort_priority.total_cmp(&right.data.sort_priority))
    });
    let mut usable = true;
    if authored {
        for category in [FACE, TOP, BOTTOM] {
            if !winners.contains_key(&category) {
                issues.push(AssemblyIssue::MissingRequired { category });
                usable = false;
            }
        }
    }
    let mut bounds: Option<Bounds> = None;
    let (mut vertex_offset, mut index_offset) = (0, 0);
    for part in &mut parts {
        let (mut vertices, mut indices) = (0, 0);
        for mesh in part.meshes() {
            vertices += mesh.positions.len();
            indices += mesh.indices.len();
            if let Some(bounds) = &mut bounds {
                bounds.include(mesh.bounds.min);
                bounds.include(mesh.bounds.max);
            } else {
                bounds = Some(mesh.bounds);
            }
        }
        part.vertex_range = vertex_offset..vertex_offset + vertices;
        part.index_range = index_offset..index_offset + indices;
        vertex_offset += vertices;
        index_offset += indices;
    }
    CharacterScene {
        parts,
        bounds,
        issues,
        usable: usable && bounds.is_some(),
    }
}
