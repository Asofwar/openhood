//! Candidates for a lot destination.
//!
//! An ordinary lot, the routing world and its graph must all exist.
//! [`SearchWorld::lot_goal_points`] supplies the positions. Each point is
//! accepted directly on level 0 at the ground height without objects, with no
//! facing. The entrance weighs 100 and the other points weigh 50. See
//! `docs/scriptcore/RouteSearch.md`.
//!
//! The fourth lane is approximate. The original position retains the previous
//! candidate's `w` lane, undefined for the first candidate. OpenHood writes 0
//! because no consumer reads it.

use crate::route_plan::Unsupported;

use super::{options::RouteOptions, point::RoutePoint, SearchWorld};

/// `RouteOption2.DestinationMustBeOnLand` restricts lot goal points to dry
/// ground.
const DESTINATION_MUST_BE_ON_LAND: u64 = 0x100;
/// Weight of the entrance point.
const ENTRANCE_WEIGHT: f32 = 100.0;
/// Weight of each other lot point.
const POINT_WEIGHT: f32 = 50.0;

/// World X/Z positions and the index of the entrance point when present.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct LotGoalPoints {
    pub(crate) points: Vec<[f32; 2]>,
    pub(crate) entrance: Option<usize>,
}

/// Generate lot candidates and report whether at least one was found.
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
