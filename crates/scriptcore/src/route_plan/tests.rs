use super::*;
use oh_formats::save_native::route::{Destination, DestinationShape};

fn goal(destinations: usize) -> RouteGoal {
    RouteGoal {
        destination_version: 4,
        destinations: (0..destinations)
            .map(|index| Destination {
                tag: index as u32,
                weight: 1.0,
                score_function_weights: Vec::new(),
                shape: DestinationShape::Lot { lot_id: 9 },
            })
            .collect(),
        trailing_word: 0,
        trailing_objects: [0; 2],
        trailing_values: Vec::new(),
    }
}

fn filter(primary: u64, secondary: u64) -> Filter {
    Filter {
        leading_objects: [primary, secondary, 0],
        leading_lists: [Vec::new(), Vec::new()],
        trailing_object: 0,
        trailing_list: Vec::new(),
    }
}

/// Records what the frame asked and answers from fixed outcomes.
#[derive(Default)]
struct Fake {
    level: i32,
    goals: Option<GoalSearch>,
    plan: Option<PathPlan>,
    seen_level_follower: Vec<Option<u64>>,
    seen_starts: Vec<PlanStart>,
    seen_path_type: Option<u32>,
    seen_blocked: Option<bool>,
    seen_portals: Vec<u64>,
    planned_with: usize,
}

impl RouteSearch for Fake {
    fn start_level(&mut self, follower: Option<u64>, _: [f32; 3]) -> Result<i32, Unsupported> {
        self.seen_level_follower.push(follower);
        Ok(self.level)
    }

    fn find_goals(&mut self, request: &SearchRequest<'_>) -> Result<GoalSearch, Unsupported> {
        self.seen_starts = request.starts.to_vec();
        self.seen_path_type = Some(request.path_type);
        self.seen_blocked = Some(request.blocked_by_people);
        self.seen_portals = request.forbidden_portals.to_vec();
        self.goals.take().ok_or(Unsupported)
    }

    fn plan_path(
        &mut self,
        _: &SearchRequest<'_>,
        accepted: &[GoalCandidate],
    ) -> Result<PathPlan, Unsupported> {
        self.planned_with = accepted.len();
        self.plan.take().ok_or(Unsupported)
    }
}

struct Route {
    state: PlanState,
    second_object: u64,
    words: [u32; 3],
    goal: Option<RouteGoal>,
    filter: Filter,
    portals: Vec<u64>,
}

impl Route {
    fn new(goal: Option<RouteGoal>, filter: Filter) -> Self {
        Self {
            state: PlanState {
                subpaths: Arc::from([RoutingPath::from_points(&[[9.0; 3]])]),
                end: Some(RouteEnd {
                    position: [1.0; 3],
                    forward: None,
                }),
                ..PlanState::default()
            },
            second_object: 77,
            words: [5, 6, 7],
            goal,
            filter,
            portals: vec![31],
        }
    }

    fn frame(&mut self) -> ReplanRoute<'_> {
        ReplanRoute {
            state: &mut self.state,
            follower: 0xF0,
            second_object: &mut self.second_object,
            route_words: &mut self.words,
            goal: self.goal.as_ref(),
            filter: &self.filter,
            forbidden_portals: &self.portals,
        }
    }
}

fn field(result: &[u8; RESULT_SIZE], offset: usize) -> u32 {
    u32::from_le_bytes(result[offset..offset + 4].try_into().unwrap())
}

fn candidate(position: [f32; 3]) -> GoalCandidate {
    GoalCandidate {
        position,
        direction: [0.0; 3],
        weight: 1.0,
        level: 0,
        slot_hash: 0x51,
        tag: 4,
    }
}

fn found(accepted: Vec<GoalCandidate>, rejected: Vec<RejectedCandidate>) -> GoalSearch {
    GoalSearch::Found {
        generated: 12,
        accepted,
        rejected,
        alternate_start: false,
    }
}

