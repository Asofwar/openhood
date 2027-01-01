//! What an edit of a building costs: the parts that it adds and, for a part of
//! the price, those that it takes away. See `docs/scriptcore/UserToolCommands.md`.
//!
//! The parts are compared by their identifiers in the saved streams. A new
//! style of a roof or a flight that stays is free, as in the original.

use super::{bytes, lot, types, BTreeMap, Change, Context, Result, Tgi};
use crate::{
    catalog_products::lists,
    route_search::height::foundation::deck_bytes,
    save_handles::WALL_QUERY_GRAPH_GROUP,
    save_resource_scope,
    saved_native_reader::lot_state::{land, worth::structure::stair_steps},
    user_tools::funds,
};
use oh_formats::{catalog_foundation, catalog_wall, lot::floors};

/// The part of its price that a removed part gives back.
pub(crate) const RETURNED: f32 = 0.8;
/// A tile has four sectors. Floors and decks are paid for by the sector.
pub(crate) const SECTOR: f32 = 0.25;

/// Both versions of a stream. An edit that leaves it alone has the same twice.
type Pair = [Option<Vec<u8>>; 2];

fn grid(data: &Option<Vec<u8>>) -> &[u8] {
    data.as_deref()
        .and_then(|data| data.get(16..))
        .unwrap_or(&[])
}

/// The sectors that differ: the old and the new value of each.
fn differing<const N: usize>([old, new]: &Pair) -> Vec<[[u8; N]; 2]> {
    let read = |value: &[u8]| <[u8; N]>::try_from(value).ok();
    grid(old)
        .chunks_exact(N)
        .zip(grid(new).chunks_exact(N))
        .filter(|(old, new)| old != new)
        .filter_map(|(old, new)| Some([read(old)?, read(new)?]))
        .collect()
}

/// Parts that the edit adds cost their price. Removed ones return a share.
/// `changed` prices a part that stays under its identifier.
fn parts<T>(
    [old, new]: [BTreeMap<u32, T>; 2],
    returned: f32,
    price: impl Fn(&T) -> f32,
    changed: impl Fn(&T, &T) -> f32,
) -> f32 {
    let added: f32 = new
        .iter()
        .map(|(id, part)| match old.get(id) {
            Some(before) => changed(before, part),
            None => price(part),
        })
        .sum();
    let removed: f32 = old
        .iter()
        .filter(|(id, _)| !new.contains_key(id))
        .map(|(_, part)| price(part))
        .sum();
    added - removed * returned
}

impl Change {
    pub(super) fn pair(&self, type_id: u32, group: u32) -> Result<Pair> {
        self.versions(Tgi {
            type_id,
            group,
            instance: self.lot,
        })
    }

    fn versions(&self, key: Tgi) -> Result<Pair> {
        if let Some(stream) = self.streams.iter().find(|stream| stream.key == key) {
            // An added level puts the older ones in other places of the stream.
            let before = match (stream.before.clone(), &self.added) {
                (Some(before), Some(added)) => Some(added.lower(key, before)?),
                (before, _) => before,
            };
            return Ok([before, Some(stream.after.clone())]);
        }
        let package = save_resource_scope::active_package()?.context("missing lot package")?;
        let same = bytes(&package, key)?;
        Ok([same.clone(), same])
    }

    /// Below zero when the edit gives money back. `returned` is the share for
    /// a removed wall, which a wall that only moves returns in full.
    pub(in crate::saved_native_reader::tool_edit) fn price(
        &self,
        returned: f32,
        cost: &dyn Fn(Tgi) -> f32,
    ) -> Result<f32> {
        // A key that is appended to the table does not change the older ones.
        let [old, new] = self.pair(types::LOT_KEYS, 0)?;
        let table = new.or(old).context("missing lot key table")?;
        let keys = lot::parse_key_table(&table)?.keys;
        let named = |ordinal| self.named(&keys, ordinal);
        let part = |ordinal| named(ordinal).map_or(0., cost);
        let mut sum = 0.;
        if self.touches(types::LOT_WALL_ATTRIBUTES) || self.touches(types::LOT_WALL) {
            sum += self.walls(returned, &part)?;
        }
        if self.touches(lot::MODULAR_STAIRS_TYPE) {
            sum += self.flights(&part)?;
        }
        if self.touches(types::LOT_ROOF) {
            sum += self.roofs(&part)?;
        }
        Ok(sum + self.basements()? + self.decks(cost)? + self.floors(named, cost)?)
    }

