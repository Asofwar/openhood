//! Recover the portrait palette from the installed literal pool. This is a
//! bounded data reader: it follows no control transfers and never loads a DLL.
use crate::installed_image::{installed_file, section, ImageSection, Section};
use anyhow::{Context, Result};
use std::sync::OnceLock;

const COUNT: usize = 27;
const STRIDE: usize = 96;
type Table = [Material; COUNT];

/// Four vertex/fragment inputs and the optional tint and atlas of a ghost.
#[derive(Clone, Copy, Debug, Default)]
pub struct Material {
    pub colors: [[f32; 4]; 2],
    pub filter: [f32; 4],
    pub noise: [f32; 4],
    pub tint: [f32; 4],
    pub image: u64,
}

/// The first slot has no ghost style. All other selectors are ordinal.
pub fn material(style: u16) -> Result<Material> {
    static TABLE: OnceLock<Table> = OnceLock::new();
    anyhow::ensure!(
        (1..COUNT).contains(&usize::from(style)),
        "invalid ghost style"
    );
    if let Some(rows) = TABLE.get() {
        return Ok(rows[usize::from(style)]);
    }
    let mut file = installed_file()?;
    let text = section(&mut file, Section::Text)?;
    let data = section(&mut file, Section::ReadOnly)?;
    let rows = parse(&text.bytes, &data).context("missing installed ghost materials")?;
    Ok(TABLE.get_or_init(|| rows)[usize::from(style)])
}

fn word(src: &[u8], offset: usize) -> Option<u32> {
    Some(u32::from_le_bytes(*src.get(offset..)?.first_chunk()?))
}

fn literal(data: &ImageSection, address: u32) -> Option<&[u8]> {
    data.bytes
        .get(address.checked_sub(data.address)? as usize..)
}

fn texture(data: &ImageSection, address: u32) -> Option<u64> {
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for (n, pair) in literal(data, address)?
        .chunks_exact(2)
        .take(256)
        .enumerate()
    {
        let c = u8::try_from(u16::from_le_bytes([pair[0], pair[1]])).ok()?;
        if c == 0 {
            return (n > 0).then_some(hash);
        }
        if !c.is_ascii_graphic() {
            return None;
        }
        hash = hash.wrapping_mul(0x100_0000_01b3) ^ u64::from(c.to_ascii_lowercase());
    }
    None
}

fn parse(text: &[u8], data: &ImageSection) -> Option<Table> {
    // Look for adjacent aligned vector stores at the first two offsets of
    // the first nonzero row. Register allocation is intentionally ignored.
    let mut result = None;
    for (i, window) in text.windows(4).enumerate() {
        if window[3] != STRIDE as u8 || window[..2] != [0x0f, 0x29] || window[2] & 0xc7 != 0x46 {
            continue;
        }
        let after = &text[i + 4..];
        if !after[..after.len().min(96)]
            .windows(4)
            .any(|w| w[..2] == [0x0f, 0x29] && w[2] & 0xc7 == 0x46 && w[3] == (STRIDE + 16) as u8)
        {
            continue;
        }
        for start in i.saturating_sub(128)..i {
            if !text[start..].starts_with(&[0xf3, 0x0f, 0x10]) {
                continue;
            }
            if let Some(rows) = palette(&text[start..], data) {
                if result.replace(rows).is_some() {
                    return None;
                }
                break;
            }
        }
    }
    result
}

fn displacement(code: &[u8], reg: u8, at: usize) -> Option<(usize, usize)> {
    match reg >> 6 {
        0 => Some((0, at)),
        1 => Some((usize::from(*code.get(at)?), at + 1)),
        2 => Some((word(code, at)? as usize, at + 4)),
        _ => None,
    }
}

struct Rows([Option<u32>; COUNT * 24]);
impl Rows {
    fn material(&self, i: usize) -> Option<Material> {
        let row = self.0.get(i * 24..)?.get(..24)?;
        let vector = |slot: usize| -> Option<[f32; 4]> {
            let a = &row[slot * 4..slot * 4 + 4];
            let v = [a[0]?, a[1]?, a[2]?, a[3]?].map(f32::from_bits);
            v.iter().all(|x| x.is_finite()).then_some(v)
        };
        let image = u64::from(row[20]?) | (u64::from(row[21]?) << 32);
        if image == 0 {
            return None;
        }
        Some(Material {
            colors: [vector(0)?, vector(1)?],
            filter: vector(2)?,
            noise: vector(3)?,
            tint: if row[16..20].iter().all(Option::is_none) {
                [0.; 4]
            } else {
                vector(4)?
            },
            image,
        })
    }
}

