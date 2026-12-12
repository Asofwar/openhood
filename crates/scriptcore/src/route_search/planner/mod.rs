//! Route planner shared by the saved-world adapter and the search tests.
//!
//! [`plan_route`] converts accepted candidates to a [`RoutingJob`]. [`plan`]
//! refreshes the lots and dispatches the job through [`PlannerWorld`].
//! [`job::run`] chooses endpoints, requests a path and fills the resulting
//! subpaths. Their final statuses determine the route length and failure
//! details returned to the replan frame.
//!
//! See `docs/scriptcore/SavedRoutePlanner.md` for the data sources and
//! `docs/scriptcore/RouteSearch.md` for the planner algorithms.

pub(crate) mod components;
pub(crate) mod connectivity;
pub(crate) mod find_link;
pub(crate) mod job;
pub(crate) mod local;
pub(crate) mod lot_entry;
pub(crate) mod open_list;
pub(crate) mod path;
pub(crate) mod point_check;
pub(crate) mod portal_cost;
pub(crate) mod portal_graph;
pub(crate) mod portal_neighbors;
pub(crate) mod portal_search;
pub(crate) mod portal_state;
pub(crate) mod portal_walk;
pub(crate) mod postprocess;
pub(crate) mod quadtree;
pub(crate) mod settings;
pub(crate) mod streets;
pub(crate) mod tunnels;
pub(crate) mod world_blockers;
pub(crate) mod world_grid;

#[cfg(test)]
mod job_tests;
#[cfg(test)]
mod tests;

use crate::route_plan::{GoalCandidate, PathPlan, SearchRequest, Unsupported};

use super::point::RoutePoint;
use super::{plan_failure, PathBlocker};
use path::RoutingPath;

/// Path planning inputs used to build a routing job.
#[derive(Clone, Copy, Debug)]
pub(crate) struct RoutingJob<'a> {
    /// Job `+0x18`, copied from argument 2 (64-byte records).
    pub(crate) starts: &'a [RoutePoint],
    /// Job `+0x28`, copied from argument 3.
    pub(crate) goals: &'a [RoutePoint],
    /// Job `+0xC0`, argument 4 (route `+0x3C`).
    pub(crate) path_type: u32,
    /// Option banks of the route filter (`+0x158`) copied into the job
    /// (`+0x40`).
    pub(crate) options: [u64; 2],
    /// Job `+0xC8`/`+0xCC`, arguments 9 and 10.
    pub(crate) follower: u64,
}

/// What the job leaves behind.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct JobResult {
    /// The new subpath list (`+0xC` of the job, the route's `+0xE0`).
    pub(crate) subpaths: Vec<RoutingPath>,
    /// Written through job `+0x38` and `+0x3C` (arguments 7 and 8).
    pub(crate) start_index: usize,
    pub(crate) goal_index: usize,
}

/// World operations used to set up and run a route plan. Implementations with
/// state use interior mutability because queries take `&self`.
pub(crate) trait PlannerWorld {
    /// World bytes `+0x97E` and `+0x976` both set: the planner answers
    /// false without locking or planning.
    fn planning_suspended(&self) -> bool;
    /// If planner flag `+0x10E` is set, rebuild changed lots in world list
    /// order and clear the flag. Copy world `+0x97D` to planner `+0x88`.
    fn refresh_lots(&self) -> Result<(), Unsupported>;
    /// Construct, execute and release a routing job. Implementations of
    /// [`job::JobWorld`] can use [`job::run`].
    fn run_job(&self, job: &RoutingJob<'_>) -> Result<JobResult, Unsupported>;
    /// Height of the reported blocker queried with
    /// `(x, z, level, 1, level >= 0)`.
    fn blocker_height(
        &self,
        x: f32,
        z: f32,
        level: i32,
        on_level: bool,
    ) -> Result<f32, Unsupported>;
}

/// Planner outcome for the routing job.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct PlannerOutput {
    /// Return value.
    pub(crate) planned: bool,
    /// `None` when the planner returned before running a job; the subpath
    /// list then stays as the caller left it.
    pub(crate) job: Option<JobResult>,
}

/// Refresh lots under the world lock (`+0x918`) and execute the job if `run`
/// (argument 5) is set. Replanning always passes 1.
pub(crate) fn plan<W: PlannerWorld>(
    world: &W,
    job: &RoutingJob<'_>,
    run: bool,
) -> Result<PlannerOutput, Unsupported> {
    if world.planning_suspended() || job.starts.is_empty() || job.goals.is_empty() {
        return Ok(PlannerOutput::default());
    }
    world.refresh_lots()?;
    if !run {
        return Ok(PlannerOutput::default());
    }
    let result = world.run_job(job)?;
    Ok(PlannerOutput {
        planned: path::planned(&result.subpaths),
        job: Some(result),
    })
}

/// Implement `SearchWorld::plan` for the starts and accepted goals. Compute the
/// total route length and derive failure details from the first subpath.
/// Replanning supplies nonempty inputs, so only suspended planning skips the
/// job.
pub(crate) fn plan_route<W: PlannerWorld>(
    world: &W,
    request: &SearchRequest<'_>,
    accepted: &[GoalCandidate],
) -> Result<PathPlan, Unsupported> {
    let starts: Vec<RoutePoint> = request
        .starts
        .iter()
        .map(|start| RoutePoint {
            position: [start.position[0], start.position[1], start.position[2], 0.0],
            facing: [
                start.direction[0],
                start.direction[1],
                start.direction[2],
                0.0,
            ],
            weight: start.weight,
            level: start.level,
            slot_hash: start.slot_hash,
            ..RoutePoint::default()
        })
        .collect();
    let goals: Vec<RoutePoint> = accepted
        .iter()
        .map(|goal| RoutePoint {
            position: [goal.position[0], goal.position[1], goal.position[2], 0.0],
            facing: [goal.direction[0], goal.direction[1], goal.direction[2], 0.0],
            weight: goal.weight,
            level: goal.level,
            slot_hash: goal.slot_hash,
            tag: goal.tag,
            ..RoutePoint::default()
        })
        .collect();
    let job = RoutingJob {
        starts: &starts,
        goals: &goals,
        path_type: request.path_type,
        options: request.options,
        follower: request.follower,
    };
    let output = plan(world, &job, true)?;
    let Some(result) = output.job else {
        return Ok(PathPlan {
            planned: false,
            start_index: 0,
            candidate_index: 0,
            subpaths: Vec::new(),
            length: 0.0,
            failure: None,
        });
    };
    let failure = match result.subpaths.first() {
        Some(first) => {
            let blockers: Vec<PathBlocker> = first
                .obstacles
                .iter()
                .map(|obstacle| PathBlocker {
                    kind: obstacle.kind,
                    object: obstacle.object,
                    x: obstacle.x,
                    z: obstacle.z,
                    level: obstacle.level,
                })
                .collect();
            let height_error = std::cell::Cell::new(None);
            let failure = plan_failure(
                first.status,
                request.follower,
                &blockers,
                |x, z, level, on| {
                    world
                        .blocker_height(x, z, level, on)
                        .unwrap_or_else(|error| {
                            height_error.set(Some(error));
                            0.0
                        })
                },
            );
            if let Some(error) = height_error.into_inner() {
                return Err(error);
            }
            Some(failure)
        }
        None => None,
    };
    Ok(PathPlan {
        planned: output.planned,
        start_index: result.start_index,
        candidate_index: result.goal_index,
        length: path::route_length(&result.subpaths),
        subpaths: result.subpaths,
        failure,
    })
}
