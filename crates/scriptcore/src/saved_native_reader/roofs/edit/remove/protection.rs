//! Flat roof finishes share the floor tool's removal constraints.

use super::{key, saved_resource};
use crate::{
    route_plan::Unsupported,
    route_search::{height::foundation::Deck, world::SavedSearchWorld},
    saved_native_reader::{footprints::pair, lot_queries, lot_state::modes, Reader, READERS},
};
use anyhow::{Context, Result};
use oh_dbpf::Package;
use oh_formats::{lot, objd, types};
use oh_world::native_objects::NativeObjectState;
use std::collections::BTreeMap;

pub(super) struct Cell {
    pub(super) tile: [i32; 2],
    pub(super) level: i32,
    pub(super) sectors: u8,
}

impl Cell {
    fn polygon(&self, sector: usize) -> [[f32; 2]; 3] {
        let [x, z] = self.tile.map(|n| n as f32);
        let corners = [[x, z], [x + 1., z], [x + 1., z + 1.], [x, z + 1.]];
        [
            corners[(sector + 1) & 3],
            corners[sector],
            [x + 0.5, z + 0.5],
        ]
    }

    fn landing(&self, stair: &lot::ModularStairPlacement) -> bool {
        let [x, z] = self.tile.map(|n| n as f32 + 0.5);
        let (a, b) = (stair.from, stair.to);
        let in_range =
            |value: f32, start: f32, end: f32| (start.min(end)..start.max(end)).contains(&value);
        let (value, from, to, direction) = match stair.orientation {
            0 | 4 if in_range(z, a.z, b.z) => {
                (x, a.x, b.x, if stair.orientation == 0 { -1. } else { 1. })
            }
            2 | 6 if in_range(x, a.x, b.x) => {
                (z, a.z, b.z, if stair.orientation == 2 { 1. } else { -1. })
            }
            _ => return false,
        };
        (self.level == a.level && in_range(value, from, from + direction))
            || (self.level == b.level && in_range(value, to, to - direction))
    }

    /// A supporting foundation immediately below permits stripping the
    /// finish independently of the placement on top. Other decks reserve
    /// their own sectors, and modular stair landings reserve a whole tile.
    fn check_placements(
        &mut self,
        deck: &Deck,
        stairs: &[lot::ModularStairPlacement],
    ) -> Result<bool> {
        if self.level > 0 {
            for bit in [1, 2, 4, 8] {
                let below = deck
                    .sector_material(self.tile, self.level - 1, bit, false)
                    .ok()
                    .context("invalid supporting foundation")?;
                if matches!(below, Some(1 | 2)) {
                    return Ok(false);
                }
            }
            self.sectors &= !deck
                .occupied_sectors(self.tile, self.level)
                .ok()
                .context("invalid deck placement")?;
            if stairs.iter().any(|s| self.landing(s)) {
                self.sectors = 0;
            }
        }
        Ok(self.sectors != 0)
    }
}

pub(super) fn filter(
    package: &Package,
    id: u64,
    desc: &lot::Description<'_>,
    cells: &mut Vec<Cell>,
) -> Result<()> {
    if cells.is_empty() {
        return Ok(());
    }
    let readers = READERS.lock().map_err(|_| anyhow::anyhow!("reader lock"))?;
    let reader = readers.active.as_ref().context("missing roof reader")?;
    if modes::floor_removal_restricted(reader, package, id)? {
        cells.clear();
        return Ok(());
    }
    let deck = Deck::read(package, id, desc.dimensions, desc.level_range, desc.version);
    let stairs = saved_resource(package, key(id, lot::MODULAR_STAIRS_TYPE))?
        .as_deref()
        .map(lot::parse_modular_stairs)
        .transpose()?
        .unwrap_or_default();
    let mut pending = Vec::new();
    for cell in cells.iter_mut() {
        if cell.check_placements(&deck, &stairs)? {
            pending.push(cell);
        }
    }
    if !pending.is_empty() && !reader.footprints.is_empty() {
        lot_queries::with_world(reader, Some(package), |world| {
            let mut cache = BTreeMap::new();
            for cell in pending {
                for sector in 0..4 {
                    let bit = 1 << sector;
                    if cell.sectors & bit == 0 {
                        continue;
                    }
                    let owners = world.lot_placement_ids(id, &cell.polygon(sector), cell.level)?;
                    for owner in owners {
                        let allowed = match cache.entry((owner, cell.level)) {
                            std::collections::btree_map::Entry::Occupied(e) => *e.get(),
                            std::collections::btree_map::Entry::Vacant(e) => {
                                *e.insert(can_stand(reader, world, owner, cell.level)?)
                            }
                        };
                        if !allowed {
                            cell.sectors &= !bit;
                            break;
                        }
                    }
                }
            }
            Ok(())
        })
        .ok()
        .context("unresolved placement over a flat roof")?;
    }
    cells.retain(|cell| cell.sectors != 0);
    Ok(())
}

