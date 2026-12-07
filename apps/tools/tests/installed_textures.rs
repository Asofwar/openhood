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
                _ if is_legacy_rle_tga(&bytes) => Some("footerless TGA RLE candidate"),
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

fn is_legacy_rle_tga(bytes: &[u8]) -> bool {
    let Some((header, data)) = bytes.split_first_chunk::<18>() else {
        return false;
    };
    let read = |offset| usize::from(u16::from_le_bytes([header[offset], header[offset + 1]]));
    let palette_len = read(5);
    let palette_depth = usize::from(header[7]);
    let pixel_depth = usize::from(header[16]);
    let palette_bytes = match (header[2], header[1], pixel_depth) {
        (9, 1, 8 | 16) if palette_len > 0 && matches!(palette_depth, 15 | 16 | 24 | 32) => {
            palette_len * palette_depth.div_ceil(8)
        }
        (10, 0, 15 | 16 | 24 | 32) | (11, 0, 8 | 16) if palette_len == 0 && palette_depth == 0 => 0,
        _ => return false,
    };
    let (width, height) = (read(12), read(14));
    if width == 0 || height == 0 || header[17] & 0xc0 == 0xc0 {
        return false;
    }
    let Some(mut packets) = data.get(usize::from(header[0]) + palette_bytes..) else {
        return false;
    };
    let mut remaining = width * height;
    let pixel_bytes = pixel_depth.div_ceil(8);
    while remaining > 0 {
        let Some((&packet, contents)) = packets.split_first() else {
            return false;
        };
        let count = usize::from(packet & 0x7f) + 1;
        let Some(left) = remaining.checked_sub(count) else {
            return false;
        };
        let stored = if packet & 0x80 != 0 { 1 } else { count };
        let Some(tail) = contents.get(stored * pixel_bytes..) else {
            return false;
        };
        remaining = left;
        packets = tail;
    }
    packets.is_empty()
}

#[test]
fn recognizes_a_footerless_tga_only_when_packets_cover_the_image() {
    let mut image = vec![0; 18];
    image[2] = 10;
    image[12..16].copy_from_slice(&[3, 0, 2, 0]);
    image[16] = 24;
    // A four-pixel run crossing the scanline, then two distinct pixels.
    image.extend([0x83, 11, 22, 33, 1, 44, 55, 66, 77, 88, 99]);
    assert!(is_legacy_rle_tga(&image));
    assert!(!is_legacy_rle_tga(&image[..image.len() - 1]));
    image[18] = 0x84;
    assert!(!is_legacy_rle_tga(&image));
    image[18] = 0x83;
    image.push(0);
    assert!(!is_legacy_rle_tga(&image));
}
