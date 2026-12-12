use std::cell::{Cell, RefCell};

use oh_formats::save_native::route::{Filter, RouteGoal};

use super::job::{
    plan_flags, run, status, JobRandom, JobReadiness, JobWorld, PlanAnswer, PlanCall, PlanOutput,
    PlanParams, PlanPoint, SubPathRecord,
};
use super::path::{PathNode, PathObstacle, RoutingPath};
use super::{plan_route, JobResult, PlannerWorld, RoutingJob};
use crate::route_plan::{
    GoalCandidate, PathPlan, PlanStart, RouteSearch, SearchRequest, Unsupported,
};
use crate::route_search::candidate::CandidateWorld;
use crate::route_search::filter::FilterWorld;
use crate::route_search::options::RouteOptions;
use crate::route_search::point::RoutePoint;
use crate::route_search::radial::{LotProbe, RadialWorld};
use crate::route_search::scoring::NativeRandom;
use crate::route_search::{SearchWorld, TsRouteSearch};

/// One recorded path search call.
#[derive(Clone, Debug, PartialEq)]
struct Call {
    flags: u32,
    mode: u32,
    goal: PlanPoint,
    weight: f32,
    goal_index: usize,
    start_index: usize,
    obstacles: bool,
    params: PlanParams,
}

/// A world whose plan is a list of node points: lots lie at `x > 100`, pools
/// at `x > 150`; the routing grid covers `x < 1000` with surface height 0.
struct Grid {
    readiness: JobReadiness,
    special_lots: bool,
    deterministic: bool,
    timestamp: u32,
    status: u32,
    plan: Vec<[f32; 3]>,
    split: Vec<usize>,
    fill_fails_at: Option<usize>,
    obstacles: Vec<PathObstacle>,
    calls: RefCell<Vec<Call>>,
    closed: Cell<u32>,
}

impl Grid {
    fn new() -> Self {
        Self {
            readiness: JobReadiness::Ready,
            special_lots: false,
            deterministic: true,
            timestamp: 0,
            status: 0,
            plan: vec![[0.0, 0.0, 0.0], [3.0, 0.0, 0.0], [3.0, 0.0, 4.0]],
            split: vec![2, 3],
            fill_fails_at: None,
            obstacles: Vec::new(),
            calls: RefCell::new(Vec::new()),
            closed: Cell::new(0),
        }
    }
}

impl JobWorld for Grid {
    type Plan = Vec<[f32; 3]>;

