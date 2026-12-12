use oh_formats::save_native::route::{Destination, DestinationShape, Filter, RouteGoal};

use super::candidate::CandidateWorld;
use super::radial::{LotProbe, RadialWorld};
use super::*;
use crate::route_plan::PlanStart;

/// `RouteOption.DoLineOfSightCheckUserOverride`.
const LINE_OF_SIGHT: u64 = 0x1_0000;

/// A flat world at height 2 without lots or routing host. With the line of
/// sight option a blocking footprint lies between the center and every
/// candidate with `x > reject_beyond`.
struct World {
    reject_beyond: f32,
}

impl RadialWorld for World {
    fn object_transform(&self, _: u64) -> Option<([f32; 4], [f32; 4])> {
        None
    }
    fn object_exists(&self, _: u64) -> bool {
        false
    }
    fn object_level(&self, _: u64) -> i32 {
        0
    }
    fn point_level(&self, position: [f32; 4]) -> i32 {
        i32::from(position[1] > 10.0)
    }
    fn lot_at(&self, _: f32, _: f32) -> Option<u64> {
        None
    }
    fn lot_probe(&self, _: u64, _: [f32; 4]) -> LotProbe {
        LotProbe::default()
    }
    fn routing_height(&self, _: f32, _: f32, _: i32, _: bool, _: bool) -> f32 {
        2.0
    }
    fn water_height(&self) -> f32 {
        -100.0
    }
}

impl CandidateWorld for World {
    fn bridge_layer(&self) -> Result<bool, Unsupported> {
        Ok(false)
    }
    fn routing_host_present(&self) -> Result<bool, Unsupported> {
        Ok(false)
    }
    fn footprints_between(
        &self,
        _: &RoutePoint,
        to: &RoutePoint,
        _: u32,
    ) -> Result<Option<Vec<u64>>, Unsupported> {
        Ok(Some(if to.position[0] > self.reject_beyond {
            vec![1]
        } else {
            Vec::new()
        }))
    }
    fn footprint_id(&self, _: u64) -> Result<u64, Unsupported> {
        Ok(99)
    }
    fn footprint_kind(&self, _: u64) -> Result<u32, Unsupported> {
        Ok(2)
    }
}

impl FilterWorld for World {
    fn start_routable(&self, _: &SearchRequest<'_>, _: &RoutePoint) -> Result<bool, Unsupported> {
        Ok(true)
    }
}

impl SearchWorld for World {
    fn follower_level(&self, _: u64) -> Result<i32, Unsupported> {
        Err(Unsupported)
    }
    fn plan(&self, _: &SearchRequest<'_>, _: &[GoalCandidate]) -> Result<PathPlan, Unsupported> {
        Err(Unsupported)
    }
}

fn radial(min_radius: f32, max_radius: f32) -> Destination {
    Destination {
        tag: 7,
        weight: 1.0,
        score_function_weights: vec![0.0; 7],
        shape: DestinationShape::Radial {
            cone_vector: [0.0, 0.0, 1.0],
            center_point: [50.0, 2.0, 50.0],
            target_id: 0,
            facing_preference: 0,
            cone_angle_radians: scoring::TWO_PI,
            min_radius,
            max_radius,
            preferred_radius: -1.0,
            preferred_spacing: 1.0,
            vertical_raycast_offset: 0.0,
        },
    }
}

fn goal(destinations: Vec<Destination>) -> RouteGoal {
    RouteGoal {
        destination_version: 4,
        destinations,
        trailing_word: 0,
        trailing_objects: [0; 2],
        trailing_values: Vec::new(),
    }
}

fn find(goal: &RouteGoal, world: &World) -> Result<GoalSearch, Unsupported> {
    find_with(goal, world, [LINE_OF_SIGHT, 0])
}

fn find_with(
    goal: &RouteGoal,
    world: &World,
    options: [u64; 2],
) -> Result<GoalSearch, Unsupported> {
    let filter = Filter {
        leading_objects: [0; 3],
        leading_lists: [Vec::new(), Vec::new()],
        trailing_object: 0,
        trailing_list: Vec::new(),
    };
    let starts = [PlanStart {
        position: [0.0, 2.0, 0.0],
        direction: [0.0; 3],
        weight: 1.0,
        level: 0,
        slot_hash: 0,
    }];
    let request = SearchRequest {
        follower: 1,
        starts: &starts,
        goal,
        path_type: 0,
        options,
        blocked_by_people: false,
        filter: &filter,
        forbidden_portals: &[],
    };
    let mut search = TsRouteSearch {
        world,
        random: &mut NativeRandom::new(1),
    };
    search.find_goals(&request)
}

#[test]
fn accepted_radial_candidates_reach_the_filter() {
    let world = World {
        reject_beyond: f32::INFINITY,
    };
    let Ok(GoalSearch::Found {
        generated,
        accepted,
        rejected,
        alternate_start,
    }) = find(&goal(vec![radial(1.0, 1.0)]), &world)
    else {
        panic!("radial goals are supported");
    };
    // Two identical rings of round(2π) = 6 points at radius 1.
    assert_eq!(generated, 12);
    assert_eq!(accepted.len(), 12);
    assert!(rejected.is_empty() && !alternate_start);
    assert!(accepted
        .iter()
        .all(|goal| goal.position[1] == 2.0 && goal.tag == 0));
}

