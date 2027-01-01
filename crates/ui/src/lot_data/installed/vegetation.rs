use std::{
    collections::{BTreeMap, BTreeSet},
    f32::consts::TAU,
    sync::{Arc, Mutex, PoisonError, Weak},
};

use anyhow::{bail, Context, Error, Result};
use glam::Vec3;
use oh_dbpf::Tgi;
use oh_formats::{rcol::Mesh, speedtree, types};
use oh_render::preview::{prepare_mesh, Instance};
use oh_vfs::Vfs;

use crate::viewer_data::ColorLod;

mod grown;
pub(crate) use grown::{Grown, Portion};

pub(crate) struct VerticalBillboard {
    /// Empty for a plant that has no picture and is only drawn grown.
    pub(crate) frames: Vec<[[f32; 2]; 4]>,
    pub(crate) grown: Option<Arc<Grown>>,
    pub(crate) plant_type: speedtree::PlantType,
    bounds: [[f32; 3]; 2],
}

impl VerticalBillboard {
    #[cfg(test)]
    pub(crate) fn of_bounds(bounds: [[f32; 3]; 2]) -> Self {
        Self {
            frames: vec![[[0.; 2]; 4]],
            grown: None,
            plant_type: speedtree::PlantType::Large,
            bounds,
        }
    }

    /// Bounds of the tree at its authored orientation and instance scale.
    pub(crate) fn culling_bounds(&self, position: Vec3, yaw: f32, scale: f32) -> [[f32; 3]; 2] {
        let [min, max] = self.bounds.map(Vec3::from_array);
        let center = (min * 0.5 + max * 0.5) * scale;
        let half = (max - min) * (0.5 * scale);
        let (sin, cos) = yaw.sin_cos();
        let center = position
            + Vec3::new(
                cos * center.x + sin * center.z,
                center.y,
                cos * center.z - sin * center.x,
            );
        let half = Vec3::new(
            cos.abs() * half.x + sin.abs() * half.z,
            half.y,
            cos.abs() * half.z + sin.abs() * half.x,
        );
        [(center - half).to_array(), (center + half).to_array()]
    }

    /// Width of the box along the X axis that `yaw` is measured from.
    pub(crate) fn width(&self, yaw: f32, scale: f32) -> f32 {
        let [min, max] = self.culling_bounds(Vec3::ZERO, yaw, scale);
        max[0] - min[0]
    }

    pub(crate) fn instance(
        &self,
        transform: Instance,
        direction_world: [f32; 3],
        yaw_world: f32,
    ) -> Instance {
        if self.frames.is_empty() {
            return transform;
        }
        let (first, second, fraction) = self.frame_selection(direction_world, yaw_world);
        let Some(primary) = frame_transform(self.frames[0], self.frames[first]) else {
            return transform;
        };
        let Some(secondary) = frame_transform(self.frames[0], self.frames[second]) else {
            return transform;
        };
        let first_weight = 0.01 + 0.9 * (1. - fraction);
        transform.with_billboard_frames(
            primary,
            secondary,
            1. - first_weight,
            0.01 + 0.9 * fraction,
        )
    }

    fn frame_selection(&self, [x, _, z]: [f32; 3], yaw: f32) -> (usize, usize, f32) {
        let mut azimuth = z.atan2(-x);
        if azimuth.abs() < 0.01 {
            azimuth = 0.01;
        }
        let count = self.frames.len();
        let frame = (azimuth - yaw).rem_euclid(TAU) / TAU * count as f32;
        let first = frame as usize % count;
        (first, (first + 1) % count, frame.fract())
    }
}

fn atlas_rect([[right, top], _, [left, bottom], _]: [[f32; 2]; 4]) -> [f32; 4] {
    [left, top, right, bottom]
}

// Endpoints for remapping the existing frame-zero mesh UV to a selected atlas cell.
fn frame_transform(from: [[f32; 2]; 4], to: [[f32; 2]; 4]) -> Option<[f32; 4]> {
    let [u0, v0, u1, v1] = atlas_rect(from).map(f64::from);
    let [su0, sv0, su1, sv1] = atlas_rect(to).map(f64::from);
    let scale_u = (su1 - su0) / (u1 - u0);
    let scale_v = (sv1 - sv0) / (v1 - v0);
    let left = su0 - u0 * scale_u;
    let top = sv0 - v0 * scale_v;
    let bounds = [left, top, left + scale_u, top + scale_v].map(|x| x as f32);
    bounds
        .iter()
        .all(|value| value.is_finite())
        .then_some(bounds)
}

