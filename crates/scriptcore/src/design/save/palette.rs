//! Independent side tables and the shared floor/ceiling palette.

use super::{count, File, Piece, Rows};
use anyhow::{ensure, Context, Result};
use oh_formats::{
    lot::{self, FinishPaletteEntry, WallEdgeAttributes},
    types,
};
use std::collections::BTreeMap;

const FLOOR: u32 = 0x0553_ead4;
const WALL: u32 = 0xf12e_5e12;
const EDGES: u32 = 0x0a0c_e7a9;

struct Palette<const N: usize> {
    header: Vec<u8>,
    rows: BTreeMap<u16, FinishPaletteEntry<N>>,
    lookup: BTreeMap<[u16; N], u16>,
    next: u16,
}

impl<const N: usize> Palette<N> {
    fn read(
        data: &[u8],
        parse: impl FnOnce(&[u8]) -> Result<BTreeMap<u16, FinishPaletteEntry<N>>, lot::Error>,
    ) -> Result<Self> {
        let rows = parse(data)?;
        let lookup = rows.iter().map(|(&i, r)| (r.key_ordinals, i)).collect();
        Ok(Self {
            header: data[..20].to_vec(),
            rows,
            lookup,
            next: 1,
        })
    }

    fn swap(&mut self, old: u16, value: Option<[u16; N]>, empty: u16) -> Result<u16> {
        let next = if let Some(value) = value {
            if self.rows.get(&old).is_some_and(|e| e.key_ordinals == value) {
                return Ok(old);
            }
            if let Some(&i) = self.lookup.get(&value) {
                i
            } else {
                while self.next != u16::MAX && self.rows.contains_key(&self.next) {
                    self.next += 1;
                }
                ensure!(self.next != u16::MAX, "finish palette full");
                self.rows.insert(
                    self.next,
                    FinishPaletteEntry {
                        key_ordinals: value,
                        use_count: 0,
                    },
                );
                self.lookup.insert(value, self.next);
                self.next
            }
        } else {
            empty
        };
        if old != next {
            if let Some(row) = self.rows.get_mut(&old) {
                row.use_count = row.use_count.saturating_sub(1);
            }
            if let Some(row) = self.rows.get_mut(&next) {
                row.use_count = row
                    .use_count
                    .checked_add(1)
                    .context("finish usage overflow")?;
            }
        }
        Ok(next)
    }

    fn finish(mut self) -> Result<Vec<u8>> {
        self.header.extend(count(self.rows.len())?);
        for (index, row) in self.rows {
            for n in row.key_ordinals {
                self.header.extend(n.to_le_bytes());
            }
            self.header.extend(u32::from(index).to_le_bytes());
            self.header.extend(row.use_count.to_le_bytes());
        }
        Ok(self.header)
    }
}

fn blank(version: u32) -> Vec<u8> {
    let mut data = vec![0; 24];
    data[..4].copy_from_slice(&version.to_le_bytes());
    data
}

pub(super) fn write(file: &mut File<'_>, rows: &Rows, null: u16) -> Result<()> {
    if rows.keys().any(|t| matches!(t.kind, 2 | 8)) {
        let raw = file.require(FLOOR, 0x0093_d9d1)?;
        let mut palette = Palette::read(&raw, lot::parse_floor_finish_palette)?;
        for (kind, group) in [(2, 0x0093_deb7), (8, 0x0081_53da)] {
            if !rows.keys().any(|t| t.kind == kind) {
                continue;
            }
            let mut data = if kind == 8 {
                match file.get(types::LOT_GRID, group)? {
                    Some(bytes) => bytes,
                    None => {
                        let mut blank = file.require(types::LOT_GRID, 0x0093_deb7)?;
                        lot::parse_floor_patterns(&blank)?;
                        blank[16..].fill(0);
                        blank
                    }
                }
            } else {
                file.require(types::LOT_GRID, group)?
            };
            let mut flags = if kind == 2 {
                file.get(types::LOT_GRID, 0x0093_d6a5)?
            } else {
                None
            };
            let grid = lot::parse_floor_patterns(&data)?;
            let [width, depth] = grid.size;
            let levels = grid.levels;
            let dimensions = flags
                .as_deref()
                .map(|bytes| -> Result<_> {
                    let existing = lot::parse_floor_flags(bytes)?;
                    ensure!(existing.levels == levels, "floor flag layer count");
                    Ok(existing.size)
                })
                .transpose()?;
            for (target, &row) in rows.iter().filter(|(t, _)| t.kind == kind) {
                let Piece::Tile {
                    layer,
                    tile: [x, z],
                    sector,
                } = target.piece
                else {
                    anyhow::bail!("invalid floor target")
                };
                let x = u32::try_from(x)?;
                let z = u32::try_from(z)?;
                ensure!(
                    layer < levels && x < width && z < depth && sector < 4,
                    "floor target outside grid"
                );
                let cell =
                    (layer as usize * width as usize + x as usize) * depth as usize + z as usize;
                let offset = 16 + cell * 8 + sector * 2;
                let old = u16::from_le_bytes([data[offset], data[offset + 1]]);
                let value = palette.swap(old, (row[1] != null).then_some(row), 0)?;
                data[offset..offset + 2].copy_from_slice(&value.to_le_bytes());
                if let (Some(bytes), Some([flag_width, flag_depth])) = (&mut flags, dimensions) {
                    ensure!(x < flag_width && z < flag_depth, "floor flags outside lot");
                    let flag = (layer as usize * flag_width as usize + x as usize)
                        * flag_depth as usize
                        + z as usize;
                    if value != 0 {
                        bytes[16 + flag] = u8::MAX;
                    }
                }
            }
            if let Some(flags) = flags {
                file.put(types::LOT_GRID, 0x0093_d6a5, flags);
            }
            file.put(types::LOT_GRID, group, data);
        }
        file.put(FLOOR, 0x0093_d9d1, palette.finish()?);
    }
    if rows.keys().any(|t| t.kind == 3) {
        walls(file, rows, null)?;
    }
    for (kind, binding, table) in [(4, 0x003b_166c, 0x003b_1255), (7, 0x000d_22a0, 0x000d_2507)] {
        if !rows.keys().any(|t| t.kind == kind) {
            continue;
        }
        let raw = file.get(FLOOR, table)?.unwrap_or_else(|| blank(4));
        let mut palette = Palette::read(&raw, lot::parse_floor_finish_palette)?;
        let mut edges = match file.get(EDGES, binding)? {
            Some(bytes) => lot::parse_edge_finishes(&bytes)?,
            None => BTreeMap::new(),
        };
        for (target, &row) in rows.iter().filter(|(t, _)| t.kind == kind) {
            let Piece::Edge { edge, .. } = target.piece else {
                anyhow::bail!("invalid edge target")
            };
            let old = edges.get(&edge).copied().unwrap_or(0);
            let value = palette.swap(old, Some(row), 0)?;
            edges.insert(edge, value);
        }
        let mut out = 1u32.to_le_bytes().to_vec();
        out.extend(count(edges.len())?);
        for (edge, index) in edges {
            out.extend(edge.to_le_bytes());
            out.extend(u32::from(index).to_le_bytes());
        }
        file.put(EDGES, binding, out);
        file.put(FLOOR, table, palette.finish()?);
    }
    Ok(())
}

