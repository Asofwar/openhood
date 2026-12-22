//! Vertical shelter at a world position.

use std::sync::Arc;

use oh_dbpf::Package;

pub(super) use cache::{greenhouse_center, Cache};

use super::{lot_queries, record_unimplemented, snow, READERS};
use crate::{
    rain_puddles::part_centre,
    route_plan::Unsupported,
    route_search::{
        height::foundation::sector_mask,
        world_lot::{LotPoint, LotView},
    },
};

mod cache;
#[cfg(test)]
mod tests;

fn covered(
    lot: &LotView,
    point: LotPoint,
    package: &Arc<Package>,
    cache: &mut Cache,
) -> Result<bool, Unsupported> {
    let level = i32::from(lot.nearest_level(point, false)? as i8);
    let tile = [point.x, point.z].map(|v| i32::from(v.floor() as i32 as i8));
    let sector = sector_mask([point.x, point.z].map(|v| v - v.floor()));
    sector_covered(lot, tile, level, sector, package, cache)
}

/// Whether a roof or a higher floor lies over one sector of a tile. The roof
/// of the sector's own storey counts without its eaves.
fn sector_covered(
    lot: &LotView,
    tile: [i32; 2],
    level: i32,
    sector: u8,
    package: &Arc<Package>,
    cache: &mut Cache,
) -> Result<bool, Unsupported> {
    if level < -1 {
        return Ok(true);
    }
    let [width, depth, layers] = lot.grid_dimensions()?;
    let Some(layer) = lot
        .layer(level)
        .filter(|_| (0..width as i32).contains(&tile[0]) && (0..depth as i32).contains(&tile[1]))
    else {
        return Ok(level < 0);
    };
    let top = level
        .checked_add(i32::try_from(layers - layer - 1).map_err(|_| Unsupported)?)
        .ok_or(Unsupported)?;
    let centre = part_centre(tile, sector);
    let roofs = cache
        .roofs(package, lot.id, [width, depth])
        .map_err(|_| Unsupported)?;
    for floor in level..=top {
        let above = floor > level;
        if (above && lot.floor_in_sectors(tile, floor, sector)?)
            || roofs
                .covers(package, centre, floor, above)
                .map_err(|_| Unsupported)?
        {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Whether nothing lies over sector `sector` (bit `1 << sector`) of a tile.
pub(super) fn open_sky(
    reader: &super::Reader,
    lot: &LotView,
    tile: [i32; 2],
    level: i32,
    sector: usize,
) -> Result<bool, Unsupported> {
    let package = crate::save_resource_scope::active_package().map_err(|_| Unsupported)?;
    let package = package.as_ref().ok_or(Unsupported)?;
    let mut cache = reader.shelter.borrow_mut();
    sector_covered(lot, tile, level, 1 << sector, package, &mut cache).map(|covered| !covered)
}

fn inside_circle(point: LotPoint, centre: LotPoint) -> bool {
    (point.x - centre.x).powi(2) + (point.z - centre.z).powi(2)
        < snow::GREENHOUSE_RADIUS * snow::GREENHOUSE_RADIUS
}

fn sheltered(position: [f32; 3]) -> Result<bool, Unsupported> {
    let package = crate::save_resource_scope::active_package().map_err(|_| Unsupported)?;
    let readers = READERS.lock().map_err(|_| Unsupported)?;
    let Some(reader) = readers.active.as_ref() else {
        return Ok(false);
    };
    let package = package.as_ref().ok_or(Unsupported)?;
    lot_queries::with_world(reader, Some(package), |world| {
        let Some(lot) = world.lot_containing(position[0], position[2])? else {
            return Ok(false);
        };
        let point = lot.local(position);
        if covered(lot, point, package, &mut reader.shelter.borrow_mut())? {
            return Ok(true);
        }
        // Greenhouses use the actual local position, not the sector centre.
        Ok(crate::resources::installed_product_flags() & 0x8000 != 0
            && snow::greenhouse_center(reader, lot.id)
                .is_some_and(|centre| inside_circle(point, lot.local(centre))))
    })
}

/// For a developer trace: whether the position is outside, plus four times
/// whether something is above it. Each is 0 unknown, 1 no, 2 yes. Unlike the
/// natives of the game it records no refusal, which would end the session.
pub(crate) fn traced(position: [f32; 3]) -> i32 {
    let answer = |known: Option<bool>| known.map_or(0, |yes| 1 + i32::from(yes));
    answer(super::outside(position).ok()) + 4 * answer(sheltered(position).ok())
}

pub(crate) fn at_position(position: [f32; 3]) -> i8 {
    match sheltered(position) {
        Ok(value) => i8::from(value),
        Err(_) => {
            record_unimplemented("World_HasAnyRoofOrFloorAbovePosImpl");
            0
        }
    }
}
