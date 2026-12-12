//! Candidates of a lot destination (`0x74FB00` -> `0x655EE0`).
//!
//! The lot (`0xC62D40`, ordinary lots only), the routing world (`0x8292D0`)
//! and its lot graph (`0x829C00`) must exist, otherwise the destination
//! answers false without candidates. The graph names the goal points of the
//! lot (`0x63D880`), which the world answers through
//! [`SearchWorld::lot_goal_points`]. Every point goes to the accepted list on
//! the ground (`0xC6A250` on level 0 without objects), at level 0 and with
//! no facing; the entrance point weighs 100 and every other one 50. The
//! candidate test `0x759B20` is not involved. The Russian specification is
//! the "Участковая цель" section of `docs/scriptcore/RouteSearch.md`.
//!
//! APPROXIMATE: the `w` lane of each position is the previous candidate's
//! and, for the first one, uninitialized stack in TS3W; OpenHood writes 0.
//! No consumer of the candidates reads it.

use crate::route_plan::Unsupported;

use super::{options::RouteOptions, point::RoutePoint, SearchWorld};

/// `RouteOption2.DestinationMustBeOnLand`, passed to `0x63D880`.
const DESTINATION_MUST_BE_ON_LAND: u64 = 0x100;
/// `0x10F5B10`: weight of the entrance point.
const ENTRANCE_WEIGHT: f32 = 100.0;
/// `0xFED328`: weight of every other point.
const POINT_WEIGHT: f32 = 50.0;

/// The goal points of a lot as `0x63D880` returns them: world X/Z of each
/// point and the index of the entrance point, if it is among them.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct LotGoalPoints {
    pub(crate) points: Vec<[f32; 2]>,
    pub(crate) entrance: Option<usize>,
}

/// `0x74FB00`: the candidates of the lot destination; the destination
/// answers true when there is at least one.
pub(crate) fn generate<W: SearchWorld>(
    lot: u64,
    options: RouteOptions,
    world: &W,
) -> Result<Vec<RoutePoint>, Unsupported> {
    let Some(goals) = world.lot_goal_points(lot, options.secondary(DESTINATION_MUST_BE_ON_LAND))?
    else {
        return Ok(Vec::new());
    };
    goals
        .points
        .iter()
        .enumerate()
        .map(|(index, &[x, z])| {
            Ok(RoutePoint {
                position: [x, world.terrain_height(x, z, 0)?, z, 0.0],
                weight: if goals.entrance == Some(index) {
                    ENTRANCE_WEIGHT
                } else {
                    POINT_WEIGHT
                },
                ..RoutePoint::default()
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::super::goal_point::test_world::GoalWorld;
    use super::*;

    #[test]
    fn lot_points_stand_on_the_ground_and_favor_the_entrance() {
        let world = GoalWorld {
            lot_points: Some(LotGoalPoints {
                points: vec![[1.0, 2.0], [3.0, 4.0]],
                entrance: Some(1),
            }),
            ..GoalWorld::default()
        };
        let points = generate(7, RouteOptions::default(), &world).unwrap();
        assert_eq!(points.len(), 2);
        assert_eq!(points[0].position, [1.0, 3.0, 2.0, 0.0]);
        assert_eq!(points[1].position, [3.0, 7.0, 4.0, 0.0]);
        assert_eq!((points[0].weight, points[1].weight), (50.0, 100.0));
        assert!(points
            .iter()
            .all(|point| point.level == 0 && point.facing == [0.0; 4] && point.tag == 0));
        // An unknown lot has no candidates.
        assert!(generate(8, RouteOptions::default(), &world)
            .unwrap()
            .is_empty());
    }
}
