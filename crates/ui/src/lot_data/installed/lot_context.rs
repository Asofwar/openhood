//! Authored opaque distance models from lots surrounding the selected lot.

use std::{collections::BTreeSet, path::Path};

use anyhow::{ensure, Context, Result};
use glam::{DVec2, Quat, Vec3};
use oh_dbpf::{Package, Tgi};
use oh_formats::{lot, rcol, types};
use oh_render::preview::{prepare_mesh, PreparedMesh};

use super::resource;

const TILE_SIZE: u32 = 256;
const TILE_HALF: DVec2 = DVec2::splat(TILE_SIZE as f64 / 2.0);
const OPAQUE_DISTANCE_GROUP: u32 = 0x00b0_c507;
const LOT_IMPOSTER_SHADER: u32 = 0x6860_1de3;
const IMPOSTER_TEXTURE: u32 = 0xbdcf_71c5;
const IMPOSTER_TEXTURE_AO_AND_SI: u32 = 0x15c9_d298;

/// Neighboring opaque geometry and per-resource diagnostics.
#[derive(Default)]
pub(in crate::lot_data) struct ContextModels {
    pub models: Vec<ContextModel>,
    pub issues: Vec<String>,
}

/// One authored MODL in selected-lot coordinates with its world-package DDS bindings.
pub(in crate::lot_data) struct ContextModel {
    pub instance: u64,
    pub mesh: PreparedMesh,
    pub textures: Vec<Option<Tgi>>,
    pub ao_textures: Vec<Option<Tgi>>,
}

/// The packages that hold lot distance models and their baked atlases.
///
/// A saved neighborhood stores only the models the game rebuilt; every other
/// lot keeps the model from the base world that the save is layered on.
pub(in crate::lot_data) struct DistanceSources {
    primary: Package,
    base: Option<Package>,
}

impl DistanceSources {
    /// Opens a world or save and, for a save, the base world it overrides.
    pub(in crate::lot_data) fn open(world: &Path, base: Option<&Path>) -> Result<Self> {
        let open =
            |path: &Path| Package::open(path).with_context(|| format!("open {}", path.display()));
        Ok(Self {
            primary: open(world)?,
            base: base.map(open).transpose()?,
        })
    }

    /// The package whose LDES entries list the lots of the opened world or save.
    pub(in crate::lot_data) fn primary(&self) -> &Package {
        &self.primary
    }

    /// Returns the package holding a lot's opaque distance model, preferring the save's copy.
    pub(in crate::lot_data) fn for_lot(&self, instance: u64) -> &Package {
        let key = distance_model_key(instance);
        match &self.base {
            Some(base) if !contains(&self.primary, key) && contains(base, key) => base,
            _ => &self.primary,
        }
    }
}

fn contains(package: &Package, key: Tgi) -> bool {
    package.entries().iter().any(|entry| entry.tgi == key)
}

fn distance_model_key(instance: u64) -> Tgi {
    Tgi {
        type_id: types::MODL,
        group: OPAQUE_DISTANCE_GROUP,
        instance,
    }
}

/// Reads same-world opaque distance models overlapping the supplied terrain tiles.
pub(in crate::lot_data) fn read(
    sources: &DistanceSources,
    center_instance: u64,
    selected_origin: [f32; 3],
    selected_heading: f32,
    tile_origins: &[[u32; 2]],
) -> Result<ContextModels> {
    if tile_origins.is_empty() {
        return Ok(ContextModels::default());
    }
    read_package(
        sources,
        center_instance,
        selected_origin,
        selected_heading,
        tile_origins,
    )
}

fn read_package(
    sources: &DistanceSources,
    center_instance: u64,
    selected_origin: [f32; 3],
    selected_heading: f32,
    tile_origins: &[[u32; 2]],
) -> Result<ContextModels> {
    let selected_origin = Vec3::from_array(selected_origin);
    ensure!(
        selected_origin.is_finite() && selected_heading.is_finite(),
        "invalid selected lot transform"
    );
    let to_selected = Quat::from_rotation_y(-selected_heading);
    let tiles = tile_origins
        .iter()
        .map(|&[x, z]| {
            ensure!(
                x.checked_add(TILE_SIZE).is_some() && z.checked_add(TILE_SIZE).is_some(),
                "world terrain tile bounds overflow"
            );
            Ok(DVec2::new(f64::from(x), f64::from(z)) + TILE_HALF)
        })
        .collect::<Result<Vec<_>>>()?;
    let mut context = ContextModels::default();
    let mut seen = BTreeSet::new();
    let package = sources.primary();
    for entry in package
        .entries()
        .iter()
        .filter(|entry| entry.tgi.type_id == types::LDES && entry.tgi.instance != center_instance)
    {
        let instance = entry.tgi.instance;
        let model = (|| -> Result<Option<ContextModel>> {
            let bytes = package.read(entry)?;
            let descriptor = lot::parse_description(&bytes)?;
            let footprint = Footprint::new(&descriptor);
            if !tiles.iter().any(|&tile| footprint.overlaps(tile)) || !seen.insert(instance) {
                return Ok(None);
            }
            let rotation = to_selected * Quat::from_rotation_y(descriptor.heading);
            let translation = to_selected * (Vec3::from_array(descriptor.origin) - selected_origin);
            read_model(sources.for_lot(instance), instance, rotation, translation).map(Some)
        })();
        match model {
            Ok(Some(model)) => context.models.push(model),
            Ok(None) => {}
            Err(error) => context
                .issues
                .push(format!("Neighbor lot {instance:016X}: {error:#}")),
        }
    }
    context.models.sort_by_key(|model| model.instance);
    Ok(context)
}

