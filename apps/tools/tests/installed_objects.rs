use std::{collections::BTreeMap, path::PathBuf};

use oh_assets::catalog::Catalog;
use oh_formats::types;
use oh_vfs::{GameInstall, Vfs};

#[test]
#[ignore = "requires OPENHOOD_GAME_DIR pointing to a local game installation"]
fn real_buy_catalog_resolves_models_and_diffuse() -> anyhow::Result<()> {
    let Some(path) = std::env::var_os("OPENHOOD_GAME_DIR") else {
        return Ok(());
    };
    let temp = tempfile::tempdir()?;
    let install = GameInstall::discover(&PathBuf::from(path))?;
    let vfs = Vfs::with_cache(install.sources().to_vec(), &temp.path().join("index"))?;
    let catalog = Catalog::new(&vfs, 0)?;
    let mut buy = 0;
    let mut model = 0;
    let mut covered = 0;
    let mut named = 0;
    let mut failures = BTreeMap::new();
    let mut missing = BTreeMap::new();
    for entry in vfs.iter_type(types::OBJD) {
        if vfs.is_removed(&entry)? {
            continue;
        }
        let object = match catalog.resolve(entry.tgi()) {
            Ok(object) => object,
            Err(error) => {
                *failures
                    .entry(error.root_cause().to_string())
                    .or_insert(0usize) += 1;
                continue;
            }
        };
        if !object.in_buy_catalog() {
            continue;
        }
        buy += 1;
        named += usize::from(!object.name.is_empty());
        model += usize::from(object.mesh_tgi.is_some());
        if object.mesh_tgi.is_some() && !object.diffuse.is_empty() {
            covered += 1;
        } else {
            *missing
                .entry((
                    object.mesh_tgi.map(|key| key.type_id),
                    object.properties.model_link.map(|key| key.type_id),
                ))
                .or_insert(0usize) += 1;
        }
    }
    println!("Buy catalog: {buy}, named: {named}, model: {model}, model and diffuse: {covered}, incomplete: {missing:?}, errors: {failures:?}");
    assert!(
        failures.is_empty(),
        "unread entries invalidate the catalog denominator"
    );
    assert!(buy > 0 && covered * 100 >= buy * 95);
    Ok(())
}
