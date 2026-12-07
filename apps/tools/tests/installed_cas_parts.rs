use std::{collections::BTreeMap, path::PathBuf};

use oh_assets::cas_catalog;
use oh_vfs::{GameInstall, Vfs};

#[test]
#[ignore = "requires OPENHOOD_GAME_DIR pointing to a local game installation"]
fn installed_cas_parts_cover_all_indexed_records() -> anyhow::Result<()> {
    let Some(path) = std::env::var_os("OPENHOOD_GAME_DIR") else {
        return Ok(());
    };
    let install = GameInstall::discover(&PathBuf::from(path))?;
    let vfs = Vfs::new(install.sources().to_vec())?;
    let mut versions = BTreeMap::new();
    let mut categories = BTreeMap::new();
    let mut errors = BTreeMap::new();
    let mut total = 0usize;
    let mut parsed = 0usize;
    let mut absent = 0usize;
    let mut available = 0usize;
    let mut missing = 0usize;
    let mut unknown = 0usize;
    let mut geometry = 0usize;
    let mut missing_geometry = 0usize;
    let mut invalid_proxies = 0usize;
    let mut unresolved_roles = BTreeMap::new();
    for entry in cas_catalog::parts(&vfs) {
        total += 1;
        *versions.entry(entry.version).or_insert(0usize) += 1;
        match entry.result {
            Ok(part) => {
                parsed += 1;
                *categories.entry(part.category.0).or_insert(0usize) += 1;
                absent += part.links.absent;
                available += part.links.available;
                missing += part.links.missing;
                unknown += part.links.unknown_type;
                invalid_proxies += part.visual_errors;
                geometry += part.geometry.len();
                missing_geometry += part.geometry.iter().filter(|link| !link.available).count();
                for link in part.unresolved {
                    if let Some(target) = link.target {
                        *unresolved_roles
                            .entry((
                                link.role,
                                format!("{:08X}", target.type_id),
                                target.instance == 0,
                            ))
                            .or_insert(0usize) += 1;
                    }
                }
            }
            Err(error) => {
                *errors
                    .entry(error.root_cause().to_string())
                    .or_insert(0usize) += 1
            }
        }
    }
    println!("CASP total: {total}; parsed: {parsed}");
    println!("Versions: {versions:?}");
    println!("Categories: {categories:?}");
    println!("Errors: {errors:?}");
    println!("CASP links: {available} available, {missing} missing, {unknown} unknown type, {absent} empty slots");
    println!("GEOM keys: {geometry}; missing GEOM: {missing_geometry}; unreadable VPXY: {invalid_proxies}");
    println!("Unresolved links by (role, type, zero instance): {unresolved_roles:?}");
    assert!(total > 0 && parsed > 0);
    assert_eq!(total, parsed + errors.values().sum::<usize>());
    Ok(())
}
