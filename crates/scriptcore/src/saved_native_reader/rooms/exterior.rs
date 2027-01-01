//! Which rooms of an edited lot count as outdoors.

use std::collections::BTreeMap;

use anyhow::{anyhow, Context, Result};
use oh_dbpf::{Package, Tgi};
use oh_formats::{
    lot::{self, room_grid, rooms},
    types,
};

use crate::{
    rain_puddles::part_centre,
    roof_volumes::{outline::Roofs, saved_resource},
    route_plan::Unsupported,
    route_search::world_lot::{LotPoint, LotView},
};

/// The lowest level whose rooms can be outdoors.
const LOWEST: i32 = -1;
/// The foundations of pools and fountains.
const BASINS: [u32; 2] = [3, 6];

/// What decides about one room.
#[derive(Default)]
struct Room {
    parts: u32,
    covered: u32,
    basin: bool,
}

/// The list of room classes with the outdoor rooms worked out anew from the
/// grids and roofs of the package, or `None` when that changes nothing.
///
/// A room is outdoors when less than half of it lies under a roof or under a
/// floor that carries no pool. On a lot with an automatic roof only a room with
/// a pool can be. The apartments of the original have a rule of their own,
/// which is not known.
pub(in crate::saved_native_reader) fn update(
    package: &Package,
    lot: u64,
) -> Result<Option<(Tgi, Vec<u8>)>> {
    let key = rooms::classification_key(lot);
    let Some(raw) = saved_resource(package, key)? else {
        return Ok(None);
    };
    let Some(grid) = saved_resource(package, rooms::resource_key(lot))? else {
        return Ok(None);
    };
    let large = room_grid::parse_index(&raw)?.large;
    let mut updated = raw[..2].to_vec();
    for ids in [list(package, lot, &grid)?, large] {
        updated.extend(u32::try_from(ids.len())?.to_le_bytes());
        updated.extend(ids.into_iter().flat_map(u16::to_le_bytes));
    }
    Ok((*updated != *raw).then_some((key, updated)))
}

/// The outdoor rooms in the order of the saved list, room 0 included.
fn list(package: &Package, lot: u64, grid: &[u8]) -> Result<Vec<u16>> {
    let grid = rooms::parse(grid)?;
    let [width, depth, layers] = grid.dimensions();
    let view = LotView::read(package, lot).context("missing lot description")?;
    let [lowest, highest] = view.level_range();
    let automatic = automatic_roof(package, lot)?;
    let mut roofs = Roofs::read(package, lot, [width, depth])?;
    let mut found = BTreeMap::<i16, Room>::new();
    for layer in 0..layers {
        let level = lowest + i32::try_from(layer)?;
        if level < LOWEST {
            continue;
        }
        for (x, z) in (0..width as i32).flat_map(|x| (0..depth as i32).map(move |z| (x, z))) {
            for sector in 0..4 {
                let id = grid.room_in_sector([x, z], layer, sector).unwrap_or(0);
                if id == 0 {
                    continue;
                }
                let room = found.entry(id).or_default();
                if automatic && !room.basin {
                    let kind = view.foundation_kind([x, z], level).map_err(unread)?;
                    room.basin = kind.is_some_and(|kind| BASINS.contains(&kind));
                }
                let mask = 1 << sector;
                let centre = part_centre([x, z], mask);
                room.parts += 1;
                let covered = floor_above(&view, [x, z], mask, level + 1..=highest)?
                    || (level..=highest).any(|own| roofs.covers(package, centre, own, true));
                room.covered += u32::from(covered);
            }
        }
    }
    let open = found
        .into_iter()
        .filter(|(_, room)| (!automatic || room.basin) && 2 * room.covered < room.parts)
        .map(|(id, _)| id);
    let mut open: Vec<_> = open.chain([0]).collect();
    open.sort_unstable();
    Ok(open.into_iter().map(|id| id as u16).collect())
}

/// Whether one of the levels has a floor over the part that is not the surface
/// of a pool.
fn floor_above(
    view: &LotView,
    tile: [i32; 2],
    sector: u8,
    mut levels: std::ops::RangeInclusive<i32>,
) -> Result<bool> {
    let [x, z] = part_centre(tile, sector);
    let point = LotPoint { x, y: 0., z };
    levels
        .try_fold(false, |covered, level| {
            Ok(covered
                || view.floor_in_sectors(tile, level, sector)?
                    && !view.in_pool(point, level - 1)?)
        })
        .map_err(unread)
}

/// Whether the player has chosen a style for the automatic roof of the lot.
fn automatic_roof(package: &Package, lot: u64) -> Result<bool> {
    let key = |type_id| Tgi {
        type_id,
        group: 0,
        instance: lot,
    };
    let Some(roof) = saved_resource(package, key(types::LOT_ROOF))? else {
        return Ok(false);
    };
    let ordinal = lot::parse_roof(&roof)?.material_refs[1];
    let table = saved_resource(package, key(types::LOT_KEYS))?.context("missing lot key table")?;
    let style = lot::parse_key_table(&table)?.keys.get(&ordinal).copied();
    Ok(style.is_some_and(|style| style.instance != 0 || style.type_id != 0 || style.group != 0))
}

fn unread(_: Unsupported) -> anyhow::Error {
    anyhow!("unreadable floors of the lot")
}
