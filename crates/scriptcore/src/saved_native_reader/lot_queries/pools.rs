//! Pool membership of a lot tile or a point in the current world.

use super::{LotView, SavedSearchWorld, Unsupported};
use crate::route_search::world_lot::LotPoint;

#[cfg(test)]
mod tests;

fn tile(lot: &LotView, location: [u8; 12]) -> Result<bool, Unsupported> {
    let [a, b, c, d, e, f, g, h, level, ..] = location;
    // Use the tile origin. Widen the rounded coordinate before narrowing
    // to its signed byte so an i32 rounded up to 2^31 keeps a zero low byte.
    let coordinate = |bytes| f32::from(i32::from_le_bytes(bytes) as f32 as i64 as i8);
    let point = LotPoint {
        x: coordinate([a, b, c, d]),
        y: 0.,
        z: coordinate([e, f, g, h]),
    };
    let level = level as i8;
    Ok(lot.in_pool(point, i32::from(level))?
        || lot.in_pool(point, i32::from(level.wrapping_sub(1)))?)
}

fn position(world: &SavedSearchWorld<'_>, point: [f32; 3]) -> Result<bool, Unsupported> {
    match world.lot_containing(point[0], point[2])? {
        Some(lot) => lot.point_in_pool(point),
        None => Ok(false),
    }
}

#[cfg(native_stubs)]
pub(crate) fn has_pool(id: u64, location: [u8; 12]) -> bool {
    super::lot_query(id, "World_HasPoolImpl", |_, lot| tile(lot, location))
}

#[cfg(native_stubs)]
pub(crate) fn is_in_pool(point: [f32; 3]) -> bool {
    use crate::saved_native_reader::{record_unimplemented, READERS};

    let read = || {
        let package = crate::save_resource_scope::active_package().map_err(|_| Unsupported)?;
        let readers = READERS.lock().map_err(|_| Unsupported)?;
        let Some(reader) = readers.active.as_ref() else {
            return Ok(false);
        };
        super::with_world(reader, package.as_deref(), |world| position(world, point))
    };
    read().unwrap_or_else(|_| {
        record_unimplemented("World_IsInPoolImpl");
        false
    })
}