    fn readiness(&self) -> Result<JobReadiness, Unsupported> {
        Ok(self.readiness)
    }
    fn lot_at(&self, x: f32, _: f32) -> Result<Option<u64>, Unsupported> {
        Ok((x > 100.0).then_some(9))
    }
    fn lot_point_in_pool(&self, lot: u64, position: [f32; 4]) -> Result<bool, Unsupported> {
        assert_eq!(lot, 9);
        Ok(position[0] > 150.0)
    }
    fn lot_is_special(&self, _: u64) -> Result<bool, Unsupported> {
        Ok(self.special_lots)
    }
    fn has_routing_grid(&self) -> Result<bool, Unsupported> {
        Ok(true)
    }
    fn routing_grid_contains(&self, x: f32, _: f32) -> Result<bool, Unsupported> {
        Ok(x < 1000.0)
    }
    fn surface_height(&self, _: f32, _: f32) -> Result<f64, Unsupported> {
        Ok(0.0)
    }
    fn deterministic(&self) -> bool {
        self.deterministic
    }
    fn timestamp(&self) -> u32 {
        self.timestamp
    }
    fn plan_path(
        &self,
        call: &PlanCall<'_>,
        start_index: &mut usize,
        goal_index: &mut usize,
        output: PlanOutput,
    ) -> Result<PlanAnswer<Self::Plan>, Unsupported> {
        let obstacles = matches!(output, PlanOutput::Obstacles);
        self.calls.borrow_mut().push(Call {
            flags: call.flags,
            mode: call.mode,
            goal: call.goal,
            weight: call.weight,
            goal_index: *goal_index,
            start_index: *start_index,
            obstacles,
            params: *call.params,
        });
        *start_index = call.starts.len() - 1;
        Ok(PlanAnswer {
            status: self.status,
            plan: (!obstacles).then(|| self.plan.clone()),
            obstacles: obstacles.then(|| self.obstacles.clone()),
        })
    }
    fn split_subpaths(
        &self,
        _: &RoutingJob<'_>,
        _: &PlanParams,
        _: &mut Self::Plan,
    ) -> Result<Vec<SubPathRecord>, Unsupported> {
        Ok(self
            .split
            .iter()
            .map(|&end| SubPathRecord {
                end,
                hash: 1,
                ..SubPathRecord::default()
            })
            .collect())
    }
    fn first_node(&self, _: &Self::Plan) -> usize {
        0
    }
    fn node_end(&self, plan: &Self::Plan) -> usize {
        plan.len()
    }
    fn fill_subpath(
        &self,
        _: &RoutingJob<'_>,
        plan: &Self::Plan,
        previous: usize,
        record: &SubPathRecord,
        _: usize,
        path: &mut RoutingPath,
    ) -> Result<bool, Unsupported> {
        if self.fill_fails_at == Some(record.end) {
            return Ok(false);
        }
        assert_eq!(
            previous,
            self.split
                .iter()
                .copied()
                .take_while(|&end| end < record.end)
                .last()
                .unwrap_or(0)
        );
        let end = plan[record.end - 1];
        path.nodes.push(PathNode {
            point: [end[0], end[1], end[2], 0.0],
            direction: [0.0, 0.0, 1.0, 0.0],
            length: f32::from(u8::try_from(record.end).unwrap()),
            ..PathNode::default()
        });
        path.length = path.nodes[0].length;
        Ok(true)
    }
    fn close_route(&self, _: &mut RoutingPath) -> Result<(), Unsupported> {
        self.closed.set(self.closed.get() + 1);
        Ok(())
    }
}

impl PlannerWorld for Grid {
    fn planning_suspended(&self) -> bool {
        false
    }
    fn refresh_lots(&self) -> Result<(), Unsupported> {
        Ok(())
    }
    fn run_job(&self, job: &RoutingJob<'_>) -> Result<JobResult, Unsupported> {
        run(self, job)
    }
    fn blocker_height(&self, x: f32, _: f32, _: i32, _: bool) -> Result<f32, Unsupported> {
        Ok(x + 0.5)
    }
}

fn point(x: f32, z: f32, weight: f32) -> RoutePoint {
    RoutePoint {
        position: [x, 0.0, z, 0.0],
        weight,
        ..RoutePoint::default()
    }
}

fn job<'a>(starts: &'a [RoutePoint], goals: &'a [RoutePoint], options: [u64; 2]) -> RoutingJob<'a> {
    RoutingJob {
        starts,
        goals,
        path_type: 0,
        options,
        follower: 0x55,
    }
}

fn statuses(result: &JobResult) -> Vec<u32> {
    result.subpaths.iter().map(|path| path.status).collect()
}

#[test]
fn the_generator_matches_the_native_sequence() {
    let mut random = JobRandom(0x539);
    assert_eq!(random.below(1000), 5);
    assert_eq!(random.0, 0x84AF_C77E);
    assert_eq!(random.below(1000), 415);
}

#[test]
fn early_exits_leave_the_first_subpath_status() {
    let starts = [point(0.0, 0.0, 1.0)];
    let goals = [point(1.0, 0.0, 1.0)];
    let mut world = Grid::new();
    world.readiness = JobReadiness::NoWorld;
    let result = run(&world, &job(&starts, &goals, [0; 2])).unwrap();
    assert_eq!(statuses(&result), [status::FAILED]);
    world.readiness = JobReadiness::NoPlanner;
    let result = run(&world, &job(&starts, &goals, [0; 2])).unwrap();
    assert_eq!(statuses(&result), [status::PLANNING]);

    let world = Grid::new();
    let result = run(&world, &job(&[], &goals, [0; 2])).unwrap();
    assert_eq!(statuses(&result), [status::NO_STARTS]);
    let result = run(&world, &job(&[], &[], [0; 2])).unwrap();
    assert_eq!(statuses(&result), [status::NO_GOALS]);
    assert!(world.calls.borrow().is_empty());
}

