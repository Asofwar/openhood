//! Generate lot destination points between successive boundary portals. See
//! “Точки цели участка” in `docs/scriptcore/RouteSearch.md`.

use super::{
    goal_lot::LotGoalPoints,
    world_lot::{LotPoint, LotView},
    world_portals::LotPortals,
    world_space::point_open,
};
use crate::route_plan::Unsupported;

/// Scale the sum of two coordinates to their midpoint.
const HALF: f32 = 0.5;

/// Transform a lot-local point to world X/Z, computing
/// `((0·r1 + x·r0) + z·r2) + 1·r3` lane by lane in `f32`.
pub(crate) fn lot_to_world(rows: &[f32; 16], x: f32, z: f32) -> [f32; 2] {
    let lane = |column: usize| {
        let sum = 0.0 * rows[4 + column] + x * rows[column];
        let sum = sum + z * rows[8 + column];
        sum + rows[12 + column]
    };
    [lane(0), lane(2)]
}

fn submerged(
    view: &LotView,
    sea_level: f32,
    x: f32,
    z: f32,
    level: i32,
) -> Result<bool, Unsupported> {
    let floor = view.floor(LotPoint { x, y: 0.0, z }, level)? as f32;
    Ok(sea_level - view.origin[1] > floor)
}

/// Test boundary midpoints on the lot's ground level.
///
/// Collect the lot area's portals with bit 1 of `+0x58` set, in table order.
/// The area index at `LotRouting+0x14` marks the entrance. Pair each portal's
/// first end (`+0x14`) with the previous one, wrapping from first to last. Keep
/// open midpoints and, when `land_only` supplies a water height, exclude
/// submerged points. Convert the results to world X/Z. If the list of portals
/// is empty, `Ok(None)` corresponds to the original result 0.
pub(crate) fn goal_points(
    lot: &LotPortals,
    view: &LotView,
    land_only: Option<f32>,
) -> Result<Option<LotGoalPoints>, Unsupported> {
    if !lot.area_current(lot.lot_area) {
        // The portal tables or area links need rebuilding before this query.
        return Err(Unsupported);
    }
    let mut collected = Vec::new();
    let mut entrance = None;
    let Some(area) = lot.connectivity.areas.get(usize::from(lot.lot_area)) else {
        return Ok(None);
    };
    for (index, portal) in area.portals.iter().enumerate() {
        let Some(portal) = portal else { continue };
        if !portal.shared_ends() {
            continue;
        }
        collected.push(portal.ends[0]);
        if lot.main_entrance != -1 && index as i64 == i64::from(lot.main_entrance) {
            entrance = Some(collected.len() - 1);
        }
    }
    let Some(&last) = collected.last() else {
        return Ok(None);
    };
    let level = i32::from(view.special);
    let mut previous = last;
    let mut points = Vec::new();
    let mut entrance_point = None;
    for (index, end) in collected.iter().enumerate() {
        let x = (end.x + previous.x) * HALF;
        let z = (previous.z + end.z) * HALF;
        previous = *end;
        if !point_open(lot, x, z, level)? {
            continue;
        }
        if let Some(water) = land_only {
            if submerged(view, water, x, z, level)? {
                continue;
            }
        }
        points.push(lot_to_world(&lot.local_to_world, x, z));
        if entrance == Some(index) {
            entrance_point = Some(points.len() - 1);
        }
    }
    Ok(Some(LotGoalPoints {
        points,
        entrance: entrance_point,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::route_search::world_lot::tests::lot_package;

    #[test]
    fn land_filter_compares_water_with_the_local_floor_at_the_requested_level() {
        let package = lot_package(2.0, [0, 0]);
        let view = LotView::read(&package, 0x77).unwrap();
        assert_eq!(view.origin[1], 5.0);
        assert_eq!(submerged(&view, 7.0, 1.0, 1.0, 0), Ok(false));
        assert_eq!(submerged(&view, 7.1, 1.0, 1.0, 0), Ok(true));
        assert_eq!(submerged(&view, 7.1, 1.0, 1.0, 1), Ok(false));
        assert_eq!(submerged(&view, 7.0, 0.0, 0.0, 0), Ok(true));
    }

    #[test]
    fn lot_points_go_through_the_lot_rows() {
        let mut rows = [0.0; 16];
        // A quarter turn and an offset.
        rows[2] = 1.0;
        rows[8] = -1.0;
        rows[12] = 10.0;
        rows[14] = 20.0;
        rows[15] = 1.0;
        assert_eq!(lot_to_world(&rows, 2.0, 3.0), [7.0, 22.0]);
    }

    #[test]
    fn stale_tables_are_unsupported() {
        let lot = LotPortals::default();
        let package = lot_package(0.0, [0, 0]);
        let view = LotView::read(&package, 0x77).unwrap();
        assert_eq!(goal_points(&lot, &view, None), Err(Unsupported));
    }
}
