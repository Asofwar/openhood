use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

use oh_dbpf::{DbpfError, Tgi};
use oh_formats::{character_materials as material, types};
use oh_vfs::{GameInstall, Vfs};

#[test]
#[ignore = "requires OPENHOOD_GAME_DIR pointing to a local game installation"]
fn check_installed_texture_references() -> anyhow::Result<()> {
    let path = std::env::var("OPENHOOD_GAME_DIR")?;
    let install = GameInstall::discover(Path::new(&path))?;
    let vfs = Vfs::new(install.sources().to_vec())?;
    for kind in [types::TXTC, types::TONE] {
        let mut parsed = 0;
        let mut references = 0;
        let mut suppressed = 0;
        let mut missing = BTreeMap::new();
        let mut operations = BTreeMap::new();
        let mut errors = BTreeMap::new();
        let mut versions = BTreeMap::new();
        for resource in vfs.iter_type(kind) {
            let bytes = match vfs.read(&resource) {
                Err(error)
                    if matches!(
                        error.downcast_ref::<DbpfError>(),
                        Some(DbpfError::NoResourceStream(_))
                    ) =>
                {
                    suppressed += 1;
                    continue;
                }
                result => result?,
            };
            let mut keys = Vec::new();
            let result = if kind == types::TXTC {
                material::parse_recipe(&bytes).map(|recipe| {
                    collect(
                        &recipe,
                        &mut keys,
                        &mut operations,
                        &BTreeSet::new(),
                        &vfs,
                        &mut missing,
                    );
                    references += keys.len();
                    keys.clear();
                    recipe.version
                })
            } else {
                material::parse_tone(&bytes).map(|tone| {
                    keys.extend([tone.ramp, tone.subsurface_ramp].into_iter().flatten());
                    keys.extend(
                        tone.maps
                            .iter()
                            .flat_map(|maps| maps.keys.into_iter().flatten()),
                    );
                    tone.version
                })
            };
            match result {
                Ok(version) => {
                    parsed += 1;
                    *versions.entry(version).or_insert(0) += 1;
                }
                Err(error) => *errors.entry(error.to_string()).or_insert(0) += 1,
            }
            references += keys.len();
            for key in keys.into_iter().filter(|key| vfs.get(key).is_none()) {
                *missing.entry(key.type_id).or_insert(0) += 1;
            }
        }
        println!("{kind:08X} parsed {parsed}/{} without a stream {suppressed} versions {versions:?} refs {references} missing {missing:08X?} errors {errors:?} diagnostic-only operations {operations:08X?}", vfs.iter_type(kind).count());
        assert!(parsed > 0);
    }
    Ok(())
}

fn collect(
    recipe: &material::Recipe,
    keys: &mut Vec<Tgi>,
    operations: &mut BTreeMap<Option<u32>, usize>,
    parent: &BTreeSet<Tgi>,
    vfs: &Vfs,
    missing: &mut BTreeMap<u32, usize>,
) {
    let mut embedded = parent.clone();
    embedded.extend(recipe.embedded.iter().filter_map(|entry| entry.key));
    for step in &recipe.steps {
        *operations.entry(step.id).or_insert(0) += 1;
        for reference in step.references.iter().filter_map(|reference| reference.key) {
            keys.push(reference);
            if !embedded.contains(&reference) && vfs.get(&reference).is_none() {
                *missing.entry(reference.type_id).or_insert(0) += 1;
            }
        }
    }
    for entry in &recipe.embedded {
        collect(&entry.recipe, keys, operations, &embedded, vfs, missing);
    }
}
