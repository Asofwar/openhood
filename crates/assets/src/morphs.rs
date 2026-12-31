use std::{
    borrow::Cow,
    collections::{BTreeMap, BTreeSet},
};

use anyhow::{ensure, Result};
use oh_dbpf::Tgi;
use oh_formats::{casp, morphs as format, objd, sim_presets::Outfit, types};
use oh_vfs::Vfs;

use crate::{
    character::CharacterSpec,
    character_assembly::{CharacterMesh, CharacterScene, ScenePart},
};

/// Associates a user-authored control with part data.
#[derive(Clone, Copy, Debug)]
pub enum Binding {
    /// Consults the selected parts' own Fat, Fit, Thin or Special CASP slot.
    PartRole(casp::Role),
    /// Applies an explicit BGEO or blend chain only to the given CASP.
    Resource { part: Tgi, source: Tgi },
}

/// One issue encountered while resolving or applying a control.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MorphProblem {
    UnknownControl,
    MissingLink,
    MissingResource { resource: Tgi },
    Placeholder { resource: Tgi },
    Unreadable { resource: Tgi, reason: String },
    UnsupportedTarget { resource: Tgi },
    CyclicLink { resource: Tgi },
    IncompatibleMesh { mesh: Tgi, geometry: Tgi },
    NoDelta { vertices: usize },
}

/// Associates a diagnostic with the control and optional part that produced it.
#[derive(Debug)]
pub struct MorphIssue {
    pub control: String,
    pub part: Option<Tgi>,
    pub problem: MorphProblem,
}

/// One mesh with evaluated positions and normals and the original indexed attributes.
pub struct DeformedMesh<'a> {
    pub part: Tgi,
    pub source: &'a CharacterMesh,
    pub positions: Cow<'a, [[f32; 3]]>,
    pub normals: Option<Cow<'a, [[f32; 3]]>>,
}

/// Evaluated triangle buffers in the assembled scene's original order.
pub struct DeformedCharacter<'a> {
    pub meshes: Vec<DeformedMesh<'a>>,
    pub issues: Vec<MorphIssue>,
}

/// An applicable local bone adjustment with its combined outfit and blend weight.
#[derive(Debug)]
pub struct WeightedBoneDelta {
    pub delta: format::BoneDelta,
    pub weight: f32,
}

/// Resolved bone operations and any unavailable links in the active morphs.
#[derive(Debug, Default)]
pub struct BoneMorphs {
    pub adjustments: Vec<WeightedBoneDelta>,
    pub issues: Vec<MorphIssue>,
}

pub(crate) fn outfit_bone_morphs(vfs: &Vfs, outfit: &Outfit) -> BoneMorphs {
    read_bone_morphs(vfs, outfit, None)
}

/// The facial weights by their place in the outfit. A key stored twice keeps its
/// first place and takes its last weight, as in the original.
pub(crate) fn face_weights(outfit: &Outfit) -> Vec<(usize, Tgi, f32)> {
    let mut weights: Vec<(usize, Tgi, f32)> = Vec::with_capacity(outfit.face_blends.len());
    for (index, blend) in outfit.face_blends.iter().enumerate() {
        let Some(key) = blend.key else {
            continue;
        };
        match weights.iter_mut().find(|(_, known, _)| *known == key) {
            Some((_, _, weight)) => *weight = blend.weight,
            None => weights.push((index, key, blend.weight)),
        }
    }
    weights
}

/// Resolve the first matching pose variant using the builder's normalized
/// age, sex and species flags and the current body controls.
pub fn builder_bone_morphs(vfs: &Vfs, outfit: &Outfit, flags: u32) -> BoneMorphs {
    read_bone_morphs(vfs, outfit, Some(flags))
}