fn plan(planned: bool, subpaths: Vec<Vec<[f32; 3]>>) -> PathPlan {
    PathPlan {
        planned,
        start_index: 0,
        candidate_index: 1,
        subpaths: subpaths
            .iter()
            .map(|points| RoutingPath::from_points(points))
            .collect(),
        length: 7.5,
        failure: None,
    }
}

#[test]
fn a_missing_goal_fails_after_resetting_the_route() {
    let mut route = Route::new(None, filter(0, 0));
    let mut search = Fake::default();
    let result = route
        .frame()
        .replan_from_position([1.0, 2.0, 3.0], Ok(None), &mut search)
        .unwrap();
    assert_eq!(result, result_with_status(status::FAILED));
    assert!(result[4..].iter().all(|&byte| byte == 0));
    assert!(route.state.subpaths.is_empty());
    assert_eq!(route.state.end, None);
    assert_eq!(route.state.replan_count, 1);
    assert_eq!(route.second_object, 0);
    assert_eq!(route.words, [5, 0, 0]);
    assert_eq!(route.state.dest_point(), None);
}

#[test]
fn an_empty_goal_answers_no_destination_without_searching() {
    let mut route = Route::new(Some(goal(0)), filter(0, 0));
    let mut search = Fake::default();
    let result = route
        .frame()
        .replan_from_position([1.0; 3], Ok(None), &mut search)
        .unwrap();
    assert_eq!(field(&result, 0), status::NO_DESTINATION);
    assert!(search.seen_starts.is_empty());
}

#[test]
fn plan_from_point_uses_the_prepared_start_and_filters_without_counting_a_replan() {
    let mut route = Route::new(
        Some(goal(1)),
        filter(BLOCKED_BY_PEOPLE, OPPOSITE_FOLLOWER_ORIENTATION | 0x20),
    );
    route.state.replan_count = 7;
    let pose = FollowerPose {
        position: [1., 8., 1.],
        forward: [0., 0., 1.],
    };
    let mut search = Fake {
        level: 1,
        goals: Some(found(Vec::new(), Vec::new())),
        ..Fake::default()
    };
    let result = route
        .frame()
        .plan_from_point(pose.position, Ok(Some(pose)), &mut search)
        .unwrap();
    assert_eq!(search.seen_level_follower, [None]);
    assert_eq!(
        search.seen_starts,
        [PlanStart::point(pose.position, [0., 0., -1.], 1)]
    );
    assert_eq!(search.seen_path_type, Some(0x4400));
    assert_eq!(search.seen_blocked, Some(true));
    assert_eq!(search.seen_portals, [31]);
    assert_eq!(result, result_with_status(status::NO_DESTINATION));
    assert_eq!(route.state.replan_count, 7);
    assert!(route.state.subpaths.is_empty());
    assert_eq!(route.state.dest_point(), None);
    assert_eq!(route.second_object, 0);
    assert_eq!(route.words, [5, 0, 0]);
}

#[test]
fn the_start_is_a_point_with_unit_weight_and_the_searched_level() {
    let mut route = Route::new(Some(goal(1)), filter(BLOCKED_BY_PEOPLE, 0));
    let mut search = Fake {
        level: 3,
        goals: Some(found(Vec::new(), Vec::new())),
        ..Fake::default()
    };
    route
        .frame()
        .replan_from_position([1.0, 2.0, 3.0], Ok(None), &mut search)
        .unwrap();
    assert_eq!(
        search.seen_starts,
        [PlanStart {
            position: [1.0, 2.0, 3.0],
            direction: [0.0; 3],
            weight: 1.0,
            level: 3,
            slot_hash: 0,
        }]
    );
    assert_eq!(search.seen_level_follower, [None]);
    assert_eq!(search.seen_blocked, Some(true));
    assert_eq!(search.seen_portals, [31]);
}