    /// The product under a number of the key table. Zero stands for none.
    fn named(&self, keys: &BTreeMap<u16, Tgi>, ordinal: u16) -> Option<Tgi> {
        let key = keys.get(&ordinal).copied();
        if key.is_none() && ordinal != 0 {
            let table = Tgi {
                type_id: types::LOT_KEYS,
                group: 0,
                instance: self.lot,
            };
            funds::unknown(Some(table), "lot_keys");
        }
        key.filter(|key| key.type_id != 0)
    }

    fn walls(&self, returned: f32, cost: &impl Fn(u16) -> f32) -> Result<f32> {
        let graphs = self.pair(types::LOT_WALL, WALL_QUERY_GRAPH_GROUP)?;
        let rows = self.pair(types::LOT_WALL_ATTRIBUTES, 0x002f_dacf)?;
        let mut edges = [BTreeMap::new(), BTreeMap::new()];
        for ((graph, rows), out) in graphs.into_iter().zip(rows).zip(&mut edges) {
            let (Some(graph), Some(rows)) = (graph, rows) else {
                continue;
            };
            let rows = lot::parse_wall_edge_attributes(&rows)?;
            let ids = lot::parse_walls(&graph)?.edges.into_iter().map(|e| e.id);
            *out = ids
                .filter_map(|id| Some((id, rows.get(&id)?.metadata)))
                .collect::<BTreeMap<_, _>>();
        }
        Ok(parts(
            edges,
            returned,
            |&key| cost(key),
            |&old, &new| {
                if old == new {
                    0.
                } else {
                    cost(new) - cost(old) * returned
                }
            },
        ))
    }

    /// A flight that goes returns all of its price.
    fn flights(&self, cost: &impl Fn(u16) -> f32) -> Result<f32> {
        let mut flights = [BTreeMap::new(), BTreeMap::new()];
        for (data, out) in self
            .pair(lot::MODULAR_STAIRS_TYPE, 0)?
            .into_iter()
            .zip(&mut flights)
        {
            for group in data
                .map(|data| lot::parse_modular_stair_groups(&data))
                .transpose()?
                .unwrap_or_default()
            {
                let flight = group.placement;
                let span = [flight.to.x - flight.from.x, flight.to.z - flight.from.z];
                let steps = stair_steps(span, flight.orientation) as f32;
                out.insert(flight.id, (steps, group.style.catalog));
            }
        }
        let price = |&(steps, key): &(f32, u16)| steps * cost(key);
        Ok(parts(flights, 1., price, |_, _| 0.))
    }

    fn roofs(&self, cost: &impl Fn(u16) -> f32) -> Result<f32> {
        let mut roofs = [BTreeMap::new(), BTreeMap::new()];
        for (data, out) in self.pair(types::LOT_ROOF, 0)?.into_iter().zip(&mut roofs) {
            let roof = data.map(|data| lot::parse_roof(&data)).transpose()?;
            for piece in roof.into_iter().flat_map(|roof| roof.pieces) {
                let [x, z] = [0, 1].map(|i| (piece.end[i] - piece.start[i]).abs());
                out.insert(piece.id, (x * z, piece.shape_ref));
            }
        }
        let price = |&(area, key): &(f32, u16)| area * cost(key);
        Ok(parts(roofs, RETURNED, price, |_, _| 0.))
    }