/// Base game tree that the original draws for a plant without a definition, such
/// as store content that this player does not have.
const FALLBACK: Tgi = Tgi {
    type_id: types::SPT2,
    group: 0,
    instance: 0x68ce_ee7b_a239_93b4,
};

fn definition(model: Tgi) -> Tgi {
    Tgi {
        type_id: speedtree::SPT,
        ..model
    }
}

/// What a plant needs from its definition.
struct Definition {
    plant_type: speedtree::PlantType,
    picture: Option<speedtree::Billboard>,
    grown: Option<Grown>,
}

fn parse(spt: &[u8], group: u32) -> Result<Definition> {
    Ok(Definition {
        plant_type: speedtree::plant_type(spt)?,
        picture: speedtree::billboard(spt, group)?,
        grown: None,
    })
}

/// The plant to draw for `model` with its definition: itself, or the fallback when
/// its own definition is missing or damaged. The last value tells why.
fn drawn_plant(
    model: Tgi,
    read: impl Fn(Tgi) -> Result<Definition>,
) -> Result<(Tgi, Definition, Option<Error>)> {
    match read(model) {
        Ok(definition) => Ok((model, definition, None)),
        // Without the fallback the error names the plant that was asked for.
        Err(error) => match read(FALLBACK) {
            Ok(definition) => Ok((FALLBACK, definition, Some(error))),
            Err(_) => Err(error),
        },
    }
}

/// Reports a plant without a usable definition once, however often its model is
/// loaded again.
fn report_missing(model: Tgi, reason: &Error) {
    static REPORTED: Mutex<BTreeSet<Tgi>> = Mutex::new(BTreeSet::new());
    let mut reported = REPORTED.lock().unwrap_or_else(PoisonError::into_inner);
    if reported.insert(model) {
        eprintln!(
            "TREE_MISSING key={} drawn={} reason={reason:#}",
            definition(model),
            definition(FALLBACK)
        );
    }
}

/// Triangles of a kind, one copy for all models that draw it: every plant without
/// a definition draws the same fallback.
fn share(plant: Tgi, grown: Grown) -> Arc<Grown> {
    static KINDS: Mutex<BTreeMap<Tgi, Weak<Grown>>> = Mutex::new(BTreeMap::new());
    let mut kinds = KINDS.lock().unwrap_or_else(PoisonError::into_inner);
    let held = kinds.get(&plant).and_then(Weak::upgrade);
    if let Some(held) = held.filter(|held| held.is_like(&grown)) {
        return held;
    }
    kinds.retain(|_, kind| kind.strong_count() > 0);
    let grown = Arc::new(grown);
    kinds.insert(plant, Arc::downgrade(&grown));
    grown
}

