//! The photo controller keeps two neighbouring, read-only arrays in the
//! installation. Find their shape in PE data without loading executable code.
use anyhow::{ensure, Context, Result};
use std::{path::PathBuf, sync::OnceLock};

const COUNT: usize = oh_scriptcore::photo_frame::PHOTO_VIEWS;
const FRONT: usize = 8;
pub(super) type Table = [(f32, f32); COUNT];

pub(super) fn installed() -> Result<&'static Table> {
    static TABLE: OnceLock<Table> = OnceLock::new();
    if let Some(table) = TABLE.get() {
        return Ok(table);
    }
    let path =
        PathBuf::from(std::env::var_os("OPENHOOD_GAME_DIR").context("missing game installation")?)
            .join("Game/Bin/TS3W.exe");
    ensure!(
        std::fs::metadata(&path)?.len() <= 128 * 1024 * 1024,
        "unexpected photo settings container size"
    );
    let data = std::fs::read(&path)
        .with_context(|| format!("read photo settings from {}", path.display()))?;
    let table = parse(&data).context("no unique photo camera table in the installation")?;
    Ok(TABLE.get_or_init(|| table))
}

fn u32_at(data: &[u8], offset: usize) -> Option<u32> {
    Some(u32::from_le_bytes(*data.get(offset..)?.first_chunk()?))
}

fn short(data: &[u8], offset: usize) -> Option<usize> {
    Some(usize::from(u16::from_le_bytes(
        *data.get(offset..)?.first_chunk()?,
    )))
}

fn parse(data: &[u8]) -> Option<Table> {
    data.strip_prefix(b"MZ")?;
    let pe = data.get(u32_at(data, 0x3c)? as usize..)?;
    pe.strip_prefix(b"PE\0\0")?;
    let header_size = short(pe, 20)?;
    let header = pe.get(24..)?.get(..header_size)?;
    if short(header, 0)? != 0x10b {
        return None;
    }
    let sections = pe.get(24 + header_size..)?.get(..short(pe, 6)? * 40)?;
    let mut result = None;
    for section in sections.chunks_exact(40) {
        // Initialized data, readable, neither writable nor executable.
        if u32_at(section, 36)? & 0xe000_0040 != 0x4000_0040 {
            continue;
        }
        let bytes = data
            .get(u32_at(section, 20)? as usize..)?
            .get(..u32_at(section, 16)? as usize)?;
        for pair in bytes.windows(COUNT * 8).step_by(4) {
            let angle =
                |i| f32::from_le_bytes(*pair[(COUNT + i) * 4..].first_chunk::<4>().unwrap());
            if !(-90.0..0.0).contains(&angle(0)) || angle(FRONT - 1) != -angle(0) {
                continue;
            }
            let weight = |i| f32::from_le_bytes(*pair[i * 4..].first_chunk::<4>().unwrap());
            let table: Table = std::array::from_fn(|i| (angle(i), weight(i)));
            if valid(&table) && result.replace(table).is_some() {
                return None;
            }
        }
    }
    result
}

fn valid(table: &Table) -> bool {
    let step = table[1].0 - table[0].0;
    let front = &table[..FRONT];
    step > 0.
        && front.windows(2).all(|pair| pair[1].0 - pair[0].0 == step)
        && front
            .iter()
            .zip(front.iter().rev())
            .all(|(a, b)| a.0 == -b.0)
        && table[FRONT].0 > 90.
        && table[COUNT - 1].0 < 360.
        && table.windows(2).all(|pair| pair[0].0 < pair[1].0)
        && table.iter().all(|&(_, weight)| weight > 0. && weight <= 1.)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn synthetic() -> Table {
        std::array::from_fn(|i| {
            let angle = if i < FRONT {
                i as f32 * 16. - 56.
            } else {
                i as f32 * 60. - 360.
            };
            (angle, (i + 1) as f32 / COUNT as f32)
        })
    }

    #[test]
    fn only_one_read_only_ordered_pair_of_tables_is_accepted() {
        let mut data = vec![0_u8; 512];
        data[..2].copy_from_slice(b"MZ");
        data[0x3c] = 64;
        data[64..68].copy_from_slice(b"PE\0\0");
        data[70] = 1;
        data[84] = 2;
        data[88..90].copy_from_slice(&0x10bu16.to_le_bytes());
        data[106..110].copy_from_slice(&256u32.to_le_bytes());
        data[110..114].copy_from_slice(&256u32.to_le_bytes());
        data[126..130].copy_from_slice(&0x4000_0040u32.to_le_bytes());
        let expected = synthetic();
        for (i, (angle, weight)) in expected.into_iter().enumerate() {
            let at = 256 + 4 * i;
            data[at..at + 4].copy_from_slice(&weight.to_le_bytes());
            let at = at + 4 * COUNT;
            data[at..at + 4].copy_from_slice(&angle.to_le_bytes());
        }
        assert_eq!(parse(&data), Some(expected));
        assert_eq!(parse(&data[..349]), None);
        data[129] |= 0x20;
        assert_eq!(parse(&data), None);
        data[129] &= !0x20;
        data.copy_within(256..256 + 8 * COUNT, 384);
        assert_eq!(parse(&data), None);
        assert!(!valid(&expected.map(|(angle, weight)| (weight, angle))));
    }
}