#[test]
fn follower_orientation_options_snap_only_a_start_at_the_follower() {
    let pose = FollowerPose {
        position: [4.0, 0.0, 4.0],
        forward: [0.0, 0.0, 1.0],
    };
    for (secondary, position, expected) in [
        (FOLLOWER_ORIENTATION, [4.0, 0.0, 4.0], [0.0, 0.0, 1.0]),
        (
            OPPOSITE_FOLLOWER_ORIENTATION,
            [4.0, 0.0, 4.0],
            [0.0, 0.0, -1.0],
        ),
        (
            FOLLOWER_ORIENTATION | OPPOSITE_FOLLOWER_ORIENTATION,
            [4.0 + SNAP_TOLERANCE, 0.0, 4.0],
            [0.0, 0.0, 1.0],
        ),
        (FOLLOWER_ORIENTATION, [4.0, 0.001, 4.0], [0.0; 3]),
        (0, [4.0, 0.0, 4.0], [0.0; 3]),
    ] {
        let mut route = Route::new(Some(goal(1)), filter(0, secondary));
        let mut search = Fake {
            goals: Some(found(Vec::new(), Vec::new())),
            ..Fake::default()
        };
        route
            .frame()
            .replan_from_position(position, Ok(Some(pose)), &mut search)
            .unwrap();
        assert_eq!(search.seen_starts[0].direction, expected, "{secondary:#x}");
    }
}

#[test]
fn an_unknown_follower_pose_matters_only_when_the_options_read_it() {
    let mut route = Route::new(Some(goal(1)), filter(0, 0));
    let mut search = Fake {
        goals: Some(found(Vec::new(), Vec::new())),
        ..Fake::default()
    };
    assert!(route
        .frame()
        .replan_from_position([1.0; 3], Err(Unsupported), &mut search)
        .is_ok());
    let mut route = Route::new(Some(goal(1)), filter(0, FOLLOWER_ORIENTATION));
    assert_eq!(
        route
            .frame()
            .replan_from_position([1.0; 3], Err(Unsupported), &mut Fake::default()),
        Err(Unsupported)
    );
}

#[test]
fn a_missing_orientation_source_keeps_the_explicit_start() {
    let mut route = Route::new(Some(goal(1)), filter(0, FOLLOWER_ORIENTATION));
    let mut search = Fake {
        goals: Some(found(Vec::new(), Vec::new())),
        ..Fake::default()
    };
    let result = route
        .frame()
        .replan_from_position([1.0; 3], Ok(None), &mut search)
        .unwrap();
    assert_eq!(result, result_with_status(status::NO_DESTINATION));
    assert_eq!(search.seen_starts[0].direction, [0.0; 3]);
    assert_eq!(route.state.dest_point(), None);
}

#[test]
fn options_select_the_path_type_and_otherwise_keep_it() {
    for (primary, secondary, expected) in [
        (0x2_0000_0000_0000, 0x20, 0x800),
        (0x4_0000_0000_0000, 0, 0x900),
        (0x8_0000_0000_0000, 0, 0xA00),
        (0x10_0000_0000_0000, 0, 0xB00),
        (0, 0x20, 0x4400),
        (0, 0, 0x123),
    ] {
        let mut route = Route::new(Some(goal(1)), filter(primary, secondary));
        route.state.path_type = 0x123;
        let mut search = Fake {
            goals: Some(found(Vec::new(), Vec::new())),
            ..Fake::default()
        };
        route
            .frame()
            .replan_from_position([1.0; 3], Ok(None), &mut search)
            .unwrap();
        assert_eq!(search.seen_path_type, Some(expected));
        assert_eq!(route.state.path_type, expected);
    }
}

#[test]
fn empty_or_origin_candidates_end_before_planning() {
    for (accepted, rejected, expected) in [
        (Vec::new(), Vec::new(), status::NO_DESTINATION),
        (
            Vec::new(),
            vec![RejectedCandidate {
                portal_locked: true,
            }],
            status::DESTINATION_PORTAL_LOCKED,
        ),
        (
            Vec::new(),
            vec![
                RejectedCandidate::default(),
                RejectedCandidate {
                    portal_locked: true,
                },
            ],
            status::NO_DESTINATION,
        ),
        (
            vec![candidate([3.0, 1.0, 3.0]), candidate([0.0, 5.0, 0.0])],
            Vec::new(),
            status::NO_DESTINATION,
        ),
    ] {
        let mut route = Route::new(Some(goal(1)), filter(0, 0));
        let mut search = Fake {
            goals: Some(found(accepted, rejected)),
            ..Fake::default()
        };
        let result = route
            .frame()
            .replan_from_position([1.0; 3], Ok(None), &mut search)
            .unwrap();
        assert_eq!(field(&result, 0), expected);
        assert!(result[4..].iter().all(|&byte| byte == 0));
        assert_eq!(search.planned_with, 0);
    }
}

