//! Candidate of a point destination (`0x759560`).
//!
//! The point itself is the only candidate. It skips the candidate test
//! `0x759B20` and always goes to the accepted list, so the generator always
//! answers true. The Russian specification is the "Точечная цель" section of
//! `docs/scriptcore/RouteSearch.md`.

use crate::route_plan::Unsupported;

use super::{
    options::{secondary, RouteOptions},
    point::RoutePoint,
    SearchWorld,
};

/// A point destination as the native object holds it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct PointDestination {
    /// `+0x28`: the destination tag.
    pub(crate) tag: u32,
    /// `+0x2C`.
    pub(crate) weight: f32,
    /// `+0x30`.
    pub(crate) position: [f32; 4],
    /// `+0x40`: the facing the candidate keeps.
    pub(crate) facing: [f32; 4],
}

/// `0x759560`: the point with the routing height and level under it.
///
/// The level is `0x74BE50` of the point, which also names the lot under it.
/// The height comes from `0x829470(x, z, level, !DestinationMustBeInDeepWater,
/// surface)`, where `surface` is false on a diving lot's level 0 and on a
/// basement tile (`0xADD7A0` -> `0xB015B0`) below level 0.
pub(crate) fn generate<W: SearchWorld>(
    destination: &PointDestination,
    options: RouteOptions,
    world: &W,
) -> Result<RoutePoint, Unsupported> {
    let [x, _, z, _] = destination.position;
    let lot = world.lot_at(x, z);
    let level = world.point_level(destination.position);
    let special = match lot {
        Some(lot) if level == 0 => world.lot_is_special(lot)?,
        _ => false,
    };
    let basement = match lot {
        Some(lot) if level < 0 => world.lot_probe(lot, destination.position).on_grid,
        _ => false,
    };
    let water = !options.secondary(secondary::DESTINATION_MUST_BE_IN_DEEP_WATER);
    let height = world.routing_height(x, z, level, water, !special && !basement);
    let mut position = destination.position;
    position[1] = height;
    Ok(RoutePoint {
        position,
        facing: destination.facing,
        weight: destination.weight,
        level,
        slot_hash: 0,
        tag: destination.tag,
        reason: 0,
    })
}

/// A scripted world for the goal generator tests.
#[cfg(test)]
pub(crate) mod test_world {
    use std::cell::RefCell;

    use super::super::{
        goal_lot::LotGoalPoints,
        goal_slot::{SlotGoalCheck, SlotGoalVerdict},
        radial::{CandidateCheck, LotProbe, RadialWorld},
        FilteredGoals, SearchWorld,
    };
    use super::*;
    use crate::route_plan::{GoalCandidate, PathPlan, SearchRequest};

    /// Flat ground at 2 (`ground` with the objects flag off), levels 1 above
    /// height 10, lot 7 on positive X, scripted lot and slot answers.
    #[derive(Default)]
    pub(crate) struct GoalWorld {
        pub(crate) special: bool,
        pub(crate) lot_points: Option<LotGoalPoints>,
        pub(crate) objects: Vec<(u64, [f32; 4], [f32; 4])>,
        pub(crate) slots: Vec<(u32, [[f32; 4]; 4])>,
        /// Slot points with `x` above this lie in a pool of the lot.
        pub(crate) pool_beyond: Option<f32>,
        /// Slot hashes the slot test blocks, with the blocker it names.
        pub(crate) blocked: Vec<(u32, u64)>,
        pub(crate) checks: RefCell<Vec<u32>>,
        pub(crate) heights: RefCell<Vec<(i32, bool, bool)>>,
    }