struct Footprint {
    center: DVec2,
    half: DVec2,
    x_axis: DVec2,
    z_axis: DVec2,
}

impl Footprint {
    fn new(descriptor: &lot::Description<'_>) -> Self {
        let half = DVec2::new(
            f64::from(descriptor.dimensions[0]),
            f64::from(descriptor.dimensions[1]),
        ) * 0.5;
        let origin = DVec2::new(
            f64::from(descriptor.origin[0]),
            f64::from(descriptor.origin[2]),
        );
        let (sin, cos) = f64::from(descriptor.heading).sin_cos();
        let x_axis = DVec2::new(cos, -sin);
        let z_axis = DVec2::new(sin, cos);
        Self {
            center: origin + x_axis * half.x + z_axis * half.y,
            half,
            x_axis,
            z_axis,
        }
    }

    fn overlaps(&self, tile_center: DVec2) -> bool {
        let delta = self.center - tile_center;
        let world_half = self.x_axis.abs() * self.half.x + self.z_axis.abs() * self.half.y;
        if !delta.abs().cmplt(world_half + TILE_HALF).all() {
            return false;
        }
        let x_extent = TILE_HALF.dot(self.x_axis.abs());
        let z_extent = TILE_HALF.dot(self.z_axis.abs());
        delta.dot(self.x_axis).abs() < self.half.x + x_extent
            && delta.dot(self.z_axis).abs() < self.half.y + z_extent
    }
}

/// Reads the selected lot's own opaque shell directly in lot-local coordinates.
pub(in crate::lot_data) fn selected_model(
    package: &Package,
    instance: u64,
) -> Result<ContextModel> {
    read_model(package, instance, Quat::IDENTITY, Vec3::ZERO)
}

fn read_model(
    package: &Package,
    instance: u64,
    rotation: Quat,
    translation: Vec3,
) -> Result<ContextModel> {
    let OpaqueDistance {
        mut mesh,
        textures,
        ao_textures,
    } = read_opaque_distance_in(package, instance)?;
    for position in &mut mesh.positions {
        *position = (translation + rotation * Vec3::from_array(*position)).to_array();
    }
    for normal in &mut mesh.normals {
        *normal = (rotation * Vec3::from_array(*normal)).to_array();
    }
    let mesh = prepare_mesh(&mesh)?;
    Ok(ContextModel {
        instance,
        mesh,
        textures,
        ao_textures,
    })
}

pub(super) struct OpaqueDistance {
    pub mesh: rcol::Mesh,
    pub textures: Vec<Option<Tgi>>,
    pub ao_textures: Vec<Option<Tgi>>,
}

/// Reads a lot's opaque distance model from the package that holds it: the save's own
/// copy, or the base world's when the save did not rebuild that lot.
pub(super) fn read_opaque_distance(
    sources: &DistanceSources,
    instance: u64,
) -> Result<OpaqueDistance> {
    read_opaque_distance_in(sources.for_lot(instance), instance)
}