#[test]
fn a_rejected_start_returns_its_status() {
    let mut route = Route::new(Some(goal(1)), filter(0, 0));
    let mut search = Fake {
        goals: Some(GoalSearch::Rejected { status: 8 }),
        ..Fake::default()
    };
    let result = route
        .frame()
        .replan_from_position([1.0; 3], Ok(None), &mut search)
        .unwrap();
    assert_eq!(result, result_with_status(8));
}

#[test]
fn a_planned_route_fills_the_result_and_publishes_its_destination() {
    let mut route = Route::new(Some(goal(1)), filter(0, 0));
    let mut chosen = candidate([6.0, 1.0, 8.0]);
    chosen.direction = [3.0, 2.0, 4.0];
    let mut search = Fake {
        goals: Some(found(
            vec![candidate([2.0, 1.0, 2.0]), chosen],
            vec![RejectedCandidate::default(); 3],
        )),
        plan: Some(plan(
            true,
            vec![vec![[1.0; 3], [2.0; 3]], vec![[2.0; 3], [6.0, 1.0, 8.0]]],
        )),
        ..Fake::default()
    };
    let result = route
        .frame()
        .replan_from_position([1.0; 3], Ok(None), &mut search)
        .unwrap();
    assert_eq!(search.planned_with, 2);
    assert_eq!(field(&result, 0), status::SUCCEEDED);
    assert_eq!(field(&result, 4), 0);
    assert_eq!(field(&result, 8), 4);
    assert_eq!(field(&result, 12), 0x51);
    assert_eq!(
        [16, 20, 24].map(|offset| f32::from_bits(field(&result, offset))),
        [6.0, 1.0, 8.0]
    );
    assert_eq!(f32::from_bits(field(&result, 28)), 7.5);
    assert_eq!(
        [56, 60, 64].map(|offset| field(&result, offset)),
        [12, 2, 3]
    );
    assert_eq!(route.words[1], 7.5f32.to_bits());
    assert_eq!(route.state.dest_point(), Some([6.0, 1.0, 8.0]));
    assert_eq!(
        route.state.end,
        Some(RouteEnd {
            position: [6.0, 1.0, 8.0],
            forward: Some([0.6, 0.0, 0.8]),
        })
    );
}

#[test]
fn the_follower_retains_segments_after_replanning_the_route() {
    use crate::route_search::planner::path::PathNode;
    let mut route = Route::new(Some(goal(1)), filter(0, 0));
    let mut outcome = plan(true, Vec::new());
    outcome.length = 5.;
    outcome.subpaths.push(RoutingPath {
        hash: 19,
        fields: [20, 21],
        length: 5.0,
        nodes: vec![PathNode {
            point: [1.0, 2.0, 3.0, 0.0],
            direction: [0.0, 0.0, 1.0, 0.0],
            length: 5.0,
            flags: 3,
            ..PathNode::default()
        }],
        ..RoutingPath::default()
    });
    let mut search = Fake {
        goals: Some(found(
            vec![candidate([2.0; 3]), candidate([1.0, 2.0, 8.0])],
            vec![],
        )),
        plan: Some(outcome),
        ..Fake::default()
    };
    let follower = FollowerPose {
        position: [1., 2., 5.],
        forward: [0., 0., 1.],
    };
    let result = route
        .frame()
        .replan_from_position([1.0, 2.0, 3.0], Ok(Some(follower)), &mut search)
        .unwrap();
    assert_eq!(field(&result, 0), status::SUCCEEDED);
    // The complete plan spans five meters. A follower two meters past
    // the explicit start only has three left, before the first event.
    assert_eq!(route.words[1], 5f32.to_bits());
    assert_eq!(route.words[2], 3f32.to_bits());
    let running = Arc::clone(&route.state.subpaths);
    route.goal = None;
    route
        .frame()
        .replan_from_position([1.0; 3], Ok(None), &mut search)
        .unwrap();
    assert!(route.state.subpaths.is_empty());
    assert_eq!(running[0].hash, 19);
    assert_eq!(running[0].fields, [20, 21]);
    assert_eq!(running[0].nodes[0].flags, 3);
    assert_eq!(running[0].start_point(), Some([1.0, 2.0, 3.0]));
    assert_eq!(running[0].end_point(), Some([1.0, 2.0, 8.0]));
}

