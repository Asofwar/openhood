//! `0x63D880`: the goal points of a lot destination, taken between the
//! lot's boundary portals. The Russian specification is the "Точки цели
//! участка 0x63D880" section of `docs/scriptcore/RouteSearch.md`.

use super::{goal_lot::LotGoalPoints, world_portals::LotPortals, world_space::point_open};
use crate::route_plan::Unsupported;

/// `0xF9A5AC`
const HALF: f32 = 0.5;

/// `0x62EB40`: a lot-local point in world X/Z through the lot-to-world rows,
/// `((0·r1 + x·r0) + z·r2) + 1·r3` lane by lane in `f32`.
pub(crate) fn lot_to_world(rows: &[f32; 16], x: f32, z: f32) -> [f32; 2] {
    let lane = |column: usize| {
        let sum = 0.0 * rows[4 + column] + x * rows[column];
        let sum = sum + z * rows[8 + column];
        sum + rows[12 + column]
    };
    [lane(0), lane(2)]
}

/// `0x63D880(lot, out, entrance, on_land)` after the lot checks
/// (`0x628A90`, `0xC62D40`): `special` is `0xAB1F00`, the level the
/// midpoints are tested on.
///
/// The lot area's portals with bit 1 of `+0x58` are collected in table
/// order; the one at the area index `LotRouting+0x14` marks the entrance.
/// Each collected portal gives the midpoint of its first end (`+0x14`) and
/// the previous collected portal's (the last one's for the first), kept
/// when `0x633750` finds it open and, with `on_land`, when the terrain
/// under it is not below the water. Kept points go to world X/Z.
/// `Ok(None)` when no portal is collected (TS3W answers 0 then).
///
/// The water test `0xA8DF80` needs the routing surface height `0xC6A540`
/// and answers [`Unsupported`].
pub(crate) fn goal_points(
    lot: &LotPortals,
    special: bool,
    on_land: bool,
) -> Result<Option<LotGoalPoints>, Unsupported> {
    if !lot.area_current(lot.lot_area) {
        // `0x63D2F0` would rebuild the tables or the area's links.
        return Err(Unsupported);
    }
    let mut collected = Vec::new();
    let mut entrance = None;
    for (index, portal) in lot.area_portals(lot.lot_area).enumerate() {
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
    let level = i32::from(special);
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
        if on_land {
            return Err(Unsupported);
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
        assert_eq!(goal_points(&lot, false, false), Err(Unsupported));
    }
}