#[test]
fn the_heaviest_then_nearest_goal_is_chosen() {
    let starts = [point(0.0, 0.0, 1.0)];
    let goals = [
        point(1.0, 0.0, 1.0),
        point(9.0, 0.0, 3.0),
        RoutePoint {
            level: 2,
            ..point(0.0, 4.0, 3.0)
        },
        point(0.0, 5.0, 3.0),
    ];
    let world = Grid::new();
    let result = run(&world, &job(&starts, &goals, [0x20_0000, 0])).unwrap();
    let calls = world.calls.borrow();
    assert_eq!(calls.len(), 1);
    assert_eq!(
        calls[0].goal,
        PlanPoint {
            x: 0.0,
            z: 4.0,
            level: 2
        }
    );
    assert_eq!(calls[0].weight, 3.0);
    assert_eq!(calls[0].goal_index, 2);
    assert_eq!(result.goal_index, 2);
    // The plan wrote the start index.
    assert_eq!(result.start_index, 0);
}

#[test]
fn tied_goals_are_drawn_from_the_job_generator() {
    let starts = [point(0.0, 0.0, 1.0)];
    // Equal weights and squared distances within 0.05.
    let goals = [
        point(5.0, 0.0, 2.0),
        point(0.0, 5.0, 2.0),
        point(-3.0, 4.0, 2.0),
    ];
    let mut world = Grid::new();
    world.deterministic = false;
    world.timestamp = 0x84AF_C77E;
    run(&world, &job(&starts, &goals, [0x20_0000, 0])).unwrap();
    assert_eq!(world.calls.borrow()[0].goal_index, 1);
    assert_eq!(world.calls.borrow()[0].goal.z, 5.0);

    // Deterministic mode reseeds with 0x539, whose first draw of 3 is 0.
    let world = Grid::new();
    run(&world, &job(&starts, &goals, [0x20_0000, 0])).unwrap();
    assert_eq!(world.calls.borrow()[0].goal_index, 0);

    // A distance difference above 0.05 breaks the tie.
    let goals = [point(5.0, 0.0, 2.0), point(0.0, 5.1, 2.0)];
    let mut world = Grid::new();
    world.deterministic = false;
    world.timestamp = 0x84AF_C77E;
    run(&world, &job(&starts, &goals, [0x20_0000, 0])).unwrap();
    assert_eq!(world.calls.borrow()[0].goal_index, 0);
}

#[test]
fn options_become_plan_flags_mode_and_parameters() {
    let mut params = PlanParams {
        pedestrian: true,
        ..PlanParams::default()
    };
    let options = RouteOptions {
        primary: 0x2 | 0x10 | 0x20 | 0x1000 | 0x8000_0000 | 0x80_0000_0000 | 0x2000_0000_0000_0000,
        secondary: 0x8 | 0x2,
    };
    let (flags, mode) = plan_flags(options, 0x4200, false, true, false, &mut params);
    assert_eq!(
        flags,
        4 | 0x400 | 0x800 | 0x800_0000 | 0x1000_0000 | 0x4000_0000 | 0x8000 | 0x400_0000
    );
    assert_eq!(mode, 2);
    assert!(!params.pedestrian);
    assert!(params.option_1000);

    let mut params = PlanParams::default();
    let options = RouteOptions {
        primary: 0x8000_0000 | 0x8000_0000_0000,
        secondary: 0,
    };
    // Ghosts in a pool keep 0x400 clear; 0x8000 << 32 selects mode 4.
    assert_eq!(
        plan_flags(options, 0, true, false, true, &mut params),
        (0x2000_0000, 4)
    );
}