fn walls(file: &mut File<'_>, rows: &Rows, null: u16) -> Result<()> {
    // Each attribute resource is indexed independently, even when the
    // diffuse and specular IDs happen to agree for most sides on one lot.
    let groups = [
        (0x002f_dacf, 0x002e_7df7),
        (0x004b_faab, 0x004b_e299),
        (0x0082_079a, 0x0082_07aa),
        (0x00dd_33e4, 0x00dd_3460),
    ];
    let structural =
        lot::parse_wall_edge_attributes(&file.require(types::LOT_WALL_ATTRIBUTES, groups[0].0)?)?;
    for (channel, (attributes, table)) in groups.into_iter().enumerate() {
        let raw = file.get(WALL, table)?.unwrap_or_else(|| blank(2));
        let mut palette = Palette::read(&raw, lot::parse_wall_finish_palette)?;
        let mut edges = match file.get(types::LOT_WALL_ATTRIBUTES, attributes)? {
            Some(data) => lot::parse_wall_edge_attributes(&data)?,
            None => BTreeMap::new(),
        };
        let empty = if channel == 0 { 0 } else { u16::MAX };
        for (target, &row) in rows.iter().filter(|(t, _)| t.kind == 3) {
            let Piece::Edge { edge, side } = target.piece else {
                anyhow::bail!("invalid wall target")
            };
            let metadata = structural
                .get(&edge)
                .context("missing wall for design")?
                .metadata;
            let binding = edges.entry(edge).or_insert(WallEdgeAttributes {
                metadata,
                sides: [empty; 2],
            });
            let slot = binding.sides.get_mut(side).context("invalid wall face")?;
            *slot = palette.swap(*slot, (row[1] != null).then_some([row[channel]]), empty)?;
        }
        let mut out = 4u32.to_le_bytes().to_vec();
        out.extend(count(edges.len())?);
        for (edge, binding) in edges {
            out.extend(edge.to_le_bytes());
            out.extend(binding.metadata.to_le_bytes());
            for index in binding.sides {
                out.extend(index.to_le_bytes());
            }
        }
        file.put(types::LOT_WALL_ATTRIBUTES, attributes, out);
        file.put(WALL, table, palette.finish()?);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_shared_palette_moves_individual_sectors_and_reuses_an_existing_finish() {
        let mut palette = Palette::read(&blank(4), lot::parse_floor_finish_palette).unwrap();
        let a = palette.swap(0, Some([1, 2, 3, 4]), 0).unwrap();
        assert_eq!(palette.swap(0, Some([1, 2, 3, 4]), 0).unwrap(), a);
        let b = palette.swap(a, Some([5, 6, 7, 8]), 0).unwrap();
        assert_ne!(a, b);
        assert_eq!(palette.swap(b, None, 0).unwrap(), 0);
        let saved = lot::parse_floor_finish_palette(&palette.finish().unwrap()).unwrap();
        assert_eq!(saved[&a].use_count, 1);
        assert_eq!(saved[&b].use_count, 0);
    }
}