    /// Digging has a rate of its own, and the floor comes on top of it. The
    /// mask also marks tiles that no level could be put under: they are free.
    fn basements(&self) -> Result<f32> {
        let key = floors::basement_mask_key(self.lot);
        if !self.streams.iter().any(|stream| stream.key == key) {
            return Ok(0.);
        }
        let [old, new] = self.versions(key)?;
        let Some(raw) = &new else {
            return Ok(0.);
        };
        let [width, depth, _] = floors::FloorMask::parse_basement(raw)?.dimensions();
        let [before, after] = self.pair(types::LDES, 0)?;
        let description = after.or(before).context("missing lot descriptor")?;
        let lowest = lot::parse_description(&description)?.level_range[0];
        let levels = usize::try_from(-lowest).unwrap_or(0);
        let there = levels * width as usize * depth as usize;
        // The mask of a new level has no older layer to compare with.
        let old = grid(&old).iter().copied().chain(std::iter::repeat(0));
        let (mut dug, mut filled) = (0, 0);
        for (old, &new) in old.zip(grid(&new)).take(there) {
            dug += (new & !old & 15).count_ones();
            filled += (old & !new & 15).count_ones();
        }
        let rate = land::basement_rate().unwrap_or_else(|| {
            funds::unknown(None, "basement");
            0.
        });
        Ok((dug as f32 - filled as f32 * RETURNED) * rate * SECTOR)
    }

    /// A deck that takes the place of another returns the whole price of it.
    fn decks(&self, cost: &dyn Fn(Tgi) -> f32) -> Result<f32> {
        let key = floors::deck_foundation_key(self.lot);
        if !self.streams.iter().any(|stream| stream.key == key) {
            return Ok(0.);
        }
        let price = |ordinal: i32| match ordinal {
            -1 => 0.,
            // One that is not installed is priced under the half of its
            // instance that is known, so that the missing price is reported.
            ordinal => cost(lists::deck_product(ordinal).unwrap_or(Tgi {
                type_id: catalog_foundation::TYPE,
                group: 0,
                instance: u64::from(ordinal as u32),
            })),
        };
        let mut versions = self.versions(key)?;
        // The first edit of an old lot adds the layers of its basements.
        if let [Some(old), Some(new)] = &mut versions {
            if old.len() != new.len() {
                let [description, _] = self.pair(types::LDES, 0)?;
                let description = description.context("missing lot descriptor")?;
                let lot = lot::parse_description(&description)?;
                let raw = std::mem::take(old).into();
                *old = deck_bytes(raw, lot.dimensions, lot.level_range, lot.version)?.into_owned();
            }
        }
        let sectors = differing::<4>(&versions).into_iter();
        let sum: f32 = sectors
            .map(|pair| pair.map(i32::from_le_bytes))
            .map(|[old, new]| match new {
                -1 => -price(old) * RETURNED,
                _ => price(new) - price(old),
            })
            .sum();
        Ok(sum * SECTOR)
    }

