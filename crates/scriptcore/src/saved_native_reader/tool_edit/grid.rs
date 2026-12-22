//! Where the hand puts an object that stands on a floor. See
//! docs/scriptcore/UserToolCommands.md.

use super::{Reader, READERS};
use crate::{
    route_plan::Unsupported, route_search::world_lot::LotPoint, saved_native_reader::lot_queries,
};
use oh_formats::objd::Routing;

/// Wall words that tie an object to a wall.
const AT_WALL: u32 = 0x403f;
/// The object moves by whole tiles.
const WHOLE_TILES: u32 = 1 << 9;
/// A build product keeps to the grid unless the object flag frees it.
const KEEPS_GRID: u32 = 1 << 17;
const FREED: u32 = 1 << 25;

/// The step of the grid for an object on a floor. `None` leaves the point
/// alone.
fn step(product: &Routing, free: bool) -> Option<f32> {
    let keeps = product.build_categories & KEEPS_GRID != 0 && product.object_flags & FREED == 0;
    (keeps || !free).then_some(if product.object_flags & WHOLE_TILES != 0 {
        1.
    } else {
        0.5
    })
}

fn nearest(value: f32, step: f32) -> f32 {
    (value / step).round_ties_even() * step
}

/// The point on the lot where a held object goes when the pointer is at
/// `point`. `free` is the key that takes the object off the grid. An object
/// that goes on a wall stays at the pointer.
pub(crate) fn aim(id: u64, point: [f32; 3], free: bool) -> [f32; 3] {
    let on_lot = || {
        let lot = super::lot()?;
        let package = crate::save_resource_scope::active_package().ok()??;
        let readers = READERS.lock().ok()?;
        on_floor(readers.active.as_ref()?, &package, lot, id, point, free)
    };
    on_lot().unwrap_or(point)
}

/// The grid belongs to the lot and turns with it.
pub(in crate::saved_native_reader) fn on_floor(
    reader: &Reader,
    package: &oh_dbpf::Package,
    lot: u64,
    id: u64,
    point: [f32; 3],
    free: bool,
) -> Option<[f32; 3]> {
    lot_queries::with_world(reader, Some(package), |world| {
        let product = world.catalog(id)?.unwrap_or_default();
        if product.wall_placement & AT_WALL != 0 {
            return Ok(None);
        }
        let Some(step) = step(&product, free) else {
            return Ok(None);
        };
        let lot = world.lot(lot).ok_or(Unsupported)?;
        let from = lot.local(point);
        if !lot.contains(from) {
            return Ok(None);
        }
        let level = lot.nearest_level(from, true)?;
        let to = LotPoint {
            x: nearest(from.x, step),
            z: nearest(from.z, step),
            ..from
        };
        if lot.layer(level).is_none() || !lot.contains(to) {
            return Ok(None);
        }
        let [x, _, z] = lot.world_point(to);
        Ok(Some([x, lot.floor_at(to, level, true)?, z]))
    })
    .ok()
    .flatten()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn product(object_flags: u32, build_categories: u32) -> Routing {
        Routing {
            object_flags,
            build_categories,
            ..Routing::default()
        }
    }

    #[test]
    fn furniture_moves_by_half_tiles_and_some_objects_by_whole_ones() {
        assert_eq!(step(&product(0, 0), false), Some(0.5));
        assert_eq!(step(&product(WHOLE_TILES, 0), false), Some(1.));
    }

    #[test]
    fn the_free_key_does_not_free_some_build_products() {
        assert_eq!(step(&product(0, 0), true), None);
        assert_eq!(step(&product(0, KEEPS_GRID), true), Some(0.5));
        assert_eq!(step(&product(FREED, KEEPS_GRID), true), None);
    }

    #[test]
    fn a_point_halfway_goes_to_the_even_line() {
        assert_eq!(nearest(2.3, 0.5), 2.5);
        assert_eq!(nearest(2.25, 0.5), 2.);
        assert_eq!(nearest(2.75, 0.5), 3.);
        assert_eq!(nearest(1.5, 1.), 2.);
        assert_eq!(nearest(2.5, 1.), 2.);
    }
}
