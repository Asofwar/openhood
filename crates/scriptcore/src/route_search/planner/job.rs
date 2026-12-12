//! The routing job `0x81B2A0`: plan parameters, start and goal records, the
//! choice of the goal, the plan flags, the plan `0x661B50` and the subpaths.
//!
//! The plan itself (`0x661B50` -> `0x65E0D0`), the split into subpath records
//! (`0x81A340`), the filling of one subpath (`0x819680`, `0x819E10`, vslots
//! `0x148`/`0x144`) and the closing vslots of the last subpath stay behind
//! [`JobWorld`]. Everything the job decides on its own is here.

use crate::route_plan::Unsupported;

use super::super::options::RouteOptions;
use super::path::{PathObstacle, RoutingPath};
use super::{JobResult, RoutingJob};

/// `0x1021240`: `f32::MAX`, the initial best goal distance.
const NO_DISTANCE: f32 = f32::MAX;
/// `0x106C770`: two goals farther apart in squared distance are not tied.
const TIE_DISTANCE: f32 = 0.05;
/// `0x102119C`: height of a start record.
const START_HEIGHT: f32 = -999.0;
/// Seed of the job generator `+0xD0` in deterministic mode (`0x588780`).
const DETERMINISTIC_SEED: u32 = 0x539;

/// Subpath status `+0x94` values the job writes.
pub(crate) mod status {
    /// Set when the subpath is created.
    pub(crate) const PLANNING: u32 = 1;
    pub(crate) const PLANNED: u32 = 2;
    pub(crate) const FAILED: u32 = 3;
    pub(crate) const NO_STARTS: u32 = 5;
    pub(crate) const NO_GOALS: u32 = 6;
}

/// The plan parameters on the job stack (`+0xB8`), argument 1 of `0x661B50`;
/// the portal searches read the path type `+0x00` of the same record.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct PlanParams {
    /// `+0x00`: job `+0xC0` after the option translation.
    pub(crate) path_type: u32,
    /// `+0x08`/`+0x0C`: the follower GUID.
    pub(crate) follower: u64,
    /// `+0x10..+0x18`: three water planning numbers (purpose unknown).
    pub(crate) water: [f32; 3],
    /// `+0x24`: set, cleared by `DisablePlanningAsPedestrian` (`0x20`).
    pub(crate) pedestrian: bool,
    /// `+0x25`: primary option `0x1000`.
    pub(crate) option_1000: bool,
    // `+0x20` holds the first subpath and `+0x28` the job filter; the world
    // owns both here.
}

/// A start record of «Routing/RoutingJob/startPts» (`0x6563E0`, 0x20 bytes).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct StartRecord {
    pub(crate) x: f32,
    pub(crate) z: f32,
    pub(crate) level: i32,
    /// `+0x0C`/`+0x10`: X and Z of the facing.
    pub(crate) facing: [f32; 2],
    /// `+0x14`: always `-999`.
    pub(crate) height: f32,
    /// `+0x18`: always 0.
    pub(crate) reserved: f32,
    /// `+0x1C`: index into the job starts.
    pub(crate) index: u32,
}

/// A goal record of «Routing/RoutingJob/goalPts» (`0x62A8B0`, 0x1C bytes).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct GoalRecord {
    pub(crate) x: f32,
    pub(crate) z: f32,
    pub(crate) level: i32,
    pub(crate) facing: [f32; 2],
    /// `+0x14`: index into the job goals.
    pub(crate) index: u32,
    /// `+0x18`: the goal weight `+0x20`.
    pub(crate) weight: f32,
}

/// Two coordinates and a level (`0x61BA00` copies them).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct PlanPoint {
    pub(crate) x: f32,
    pub(crate) z: f32,
    pub(crate) level: i32,
}

/// The arguments of `0x661B50` besides the output pointers.
#[derive(Clone, Copy, Debug)]
pub(crate) struct PlanCall<'a> {
    pub(crate) params: &'a PlanParams,
    pub(crate) starts: &'a [StartRecord],
    /// Argument 3: the chosen goal point.
    pub(crate) goal: PlanPoint,
    /// Argument 4: weight of the best goal.
    pub(crate) weight: f32,
    pub(crate) goals: &'a [GoalRecord],
    /// Argument 9.
    pub(crate) flags: u32,
    /// Argument 11 (argument 10 is always 0).
    pub(crate) mode: u32,
}

