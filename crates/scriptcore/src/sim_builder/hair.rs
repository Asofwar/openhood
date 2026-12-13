//! Colors set through CAS or, for untouched channels, supplied by the installation.
use std::{
    fs::File,
    io::{Read, Seek, SeekFrom},
    path::PathBuf,
    sync::OnceLock,
};

use anyhow::{ensure, Context, Result};

pub(super) fn pack(rgb: [f32; 3]) -> u32 {
    // The unit spacing at this magnitude rounds to nearest, ties to even.
    // Keep the low bits, including the native behavior outside the unit range.
    const BIAS: f32 = (3 << 22) as f32;
    let [r, g, b] = rgb.map(|v| (v * 255. + BIAS).to_bits().wrapping_sub(BIAS.to_bits()));
    0xff00_0000 | (r << 16) | (g << 8) | b
}

pub(super) fn resolve(colors: [Option<u32>; 3]) -> Result<[u32; 3]> {
    static DEFAULTS: OnceLock<[u32; 3]> = OnceLock::new();
    if let [Some(base), Some(low), Some(high)] = colors {
        return Ok([base, low, high]);
    }
    if DEFAULTS.get().is_none() {
        let _ = DEFAULTS.set(installed_defaults()?);
    }
    let defaults = DEFAULTS.get().expect("initialized above");
    Ok(std::array::from_fn(|i| colors[i].unwrap_or(defaults[i])))
}

fn installed_defaults() -> Result<[u32; 3]> {
    palette(&section(&mut installed_file()?, Palette::Builder)?)
}

fn installed_file() -> Result<File> {
    let root = std::env::var_os("OPENHOOD_GAME_DIR")
        .filter(|dir| !dir.is_empty())
        .context("missing installation for CAS colors")?;
    Ok(File::open(PathBuf::from(root).join("Game/Bin/TS3W.exe"))?)
}

/// A SIMO without serialized hair colors uses the outfit constructor's
/// packed palette, which differs slightly from the builder's float palette.
pub(crate) fn legacy_outfit_colors() -> Result<[u32; 3]> {
    static OUTFIT: OnceLock<[u32; 3]> = OnceLock::new();
    if let Some(colors) = OUTFIT.get() {
        return Ok(*colors);
    }
    let builder = resolve([None; 3])?;
    let bytes = section(&mut installed_file()?, Palette::LegacyOutfit)?;
    let colors = legacy_palette(&bytes, builder)?;
    Ok(*OUTFIT.get_or_init(|| colors))
}

enum Palette {
    Builder,
    LegacyOutfit,
}

// Read the file as ordinary data. Never map or run the image. A builder
// query reads only .rdata, a legacy outfit query can also read .text.
fn section(file: &mut (impl Read + Seek), source: Palette) -> Result<Vec<u8>> {
    let (name, flags) = match source {
        Palette::Builder => (b".rdata\0\0", 0x4000_0040),
        Palette::LegacyOutfit => (b".text\0\0\0", 0x6000_0020),
    };
    let len = file.seek(SeekFrom::End(0))?;
    let mut dos = [0; 64];
    file.rewind()?;
    file.read_exact(&mut dos)?;
    ensure!(dos.starts_with(b"MZ"), "missing DOS header");
    let pe = u64::from(word(&dos, 60));
    ensure!(pe >= 64, "invalid PE offset");
    file.seek(SeekFrom::Start(pe))?;
    let mut nt = [0; 24];
    file.read_exact(&mut nt)?;
    ensure!(nt.starts_with(b"PE\0\0\x4c\x01"), "expected i386 PE file");
    let count = u16::from_le_bytes([nt[6], nt[7]]);
    let optional = u64::from(u16::from_le_bytes([nt[20], nt[21]]));
    ensure!(
        (1..=96).contains(&count) && optional >= 64,
        "invalid PE table"
    );
    let mut header = [0; 64];
    file.read_exact(&mut header)?;
    let headers_end = u64::from(word(&header, 60));
    let table = pe + 24 + optional;
    ensure!(
        header.starts_with(b"\x0b\x01")
            && table + u64::from(count) * 40 <= headers_end
            && headers_end <= len,
        "invalid PE32 header"
    );
    file.seek(SeekFrom::Start(table))?;
    let mut ranges = Vec::new();
    let mut section = None;
    for _ in 0..count {
        let mut entry = [0; 40];
        file.read_exact(&mut entry)?;
        let size = word(&entry, 16);
        let start = u64::from(word(&entry, 20));
        let end = start + u64::from(size);
        if size != 0 {
            ensure!(start >= headers_end && end <= len, "invalid section bounds");
            ensure!(
                ranges.iter().all(|&(a, b)| end <= a || start >= b),
                "overlapping sections"
            );
            ranges.push((start, end));
        }
        if entry.starts_with(name) {
            ensure!(
                section.is_none() && word(&entry, 36) == flags && size != 0,
                "ambiguous or invalid CAS palette section"
            );
            section = Some((start, size.min(word(&entry, 8))));
        }
    }
    let (start, size) = section.context("missing CAS palette section")?;
    file.seek(SeekFrom::Start(start))?;
    let mut data = Vec::new();
    file.take(u64::from(size)).read_to_end(&mut data)?;
    ensure!(data.len() == size as usize, "truncated CAS palette section");
    Ok(data)
}

