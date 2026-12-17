//! Rewrite style ordinals without changing run geometry, owners or state.

use super::{word, File, Piece, Rows};
use anyhow::{ensure, Result};
use oh_formats::lot;

pub(super) fn write(file: &mut File<'_>, rows: &Rows, null: u16) -> Result<()> {
    if !rows.keys().any(|t| matches!(t.kind, 5 | 6)) {
        return Ok(());
    }
    let bytes = file.require(lot::MODULAR_STAIRS_TYPE, 0)?;
    let out = styles(&bytes, null, |owner, flight, rail| {
        let kind = if rail.is_some() { 6 } else { 5 };
        let piece = Piece::Flight {
            owner,
            flight,
            rail: rail.unwrap_or(0),
        };
        rows.get(&super::Target {
            lot: file.lot,
            kind,
            piece,
        })
        .copied()
    })?;
    file.put(lot::MODULAR_STAIRS_TYPE, 0, out);
    Ok(())
}

fn styles(
    bytes: &[u8],
    null: u16,
    mut updated: impl FnMut(u64, u32, Option<u32>) -> Option<[u16; 4]>,
) -> Result<Vec<u8>> {
    let groups = lot::parse_modular_stair_groups(bytes)?;
    let version = word(bytes, 0)?;
    let mut out = version.max(5).to_le_bytes().to_vec();
    out.extend_from_slice(&bytes[4..8]);
    let mut cursor = 8;
    for group in groups {
        let p = group.placement;
        let mut style = |row: lot::ModularStyle, rail: Option<u32>, suffix: usize| {
            let original = row.finishes.unwrap_or([null; 3]);
            let ordinals = updated(p.owner, p.id, rail).unwrap_or([
                row.catalog,
                original[0],
                original[1],
                original[2],
            ]);
            out.extend_from_slice(&bytes[cursor..cursor + 4]);
            for n in ordinals {
                out.extend(n.to_le_bytes());
            }
            cursor += if version >= 5 { 12 } else { 6 };
            out.extend_from_slice(&bytes[cursor..cursor + suffix]);
            cursor += suffix;
        };
        // owner, orientation, two endpoints, rail count
        style(group.style, None, 40);
        for rail in group.railings {
            style(rail.style, Some(rail.id), 8);
        }
    }
    ensure!(cursor <= bytes.len(), "invalid staircase record boundary");
    if version >= 4 {
        out.extend_from_slice(&bytes[cursor..]);
    } else {
        out.extend(0u32.to_le_bytes());
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_staircase_keeps_its_owner_and_only_the_selected_railing_changes() {
        let mut bytes: Vec<_> = [3u32, 1, 21]
            .into_iter()
            .flat_map(u32::to_le_bytes)
            .collect();
        bytes.extend(19u16.to_le_bytes());
        bytes.extend(123u64.to_le_bytes());
        bytes.extend([0; 28]);
        bytes.extend(1u32.to_le_bytes());
        bytes.extend(77u32.to_le_bytes());
        bytes.extend(38u16.to_le_bytes());
        bytes.extend([0; 8]);
        let encoded = styles(&bytes, 7, |owner, id, rail| {
            assert_eq!((owner, id), (123, 21));
            (rail == Some(77)).then_some([38, 41, 59, 91])
        })
        .unwrap();
        let stair = lot::parse_modular_stair_groups(&encoded).unwrap().remove(0);
        assert_eq!(stair.style.finishes, Some([7; 3]));
        assert_eq!(stair.railings[0].style.finishes, Some([41, 59, 91]));
        assert_eq!(stair.placement.owner, 123);
    }
}