/// What `0x661B50` writes besides its status.
#[derive(Clone, Copy, Debug)]
pub(crate) enum PlanOutput {
    /// Argument 6 set, argument 12 null: the first pass.
    Plan,
    /// Argument 6 null, argument 12 set: the obstacle pass.
    Obstacles,
}

/// Answer of `0x661B50`.
#[derive(Debug)]
pub(crate) struct PlanAnswer<P> {
    /// 0 is success.
    pub(crate) status: u32,
    /// The plan object (argument 6) of the first pass.
    pub(crate) plan: Option<P>,
    /// The obstacle object (argument 12) of the obstacle pass, `0x64E550`
    /// records read with `0x64E570`.
    pub(crate) obstacles: Option<Vec<PathObstacle>>,
}

/// A subpath record of «Routing/SubPaths» (0x40 bytes, `0x81A340`,
/// `0x819B20`, `0x81A180`).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct SubPathRecord {
    /// `+0x00`: end (exclusive) of the run of plan nodes.
    pub(crate) end: usize,
    // `+0x08` is not copied by `0x81A180`.
    /// `+0x10`: hash copied to the subpath `+0xB0`.
    pub(crate) hash: u32,
    /// `+0x18`, `+0x1C`: copied to the subpath `+0xB8`, `+0xBC`.
    pub(crate) fields: [u32; 2],
    /// `+0x20`: copied to the subpath `+0xC0`.
    pub(crate) vector: [f32; 4],
    /// `+0x30`: when clear the value of `0x819680` is replaced by 0.
    pub(crate) keep_value: bool,
}

/// Why the job stopped before planning.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum JobReadiness {
    /// `0x8292D0` returned null.
    NoWorld,
    /// No planner `+0x14`, no planner data `0x829C00` or `0x5169B0()+0x64`
    /// is null (exit `0x81C7E1`).
    NoPlanner,
    Ready,
}

/// The world as the routing job sees it.
pub(crate) trait JobWorld {
    /// The plan object of `0x661B50` (argument 6).
    type Plan;

    /// `0x8292D0`, `0x829C00` and `0x5169B0`.
    fn readiness(&self) -> Result<JobReadiness, Unsupported>;
    /// `0xC68990`: the lot whose grid contains the point.
    fn lot_at(&self, x: f32, z: f32) -> Result<Option<u64>, Unsupported>;
    /// `0xB01390(lot, position, null, 1)`: the point lies in a pool of the lot.
    fn lot_point_in_pool(&self, lot: u64, position: [f32; 4]) -> Result<bool, Unsupported>;
    /// `Lot+0x408 == 1 && Lot+0x40C == 0x50` (`0x6243D0`).
    fn lot_is_special(&self, lot: u64) -> Result<bool, Unsupported>;
    /// Planner data `+0x14` is set.
    fn has_routing_grid(&self) -> Result<bool, Unsupported>;
    /// `0x66DA10(planner, x, z)` on planner data `+0x14`.
    fn routing_grid_contains(&self, x: f32, z: f32) -> Result<bool, Unsupported>;
    /// `0xC6A540(x, z, 0, 0, 1, 0, 0, 0, 0, 0, 1)`: the x87 surface height.
    fn surface_height(&self, x: f32, z: f32) -> Result<f64, Unsupported>;
    /// `0x588780`: the global deterministic byte `0x11CDBC5`.
    fn deterministic(&self) -> bool;
    /// `rdtsc` of `0x4FA800(-1)` when the job is built.
    fn timestamp(&self) -> u32;
    /// `0x661B50(params, starts, goal, weight, goals, out, start index, goal
    /// index, flags, 0, mode, obstacles)`; the indices are written in place.
    fn plan_path(
        &self,
        call: &PlanCall<'_>,
        start_index: &mut usize,
        goal_index: &mut usize,
        output: PlanOutput,
    ) -> Result<PlanAnswer<Self::Plan>, Unsupported>;
    /// `0x81A340(job, plan, out)`: the subpath records of a plan.
    fn split_subpaths(
        &self,
        job: &RoutingJob<'_>,
        params: &PlanParams,
        plan: &Self::Plan,
    ) -> Result<Vec<SubPathRecord>, Unsupported>;
    /// Plan `+0x08`: where the first run of nodes starts.
    fn first_node(&self, plan: &Self::Plan) -> usize;
    /// Plan `+0x0C`: the end of the plan nodes, the run end of the single
    /// record that replaces the split.
    fn node_end(&self, plan: &Self::Plan) -> usize;
    /// One record of the subpath loop after the order check: `0x819680`
    /// (its x87 value replaced by 0 without [`SubPathRecord::keep_value`]),
    /// `0x819E10` (false fails the job with status 2), then vslot `0x148`
    /// with the node `end - 1` and, for a non-zero horizontal direction from
    /// `0x819680`, `0x860460` and vslot `0x144`.
    fn fill_subpath(
        &self,
        job: &RoutingJob<'_>,
        plan: &Self::Plan,
        record: &SubPathRecord,
        goal_index: usize,
        path: &mut RoutingPath,
    ) -> Result<bool, Unsupported>;
    /// The last subpath after a plan: `n = vslot 0x48(3.0, 1)`, vslot
    /// `0xEC(n - 1)`, `m = vslot 0x4C()`, vslot `0xC4(m - 1, 8)` and, for
    /// `m > 1`, vslot `0xC4(m - 2, 4)`.
    fn close_route(&self, path: &mut RoutingPath) -> Result<(), Unsupported>;
}