fn word(bytes: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes(
        bytes[offset..offset + 4]
            .try_into()
            .expect("word in fixed record"),
    )
}

// Seek three opaque ARGB words in consecutive, equally shaped writes to
// adjacent aligned fields. Only the palette corroborated by the builder
// data is accepted. No instruction bytes, addresses or colors are fixed.
fn legacy_palette(data: &[u8], builder: [u32; 3]) -> Result<[u32; 3]> {
    let mut found = None;
    for row in data.windows(21) {
        if row[6] != 255
            || row[13] != 255
            || row[20] != 255
            || row[..2] != row[7..9]
            || row[..2] != row[14..16]
            || row[2] & 3 != 0
            || row[2].checked_add(4) != Some(row[9])
            || row[2].checked_add(8) != Some(row[16])
        {
            continue;
        }
        let colors = [3, 10, 17].map(|offset| word(row, offset));
        if colors.into_iter().zip(builder).all(|(packed, reference)| {
            packed
                .to_le_bytes()
                .into_iter()
                .zip(reference.to_le_bytes())
                .all(|(a, b)| a.abs_diff(b) <= 1)
        }) {
            ensure!(found.is_none(), "ambiguous legacy outfit palette");
            found = Some(colors);
        }
    }
    found.context("no verified legacy outfit palette")
}

// The two adjacent model-builder container names delimit eight floats in
// the 1.67.2 installation. The low and high highlights share their red value.
const BEFORE: &[u8] = b"CAS/ModelBuilder/BodyTypeToPickDataIndexMap\0";
const AFTER: &[u8] = b"CAS/ModelBuilder/InvBindPoseMap\0";
fn palette(data: &[u8]) -> Result<[u32; 3]> {
    let position = |name: &[u8]| -> Result<usize> {
        let mut matches = data
            .windows(name.len())
            .enumerate()
            .filter(|(_, s)| *s == name);
        let (offset, _) = matches.next().context("missing SimBuilder label")?;
        ensure!(matches.next().is_none(), "ambiguous SimBuilder label");
        Ok(offset)
    };
    let first = position(BEFORE)? + BEFORE.len();
    let last = position(AFTER)?;
    ensure!(
        first % 4 == 0 && last == first + 32,
        "unknown SimBuilder palette layout"
    );
    let values: [f32; 8] = std::array::from_fn(|i| f32::from_bits(word(data, first + i * 4)));
    ensure!(
        values.iter().all(|v| (0.0..=1.0).contains(v)),
        "invalid RGB component"
    );
    let [high_g, high_b, red, low_g, low_b, g, r, b] = values;
    Ok([
        pack([r, g, b]),
        pack([red, low_g, low_b]),
        pack([red, high_g, high_b]),
    ])
}

#[cfg(test)]
mod tests;