fn read_bone_morphs(vfs: &Vfs, outfit: &Outfit, builder: Option<u32>) -> BoneMorphs {
    let appearance = &outfit.appearance;
    let species = match appearance.species {
        Some(0x10000) => 0x100,
        species => species.unwrap_or_default() & 0xcf00,
    };
    let applicability = species | appearance.age | appearance.gender;
    let mut result = BoneMorphs::default();
    for (index, key, control) in face_weights(outfit) {
        if control == 0. || !matches!(key.type_id, types::FACE | types::PET_BLEND) {
            continue;
        }
        let name = format!("face_{index}");
        let blend = match read(vfs, key, format::parse_blend) {
            Ok(blend) => blend,
            Err(problem) => {
                result.issues.push(issue(&name, None, problem));
                continue;
            }
        };
        let mut selected = None;
        let amount = builder.map_or(control, |_| {
            builder_weight(key.instance, control, appearance)
        });
        for reference in blend.regions.into_iter().flat_map(|region| region.bones) {
            let weight = amount * reference.amount;
            let Some(target) = reference.target.filter(|_| {
                weight != 0.
                    && builder.map_or_else(
                        || applicable(applicability, reference.applicability),
                        |flags| {
                            let mask = reference.applicability;
                            builder_matches(flags, mask) && *selected.get_or_insert(mask) == mask
                        },
                    )
            }) else {
                continue;
            };
            let keys = match target.type_id {
                types::BONE_DELTA => vec![target],
                types::VPXY => match read(vfs, target, objd::parse_vpxy_references) {
                    Ok(links) => links
                        .into_iter()
                        .map(|link| link.key)
                        .filter(|key| key.type_id == types::BONE_DELTA)
                        .collect(),
                    Err(problem) => {
                        result.issues.push(issue(&name, None, problem));
                        continue;
                    }
                },
                _ => {
                    result.issues.push(issue(
                        &name,
                        None,
                        MorphProblem::UnsupportedTarget { resource: target },
                    ));
                    continue;
                }
            };
            for key in keys {
                match read(vfs, key, format::parse_bone_deltas) {
                    Ok(deltas) => result.adjustments.extend(
                        deltas
                            .into_iter()
                            .map(|delta| WeightedBoneDelta { delta, weight }),
                    ),
                    Err(problem) => result.issues.push(issue(&name, None, problem)),
                }
            }
        }
    }
    result
}

fn builder_matches(mut flags: u32, mut mask: u32) -> bool {
    if flags & 0xcf00 == 0x700 {
        flags -= 0x400;
    }
    if flags & 0xcf00 != 0x100 && flags & 0x7f == 0x40 {
        flags -= 0x20;
    }
    if flags & 0xcf00 == 0x500 && flags & 0x7f == 4 {
        flags -= 0x100;
    }
    if mask & 0xcf00 == 0 {
        mask |= 0x100;
    }
    (mask & flags & 0x307f) == (flags & 0x307f) && (mask ^ flags) & 0xcf00 == 0
}

fn builder_weight(
    instance: u64,
    mut weight: f32,
    appearance: &oh_formats::sim_presets::Appearance,
) -> f32 {
    let [a, b, c] = appearance.body_weights.unwrap_or_default();
    match instance {
        0x35d3_4e5f_520d_0297 if weight > 0. => {
            for value in [a, appearance.morph_d.unwrap_or_default()] {
                if value > 0.2 {
                    weight *= 1. - (value - 0.2) * 0.75;
                }
            }
        }
        0x36d2_6200_0f21_0403 => {
            for value in [b, c] {
                if value > 0.5 {
                    weight *= 1. - (value - 0.5);
                }
            }
        }
        _ => {}
    }
    weight
}