/// The job generator `+0xD0` (`0x4FA800`, `0x4FA840`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct JobRandom(pub(crate) u32);

impl JobRandom {
    /// `0x4FA840(n)`: `x = x·0x41C64E6D + 0x3039` over 64 bits, keep the low
    /// word; bits 16..48 of the sum scale `n`.
    pub(crate) fn below(&mut self, n: u32) -> u32 {
        let wide = u64::from(self.0) * 0x41C6_4E6D + 0x3039;
        self.0 = wide as u32;
        let value = (wide >> 16) as u32;
        ((u64::from(value) * u64::from(n)) >> 32) as u32
    }
}

/// The routing job `0x81B2A0`.
pub(crate) fn run<W: JobWorld>(world: &W, job: &RoutingJob<'_>) -> Result<JobResult, Unsupported> {
    let mut result = JobResult {
        subpaths: vec![RoutingPath {
            status: status::PLANNING,
            ..RoutingPath::default()
        }],
        ..JobResult::default()
    };
    let mut current = 0usize;
    match world.readiness()? {
        JobReadiness::NoWorld => {
            result.subpaths[0].status = status::FAILED;
            return Ok(result);
        }
        JobReadiness::NoPlanner => return Ok(result),
        JobReadiness::Ready => {}
    }
    if job.starts.is_empty() || job.goals.is_empty() {
        let path = &mut result.subpaths[0];
        path.status = status::FAILED;
        if job.starts.is_empty() {
            path.status = status::NO_STARTS;
        }
        if job.goals.is_empty() {
            path.status = status::NO_GOALS;
        }
        return Ok(result);
    }
    let options = RouteOptions {
        primary: job.options[0],
        secondary: job.options[1],
    };
    let path_type = options.path_type(job.path_type);
    let mut random = JobRandom(world.timestamp());
    let mut params = PlanParams {
        path_type,
        follower: job.follower,
        pedestrian: true,
        ..PlanParams::default()
    };
    if options.primary(0x1000_0000_0000_0000) {
        params.water = if options.secondary(0x40) {
            [1.066, 3.719, 1.621]
        } else if options.secondary(0x80) {
            [1.1, 4.375, 1.198]
        } else if path_type & 4 != 0 {
            [0.976, 0.413, 0.597]
        } else {
            [1.389, 0.595, 0.888]
        };
    }

    // Starts: records, and the pool and surface flags.
    let mut in_pool = false;
    let mut start_surface = false;
    let mut starts = Vec::with_capacity(job.starts.len());
    for (index, start) in job.starts.iter().enumerate() {
        starts.push(StartRecord {
            x: start.position[0],
            z: start.position[2],
            level: start.level,
            facing: [start.facing[0], start.facing[2]],
            height: START_HEIGHT,
            reserved: 0.0,
            index: index as u32,
        });
        let lot = world.lot_at(start.position[0], start.position[2])?;
        if let Some(lot) = lot {
            if world.lot_point_in_pool(lot, start.position)? {
                in_pool = true;
            }
        }
        if world.has_routing_grid()?
            && world.routing_grid_contains(start.position[0], start.position[2])?
        {
            start_surface = surface_flag(world, lot, start.position, start.level)?;
        }
    }

    // Goals: records and the best goal.
    let mut tied = job.goals.len() > 1;
    let mut best_distance = NO_DISTANCE;
    let mut best_weight = job.goals[0].weight;
    let mut best_index = 0usize;
    let mut best = PlanPoint::default();
    let mut goals = Vec::with_capacity(job.goals.len());
    for (index, goal) in job.goals.iter().enumerate() {
        let record = GoalRecord {
            x: goal.position[0],
            z: goal.position[2],
            level: goal.level,
            facing: [goal.facing[0], goal.facing[2]],
            index: index as u32,
            weight: goal.weight,
        };
        goals.push(record);
        let dx = record.x - starts[0].x;
        let dz = record.z - starts[0].z;
        let distance = dx * dx + dz * dz;
        if tied
            && index > 0
            && (f64::from(distance) - f64::from(best_distance)).abs() > f64::from(TIE_DISTANCE)
        {
            tied = false;
        }
        #[allow(clippy::float_cmp)]
        let same_weight = goal.weight == best_weight;
        if !same_weight {
            tied = false;
        }
        if index == 0 || goal.weight > best_weight {
            best = PlanPoint {
                x: record.x,
                z: record.z,
                level: record.level,
            };
            best_distance = distance;
            best_weight = goal.weight;
            best_index = index;
        } else if same_weight && best_distance > distance {
            best = PlanPoint {
                x: record.x,
                z: record.z,
                level: record.level,
            };
            best_distance = distance;
            best_index = index;
        }
    }
    let chosen = &job.goals[best_index];
    if !in_pool {
        if let Some(lot) = world.lot_at(best.x, best.z)? {
            if world.lot_point_in_pool(lot, chosen.position)? {
                in_pool = true;
            }
        }
    }
    let mut goal_surface = false;
    if world.has_routing_grid()?
        && world.routing_grid_contains(chosen.position[0], chosen.position[2])?
    {
        let lot = world.lot_at(best.x, best.z)?;
        goal_surface = surface_flag(world, lot, chosen.position, chosen.level)?;
    }
    if tied {
        if world.deterministic() {
            random = JobRandom(DETERMINISTIC_SEED);
        }
        let index = random.below(job.goals.len() as u32) as usize;
        let record = goals[index];
        best = PlanPoint {
            x: record.x,
            z: record.z,
            level: record.level,
        };
        best_index = index;
    }
    result.goal_index = best_index;

    let (flags, mode) = plan_flags(
        options,
        path_type,
        in_pool,
        start_surface,
        goal_surface,
        &mut params,
    );
    let call = PlanCall {
        params: &params,
        starts: &starts,
        goal: best,
        weight: best_weight,
        goals: &goals,
        flags,
        mode,
    };
    let answer = world.plan_path(
        &call,
        &mut result.start_index,
        &mut result.goal_index,
        PlanOutput::Plan,
    )?;
    let mut failure = answer.status;
    if failure == 0 {
        let plan = answer.plan.ok_or(Unsupported)?;
        let mut records = world.split_subpaths(job, &params, &plan)?;
        if !options.primary(0x20_0000) {
            if records.len() > 1 {
                failure = 5;
            }
            let hash = if options.primary(0x40) {
                0xF00E_2192
            } else if options.secondary(8) {
                0x8D43_950A
            } else {
                0xC660_0B67
            };
            records.clear();
            records.push(SubPathRecord {
                end: world.node_end(&plan),
                hash,
                ..SubPathRecord::default()
            });
        }
        let mut previous = world.first_node(&plan);
        for (number, record) in records.iter().enumerate() {
            if failure != 0 {
                break;
            }
            if number > 0 {
                result.subpaths.push(RoutingPath {
                    status: 0,
                    ..RoutingPath::default()
                });
                current = result.subpaths.len() - 1;
            }
            let path = &mut result.subpaths[current];
            if previous > record.end {
                failure = 2;
                break;
            }
            if !world.fill_subpath(job, &plan, record, result.goal_index, path)? {
                failure = 2;
                break;
            }
            previous = record.end;
        }
        if failure == 0 {
            let path = &mut result.subpaths[current];
            world.close_route(path)?;
            path.status = status::PLANNED;
            return Ok(result);
        }
    }

    // Failure: the current subpath takes the planner status.
    let path = &mut result.subpaths[current];
    path.status = match failure {
        2 => 5,
        3 => 6,
        4 => 7,
        5 | 8 => 8,
        _ => status::FAILED,
    };
    if matches!(failure, 4 | 5 | 8) && options.primary(0x100) {
        let call = PlanCall {
            flags: 0x1F,
            ..call
        };
        let mut start_index = 0usize;
        let mut goal_index = best_index;
        let answer = world.plan_path(
            &call,
            &mut start_index,
            &mut goal_index,
            PlanOutput::Obstacles,
        )?;
        // An empty obstacle object leaves the vector alone.
        if let Some(obstacles) = answer.obstacles.filter(|list| !list.is_empty()) {
            path.obstacles = obstacles;
        }
    }
    Ok(result)
}