#[test]
fn only_rejected_candidates_become_the_alternate_list() {
    let world = World {
        reject_beyond: f32::NEG_INFINITY,
    };
    let Ok(GoalSearch::Found {
        alternate_start,
        accepted,
        ..
    }) = find(&goal(vec![radial(1.0, 1.0)]), &world)
    else {
        panic!("radial goals are supported");
    };
    assert!(alternate_start);
    assert_eq!(accepted.len(), 12);
}

#[test]
fn no_candidates_reject_with_no_destination() {
    let world = World {
        reject_beyond: f32::NEG_INFINITY,
    };
    let mut empty = radial(1.0, 1.0);
    empty.score_function_weights = vec![0.0; 7];
    if let DestinationShape::Radial {
        cone_angle_radians, ..
    } = &mut empty.shape
    {
        // A zero-width cone still yields one point per ring; an empty goal
        // list is the only way to get no candidate at all.
        *cone_angle_radians = 0.0;
    }
    assert_eq!(
        find(&goal(Vec::new()), &world),
        Ok(GoalSearch::Rejected { status: 10 })
    );
    assert!(matches!(
        find(&goal(vec![empty]), &world),
        Ok(GoalSearch::Found { generated: 2, .. })
    ));
}

#[test]
fn other_destination_shapes_are_unsupported() {
    let world = World {
        reject_beyond: f32::INFINITY,
    };
    let lot = Destination {
        tag: 1,
        weight: 1.0,
        score_function_weights: vec![0.0; 7],
        shape: DestinationShape::Lot { lot_id: 3 },
    };
    assert_eq!(
        find(&goal(vec![radial(1.0, 2.0), lot]), &world),
        Err(Unsupported)
    );
}

#[test]
fn point_starts_take_the_point_level() {
    let world = World {
        reject_beyond: f32::INFINITY,
    };
    let mut search = TsRouteSearch {
        world: &world,
        random: &mut NativeRandom::new(1),
    };
    assert_eq!(search.start_level(None, [0.0, 12.0, 0.0]), Ok(1));
    assert_eq!(search.start_level(Some(5), [0.0; 3]), Err(Unsupported));
}

#[test]
fn failure_details_follow_the_path_status() {
    let none = |_, _, _, _| 0.0;
    let statuses: Vec<u32> = (0..10)
        .map(|status| plan_failure(status, 1, &[], none).status)
        .collect();
    assert_eq!(statuses, [1, 1, 1, 2, 3, 4, 10, 16, 16, 2]);

    let blockers = [
        PathBlocker {
            kind: 0x14,
            object: 1,
            x: 1.0,
            z: 2.0,
            level: 0,
        },
        PathBlocker {
            kind: 3,
            object: 8,
            x: 1.0,
            z: 2.0,
            level: 0,
        },
        PathBlocker {
            kind: 9,
            object: 9,
            x: 4.0,
            z: 5.0,
            level: -1,
        },
        PathBlocker {
            kind: 0x14,
            object: 10,
            x: 0.0,
            z: 0.0,
            level: 0,
        },
    ];
    let height =
        |x: f32, _: f32, level: i32, flag: bool| x + level as f32 + f32::from(u8::from(flag));
    let failure = plan_failure(7, 1, &blockers, height);
    // The follower's own record and the unknown kind 3 are skipped.
    assert_eq!(failure.blocker, 9);
    assert_eq!(failure.blocker_type, 3);
    assert_eq!(failure.blocker_location, [4.0, 3.0, 5.0]);

    let unowned = [PathBlocker {
        kind: 0xC,
        object: 4,
        x: 1.0,
        z: 1.0,
        level: 0,
    }];
    let failure = plan_failure(8, 1, &unowned, height);
    assert_eq!((failure.blocker, failure.blocker_type), (0, 6));
}

#[test]
fn dynamic_adjustments_require_locations_when_the_goal_has_a_target() {
    let world = World {
        reject_beyond: f32::INFINITY,
    };
    let mut targeted = radial(1.0, 1.0);
    if let DestinationShape::Radial { target_id, .. } = &mut targeted.shape {
        *target_id = 5;
    }
    let adjust = [
        LINE_OF_SIGHT | options::primary::MAKE_DYNAMIC_OBJECT_ADJUSTMENTS,
        0,
    ];
    assert_eq!(
        find_with(&goal(vec![targeted]), &world, adjust),
        Err(Unsupported)
    );
    assert!(matches!(
        find_with(&goal(vec![radial(1.0, 1.0)]), &world, adjust),
        Ok(GoalSearch::Found { .. })
    ));
}

#[test]
fn adjustments_take_the_first_nonzero_radial_or_slot_owner() {
    let mut slots = radial(1.0, 1.0);
    slots.shape = DestinationShape::SlotArray {
        object_fields: [11, 23],
        slot_type: 0,
        flag: false,
        slots: vec![],
    };
    let mut radial_target = radial(1.0, 1.0);
    if let DestinationShape::Radial { target_id, .. } = &mut radial_target.shape {
        *target_id = 37;
    }
    let mut destinations = goal(vec![radial(1.0, 1.0), slots, radial_target]);
    assert_eq!(goal_adjustment::target(&destinations), Some(23));
    destinations.destinations.swap(1, 2);
    assert_eq!(goal_adjustment::target(&destinations), Some(37));
    destinations.destinations.truncate(1);
    assert_eq!(goal_adjustment::target(&destinations), None);
}
