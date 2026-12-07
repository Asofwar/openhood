use std::{collections::BTreeMap, path::PathBuf};

use oh_dbpf::Package;
use oh_formats::{texture, types};
use oh_vfs::GameInstall;

#[test]
#[ignore = "requires OPENHOOD_GAME_DIR pointing to a local game installation"]
fn real_game_textures_parse() -> anyhow::Result<()> {
    let Some(path) = std::env::var_os("OPENHOOD_GAME_DIR") else {
        return Ok(());
    };
    let install = GameInstall::discover(&PathBuf::from(path))?;
    let mut formats = BTreeMap::new();
    let mut errors = BTreeMap::new();
    let mut placeholders = 0usize;
    for source in install.sources() {
        let package = Package::open(source.path())?;
        for entry in package
            .entries()
            .iter()
            .filter(|entry| matches!(entry.tgi.type_id, types::DDS | types::ADS))
        {
            let data = match package.read(entry) {
                Ok(data) => data,
                Err(_) => {
                    *errors.entry("package read".to_owned()).or_insert(0) += 1;
                    continue;
                }
            };
            match texture::parse(&data) {
                Ok(texture) => *formats.entry(texture.format()).or_insert(0) += 1,
                Err(texture::Error::Placeholder) => placeholders += 1,
                Err(error) => *errors.entry(error.to_string()).or_insert(0) += 1,
            }
        }
    }
    let parsed: usize = formats.values().sum();
    let failed: usize = errors.values().sum();
    println!("parsed: {parsed}, placeholders: {placeholders}, errors: {failed}");
    println!("formats: {formats:?}");
    println!("error types: {errors:?}");
    assert!(parsed > 0);
    assert!(parsed * 100 >= (parsed + failed + placeholders) * 99);
    Ok(())
}
