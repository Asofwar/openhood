use std::f32::consts::TAU;

use anyhow::{ensure, Context, Result};
use oh_dbpf::Tgi;
use oh_formats::{rcol::Mesh, speedtree};
use oh_render::preview::{prepare_mesh, Instance};
use oh_vfs::Vfs;

use crate::viewer_data::ColorLod;

pub(crate) struct VerticalBillboard {
    pub(crate) frames: Vec<[[f32; 2]; 4]>,
}

impl VerticalBillboard {
    pub(crate) fn instance(
        &self,
        transform: Instance,
        direction_world: [f32; 3],
        yaw_world: f32,
    ) -> Instance {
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

/// Builds a camera-facing plane with the original vertical atlas frames.
pub(crate) fn load(vfs: &Vfs, model: Tgi) -> Result<ColorLod> {
    let spt = Tgi {
        type_id: speedtree::SPT,
        ..model
    };
    let entry = vfs
        .get(&spt)
        .with_context(|| format!("missing SpeedTree definition {spt}"))?;
    let atlas = speedtree::billboard(&vfs.read(&entry)?, model.group)?
        .with_context(|| format!("SpeedTree model {model} has no baked vertical billboard"))?;
    ensure!(
        !atlas.frames.is_empty(),
        "SpeedTree model {model} has no baked vertical billboard"
    );
    vfs.get(&atlas.texture)
        .with_context(|| format!("missing SpeedTree billboard image {}", atlas.texture))?;

    let entry = vfs
        .get(&model)
        .with_context(|| format!("missing SpeedTree metadata {model}"))?;
    let [[left, base, _], [right, top, _]] = speedtree::bounds(&vfs.read(&entry)?, model)?;
    let mesh = prepare_mesh(&Mesh {
        positions: vec![
            [right, top, 0.],
            [left, top, 0.],
            [left, base, 0.],
            [right, base, 0.],
        ],
        normals: vec![[0., 0., 1.]; 4],
        uvs: atlas.frames[0].to_vec(),
        indices: vec![0, 1, 2, 0, 2, 3],
        ..Mesh::default()
    })?;
    Ok(ColorLod {
        id: 0,
        key: model,
        mesh,
        colors: vec![vec![atlas.texture]],
        placement_diffuse: vec![false],
        mirror_parts: Vec::new(),
        vertical_billboard: Some(VerticalBillboard {
            frames: atlas.frames,
        }),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use oh_assets::catalog::Catalog;
    use oh_vfs::{GameInstall, Vfs};

    #[test]
    fn vertical_frames_follow_camera_azimuth_and_instance_yaw() {
        let billboard = VerticalBillboard {
            frames: vec![[[0.; 2]; 4]; 7],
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

    #[test]
    #[ignore = "requires OPENHOOD_GAME_DIR pointing to a base-game installation"]
    fn reads_baked_silhouette_and_reports_hedge_without_one() -> Result<()> {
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
        assert_eq!(
            tree.vertical_billboard
                .as_ref()
                .context("missing prepared tree atlas")?
                .frames,
            atlas.frames
        );
        assert_eq!(
            tree.colors,
            vec![vec!["00B2D882:00000000:EB549544D3DEE627".parse()?]]
        );
        assert!(load(&vfs, model("319E4F1D:00000000:0000000000000471")?)
            .err()
            .context("unexpected hedge billboard")?
            .to_string()
            .contains("no baked vertical billboard"));
        Ok(())
    }
}
