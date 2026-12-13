//! Select the strongest painted texture over a quarter tile.

use anyhow::{ensure, Context, Result};
use oh_dbpf::Tgi;
use oh_formats::{lot, types};

use super::{super::resource, Lot, Part};
use crate::simulator_table::ObjectTable;

#[derive(Default)]
pub(super) struct Paint {
    size: [u32; 2],
    layers: Vec<(Tgi, Vec<u8>)>,
}

impl Paint {
    pub(super) fn read(lot: &Lot<'_>) -> Result<Self> {
        let key = |type_id, group| Tgi {
            type_id,
            group,
            instance: lot.id,
        };
        let Some(layers) = resource(lot.package, key(types::LOT_TERRAIN_LAYERS, 0))? else {
            return Ok(Self::default());
        };
        let list = lot::parse_terrain_layers(&layers)?.layers;
        if list.is_empty() {
            return Ok(Self::default());
        }
        let table =
            resource(lot.package, key(types::LOT_KEYS, 0))?.context("missing paint keys")?;
        let keys = lot::parse_key_table(&table)?.keys;
        let [width, depth] = lot.dimensions.map(|v| v.checked_mul(4)?.checked_add(1));
        let size = [width.context("paint width")?, depth.context("paint depth")?];
        let mut layers = Vec::with_capacity(list.len());
        for (slot, layer) in list.iter().enumerate() {
            let texture = *keys
                .get(&layer.texture_ref)
                .filter(|k| k.type_id == types::DDS)
                .context("invalid paint texture")?;
            let group = 0x00d4_daa4u32
                .checked_add(u32::try_from(slot)?)
                .context("paint slot")?;
            let bytes = resource(lot.package, key(types::LOT_TERRAIN_PAINT, group))?
                .context("missing paint mask")?;
            let mask = lot::parse_terrain_mask(&bytes)?;
            ensure!(mask.size == size, "incompatible paint mask");
            let [w, d] = size;
            let coverage = (0..d)
                .flat_map(|z| (0..w).map(move |x| (x, z)))
                .map(|(x, z)| mask.sample(x, z))
                .collect::<Option<Vec<_>>>()
                .context("incomplete paint layer")?;
            layers.push((texture, coverage));
        }
        Ok(Self { size, layers })
    }

    pub(super) fn texture(&self, part: Part) -> Result<Option<Tgi>> {
        if self.layers.is_empty() {
            return Ok(None);
        }
        let mut order = ObjectTable::default();
        let mut totals = vec![(0u16, 0u16); self.layers.len()];
        let [width, depth] = self.size;
        let [left, top] = part.tile.map(|v| 4 * v);
        // Include both diagonals. Visit the nine lattice points row first,
        // and layers in palette order within each point.
        for z in 0..=4 {
            let (first, last) = match part.sector {
                1 => (z, 4 - z),
                2 => (z.max(4 - z), 4),
                4 => (4 - z, z),
                8 => (0, z.min(4 - z)),
                _ => anyhow::bail!("invalid tile sector"),
            };
            for x in first..=last {
                let [x, z] = [(left + x) as u32, (top + z) as u32];
                if x >= width || z >= depth {
                    continue;
                }
                let offset = z as usize * width as usize + x as usize;
                for (slot, (_, coverage)) in self.layers.iter().enumerate() {
                    let weight = coverage[offset];
                    if weight != 0 {
                        let (sum, count) = &mut totals[slot];
                        if *count == 0 {
                            order.insert(slot as u64).context("too many paint layers")?;
                        }
                        *sum += u16::from(weight);
                        *count += 1;
                    }
                }
            }
        }
        // Zero samples do not dilute a layer. Equal integer averages keep
        // the first entry in the original hash table's iteration order.
        let mut best = 0;
        let mut selected = None;
        for slot in order.iter() {
            let (sum, count) = totals[slot as usize];
            if sum / count > best {
                best = sum / count;
                selected = Some(self.layers[slot as usize].0);
            }
        }
        Ok(selected)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texture(instance: u64) -> Tgi {
        Tgi {
            type_id: types::DDS,
            group: 0,
            instance,
        }
    }

    #[test]
    fn diagonals_belong_to_both_neighbouring_sectors_and_zeroes_are_excluded() {
        let mut paint = Paint {
            size: [5, 5],
            layers: vec![(texture(1), vec![44; 25]), (texture(2), vec![0; 25])],
        };
        let layer = &mut paint.layers[1].1;
        layer[0] = 45;
        layer[6] = 46;
        let at = |point| paint.texture(Part::at(point, 2)).unwrap();
        assert_eq!(at([0.5, 0.1]), Some(texture(2)));
        assert_eq!(at([0.1, 0.5]), Some(texture(2)));
        assert_eq!(at([0.9, 0.5]), Some(texture(1)));
        assert_eq!(at([0.5, 0.9]), Some(texture(1)));
    }

    #[test]
    fn equal_integer_averages_keep_the_first_bucket_and_chain_entry() {
        let mut paint = Paint {
            size: [5, 5],
            layers: vec![
                (texture(1), vec![0; 25]),
                (texture(2), vec![0; 25]),
                (texture(3), vec![0; 25]),
            ],
        };
        let part = Part::at([0.5, 0.1], 0);
        assert_eq!(paint.texture(part).unwrap(), None);
        paint.layers[0].1[0] = 10;
        paint.layers[0].1[1] = 11;
        paint.layers[2].1[1] = 10;
        assert_eq!(paint.texture(part).unwrap(), Some(texture(3)));
        paint.layers[1].1[1] = 10;
        assert_eq!(paint.texture(part).unwrap(), Some(texture(1)));
    }
}