    /// A covering costs its full price over another one, which is lost. Only
    /// a floor that is taken away returns something.
    fn floors(&self, named: impl Fn(u16) -> Option<Tgi>, cost: &dyn Fn(Tgi) -> f32) -> Result<f32> {
        let key = floors::floor_pattern_key(self.lot);
        if !self.streams.iter().any(|stream| stream.key == key) {
            return Ok(0.);
        }
        let palettes = self.pair(0x0553_ead4, 0x0093_d9d1)?;
        let mut rows = [BTreeMap::new(), BTreeMap::new()];
        for (data, out) in palettes.into_iter().zip(&mut rows) {
            if let Some(data) = data {
                *out = lot::parse_floor_finish_palette(&data)?;
            }
        }
        let product = |version: usize, id: u16| {
            let ordinal = rows[version].get(&id)?.key_ordinals[0];
            // A cut hole has a key of its own that is no covering.
            named(ordinal).filter(|key| key.type_id == catalog_wall::FINISH_TYPE)
        };
        let sectors = differing::<2>(&self.versions(key)?).into_iter();
        let sum: f32 = sectors
            .map(|pair| pair.map(u16::from_le_bytes))
            .map(|[old, new]| match (product(0, old), product(1, new)) {
                (old, new) if old == new => 0.,
                (_, Some(new)) => cost(new),
                (Some(old), None) => -cost(old) * RETURNED,
                (None, None) => 0.,
            })
            .sum();
        // The tool of a pool costs its foundation and nothing for the bottom.
        let sum = sum - self.basin.free(RETURNED, cost);
        Ok(sum * SECTOR)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::saved_native_reader::tool_edit::structure::Stream;

    const LOT: u64 = 7;
    /// The products with the ordinals 1 and 2 cost 100 and 10.
    const PRICES: [f32; 2] = [100., 10.];

    fn key(type_id: u32, group: u32) -> Tgi {
        Tgi {
            type_id,
            group,
            instance: LOT,
        }
    }

    fn words(values: &[u32]) -> Vec<u8> {
        values.iter().flat_map(|v| v.to_le_bytes()).collect()
    }

    /// The price of an edit that replaces these streams, whose key table is
    /// in place already.
    fn price(streams: Vec<(Tgi, Vec<u8>, Vec<u8>)>, returned: f32) -> f32 {
        let mut table = vec![3, 0, 0];
        table.extend(words(&[2]));
        for ordinal in 1..=2_u16 {
            table.extend(words(&[catalog_wall::FINISH_TYPE, 0]));
            table.extend(u64::from(ordinal).to_le_bytes());
            table.extend(ordinal.to_le_bytes());
        }
        let keys = (key(types::LOT_KEYS, 0), table.clone(), table);
        let streams = streams.into_iter().chain([keys]);
        let streams = streams.map(|(key, before, after)| Stream {
            key,
            before: Some(before),
            after,
        });
        let change = Change {
            lot: LOT,
            roof_tool: false,
            stair: None,
            streams: streams.collect(),
            rooms: Default::default(),
            added: None,
            basin: Default::default(),
        };
        let cost = |key: Tgi| PRICES[key.instance as usize - 1];
        change.price(returned, &cost).unwrap()
    }

    /// A row of walls with these identifiers and products.
    fn walls(before: &[(u32, u16)], after: &[(u32, u16)], returned: f32) -> f32 {
        let graph = |edges: &[(u32, u16)]| {
            let mut data = words(&[1, 0, 4, 4, 0, 3, 9, 2]);
            for (id, x) in [(1, 0_f32), (2, 1.)] {
                data.extend(words(&[id, x.to_bits(), 0, 0]));
            }
            data.extend(words(&[1, 0, edges.len() as u32]));
            for (id, _) in edges {
                data.extend(words(&[*id, 1, 0, 2, 0]));
            }
            data
        };
        let rows = |edges: &[(u32, u16)]| {
            let mut data = words(&[4, edges.len() as u32]);
            for (id, product) in edges {
                data.extend(id.to_le_bytes());
                data.extend([product.to_le_bytes(), [0; 2], [0; 2]].concat());
            }
            data
        };
        let graphs = (
            key(types::LOT_WALL, WALL_QUERY_GRAPH_GROUP),
            graph(before),
            graph(after),
        );
        let rows = (
            key(types::LOT_WALL_ATTRIBUTES, 0x002f_dacf),
            rows(before),
            rows(after),
        );
        price(vec![graphs, rows], returned)
    }

    #[test]
    fn a_removed_wall_returns_most_of_its_price_and_a_moved_one_all() {
        assert_eq!(walls(&[], &[(1, 1), (2, 1)], RETURNED), 200.);
        assert_eq!(walls(&[(1, 1), (2, 2)], &[(1, 1)], RETURNED), -8.);
        assert_eq!(walls(&[(1, 1)], &[(1, 2)], RETURNED), -70.);
        assert_eq!(walls(&[(1, 1)], &[(2, 1)], RETURNED), 20.);
        assert_eq!(walls(&[(1, 1)], &[(2, 1)], 1.), 0.);
    }

    /// The lot was built with a package that is not installed any more.
    #[test]
    fn a_deck_that_is_not_installed_is_asked_for_its_price() {
        let deck = |ordinals: [i32; 4]| {
            let mut data = words(&[1, 1, 1, 1]);
            data.extend(ordinals.iter().flat_map(|v| v.to_le_bytes()));
            data
        };
        let grid = (
            floors::deck_foundation_key(LOT),
            deck([1; 4]),
            deck([2, 2, -1, -1]),
        );
        assert_eq!(price(vec![grid], RETURNED), -85.);
    }

    #[test]
    fn a_wall_without_its_key_is_reported() {
        // The table has two keys.
        assert_eq!(walls(&[(1, 9)], &[], RETURNED), 0.);
        assert!(!funds::unknown(Some(key(types::LOT_KEYS, 0)), "lot_keys"));
    }

    #[test]
    fn a_floor_sector_costs_a_quarter_and_only_a_removal_returns() {
        // Pattern 3 is a hole without a covering.
        let palette = {
            let mut data = words(&[4, 0, 0, 0, 0, 3]);
            for (id, product) in [(1, 1_u16), (2, 2), (3, 0)] {
                data.extend([product, 0, 0, 0].iter().flat_map(|v| v.to_le_bytes()));
                data.extend(words(&[id, 1]));
            }
            data
        };
        let floor = |before: [u16; 4], after: [u16; 4]| {
            let grid = |ids: [u16; 4]| {
                let mut data = words(&[1, 1, 1, 1]);
                data.extend(ids.iter().flat_map(|v| v.to_le_bytes()));
                data
            };
            let palette = (
                key(0x0553_ead4, 0x0093_d9d1),
                palette.clone(),
                palette.clone(),
            );
            let grid = (floors::floor_pattern_key(LOT), grid(before), grid(after));
            price(vec![palette, grid], RETURNED)
        };
        assert_eq!(floor([0; 4], [1; 4]), 100.);
        assert_eq!(floor([1, 1, 0, 0], [1, 2, 0, 0]), 2.5);
        assert_eq!(floor([1; 4], [0; 4]), -80.);
        assert_eq!(floor([3; 4], [0; 4]), 0.);
    }

    #[test]
    fn a_flight_returns_all_of_its_price() {
        let flights = |rows: &[u32]| {
            let mut data = words(&[4, rows.len() as u32]);
            for &id in rows {
                data.extend(id.to_le_bytes());
                data.extend(2_u16.to_le_bytes());
                data.extend(9_u64.to_le_bytes());
                // Two tiles across and three down, which are twelve steps.
                let [x, z] = [2_f32, -3.].map(f32::to_bits);
                data.extend(words(&[0, 0, 0, 1, x, z, 0, 0]));
            }
            data.extend(words(&[0]));
            data
        };
        let stairs = |before: &[u32], after: &[u32]| {
            let key = key(lot::MODULAR_STAIRS_TYPE, 0);
            price(vec![(key, flights(before), flights(after))], RETURNED)
        };
        assert_eq!(stairs(&[], &[1]), 240.);
        assert_eq!(stairs(&[1, 2], &[2]), -240.);
    }

    #[test]
    fn a_roof_costs_its_area_and_a_new_style_nothing() {
        let roof = |rows: &[(u32, u16)]| {
            let mut data = words(&[5, 0, 0, 0, 0]);
            data.push(1);
            data.extend(words(&[rows.len() as u32]));
            for &(id, style) in rows {
                let [near, far] = [2_f32, 5.].map(f32::to_bits);
                data.extend(words(&[id, near, near, 1, far, far, 1]));
                data.extend(style.to_le_bytes());
                data.extend(0.5_f32.to_le_bytes());
            }
            data
        };
        let roofs = |before: &[(u32, u16)], after: &[(u32, u16)]| {
            let key = key(types::LOT_ROOF, 0);
            price(vec![(key, roof(before), roof(after))], RETURNED)
        };
        assert_eq!(roofs(&[], &[(1, 2)]), 90.);
        assert_eq!(roofs(&[(1, 2)], &[(1, 1)]), 0.);
        assert_eq!(roofs(&[(1, 2)], &[]), -72.);
    }
}