fn can_stand(
    reader: &Reader,
    world: &SavedSearchWorld<'_>,
    guid: u64,
    level: i32,
) -> Result<bool, Unsupported> {
    let object = reader
        .world
        .handle_for_guid(guid)
        .and_then(|h| reader.world.get(h))
        .ok_or(Unsupported)?;
    let catalog = world.catalog(guid)?;
    if catalog.is_some_and(|c| c.build_categories & 0x30000 != 0) {
        return Ok(false);
    }
    if catalog.is_some_and(|c| c.object_flags & 0x400 != 0)
        || supported_by_slot(reader, object).map_err(|_| Unsupported)?
    {
        return Ok(true);
    }
    if object.spatial.sim {
        return Ok(level == 0);
    }
    let footprint = pair::state(reader, guid)?.ok_or(Unsupported)?;
    let offset = level.wrapping_sub(object.location.ok_or(Unsupported)?.level);
    Ok(footprint.allows_floor_removal((level != 0).then_some(offset)))
}

/// Ordinary containment slots carry their children. Some slot families
/// and item placement flags also require a compatible floor underneath.
fn supported_by_slot(reader: &Reader, object: &NativeObjectState) -> Result<bool> {
    let Some(link) = object.transform.and_then(|t| t.parent) else {
        return Ok(false);
    };
    if let Some(key) = reader
        .world
        .handle_for_guid(link.guid)
        .and_then(|h| reader.world.get(h))
        .and_then(|parent| parent.slot_resource)
    {
        let flags = crate::slots::find_slot_resource(key, |bytes| {
            Ok(lot::parse_slot_table(bytes)?
                .named_slot(link.slot_hash)
                .and_then(|slot| slot.flags))
        })?
        .flatten()
        .unwrap_or(0);
        if flags & 0x0c00_1a00 != 0 {
            return Ok(false);
        }
    }
    let Some(key) = object.catalog.filter(|key| key.type_id == types::OBJD) else {
        return Ok(true);
    };
    let Some(product) = crate::object_factory::saved_or_catalog(key)? else {
        return Ok(true);
    };
    Ok(objd::slot_placement_flags(&product)? & 0x0800_0000 == 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn landings_follow_the_stair_orientation_at_both_ends_and_match_only_their_level() {
        let mut stair = lot::ModularStairPlacement {
            id: 3,
            owner: 0,
            orientation: 0,
            from: lot::ModularStairPoint {
                x: 2.,
                z: 3.,
                level: 1,
            },
            to: lot::ModularStairPoint {
                x: 5.,
                z: 4.,
                level: 2,
            },
            state: None,
        };
        let touches = |stairs: &lot::ModularStairPlacement, tile, level| {
            Cell {
                tile,
                level,
                sectors: 15,
            }
            .landing(stairs)
        };
        assert!(touches(&stair, [1, 3], 1));
        assert!(touches(&stair, [5, 3], 2));
        assert!(!touches(&stair, [1, 3], 2));
        assert!(!touches(&stair, [5, 4], 2));
        assert!(!touches(&stair, [2, 3], 1));
        stair.orientation = 4;
        assert!(touches(&stair, [2, 3], 1));
        assert!(touches(&stair, [4, 3], 2));
        stair.orientation = 2;
        stair.from.z = 6.;
        assert!(touches(&stair, [2, 6], 1));
        assert!(touches(&stair, [4, 3], 2));
        assert!(!touches(&stair, [5, 3], 2));
        stair.orientation = 6;
        stair.from.level = 2;
        assert!(touches(&stair, [4, 5], 2));
        assert!(touches(&stair, [4, 4], 2));
    }

    #[test]
    fn a_foundation_below_wins_over_a_modular_stair_and_deck_above() -> Result<()> {
        let mut data = oh_dbpf::PackageWriter::new();
        let mut deck = vec![1_u32, 1, 1, 2];
        deck.extend([u32::MAX, 1, u32::MAX, u32::MAX, 2, 2, 2, 2]);
        data.add(
            lot::floors::deck_foundation_key(19),
            &deck
                .into_iter()
                .flat_map(u32::to_le_bytes)
                .collect::<Vec<_>>(),
            false,
        )?;
        let package = Package::from_bytes(data.finish()?)?;
        let layer = Deck::read(&package, 19, [1, 1], [0, 1], 69);
        let stairs = [lot::ModularStairPlacement {
            id: 4,
            owner: 0,
            orientation: 0,
            from: lot::ModularStairPoint {
                x: 1.,
                z: 0.,
                level: 1,
            },
            to: lot::ModularStairPoint {
                x: 3.,
                z: 1.,
                level: 2,
            },
            state: None,
        }];
        let mut cell = Cell {
            tile: [0, 0],
            level: 1,
            sectors: 3,
        };
        layer.cache_kind(1, Some(2));
        assert!(!cell.check_placements(&layer, &stairs)?);
        assert_eq!(cell.sectors, 3);
        layer.cache_kind(1, Some(4));
        assert!(!cell.check_placements(&layer, &stairs)?);
        assert_eq!(cell.sectors, 0);
        Ok(())
    }
}