#[test]
fn a_failed_plan_keeps_its_subpaths_and_their_failure() {
    let failure = PlanFailure {
        status: 16,
        blocker: 0x1122_3344_5566_7788,
        blocker_type: 3,
        blocker_location: [1.5, 2.5, 3.5],
    };
    for (subpaths, alternate_start, expected_status) in [
        (vec![vec![[1.0; 3], [2.0; 3]]], false, 16),
        (Vec::new(), false, status::FAILED),
        (vec![vec![[1.0; 3]]], true, 16),
    ] {
        let mut route = Route::new(Some(goal(1)), filter(0, 0));
        // A plan from an alternate start reports its failure even when the
        // planner succeeded.
        let mut outcome = plan(alternate_start, subpaths.clone());
        outcome.failure = Some(failure);
        let mut search = Fake {
            goals: Some(GoalSearch::Found {
                generated: 1,
                accepted: vec![candidate([2.0; 3]), candidate([3.0; 3])],
                rejected: Vec::new(),
                alternate_start,
            }),
            plan: Some(outcome),
            ..Fake::default()
        };
        let result = route
            .frame()
            .replan_from_position([1.0; 3], Ok(None), &mut search)
            .unwrap();
        assert_eq!(field(&result, 0), expected_status);
        assert_eq!([56, 60, 64].map(|offset| field(&result, offset)), [1, 2, 0]);
        if subpaths.is_empty() {
            assert_eq!(field(&result, 32), 0);
            assert_eq!(route.state.dest_point(), None);
        } else {
            assert_eq!(field(&result, 32), 0x5566_7788);
            assert_eq!(field(&result, 36), 0x1122_3344);
            assert_eq!(field(&result, 40), 3);
            assert_eq!(f32::from_bits(field(&result, 44)), 1.5);
            assert_eq!(route.state.dest_point(), subpaths[0].last().copied());
        }
        assert_eq!(route.state.end, None);
    }
}

#[test]
fn a_planner_without_a_path_cannot_publish_success() {
    for paths in [vec![], vec![vec![]]] {
        let mut route = Route::new(Some(goal(1)), filter(0, 0));
        let mut search = Fake {
            goals: Some(found(
                vec![candidate([1.0; 3]), candidate([2.0; 3])],
                vec![],
            )),
            plan: Some(plan(true, paths)),
            ..Fake::default()
        };
        assert_eq!(
            route
                .frame()
                .replan_from_position([3.0; 3], Ok(None), &mut search),
            Err(Unsupported)
        );
        assert_eq!(route.state.dest_point(), None);
    }
}

#[test]
fn planning_from_the_follower_keeps_the_replan_count_and_replaces_a_loop() {
    let mut route = Route::new(Some(goal(1)), filter(0, FOLLOWER_ORIENTATION));
    route.state.replan_count = 7;
    route.state.loop_start = Some(0);
    let old_state = route.state.clone();
    let mut search = Fake {
        level: 3,
        goals: Some(found(
            vec![candidate([2.0; 3]), candidate([4.0; 3])],
            vec![],
        )),
        plan: Some(plan(true, vec![vec![[3.0; 3], [4.0; 3]]])),
        ..Fake::default()
    };
    let result = route.frame().plan(Ok(None), &mut search).unwrap();
    assert_eq!(result, result_with_status(status::START_OBJECT_NOT_FOUND));
    assert_eq!(route.state, old_state);

    let pose = FollowerPose {
        position: [3.0; 3],
        forward: [0.0, 0.0, 1.0],
    };
    let result = route.frame().plan(Ok(Some(pose)), &mut search).unwrap();
    assert_eq!(field(&result, 0), status::SUCCEEDED);
    assert_eq!(search.seen_level_follower, [Some(0xF0)]);
    assert_eq!(
        search.seen_starts,
        [PlanStart::point(pose.position, pose.forward, 3)]
    );
    assert_eq!(route.state.replan_count, 7);
    assert_eq!(route.state.loop_start, None);
    assert_eq!(route.state.dest_point(), Some([4.0; 3]));
    // The follower projects onto the first node. The full length remains.
    let length = field(&result, 28);
    assert_eq!(length, 7.5_f32.to_bits());
    assert_eq!(route.words, [5, length, length]);
}