/// Resolves the named controls and evaluates each mesh afresh from neutral vertices.
/// A negative weight leaves positions and normals alone, as in the original: it acts on
/// bones. The other side of a two-sided slider is a shape with its own positive weight.
pub fn deform<'a>(
    vfs: &Vfs,
    scene: &'a CharacterScene,
    spec: &CharacterSpec,
    bindings: &BTreeMap<String, Binding>,
) -> Result<DeformedCharacter<'a>> {
    spec.validate()?;
    let mut result = DeformedCharacter {
        meshes: Vec::new(),
        issues: Vec::new(),
    };
    let mut resolver = Resolver {
        vfs,
        geometry: BTreeMap::new(),
    };
    let mut controls = Vec::new();
    for (name, &weight) in &spec.morphs {
        if weight <= 0. {
            continue;
        }
        match bindings.get(name) {
            Some(binding) => controls.push((name, weight, binding)),
            None => result
                .issues
                .push(issue(name, None, MorphProblem::UnknownControl)),
        }
    }

    let mut linked = BTreeSet::new();
    for part in &scene.parts {
        let mut meshes = part
            .meshes()
            .map(|source| DeformedMesh {
                part: part.key,
                source,
                positions: Cow::Borrowed(&source.positions),
                normals: source.normals.as_deref().map(Cow::Borrowed),
            })
            .collect::<Vec<_>>();
        for &(name, weight, binding) in &controls {
            let Some(root) = root_for(part, *binding) else {
                continue;
            };
            linked.insert(name);
            let mut links = GeometryLinks::default();
            resolver.follow(root, part.applicability, 1., &mut links)?;
            result.issues.extend(
                links
                    .problems
                    .into_iter()
                    .map(|problem| issue(name, Some(part.key), problem)),
            );
            for (key, multiplier) in links.targets {
                let source = match resolver.geometry(key) {
                    Ok(geometry) => geometry,
                    Err(problem) => {
                        result
                            .issues
                            .push(issue(name, Some(part.key), problem.clone()));
                        continue;
                    }
                };
                let levels = source
                    .regions
                    .iter()
                    .filter(|region| applicable(part.applicability, region.applicability))
                    .filter_map(|region| region.levels.get(usize::from(part.lod.unwrap_or(0))))
                    .collect::<Vec<_>>();
                if !levels.iter().any(|level| level.has_deltas()) {
                    continue;
                }
                let mut matched = false;
                let mut first_mismatch = None;
                for mesh in &mut meshes {
                    match apply(mesh, key, &levels, weight * multiplier)? {
                        Some(problem @ MorphProblem::IncompatibleMesh { .. }) => {
                            first_mismatch.get_or_insert(problem);
                        }
                        problem => {
                            matched = true;
                            if let Some(problem) = problem {
                                result.issues.push(issue(name, Some(part.key), problem));
                            }
                        }
                    }
                }
                // A BGEO region can target a subset of the selected GEOM meshes.
                if !matched {
                    if let Some(problem) = first_mismatch {
                        result.issues.push(issue(name, Some(part.key), problem));
                    }
                }
            }
        }
        result.meshes.extend(meshes);
    }
    result.issues.extend(
        controls
            .iter()
            .filter(|(name, _, _)| !linked.contains(name))
            .map(|(name, _, _)| issue(name, None, MorphProblem::MissingLink)),
    );
    Ok(result)
}

fn root_for(part: &ScenePart, binding: Binding) -> Option<Tgi> {
    match binding {
        Binding::PartRole(role) => {
            part.morph_links()
                .iter()
                .find(|link| link.role == role)?
                .target
        }
        Binding::Resource {
            part: target,
            source,
        } => (part.key == target).then_some(source),
    }
}

fn issue(name: &str, part: Option<Tgi>, problem: MorphProblem) -> MorphIssue {
    MorphIssue {
        control: name.to_owned(),
        part,
        problem,
    }
}

fn applicable(left: u32, right: u32) -> bool {
    let species = (left & 0xcf00, right & 0xcf00);
    (species.0 == 0 || species.1 == 0 || species.0 == species.1)
        && [0x7f, 0x3000, 0x0030_0000].into_iter().all(|mask| {
            let (left, right) = (left & mask, right & mask);
            left == 0 || right == 0 || (left & right) != 0
        })
}

fn apply(
    mesh: &mut DeformedMesh<'_>,
    geometry: Tgi,
    levels: &[&format::Level],
    weight: f32,
) -> Result<Option<MorphProblem>> {
    ensure!(weight.is_finite(), "nonfinite linked weight for {geometry}");
    let incompatible = MorphProblem::IncompatibleMesh {
        mesh: mesh.source.key,
        geometry,
    };
    let Some(ids) = mesh.source.vertex_ids.as_deref() else {
        return Ok(Some(incompatible));
    };
    let mut matched = 0;
    let mut no_delta = 0;
    for (index, &id) in ids.iter().enumerate() {
        let Some(level) = levels.iter().find(|level| level.contains(id)) else {
            continue;
        };
        matched += 1;
        let Some(delta) = level.delta(id) else {
            no_delta += 1;
            continue;
        };
        if let Some(delta) = delta.position {
            accumulate(&mut mesh.positions.to_mut()[index], delta, weight)?;
        }
        if let (Some(delta), Some(normals)) = (delta.normal, &mut mesh.normals) {
            accumulate(&mut normals.to_mut()[index], delta, weight)?;
        }
    }
    Ok(if matched == 0 {
        Some(incompatible)
    } else if no_delta > 0 {
        Some(MorphProblem::NoDelta { vertices: no_delta })
    } else {
        None
    })
}

