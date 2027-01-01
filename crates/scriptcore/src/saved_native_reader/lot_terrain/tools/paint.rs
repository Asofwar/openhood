//! Lot paint pairs a texture ordinal with a version-one block mask. Entry
//! numbers of existing layers and other consumers of the key table are stable.

use super::{
    ensure, key, lot, save_resource_scope, types, Arc, Context, Coverage, Ground, Package, Result,
    Tgi,
};
use std::collections::BTreeSet;

struct Resource {
    key: Tgi,
    before: Option<Vec<u8>>,
    after: Vec<u8>,
}

pub(super) struct Change(Vec<Resource>);

fn raw(package: &Package, key: Tgi) -> Result<Option<Vec<u8>>> {
    package
        .entries()
        .iter()
        .find(|e| e.tgi == key && e.has_stream())
        .map(|entry| package.read(entry).map(|bytes| bytes.into_owned()))
        .transpose()
        .map_err(Into::into)
}

impl Change {
    pub(super) fn apply(&self, package: &Arc<Package>, redo: bool) -> Result<()> {
        let next = package.with_overlay(self.edits(package, redo)?)?;
        let keys: BTreeSet<_> = self.0.iter().map(|item| item.key).collect();
        save_resource_scope::install_lot(package, next, &keys, || Some(()))
            .context("terrain package changed")
    }

    /// The streams of the lot with the paint made or taken back.
    pub(super) fn edits(
        &self,
        package: &Package,
        redo: bool,
    ) -> Result<Vec<(Tgi, Option<Vec<u8>>)>> {
        let mut edits = Vec::with_capacity(self.0.len());
        for item in &self.0 {
            let expected = if redo {
                item.before.as_deref()
            } else {
                Some(item.after.as_slice())
            };
            ensure!(
                raw(package, item.key)?.as_deref() == expected,
                "stale terrain layer"
            );
            edits.push((
                item.key,
                if redo {
                    Some(item.after.clone())
                } else {
                    item.before.clone()
                },
            ));
        }
        Ok(edits)
    }
}

struct Mask {
    size: [u32; 2],
    columns: usize,
    blocks: Vec<[u8; 16]>,
}

impl Mask {
    fn read(size: [u32; 2], data: Option<&[u8]>) -> Result<Self> {
        let [columns, rows] = size.map(|side| side.div_ceil(4) as usize);
        let count = columns
            .checked_mul(rows)
            .context("paint block count overflow")?;
        ensure!((1..=0x8000).contains(&count), "lot paint dimensions");
        let blocks = if let Some(raw) = data {
            let mask = lot::parse_terrain_mask(raw)?;
            ensure!(mask.size == size, "misaligned lot paint");
            (0..count)
                .map(|i| mask.block(i).context("missing terrain block"))
                .collect::<Result<Vec<_>>>()?
        } else {
            vec![[0; 16]; count]
        };
        Ok(Self {
            size,
            columns,
            blocks,
        })
    }

    fn at(&mut self, [x, z]: [u32; 2]) -> &mut u8 {
        let index = (z / 4) as usize * self.columns + (x / 4) as usize;
        &mut self.blocks[index][((z % 4) * 4 + x % 4) as usize]
    }

    fn encode(&self) -> Vec<u8> {
        let count = self.blocks.len();
        let mut out = Vec::with_capacity(16 + 3 * count);
        for word in [1u32, self.size[0], self.size[1], 0] {
            out.extend(word.to_le_bytes());
        }
        out.resize(16 + 3 * count, 0);
        let mut length = 0u32;
        for (i, block) in self.blocks.iter().enumerate() {
            let selector = if block.iter().all(|value| *value == block[0]) {
                out[16 + 2 * count + i] = block[0];
                0x8000u16
            } else {
                out.extend(block);
                let selector = (length / 16) as u16;
                length += 16;
                selector
            };
            let start = 16 + 2 * i;
            out[start..start + 2].copy_from_slice(&selector.to_le_bytes());
        }
        out[12..16].copy_from_slice(&length.to_le_bytes());
        out
    }

    fn paint(&mut self, coverage: &Coverage, add: bool, mut occupied: u32) -> (u32, bool) {
        let mut changed = false;
        for (&point, &alpha) in coverage {
            if point[0] >= self.size[0] || point[1] >= self.size[1] {
                continue;
            }
            let slot = self.at(point);
            let target = if add { 255. } else { 0. };
            let next = (f32::from(*slot) * (1. - alpha) + target * alpha).round() as u8;
            if next == *slot {
                continue;
            }
            occupied = occupied
                .saturating_sub(u32::from(next == 0))
                .saturating_add(u32::from(*slot == 0));
            *slot = next;
            changed = true;
        }
        (occupied, changed)
    }
}