/// Grows a plant and builds a camera-facing plane with its original vertical atlas
/// frames for the distance. A plant without such a picture gets a mesh that is
/// never drawn and takes the clicks.
pub(crate) fn load(vfs: &Vfs, model: Tgi) -> Result<ColorLod> {
    let requested = model;
    let (model, plant, failure) = drawn_plant(requested, |model| {
        let spt = definition(model);
        let entry = vfs
            .find(&spt)
            .with_context(|| format!("missing SpeedTree definition {spt}"))?;
        let bytes = vfs.read(&entry)?;
        let read = || -> Result<Definition> {
            Ok(Definition {
                grown: Grown::new(&bytes, model.group, |key| vfs.find(key).is_some())?,
                ..parse(&bytes, model.group)?
            })
        };
        read().with_context(|| format!("damaged SpeedTree definition {spt}"))
    })?;
    if let Some(reason) = failure {
        report_missing(requested, &reason);
    }
    let picture = plant.picture.filter(|picture| !picture.frames.is_empty());
    let picture = picture.map(|picture| {
        vfs.find(&picture.texture)
            .with_context(|| format!("missing SpeedTree billboard image {}", picture.texture))?;
        Ok((picture.frames, vec![picture.texture]))
    });
    let (frames, colors) = match picture.transpose() {
        Ok(Some((frames, colors))) => (frames, vec![colors]),
        // The grown form alone is enough.
        _ if plant.grown.is_some() => Default::default(),
        Ok(None) => bail!("SpeedTree model {model} has no baked vertical billboard"),
        Err(error) => return Err(error),
    };

    let entry = vfs
        .find(&model)
        .with_context(|| format!("missing SpeedTree metadata {model}"))?;
    let bounds = speedtree::bounds(&vfs.read(&entry)?, model)?;
    let [[left, base, _], [right, top, _]] = bounds;
    let clicks = plant.grown.as_ref().filter(|_| frames.is_empty());
    let (mesh, colors) = clicks.map(Grown::click_mesh).unwrap_or_else(|| {
        let plane = Mesh {
            positions: vec![
                [right, top, 0.],
                [left, top, 0.],
                [left, base, 0.],
                [right, base, 0.],
            ],
            normals: vec![[0., 0., 1.]; 4],
            uvs: frames.first().copied().unwrap_or_default().to_vec(),
            indices: vec![0, 1, 2, 0, 2, 3],
            ..Mesh::default()
        };
        (plane, colors)
    });
    let mesh = prepare_mesh(&mesh)?;
    Ok(ColorLod {
        media_parts: Box::default(),
        source: model,
        id: 0,
        key: model,
        distances: None,
        source_groups: Box::default(),
        overlay_slots: Box::default(),
        geometry_states: Box::default(),
        lit_room: None,
        glow: None,
        diffuse_uses: Default::default(),
        mesh,
        placement_diffuse: vec![false; colors.len()],
        colors,
        mirror_parts: Vec::new(),
        blends: Vec::new(),
        blend_states: Vec::new(),
        fullbright_parts: Box::default(),
        fullbright_states: Vec::new(),
        particle_jets: Vec::new(),
        vertex_colors: Box::default(),
        vertical_billboard: Some(VerticalBillboard {
            frames,
            grown: plant.grown.map(|grown| share(model, grown)),
            plant_type: plant.plant_type,
            bounds,
        }),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use oh_assets::catalog::Catalog;
    use oh_vfs::{GameInstall, Vfs};

    #[test]
    fn culling_bounds_rotate_an_asymmetric_box_at_the_authored_scale() {
        let billboard = VerticalBillboard {
            frames: vec![[[0.; 2]; 4]],
            grown: None,
            plant_type: speedtree::PlantType::Large,
            bounds: [[-2., -1., 3.], [4., 5., 8.]],
        };
        let [lower, upper] =
            billboard.culling_bounds(Vec3::new(10., 20., 30.), std::f32::consts::FRAC_PI_2, 2.);
        assert!(Vec3::from_array(lower).abs_diff_eq(Vec3::new(16., 18., 22.), 1e-5));
        assert!(Vec3::from_array(upper).abs_diff_eq(Vec3::new(26., 30., 34.), 1e-5));
        for (yaw, width) in [
            (0., 12.),
            (std::f32::consts::FRAC_PI_4, 22. * 0.5_f32.sqrt()),
        ] {
            assert!((billboard.width(yaw, 2.) - width).abs() < 1e-4);
        }
    }

    #[test]
    fn vertical_frames_follow_camera_azimuth_and_instance_yaw() {
        let billboard = VerticalBillboard {
            frames: vec![[[0.; 2]; 4]; 7],
            grown: None,
            plant_type: speedtree::PlantType::Large,
            bounds: [[-1.; 3], [1.; 3]],
        };
        let sector = std::f32::consts::TAU / 7.;
        let check = |direction, yaw, expected, fraction: f32| {
            let (first, second, blend) = billboard.frame_selection(direction, yaw);
            assert_eq!([first, second], expected);
            assert!((blend - fraction).abs() < 1e-5_f32);
        };
        check([-1., 0., 0.], 0., [0, 1], 0.01 / sector);
        check([0., 1., 1.], 0., [1, 2], 0.75);
        check([0., 0., 1.], sector, [0, 1], 0.75);
        check([0., 0., -1.], 0., [5, 6], 0.25);

        let (sine, cosine) = (-0.5 * sector).sin_cos();
        check([-cosine, 0., sine], 0., [6, 0], 0.5);
    }

    #[test]
    fn one_frame_selects_the_same_rectangle_twice() {
        let billboard = VerticalBillboard {
            frames: vec![[[0.; 2]; 4]],
            grown: None,
            plant_type: speedtree::PlantType::Large,
            bounds: [[-1.; 3], [1.; 3]],
        };
        assert_eq!(billboard.frame_selection([0., 0., 1.], 0.), (0, 0, 0.25));
    }

    #[test]
    fn remaps_the_mesh_uvs_from_the_first_cell_to_a_different_cell() {
        let from = [[0.375, 0.], [0.125, 0.], [0.125, 0.5], [0.375, 0.5]];
        let to = [[1., 0.75], [0.5, 0.75], [0.5, 1.], [1., 1.]];
        let [u0, v0, u1, v1] = frame_transform(from, to).unwrap();
        assert_eq!(
            from.map(|[u, v]| [u0 * (1. - u) + u1 * u, v0 * (1. - v) + v1 * v]),
            to
        );
    }

    /// A definition without a picture, like the one of a hedge.
    fn hedge() -> Vec<u8> {
        let words = |words: &[u32]| {
            words
                .iter()
                .flat_map(|w| w.to_le_bytes())
                .collect::<Vec<_>>()
        };
        let mut spt = words(&[1000, 12]);
        spt.extend(b"__IdvSpt_02_");
        spt.extend(words(&[
            1002, 10_000, 10_002, 0, 10_003, 0, 10_004, 0, 10_001,
        ]));
        spt
    }

    #[test]
    fn a_missing_or_damaged_plant_gets_the_fallback() {
        let plant = Tgi {
            type_id: types::SPT2,
            group: 0,
            instance: 1,
        };
        let whole = hedge();
        let damaged = &whole[..whole.len() - 6];
        let with = |own: Option<&[u8]>, fallback: Option<&[u8]>| {
            let drawn = drawn_plant(plant, |model| {
                let spt = if model == plant { own } else { fallback };
                parse(spt.with_context(|| format!("missing {model}"))?, 0)
            });
            drawn.map(|(model, _, failure)| (model, failure.is_some()))
        };
        let whole = Some(whole.as_slice());
        assert_eq!(with(None, whole).unwrap(), (FALLBACK, true));
        assert_eq!(with(Some(damaged), whole).unwrap(), (FALLBACK, true));
        assert_eq!(with(Some(b""), whole).unwrap(), (FALLBACK, true));
        // A plant without a picture is whole and stays itself.
        assert_eq!(with(whole, whole).unwrap(), (plant, false));
        // Without the fallback the error names the plant that was asked for.
        let error = with(None, None).unwrap_err().to_string();
        assert_eq!(error, format!("missing {plant}"));
    }

    #[test]
    #[ignore = "requires OPENHOOD_GAME_DIR pointing to a base-game installation"]
    fn a_plant_missing_from_the_installation_draws_the_base_game_tree() -> Result<()> {
        let root = std::env::var_os("OPENHOOD_GAME_DIR").context("missing OPENHOOD_GAME_DIR")?;
        let install = GameInstall::discover(std::path::Path::new(&root))?;
        let vfs = Vfs::new(install.sources().to_vec())?;
        // Store plant that Aurora Skies places 578 times.
        let store = Tgi {
            instance: 0x10c3_4230_49f2_4c02,
            ..FALLBACK
        };
        assert!(vfs.find(&definition(store)).is_none());
        let tree = load(&vfs, store)?;
        let fallback = load(&vfs, FALLBACK)?;
        assert_eq!((tree.key, &tree.colors), (FALLBACK, &fallback.colors));
        let frames = |lod: &Option<VerticalBillboard>| lod.as_ref().map(|tree| tree.frames.len());
        assert_eq!(frames(&tree.vertical_billboard), Some(9));
        let grown = |lod: ColorLod| lod.vertical_billboard.and_then(|tree| tree.grown);
        let [tree, fallback] = [tree, fallback].map(|lod| grown(lod).expect("a grown tree"));
        assert!(Arc::ptr_eq(&tree, &fallback));
        Ok(())
    }

    #[test]
    #[ignore = "requires OPENHOOD_GAME_DIR pointing to a base-game installation"]
    fn reads_the_baked_silhouette_and_grows_a_hedge_without_one() -> Result<()> {
        let root = std::env::var_os("OPENHOOD_GAME_DIR").context("missing OPENHOOD_GAME_DIR")?;
        let install = GameInstall::discover(std::path::Path::new(&root))?;
        let vfs = Vfs::new(install.sources().to_vec())?;
        let catalog = Catalog::new(&vfs, 0)?;
        let model = |key: &str| -> Result<Tgi> {
            catalog
                .describe(key.parse()?)?
                .1
                .speedtree
                .context("missing plant SPT2")
        };
        let tree_key = model("319E4F1D:00000000:000000000000046B")?;
        let source = vfs
            .get(&Tgi {
                type_id: speedtree::SPT,
                ..tree_key
            })
            .context("missing installed tree definition")?;
        let atlas = speedtree::billboard(&vfs.read(&source)?, tree_key.group)?
            .context("missing installed tree atlas frames")?;
        assert_eq!(atlas.frames.len(), 7);
        let horizontal = atlas.horizontal.context("missing source overhead frame")?;
        assert!(!atlas.frames.contains(&horizontal));
        for (index, frame) in atlas.frames.iter().enumerate() {
            assert!(!atlas.frames[..index].contains(frame));
        }
        let tree = load(&vfs, tree_key)?;
        assert_eq!(tree.mesh.triangles.len(), 6);
        let prepared = tree
            .vertical_billboard
            .as_ref()
            .context("missing prepared tree atlas")?;
        assert_eq!(prepared.frames, atlas.frames);
        let tree_metadata = vfs
            .get(&tree_key)
            .context("missing installed tree metadata")?;
        assert_eq!(
            prepared.bounds,
            speedtree::bounds(&vfs.read(&tree_metadata)?, tree_key)?
        );
        assert_eq!(
            tree.colors,
            vec![vec!["00B2D882:00000000:EB549544D3DEE627".parse()?]]
        );
        let hedge = load(&vfs, model("319E4F1D:00000000:0000000000000471")?)?;
        let (hedge_mesh, hedge_colors) = (hedge.mesh, hedge.colors);
        let hedge = hedge.vertical_billboard.context("missing prepared hedge")?;
        assert!(hedge.frames.is_empty());
        let grown = hedge.grown.context("the hedge did not grow")?;
        let (near, picture) = grown.portions(1.);
        assert!(!near.is_empty() && picture == 0.);
        // Every part takes clicks through the holes of its own texture only.
        assert_eq!(hedge_mesh.parts.len(), near.len());
        let textures: Vec<_> = (near.iter())
            .map(|part| Vec::from_iter(grown.textures[usize::from(!part.bark)]))
            .collect();
        assert_eq!(hedge_colors, textures);
        assert!(grown.portions(0.).0.is_empty());
        Ok(())
    }

    #[test]
    #[ignore = "requires OPENHOOD_GAME_DIR pointing at an installation"]
    fn all_installed_kinds_together_grow_into_little_memory() -> Result<()> {
        let game = std::env::var_os("OPENHOOD_GAME_DIR").context("set OPENHOOD_GAME_DIR")?;
        let install = GameInstall::discover(std::path::Path::new(&game))?;
        let vfs = Vfs::new(install.sources().to_vec())?;
        let (mut kinds, mut bytes) = (0, 0);
        let mut total = std::time::Duration::ZERO;
        let mut longest = total;
        for entry in vfs.iter_type(speedtree::SPT) {
            let key = entry.tgi();
            let data = vfs.read(&entry)?;
            let started = std::time::Instant::now();
            let Some(grown) = Grown::new(&data, key.group, |key| vfs.find(key).is_some())? else {
                println!("{key} lacks a texture");
                continue;
            };
            let time = started.elapsed();
            total += time;
            longest = time.max(longest);
            kinds += 1;
            bytes += grown.bytes();
        }
        println!("{kinds} kinds, {bytes} bytes, {total:?}, longest {longest:?}");
        assert!(kinds > 0);
        // A lot holds a kind once, so without store content none can need more and
        // the triangles stay in memory with their models.
        assert!(bytes < 64 << 20);
        Ok(())
    }
}