/// The surface flag of a start (`+0x2F`) or of the chosen goal (`+0x37`) on
/// the routing grid: set unless the point is more than 1 above the surface
/// height or lies on level 0 of a special lot.
fn surface_flag<W: JobWorld>(
    world: &W,
    lot: Option<u64>,
    position: [f32; 4],
    level: i32,
) -> Result<bool, Unsupported> {
    let limit = (world.surface_height(position[0], position[2])? + 1.0) as f32;
    if position[1] > limit {
        return Ok(false);
    }
    if let Some(lot) = lot {
        if world.lot_is_special(lot)? && level == 0 {
            return Ok(false);
        }
    }
    Ok(true)
}

/// The plan flags (argument 9 of `0x661B50`) and mode (argument 11); also
/// sets the parameter bytes `+0x24` and `+0x25`.
pub(crate) fn plan_flags(
    options: RouteOptions,
    path_type: u32,
    in_pool: bool,
    start_surface: bool,
    goal_surface: bool,
    params: &mut PlanParams,
) -> (u32, u32) {
    let primary = |bit: u64| options.primary(bit);
    let secondary = |bit: u64| options.secondary(bit);
    let mut flags = 0u32;
    if primary(2) {
        flags = 4;
    }
    if primary(1) {
        flags |= 8;
    }
    if primary(8) {
        flags |= 0x10;
    }
    if primary(0x1000) {
        params.option_1000 = true;
    }
    if primary(0x8000_0000) && !in_pool {
        flags |= 0x400;
    }
    let mut mode = 1u32;
    if primary(0x10) {
        mode = 3;
    }
    if primary(0x20) {
        mode &= !1;
        params.pedestrian = false;
    }
    if primary(0x8000_0000_0000) {
        mode = 4;
    }
    for (bit, flag) in [
        (0x40, 0x80),
        (0x80, 0x200),
        (0x1000_0000_0000, 0x20_0000),
        (0x4000_0000_0000, 0x40_0000),
    ] {
        if primary(bit) {
            flags |= flag;
        }
    }
    if primary(0x80_0000_0000) {
        flags = (flags & !2) | 0x800;
    }
    for (bit, flag) in [
        (0x100_0000_0000, 0x1000),
        (0x200_0000_0000, 0x2000),
        (0x400_0000_0000, 0x4000),
        (0x1000_0000_0000_0000, 0x100_0000),
        (0x2000_0000_0000_0000, 0x800_0000),
    ] {
        if primary(bit) {
            flags |= flag;
        }
    }
    if start_surface {
        flags |= 0x1000_0000;
    }
    if goal_surface {
        flags |= 0x2000_0000;
    }
    for (bit, flag) in [
        (8, 0x4000_0000),
        (0x10, 0x8000_0000),
        (4, 0x40),
        (2, 0x8000),
    ] {
        if secondary(bit) {
            flags |= flag;
        }
    }
    if matches!(path_type & 0xCF00, 0x4100 | 0x4200 | 0x4300) {
        flags |= 0x400_0000;
    }
    (flags, mode)
}