#[test]
fn starts_in_pools_and_surfaces_shape_the_flags() {
    let starts = [point(160.0, 0.0, 1.0), point(0.0, 0.0, 1.0)];
    let goals = [RoutePoint {
        position: [120.0, 0.5, 0.0, 0.0],
        weight: 1.0,
        ..RoutePoint::default()
    }];
    let world = Grid::new();
    let options = [0x20_0000 | 0x8000_0000 | 0x1000_0000_0000_0000, 0x80];
    run(&world, &job(&starts, &goals, options)).unwrap();
    let call = world.calls.borrow()[0].clone();
    // The first start lies in a pool: no 0x400. Both surface flags are set.
    assert_eq!(call.flags, 0x100_0000 | 0x1000_0000 | 0x2000_0000);
    assert_eq!(call.params.water, [1.1, 4.375, 1.198]);
    assert_eq!(call.params.follower, 0x55);

    // On level 0 of a special lot the goal surface flag stays clear; the
    // last start (off the lots) still sets the start flag.
    let mut world = Grid::new();
    world.special_lots = true;
    run(&world, &job(&starts, &goals, [0x20_0000, 0])).unwrap();
    assert_eq!(world.calls.borrow()[0].flags, 0x1000_0000);

    // A goal more than 1 above the surface clears its flag.
    let high = [RoutePoint {
        position: [0.0, 1.5, 0.0, 0.0],
        weight: 1.0,
        ..RoutePoint::default()
    }];
    let world = Grid::new();
    run(&world, &job(&starts[1..], &high, [0x20_0000, 0])).unwrap();
    assert_eq!(world.calls.borrow()[0].flags, 0x1000_0000);
}

#[test]
fn split_plans_become_subpaths_and_the_last_is_closed() {
    let starts = [point(0.0, 0.0, 1.0)];
    let goals = [point(3.0, 4.0, 1.0)];
    let world = Grid::new();
    let result = run(&world, &job(&starts, &goals, [0x20_0000, 0])).unwrap();
    // The first subpath keeps the status it was created with.
    assert_eq!(statuses(&result), [status::PLANNING, status::PLANNED]);
    assert_eq!(result.subpaths[0].nodes[0].point, [3.0, 0.0, 0.0, 0.0]);
    assert_eq!(result.subpaths[1].nodes[0].point, [3.0, 0.0, 4.0, 0.0]);
    assert_eq!(world.closed.get(), 1);

    // Out-of-order runs fail with status 2, which the subpath reads as 5.
    let mut world = Grid::new();
    world.split = vec![3, 2];
    let result = run(&world, &job(&starts, &goals, [0x20_0000, 0])).unwrap();
    assert_eq!(statuses(&result), [status::PLANNING, 5]);
    assert_eq!(world.closed.get(), 0);

    let mut world = Grid::new();
    world.fill_fails_at = Some(2);
    let result = run(&world, &job(&starts, &goals, [0x20_0000, 0])).unwrap();
    assert_eq!(statuses(&result), [5]);
}

#[test]
fn without_subpath_option_the_plan_is_one_subpath() {
    let starts = [point(0.0, 0.0, 1.0)];
    let goals = [point(3.0, 4.0, 1.0)];
    let mut world = Grid::new();
    world.split = vec![3];
    let result = run(&world, &job(&starts, &goals, [0, 0])).unwrap();
    assert_eq!(statuses(&result), [status::PLANNED]);
    // The single record ends at the plan end.
    assert_eq!(result.subpaths[0].nodes[0].point, [3.0, 0.0, 4.0, 0.0]);

    // Several records without the option fail with 5 (status 8), and with
    // option 0x100 the obstacle pass fills the current subpath.
    let mut world = Grid::new();
    world.obstacles = vec![PathObstacle {
        kind: 0x14,
        object: 0x77,
        x: 1.0,
        z: 2.0,
        ..PathObstacle::default()
    }];
    let result = run(&world, &job(&starts, &goals, [0x100, 0])).unwrap();
    assert_eq!(statuses(&result), [8]);
    assert_eq!(result.subpaths[0].obstacles, world.obstacles);
    let calls = world.calls.borrow();
    assert_eq!(calls.len(), 2);
    assert!(calls[1].obstacles);
    assert_eq!(
        (calls[1].flags, calls[1].start_index, calls[1].goal_index),
        (0x1F, 0, 0)
    );
}