    impl RadialWorld for GoalWorld {
        fn object_transform(&self, object: u64) -> Option<([f32; 4], [f32; 4])> {
            self.objects
                .iter()
                .find(|(id, ..)| *id == object)
                .map(|&(_, rotation, position)| (rotation, position))
        }
        fn object_exists(&self, object: u64) -> bool {
            self.object_transform(object).is_some()
        }
        fn object_level(&self, _: u64) -> i32 {
            0
        }
        fn point_level(&self, position: [f32; 4]) -> i32 {
            i32::from(position[1] > 10.0)
        }
        fn lot_at(&self, x: f32, _: f32) -> Option<u64> {
            (x > 0.0).then_some(7)
        }
        fn lot_probe(&self, _: u64, _: [f32; 4]) -> LotProbe {
            LotProbe::default()
        }
        fn routing_height(&self, _: f32, _: f32, level: i32, water: bool, surface: bool) -> f32 {
            self.heights.borrow_mut().push((level, water, surface));
            2.0
        }
        fn water_height(&self) -> f32 {
            -1.5
        }
        fn check_candidate(&self, _: &RoutePoint, _: bool) -> Result<CandidateCheck, Unsupported> {
            Err(Unsupported)
        }
    }

    impl SearchWorld for GoalWorld {
        fn follower_level(&self, _: u64) -> Result<i32, Unsupported> {
            Err(Unsupported)
        }
        fn filter_goals(
            &self,
            _: &SearchRequest<'_>,
            candidates: &[RoutePoint],
        ) -> Result<FilteredGoals, Unsupported> {
            Ok(FilteredGoals {
                accepted: candidates.to_vec(),
                rejected: Vec::new(),
            })
        }
        fn plan(
            &self,
            _: &SearchRequest<'_>,
            _: &[GoalCandidate],
        ) -> Result<PathPlan, Unsupported> {
            Err(Unsupported)
        }
        fn lot_point_in_pool(&self, _: u64, position: [f32; 4]) -> Result<bool, Unsupported> {
            Ok(self.pool_beyond.is_some_and(|limit| position[0] > limit))
        }
        fn lot_is_special(&self, _: u64) -> Result<bool, Unsupported> {
            Ok(self.special)
        }
        fn ground_height(&self, x: f32, z: f32) -> Result<f32, Unsupported> {
            Ok(x + z)
        }
        fn lot_goal_points(&self, lot: u64, _: bool) -> Result<Option<LotGoalPoints>, Unsupported> {
            Ok(self.lot_points.clone().filter(|_| lot == 7))
        }
        fn has_slots(&self, object: u64) -> Result<bool, Unsupported> {
            Ok(self.object_exists(object))
        }
        fn slot_matrix(&self, _: u64, slot: u32) -> Result<Option<[[f32; 4]; 4]>, Unsupported> {
            Ok(self
                .slots
                .iter()
                .find(|(hash, _)| *hash == slot)
                .map(|&(_, matrix)| matrix))
        }
        fn check_slot_goal(&self, check: &SlotGoalCheck) -> Result<SlotGoalVerdict, Unsupported> {
            self.checks.borrow_mut().push(check.point.slot_hash);
            let blocker = self
                .blocked
                .iter()
                .find(|(hash, _)| *hash == check.point.slot_hash)
                .map(|&(_, blocker)| blocker);
            Ok(SlotGoalVerdict {
                blocked: blocker.is_some(),
                blocker: blocker.unwrap_or(0),
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::test_world::GoalWorld;
    use super::*;

    #[test]
    fn the_point_keeps_its_facing_and_takes_the_surface() {
        let world = GoalWorld::default();
        let destination = PointDestination {
            tag: 9,
            weight: 3.0,
            position: [4.0, 12.0, 5.0, 0.0],
            facing: [0.0, 0.0, 1.0, 0.0],
        };
        let point = generate(&destination, RouteOptions::default(), &world).unwrap();
        // The test world puts points above 10 on level 1 and the surface at 2.
        assert_eq!(point.position, [4.0, 2.0, 5.0, 0.0]);
        assert_eq!(point.facing, [0.0, 0.0, 1.0, 0.0]);
        assert_eq!((point.weight, point.level, point.tag), (3.0, 1, 9));
        assert_eq!((point.slot_hash, point.reason), (0, 0));
        // Off the lot, with deep water required: the water flag drops.
        let deep = RouteOptions {
            primary: 0,
            secondary: secondary::DESTINATION_MUST_BE_IN_DEEP_WATER,
        };
        let mut level_zero = destination;
        level_zero.position = [-4.0, 1.0, 5.0, 0.0];
        generate(&level_zero, deep, &world).unwrap();
        // On a diving lot's level 0 the surface flag drops.
        let diving = GoalWorld {
            special: true,
            ..GoalWorld::default()
        };
        level_zero.position[0] = 4.0;
        generate(&level_zero, RouteOptions::default(), &diving).unwrap();
        assert_eq!(*world.heights.borrow(), [(1, true, true), (0, false, true)]);
        assert_eq!(*diving.heights.borrow(), [(0, true, false)]);
    }

    /// The goal walk `0x751FF0` over point, lot and slot array destinations.
    #[test]
    fn the_goal_walk_collects_every_destination_kind() {
        use oh_formats::save_native::route::{Destination, DestinationShape, Filter, RouteGoal};

        use super::super::{goal_lot::LotGoalPoints, scoring::NativeRandom, TsRouteSearch};
        use crate::route_plan::{GoalSearch, PlanStart, RouteSearch, SearchRequest};

        let find = |world: &GoalWorld, shapes: Vec<DestinationShape>| {
            let goal = RouteGoal {
                destination_version: 4,
                destinations: shapes
                    .into_iter()
                    .map(|shape| Destination {
                        tag: 2,
                        weight: 1.0,
                        score_function_weights: vec![0.0; 7],
                        shape,
                    })
                    .collect(),
                trailing_word: 0,
                trailing_objects: [0; 2],
                trailing_values: Vec::new(),
            };
            let filter = Filter {
                leading_objects: [0; 3],
                leading_lists: [Vec::new(), Vec::new()],
                trailing_object: 0,
                trailing_list: Vec::new(),
            };
            let starts = [PlanStart {
                position: [0.0; 3],
                direction: [0.0; 3],
                weight: 1.0,
                level: 0,
                slot_hash: 0,
            }];
            let request = SearchRequest {
                follower: 1,
                starts: &starts,
                goal: &goal,
                path_type: 0,
                options: [0, 0],
                blocked_by_people: false,
                filter: &filter,
                forbidden_portals: &[],
            };
            TsRouteSearch {
                world,
                random: NativeRandom::new(1),
            }
            .find_goals(&request)
        };
        let identity = [
            [1.0, 0.0, 0.0, 0.0],
            [0.0, 1.0, 0.0, 0.0],
            [0.0, 0.0, 1.0, 0.0],
            [0.0, 0.0, 0.0, 1.0],
        ];
        let world = GoalWorld {
            lot_points: Some(LotGoalPoints {
                points: vec![[1.0, 1.0]],
                entrance: None,
            }),
            objects: vec![
                (5, [0.0, 0.0, 0.0, 1.0], [3.0, 0.0, 3.0, 0.0]),
                (6, [0.0, 0.0, 0.0, 1.0], [0.0; 4]),
            ],
            slots: vec![(1, identity)],
            blocked: vec![(1, 6)],
            ..GoalWorld::default()
        };
        let point = DestinationShape::Point {
            position: [1.0, 0.0, 2.0],
            direction: [0.0; 3],
        };
        let lot = DestinationShape::Lot { lot_id: 7 };
        let slot = || DestinationShape::SlotArray {
            object_fields: [0, 5],
            slot_type: 0,
            flag: false,
            slots: vec![(1, 1.0)],
        };
        let Ok(GoalSearch::Found {
            generated,
            accepted,
            alternate_start,
            ..
        }) = find(&world, vec![point, lot, slot()])
        else {
            panic!("point, lot and slot goals are supported");
        };
        // The blocked slot goes to the rejected list, which the accepted
        // point and lot candidates keep out of the search.
        assert_eq!((generated, alternate_start), (2, false));
        assert_eq!(accepted[0].position, [1.0, 2.0, 2.0]);
        assert_eq!(accepted[0].tag, 2);
        assert_eq!(accepted[1].position, [1.0, 2.0, 1.0]);
        // A blocked slot goal alone reports its blocker, which the frame
        // cannot carry.
        assert_eq!(find(&world, vec![slot()]), Err(Unsupported));
    }
}