fn read_opaque_distance_in(package: &Package, instance: u64) -> Result<OpaqueDistance> {
    let data = resource(package, distance_model_key(instance))?;
    let graph = rcol::parse(&data)?;
    let lod = graph
        .lods()?
        .into_iter()
        .min_by_key(|lod| lod.id)
        .context("missing opaque distance LOD")?;
    let source = graph.decode_lod(&lod, |target| resource(package, target).ok())?;
    let mut textures = Vec::with_capacity(source.parts.len());
    let mut ao_textures = Vec::with_capacity(source.parts.len());
    for (ordinal, part) in source.parts.iter().enumerate() {
        if part.indices.is_empty() {
            textures.push(None);
            ao_textures.push(None);
            continue;
        }
        ensure!(
            source.part_shader(ordinal) == Some(LOT_IMPOSTER_SHADER)
                && matches!(part.materials.as_slice(), [material] if material.type_id == types::MATD),
            "unsupported opaque distance material on part {ordinal}"
        );
        let texture = |parameter| {
            part.textures
                .iter()
                .find(|binding| binding.parameter == parameter)
                .map(|binding| binding.texture)
                .filter(|key| {
                    key.type_id == types::DDS
                        && package.entries().iter().any(|entry| entry.tgi == *key)
                })
        };
        textures.push(Some(texture(IMPOSTER_TEXTURE).with_context(|| {
            format!("missing primary imposter DDS on part {ordinal}")
        })?));
        ao_textures.push(texture(IMPOSTER_TEXTURE_AO_AND_SI));
    }
    ensure!(
        textures.iter().any(Option::is_some),
        "no opaque distance draw parts"
    );

    Ok(OpaqueDistance {
        mesh: source,
        textures,
        ao_textures,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_save_falls_back_to_the_base_world_for_distance_models_it_lacks() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let write = |name: &str, instances: &[(u64, u8)]| -> Result<std::path::PathBuf> {
            let mut writer = oh_dbpf::PackageWriter::new();
            for &(instance, tag) in instances {
                writer.add(distance_model_key(instance), &[tag], false)?;
            }
            let path = dir.path().join(name);
            std::fs::write(&path, writer.finish()?)?;
            Ok(path)
        };
        let save = write("scenic_0x00000001.nhd", &[(1, b's')])?;
        let base = write("scenic.world", &[(1, b'b'), (2, b'b')])?;
        let first = |package: &Package, instance| -> Result<Vec<u8>> {
            Ok(resource(package, distance_model_key(instance))?.into_owned())
        };

        let layered = DistanceSources::open(&save, Some(&base))?;
        assert_eq!(first(layered.for_lot(1), 1)?, b"s");
        assert_eq!(first(layered.for_lot(2), 2)?, b"b");
        // A lot missing from both packages keeps the save, which reports the missing model.
        assert!(first(layered.for_lot(3), 3).is_err());

        let alone = DistanceSources::open(&save, None)?;
        assert!(first(alone.for_lot(2), 2).is_err());
        Ok(())
    }

    #[test]
    fn clips_the_rotated_footprint_against_the_tile_corners() {
        let cos = std::f64::consts::FRAC_1_SQRT_2;
        let footprint = Footprint {
            center: DVec2::new(257.5, 257.5),
            half: DVec2::new(4.0, 0.25),
            x_axis: DVec2::new(cos, -cos),
            z_axis: DVec2::new(cos, cos),
        };
        assert!(!footprint.overlaps(TILE_HALF));
        assert!(footprint.overlaps(TILE_HALF + DVec2::new(f64::from(TILE_SIZE), 0.0)));
    }

    #[test]
    #[ignore = "requires OPENHOOD_GAME_DIR with an installed Sunset Valley world"]
    fn reads_the_nearest_authored_opaque_neighbor_of_monotone() -> Result<()> {
        let root = std::env::var_os("OPENHOOD_GAME_DIR").context("set OPENHOOD_GAME_DIR")?;
        let world = std::path::PathBuf::from(root)
            .join("GameData/Shared/NonPackaged/Worlds/Sunset Valley.world");
        let sources = DistanceSources::open(&world, None)?;
        let package = sources.primary();
        let center = Tgi {
            type_id: types::LDES,
            group: 0,
            instance: 0x6c11_001b_a64b_daf0,
        };
        let descriptor = resource(package, center)?;
        let descriptor = lot::parse_description(&descriptor)?;
        let context = read_package(
            &sources,
            center.instance,
            descriptor.origin,
            descriptor.heading,
            &[[1024, 768], [1024, 1024]],
        )?;
        assert_eq!(context.models.len(), 34, "{:?}", context.issues);
        assert!(context.issues.is_empty(), "{:?}", context.issues);
        assert!(context
            .models
            .iter()
            .all(|model| model.instance != center.instance));
        let nearest = context
            .models
            .iter()
            .find(|model| model.instance == 0x6c11_001b_93ea_37d0)
            .context("missing the nearest opaque lot model")?;
        assert_eq!(nearest.mesh.vertices.len(), 2_185);
        assert_eq!(nearest.mesh.triangles.len(), 1_116 * 3);
        assert_eq!(
            nearest.textures,
            [Some(Tgi {
                type_id: types::DDS,
                group: 0x00b0_c507,
                instance: nearest.instance
            })]
        );
        assert_eq!(
            nearest.ao_textures,
            [Some(Tgi {
                type_id: types::DDS,
                group: 0x007e_7555,
                instance: nearest.instance
            })]
        );
        Ok(())
    }
}
