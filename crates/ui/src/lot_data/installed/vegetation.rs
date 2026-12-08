use anyhow::{Context, Result};
use oh_dbpf::Tgi;
use oh_formats::{rcol::Mesh, speedtree};
use oh_render::preview::prepare_mesh;
use oh_vfs::Vfs;

use crate::viewer_data::ColorLod;

/// Builds a camera-facing preview plane for the first original vertical atlas frame.
pub(crate) fn load(vfs: &Vfs, model: Tgi) -> Result<ColorLod> {
    let spt = Tgi {
        type_id: speedtree::SPT,
        ..model
    };
    let entry = vfs
        .get(&spt)
        .with_context(|| format!("missing SpeedTree definition {spt}"))?;
    let frame = speedtree::billboard(&vfs.read(&entry)?, model.group)?
        .with_context(|| format!("SpeedTree model {model} has no baked vertical billboard"))?;
    let uv = frame
        .frames
        .first()
        .with_context(|| format!("SpeedTree model {model} has no baked vertical billboard"))?;
    vfs.get(&frame.texture)
        .with_context(|| format!("missing SpeedTree billboard image {}", frame.texture))?;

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
        uvs: uv.to_vec(),
        indices: vec![0, 1, 2, 0, 2, 3],
        ..Mesh::default()
    })?;
    Ok(ColorLod {
        id: 0,
        key: model,
        mesh,
        colors: vec![vec![frame.texture]],
        placement_diffuse: vec![false],
        mirror_parts: Vec::new(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use oh_assets::catalog::Catalog;
    use oh_vfs::{GameInstall, Vfs};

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
