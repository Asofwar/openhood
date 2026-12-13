//! Colors set through CAS or, for untouched channels, supplied by the installation.
use crate::installed_image::{installed_file, section, word, Section};
use std::sync::OnceLock;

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
    palette(&section(&mut installed_file()?, Section::ReadOnly)?.bytes)
}

/// A SIMO without serialized hair colors uses the outfit constructor's
/// packed palette, which differs slightly from the builder's float palette.
pub(crate) fn legacy_outfit_colors() -> Result<[u32; 3]> {
    static OUTFIT: OnceLock<[u32; 3]> = OnceLock::new();
    if let Some(colors) = OUTFIT.get() {
        return Ok(*colors);
    }
    let builder = resolve([None; 3])?;
    let bytes = section(&mut installed_file()?, Section::Text)?.bytes;
    let colors = legacy_palette(&bytes, builder)?;
    Ok(*OUTFIT.get_or_init(|| colors))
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
