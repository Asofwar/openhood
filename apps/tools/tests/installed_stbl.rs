use std::{collections::BTreeMap, path::PathBuf};

use oh_formats::{stbl, types};
use oh_vfs::{GameInstall, Vfs};

#[test]
#[ignore = "requires OPENHOOD_GAME_DIR pointing to a local game installation"]
fn real_game_string_tables_parse() -> anyhow::Result<()> {
    let Some(path) = std::env::var_os("OPENHOOD_GAME_DIR") else {
        return Ok(());
    };
    let temp = tempfile::tempdir()?;
    let install = GameInstall::discover(&PathBuf::from(path))?;
    let vfs = Vfs::with_cache(install.sources().to_vec(), &temp.path().join("cache"))?;
    let mut tables = 0;
    let mut entries = 0;
    let mut errors = BTreeMap::new();
    for table in vfs.iter_type(types::STBL) {
        tables += 1;
        let data = match vfs.read(&table) {
            Ok(data) => data,
            Err(_) => {
                *errors.entry("package read").or_insert(0) += 1;
                continue;
            }
        };
        match stbl::parse(&data) {
            Ok(strings) => entries += strings.len(),
            Err(error) => {
                let category = match error {
                    stbl::Error::Signature => "signature",
                    stbl::Error::Version(_) => "version",
                    stbl::Error::Truncated => "truncated",
                    stbl::Error::Utf16 { .. } => "invalid UTF-16",
                    stbl::Error::TrailingData => "trailing data",
                };
                *errors.entry(category).or_insert(0) += 1;
            }
        }
    }
    println!("tables: {tables}, entries: {entries}, errors: {errors:?}");
    assert!(tables > 0 && entries > 0);
    assert!(errors.is_empty());
    Ok(())
}