#[test]
fn planner_statuses_map_to_subpath_statuses() {
    let starts = [point(0.0, 0.0, 1.0)];
    let goals = [point(3.0, 4.0, 1.0)];
    for (planner, path, second) in [
        (1, 3, false),
        (2, 5, false),
        (3, 6, false),
        (4, 7, true),
        (5, 8, true),
        (6, 3, false),
        (7, 3, false),
        (8, 8, true),
        (9, 3, false),
    ] {
        let mut world = Grid::new();
        world.status = planner;
        let result = run(&world, &job(&starts, &goals, [0x100, 0])).unwrap();
        assert_eq!(statuses(&result), [path], "planner status {planner}");
        assert_eq!(world.calls.borrow().len(), 1 + usize::from(second));
    }
}

/// The search world of the end-to-end test: the planner through
/// [`plan_route`]; goal generation and the filter are not exercised.
impl RadialWorld for Grid {
    fn object_transform(&self, _: u64) -> Option<([f32; 4], [f32; 4])> {
        None
    }
    fn object_exists(&self, _: u64) -> bool {
        false
    }
    fn object_level(&self, _: u64) -> i32 {
        0
    }
    fn point_level(&self, _: [f32; 4]) -> i32 {
        0
    }
    fn lot_at(&self, _: f32, _: f32) -> Option<u64> {
        None
    }
    fn lot_probe(&self, _: u64, _: [f32; 4]) -> LotProbe {
        LotProbe::default()
    }
    fn routing_height(&self, _: f32, _: f32, _: i32, _: bool, _: bool) -> f32 {
        0.0
    }
    fn water_height(&self) -> f32 {
        -100.0
    }
}

impl CandidateWorld for Grid {}

impl FilterWorld for Grid {}

impl SearchWorld for Grid {
    fn follower_level(&self, _: u64) -> Result<i32, Unsupported> {
        Ok(0)
    }
    fn plan(
        &self,
        request: &SearchRequest<'_>,
        accepted: &[GoalCandidate],
    ) -> Result<PathPlan, Unsupported> {
        plan_route(self, request, accepted)
    }
}

#[test]
fn the_search_plans_through_the_job() {
    let goal = RouteGoal {
        destination_version: 4,
        destinations: Vec::new(),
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
        position: [0.0, 0.0, 0.0],
        direction: [0.0; 3],
        weight: 1.0,
        level: 0,
        slot_hash: 0,
    }];
    let request = SearchRequest {
        follower: 0x55,
        starts: &starts,
        goal: &goal,
        path_type: 0,
        options: [0x20_0000, 0],
        blocked_by_people: false,
        filter: &filter,
        forbidden_portals: &[],
    };
    let accepted = [GoalCandidate {
        position: [3.0, 0.0, 4.0],
        direction: [0.0; 3],
        weight: 1.0,
        level: 0,
        slot_hash: 0,
        tag: 0,
    }];
    let world = Grid::new();
    let mut search = TsRouteSearch {
        world: &world,
        random: &mut NativeRandom::new(1),
    };
    let plan = search.plan_path(&request, &accepted).expect("planned");
    // The first subpath keeps status 1, so the frame reports success.
    assert!(plan.planned);
    assert_eq!(
        plan.subpaths
            .iter()
            .map(RoutingPath::points)
            .collect::<Vec<_>>(),
        [
            vec![[3.0, 0.0, 0.0], [3.0, 0.0, 2.0]],
            vec![[3.0, 0.0, 4.0], [3.0, 0.0, 7.0]]
        ]
    );
    assert_eq!(plan.length, 5.0);
    assert_eq!(plan.failure.map(|failure| failure.status), Some(1));

    // A failed plan exposes its obstacle through the failure details.
    let mut world = Grid::new();
    world.status = 5;
    world.obstacles = vec![PathObstacle {
        kind: 0x14,
        object: 0x77,
        x: 1.0,
        z: 2.0,
        ..PathObstacle::default()
    }];
    let request = SearchRequest {
        options: [0x100, 0],
        ..request
    };
    let plan = plan_route(&world, &request, &accepted).expect("planned");
    assert!(!plan.planned);
    let failure = plan.failure.expect("failure");
    assert_eq!(
        (failure.status, failure.blocker, failure.blocker_type),
        (16, 0x77, 1)
    );
    assert_eq!(failure.blocker_location, [1.0, 1.5, 2.0]);
}
