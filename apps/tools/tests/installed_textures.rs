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

#[test]
#[ignore = "requires OPENHOOD_GAME_DIR pointing to a local game installation"]
fn installed_packages_probe_rle_texture_candidates() -> anyhow::Result<()> {
    let Some(path) = std::env::var_os("OPENHOOD_GAME_DIR") else {
        return Ok(());
    };
    // The two community type lists disagree on the first IMAG type.
    const UI_IMAGE: u32 = 0x2F7D_0002;
    const TGA_IMAGE: u32 = 0x2F7D_0006;
    const RLE2: u32 = 0x3453_CF95;
    const RLES: u32 = 0xBA85_6C78;
    let install = GameInstall::discover(&PathBuf::from(path))?;
    let mut inspected = 0usize;
    let mut candidates = BTreeMap::new();
    for source in install.sources() {
        let package = Package::open(source.path())?;
        for entry in package.entries() {
            let bytes = package.read(entry)?;
            inspected += 1;
            let kind = entry.tgi.type_id;
            let signature = match (bytes.get(0..4), bytes.get(4..8)) {
                (Some(b"RLE2"), _) | (_, Some(b"RLE2")) => Some("RLE2 header"),
                (Some(b"RLES"), _) | (_, Some(b"RLES")) => Some("RLES header"),
                _ if bytes.ends_with(b"TRUEVISION-XFILE.\0") => Some("TGA v2 footer"),
                _ => None,
            };
            let classification = signature.or_else(|| match kind {
                UI_IMAGE | types::IMAG_PNG | TGA_IMAGE | RLE2 | RLES => {
                    Some(match bytes.as_ref() {
                        [0] | [] => "placeholder",
                        [0x89, b'P', b'N', b'G', 13, 10, 26, 10, ..] => "PNG",
                        [0xFF, 0xD8, 0xFF, ..] => "JPEG",
                        _ => "needs format inspection",
                    })
                }
                _ => None,
            });
            if let Some(label) = classification {
                *candidates.entry((kind, label)).or_insert(0usize) += 1;
            }
        }
    }
    println!("inspected: {inspected}");
    for ((kind, label), count) in candidates {
        println!("{kind:08X} {label}: {count}");
    }
    assert!(inspected > 0);
    Ok(())
}