// Read the scalar and packed-vector data references of a straight-line
// initializer. Unknown addressing modes reject the candidate. The only
// recognised call site is a six-field DDS reference, parsed as metadata.
fn palette(code: &[u8], data: &ImageSection) -> Option<Table> {
    let mut rows = Rows([None; COUNT * 24]);
    let mut vectors = [[None; 4]; 8];
    let mut ids = [None; 8];
    let mut bases = [None; 8];
    bases[6] = Some(0usize);
    let mut stack = [None; 256];
    let mut sp = 128usize;
    let mut args = Vec::new();
    let mut src = &code[..code.len().min(16384)];
    for _ in 0..2048 {
        let used = match src {
            [0xf3, 0x0f, 0x10, reg, ..] if reg & 0xc7 == 5 => {
                let value = word(literal(data, word(src, 4)?)?, 0)?;
                vectors[usize::from((reg >> 3) & 7)] = [Some(value), Some(0), Some(0), Some(0)];
                8
            }
            [0xf3, 0x0f, 0x11, reg, 0x24, ..] if reg & 7 == 4 => {
                let (off, n) = displacement(src, *reg, 5)?;
                *stack.get_mut(sp.checked_add(off / 4)?)? = vectors[usize::from((reg >> 3) & 7)][0];
                n
            }
            [0x0f, 0x57, reg, ..] if reg >> 6 == 3 && reg & 7 == (reg >> 3) & 7 => {
                vectors[usize::from(reg & 7)] = [Some(0); 4];
                3
            }
            [0x0f, op @ (0x28 | 0x29), reg, 0x24, ..] if reg & 7 == 4 => {
                let (off, n) = displacement(src, *reg, 4)?;
                let target = stack.get_mut(sp.checked_add(off / 4)?..)?.get_mut(..4)?;
                let v = &mut vectors[usize::from((reg >> 3) & 7)];
                if *op == 0x28 {
                    v.copy_from_slice(target)
                } else {
                    target.copy_from_slice(v)
                }
                n
            }
            [0x0f, 0x29, reg, ..] if reg & 7 == 6 => {
                let (off, n) = displacement(src, *reg, 3)?;
                if !off.is_multiple_of(16) {
                    return None;
                }
                rows.0
                    .get_mut(off / 4..)?
                    .get_mut(..4)?
                    .copy_from_slice(&vectors[usize::from((reg >> 3) & 7)]);
                n
            }
            [0x8b, reg, ..] if reg & 7 == 5 && reg >> 6 == 1 => 3,
            [op @ (0x8b | 0x89 | 0x8d), reg, ..] => {
                let dst = usize::from((reg >> 3) & 7);
                let base = bases[usize::from(reg & 7)]?;
                let (offset, n) = displacement(src, *reg, 2)?;
                let index = base.checked_add(offset / 4)?;
                match op {
                    0x8d => bases[dst] = Some(index),
                    0x8b => ids[dst] = *rows.0.get(index)?,
                    _ => *rows.0.get_mut(index)? = ids[dst],
                }
                n
            }
            [0x81, 0xc6, ..] => {
                bases[6] = Some(word(src, 2)? as usize / 4);
                6
            }
            [reg @ 0x50..=0x57, ..] => {
                sp = sp.checked_sub(1)?;
                args.push(bases[usize::from(reg & 7)].and_then(|b| u32::try_from(b).ok()));
                1
            }
            [0x6a, value, ..] => {
                sp = sp.checked_sub(1)?;
                args.push(Some(u32::from(*value)));
                2
            }
            [0x68, ..] => {
                sp = sp.checked_sub(1)?;
                args.push(Some(word(src, 1)?));
                5
            }
            [0x83, 0xc4, count, ..] => {
                sp = sp.checked_add(usize::from(*count) / 4)?;
                3
            }
            [0xe8, ..] => {
                let [.., Some(0), Some(0), Some(0), Some(oh_formats::types::DDS), Some(name), Some(index)] =
                    args.as_slice()
                else {
                    return None;
                };
                let id = texture(data, *name)?;
                let index = *index as usize;
                if index % 24 != 20 {
                    return None;
                }
                rows.0.get_mut(index..)?.get_mut(..4)?.copy_from_slice(&[
                    Some(id as u32),
                    Some((id >> 32) as u32),
                    Some(oh_formats::types::DDS),
                    Some(0),
                ]);
                args.clear();
                5
            }
            [0x58..=0x5f, ..] => {
                let mut result = [Material::default(); COUNT];
                for (i, material) in result.iter_mut().enumerate().skip(1) {
                    *material = rows.material(i)?;
                }
                return Some(result);
            }
            _ => return None,
        };
        src = src.get(used..)?;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_literals_and_unterminated_image_names_do_not_escape_the_pool() {
        let data = ImageSection {
            address: 100,
            bytes: vec![b'A', 0, b'b', 0, 0, 0],
        };
        assert_eq!(
            texture(&data, 100),
            texture(
                &ImageSection {
                    address: 2,
                    bytes: vec![b'a', 0, b'B', 0, 0, 0]
                },
                2
            )
        );
        assert!(texture(&data, 99).is_none());
        assert!(texture(&data, 104).is_none());
        assert!(texture(
            &ImageSection {
                address: 0,
                bytes: vec![b'a', 0]
            },
            0
        )
        .is_none());
        assert!(parse(&[0; 200], &data).is_none());
    }

    #[test]
    fn optional_filter_color_does_not_mask_invalid_required_vectors() {
        let mut rows = Rows([None; COUNT * 24]);
        rows.0[24..40].fill(Some(1f32.to_bits()));
        rows.0[44] = Some(1);
        rows.0[45] = Some(2);
        let row = rows.material(1).unwrap();
        assert_eq!(row.image, (2u64 << 32) | 1);
        assert_eq!(row.tint, [0.; 4]);
        rows.0[31] = Some(f32::NAN.to_bits());
        assert!(rows.material(1).is_none());
    }
}