#[test]
fn replan_starts_at_the_follower_or_answers_five_without_it() {
    let mut route = Route::new(Some(goal(1)), filter(0, OPPOSITE_FOLLOWER_ORIENTATION));
    let result = route
        .frame()
        .replan(Ok(None), &mut Fake::default())
        .unwrap();
    assert_eq!(result, result_with_status(status::START_OBJECT_NOT_FOUND));
    // The start check comes before the core, so the old path survives.
    assert_eq!(route.state.subpaths.len(), 1);
    assert_eq!(route.state.dest_point(), Some([9.0; 3]));
    assert_eq!(route.state.replan_count, 1);

    let pose = FollowerPose {
        position: [5.0, 1.0, 5.0],
        forward: [1.0, 0.0, 0.0],
    };
    let mut search = Fake {
        level: 2,
        goals: Some(found(Vec::new(), Vec::new())),
        ..Fake::default()
    };
    route.frame().replan(Ok(Some(pose)), &mut search).unwrap();
    assert_eq!(search.seen_level_follower, [Some(0xF0)]);
    assert_eq!(
        search.seen_starts,
        [PlanStart {
            position: [5.0, 1.0, 5.0],
            direction: [-1.0, 0.0, 0.0],
            weight: 1.0,
            level: 2,
            slot_hash: 0,
        }]
    );
}

#[test]
fn the_dest_point_follows_the_leading_valid_subpaths() {
    let mut state = PlanState::default();
    assert_eq!(state.dest_point(), None);
    state.subpaths = Arc::from([
        RoutingPath::from_points(&[[1.0; 3]]),
        RoutingPath::from_points(&[[2.0; 3], [3.0; 3]]),
        RoutingPath::default(),
        RoutingPath::from_points(&[[8.0; 3]]),
    ]);
    assert_eq!(state.dest_point(), Some([3.0; 3]));
    Arc::make_mut(&mut state.subpaths)[0].nodes.clear();
    assert_eq!(state.dest_point(), None);
    state.following = Some(3);
    // Only a cyclic route consults the explicitly selected path.
    assert_eq!(state.dest_point(), None);
    state.loop_start = Some(0);
    assert_eq!(state.dest_point(), Some([8.0; 3]));
    state.following = Some(4);
    assert_eq!(state.dest_point(), None);
}

#[test]
fn stopping_a_route_nobody_follows_fails_and_clears_the_active_flag() {
    for mode in [0, 1, 2] {
        let mut state = PlanState {
            active: true,
            ..PlanState::default()
        };
        assert!(!state.stop_following(None, mode));
        assert!(!state.active);
    }
}

#[test]
fn a_stop_request_keeps_the_strongest_mode_until_the_follower_stops() {
    let mut state = PlanState {
        active: true,
        following: Some(0),
        subpaths: Arc::from([RoutingPath::from_points(&[[1.0; 3], [3.0; 3]])]),
        ..PlanState::default()
    };
    let mut pending = StopRequest::default();
    for (mode, expected) in [(3, 2), (0, 0), (1, 0), (-1, -1)] {
        assert!(state.stop_following(Some(&mut pending), mode));
        assert!(state.active);
        assert_eq!(pending.mode, Some(expected));
        assert_eq!(state.dest_point(), Some([3.0; 3]));
    }
}