fn accumulate(target: &mut [f32; 3], delta: [f32; 3], weight: f32) -> Result<()> {
    for (value, delta) in target.iter_mut().zip(delta) {
        *value += delta * weight;
        ensure!(value.is_finite(), "nonfinite deformed vertex");
    }
    Ok(())
}

struct Resolver<'a> {
    vfs: &'a Vfs,
    geometry: BTreeMap<Tgi, Result<format::Geometry, MorphProblem>>,
}

#[derive(Default)]
struct GeometryLinks {
    targets: BTreeMap<Tgi, f32>,
    problems: Vec<MorphProblem>,
    active: BTreeSet<Tgi>,
}

impl Resolver<'_> {
    fn geometry(&mut self, key: Tgi) -> &Result<format::Geometry, MorphProblem> {
        self.geometry
            .entry(key)
            .or_insert_with(|| read(self.vfs, key, format::parse_geometry))
    }

    fn follow(
        &self,
        key: Tgi,
        applicability: u32,
        amount: f32,
        links: &mut GeometryLinks,
    ) -> Result<()> {
        if amount == 0. {
            return Ok(());
        }
        ensure!(amount.is_finite(), "nonfinite linked weight for {key}");
        if !links.active.insert(key) {
            links
                .problems
                .push(MorphProblem::CyclicLink { resource: key });
            return Ok(());
        }
        if links.active.len() > 8 {
            links
                .problems
                .push(MorphProblem::UnsupportedTarget { resource: key });
        } else {
            match key.type_id {
                types::BGEO => {
                    links.targets.entry(key).or_insert(amount);
                }
                types::FACE | types::BLEND_INFO | types::PET_BLEND => {
                    match read(self.vfs, key, format::parse_blend) {
                        Ok(blend) => {
                            if let Some(geometry) = blend.geometry.filter(|key| key.instance != 0) {
                                self.follow(geometry, applicability, amount, links)?;
                            } else {
                                let mut found = false;
                                for reference in
                                    blend.regions.iter().flat_map(|region| &region.geometry)
                                {
                                    if let Some(target) = reference.target.filter(|_| {
                                        applicable(applicability, reference.applicability)
                                    }) {
                                        found = true;
                                        self.follow(
                                            target,
                                            applicability,
                                            amount * reference.amount,
                                            links,
                                        )?;
                                    }
                                }
                                if !found {
                                    links.problems.push(MorphProblem::MissingLink);
                                }
                            }
                        }
                        Err(problem) => links.problems.push(problem),
                    }
                }
                types::VPXY => match read(self.vfs, key, objd::parse_vpxy_references) {
                    Ok(references) => {
                        let mut found = false;
                        for reference in references
                            .iter()
                            .filter(|reference| reference.key.type_id == types::BGEO)
                        {
                            found = true;
                            self.follow(reference.key, applicability, amount, links)?;
                        }
                        if !found {
                            links.problems.push(MorphProblem::MissingLink);
                        }
                    }
                    Err(problem) => links.problems.push(problem),
                },
                _ => links
                    .problems
                    .push(MorphProblem::UnsupportedTarget { resource: key }),
            }
        }
        links.active.remove(&key);
        Ok(())
    }
}

fn read<T, E: std::error::Error + 'static>(
    vfs: &Vfs,
    key: Tgi,
    parse: impl FnOnce(&[u8]) -> Result<T, E>,
) -> Result<T, MorphProblem> {
    let entry = vfs
        .find(&key)
        .ok_or(MorphProblem::MissingResource { resource: key })?;
    let error = |reason| MorphProblem::Unreadable {
        resource: key,
        reason,
    };
    let bytes = vfs.read(&entry).map_err(|e| error(e.to_string()))?;
    parse(&bytes).map_err(|e| {
        if matches!(
            (&e as &dyn std::error::Error).downcast_ref(),
            Some(format::Error::Placeholder)
        ) {
            MorphProblem::Placeholder { resource: key }
        } else {
            error(e.to_string())
        }
    })
}