fn insert_key(data: &[u8], index: u16, texture: Tgi, count: usize) -> Result<Vec<u8>> {
    let end = 7 + count * 18;
    let mut after = Vec::with_capacity(data.len() + 18);
    after.extend(&data[..3]);
    after.extend(u32::try_from(count + 1)?.to_le_bytes());
    after.extend(&data[7..end]);
    after.extend(texture.type_id.to_le_bytes());
    after.extend(texture.group.to_le_bytes());
    after.extend(texture.instance.to_le_bytes());
    after.extend(index.to_le_bytes());
    after.extend(&data[end..]);
    Ok(after)
}

pub(super) fn prepare(
    package: &Package,
    lot: &Ground,
    texture: Tgi,
    operation: u32,
    coverage: &Coverage,
) -> Result<Option<Change>> {
    if coverage.is_empty() || !matches!(operation, 5 | 6) {
        return Ok(None);
    }
    let erase = operation == 6;
    let layer_key = key(lot.lot, types::LOT_TERRAIN_LAYERS);
    let key_table = key(lot.lot, types::LOT_KEYS);
    let raw_layers = raw(package, layer_key)?.context("missing lot layers")?;
    let raw_keys = raw(package, key_table)?.context("missing lot key table")?;
    let mut layers = lot::parse_terrain_layers(&raw_layers)?.layers;
    let keys = lot::parse_editable_key_table(&raw_keys)?;
    let mut edits = Vec::new();
    let count = layers.len();
    let mut selected = layers
        .iter()
        .position(|l| keys.keys.get(&l.texture_ref) == Some(&texture));
    if !erase && selected.is_none() {
        let existing = keys
            .keys
            .iter()
            .find(|(_, tgi)| **tgi == texture)
            .map(|(&index, _)| index);
        let ordinal = if let Some(index) = existing {
            index
        } else {
            let index = (0..u16::MAX)
                .find(|i| !keys.keys.contains_key(i))
                .context("lot key table full")?;
            let after = insert_key(&raw_keys, index, texture, keys.keys.len())?;
            edits.push(Resource {
                key: key_table,
                before: Some(raw_keys.clone()),
                after,
            });
            index
        };
        selected = Some(count);
        layers.push(lot::TerrainLayer {
            texture_ref: ordinal,
            coverage_count: 0,
        });
    }
    let size = lot.size.map(|n| n * 4 + 1);
    let mut changed = false;
    for (slot, layer) in layers.iter_mut().enumerate() {
        let key = Tgi {
            type_id: types::LOT_TERRAIN_PAINT,
            group: 0x00d4_daa4u32
                .checked_add(u32::try_from(slot)?)
                .context("terrain layer number")?,
            instance: lot.lot,
        };
        let before = raw(package, key)?;
        ensure!(before.is_some() == (slot < count), "invalid lot mask slot");
        let mut mask = Mask::read(size, before.as_deref())?;
        let (occupied, modified) = mask.paint(
            coverage,
            !erase && selected == Some(slot),
            layer.coverage_count,
        );
        if modified {
            layer.coverage_count = occupied;
            edits.push(Resource {
                key,
                before,
                after: mask.encode(),
            });
            changed = true;
        } else if slot >= count {
            // A new layer whose coverage quantizes entirely to zero must
            // not leave a dangling mask reference in the table.
            return Ok(None);
        }
    }
    if !changed {
        return Ok(None);
    }
    let mut after = Vec::with_capacity(raw_layers.len() + 6);
    after.extend(&raw_layers[..4]);
    after.extend(u32::try_from(layers.len())?.to_le_bytes());
    for layer in &layers {
        after.extend(layer.texture_ref.to_le_bytes());
        after.extend(layer.coverage_count.to_le_bytes());
    }
    after.extend(&raw_layers[8 + 6 * count..]);
    if after != raw_layers {
        edits.push(Resource {
            key: layer_key,
            before: Some(raw_layers),
            after,
        });
    }
    Ok(Some(Change(edits)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compressed_blocks_keep_edge_samples_and_coverage_counts() -> Result<()> {
        let mut mask = Mask::read([5, 5], None)?;
        let coverage = Coverage::from([([1, 2], 1.), ([4, 4], 0.5)]);
        assert_eq!(mask.paint(&coverage, true, 0), (2, true));
        let raw = mask.encode();
        let parsed = lot::parse_terrain_mask(&raw)?;
        assert_eq!(parsed.explicit_blocks(), 2);
        assert_eq!(parsed.sample(1, 2), Some(255));
        assert_eq!(parsed.sample(4, 4), Some(128));
        assert_eq!(parsed.sample(2, 1), Some(0));
        let clear = Coverage::from([([1, 2], 1.), ([4, 4], 1.)]);
        assert_eq!(mask.paint(&clear, false, 2), (0, true));
        assert_eq!(
            lot::parse_terrain_mask(&mask.encode())?.explicit_blocks(),
            0
        );
        Ok(())
    }
}
