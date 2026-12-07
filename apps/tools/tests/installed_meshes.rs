use std::{collections::BTreeMap, path::PathBuf};

use anyhow::Context;
use oh_dbpf::Tgi;
use oh_formats::{rcol, types};
use oh_vfs::Vfs;

#[test]
#[ignore = "requires OPENHOOD_GAME_DIR pointing to a local game installation"]
fn real_game_meshes_decode() -> anyhow::Result<()> {
    let Some(path) = std::env::var_os("OPENHOOD_GAME_DIR") else {
        return Ok(());
    };
    let temp = tempfile::tempdir()?;
    let install = oh_vfs::GameInstall::discover(&PathBuf::from(path))?;
    let vfs = Vfs::with_cache(install.sources().to_vec(), &temp.path().join("index"))?;
    for kind in [types::MLOD, types::MODL] {
        let mut total = 0;
        let mut decoded = 0;
        let mut empty = 0;
        let mut errors = BTreeMap::new();
        for entry in vfs.iter_type(kind) {
            total += 1;
            match triangle_count(&vfs, entry.tgi()) {
                Ok(0) => empty += 1,
                Ok(_) => decoded += 1,
                Err(error) => *errors.entry(format!("{error:#}")).or_insert(0usize) += 1,
            }
        }
        println!("type: {kind:08X}, total: {total}, with geometry: {decoded}, empty: {empty}, errors: {errors:?}");
        assert!(decoded > 0);
        assert!(decoded * 100 >= (total - empty) * 95);
    }
    Ok(())
}

fn triangle_count(vfs: &Vfs, tgi: Tgi) -> anyhow::Result<usize> {
    let entry = vfs.get(&tgi).context("missing model")?;
    let bytes = vfs.read(&entry)?;
    let graph = rcol::parse(&bytes).context("root RCOL")?;
    if tgi.type_id == types::MLOD {
        return Ok(graph.decode_mesh()?.indices.len() / 3);
    }

    let lods = graph.lods()?;
    let mut triangles = 0;
    for lod in &lods {
        let mesh = graph
            .decode_lod(lod, |key| {
                vfs.get(&key).and_then(|entry| vfs.read(&entry).ok())
            })
            .context("MODL LOD")?;
        triangles += mesh.indices.len() / 3;
    }
    Ok(triangles)
}
