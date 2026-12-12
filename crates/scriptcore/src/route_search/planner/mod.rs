//! The TS3W path planner `0x82C6E0` and the pieces of it that are ported.
//!
//! `0x7606E0` calls `0x82C6E0` on the planner world (`0x8292D0`) with the
//! subpath list `+0xE0`, the starts, the accepted goals, the path type, the
//! route filter and the follower. The planner builds a routing job
//! (`0x819D50`), runs it (`0x81B2A0`) and destroys it (`0x819AE0`).
//!
//! Ported here:
//!
//! * [`plan`] — the frame of `0x82C6E0`, [`plan_route`] — the frame with the
//!   route length `0x74FEF0` and the failure details `0x752620`, as
//!   `SearchWorld::plan` answers;
//! * [`job`] — the routing job `0x81B2A0` over [`job::JobWorld`] (the plan
//!   `0x661B50` and the subpath filling stay behind it);
//! * [`path`] — subpath finalization `0x81EEB0`, route length `0x74FEF0`;
//! * [`open_list`] — the bucketed open list of the planner searches;
//! * [`portal_search`] — portal A* `0x63E340`, flood `0x63EC40`,
//!   heuristic `0x6274D0` and node positions `0x626540`;
//! * [`portal_neighbors`] — the neighbor walk `0x63DF60` over area data;
//! * [`portal_cost`] — the edge cost `0x634500`, portal ends `0x64E910`,
//!   path type permissions `0x624180` and distance `0x624810`;
//! * [`connectivity`] — the lot connectivity object `0x62AA60`, the area
//!   table resize `0x6234D0`, area connectivity `0x63D2F0` and its cell test
//!   `0x6339F0`;
//! * [`find_link`] — the portal a point connects to, `0x633FA0`;
//! * [`portal_state`] — portal locks and permissions `0x64F2C0` with the
//!   portal check cache;
//! * [`point_check`] — the point check `0x6338A0`.
//!
//! The Russian specification is the section "Планировщик пути" of
//! `docs/scriptcore/RouteSearch.md`.

// Nothing drives the planner until a world implements the job.
#![allow(dead_code)]

pub(crate) mod connectivity;
pub(crate) mod find_link;
pub(crate) mod job;
pub(crate) mod local;
pub(crate) mod open_list;
pub(crate) mod path;
pub(crate) mod point_check;
pub(crate) mod portal_cost;
pub(crate) mod portal_neighbors;
pub(crate) mod portal_search;
pub(crate) mod portal_state;

#[cfg(test)]
mod job_tests;
#[cfg(test)]
mod tests;

use crate::route_plan::{GoalCandidate, PathPlan, SearchRequest, Unsupported};

use super::point::RoutePoint;
use super::{plan_failure, PathBlocker};
use path::RoutingPath;

/// The arguments of `0x82C6E0` that become the routing job (`0x819D50`).
#[derive(Clone, Copy, Debug)]
pub(crate) struct RoutingJob<'a> {
    /// Job `+0x18`, copied from argument 2 (64-byte records).
    pub(crate) starts: &'a [RoutePoint],
    /// Job `+0x28`, copied from argument 3.
    pub(crate) goals: &'a [RoutePoint],
    /// Job `+0xC0`, argument 4 (route `+0x3C`).
    pub(crate) path_type: u32,
    /// Job `+0x40`: the route filter `+0x158` copied by `0x81D440`;
    /// here its two option banks.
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

/// The planner world `0x8292D0` as the frame of `0x82C6E0` sees it.
///
/// Methods take `&self` like the other search worlds; a world that keeps
/// state uses interior mutability.
pub(crate) trait PlannerWorld {
    /// World bytes `+0x97E` and `+0x976` both set: the planner answers
    /// false without locking or planning.
    fn planning_suspended(&self) -> bool;
    /// `0x82C420`: when the planner flag `+0x10E` is set, rebuild every lot
    /// of the world list (`0xC68960`) that `0x631A60` reports changed
    /// (`0x82B590`), then clear the flag. Also copies world `+0x97D` to
    /// planner `+0x88`.
    fn refresh_lots(&self) -> Result<(), Unsupported>;
    /// `0x819D50` -> `0x81B2A0` -> `0x819AE0`: run the routing job; a world
    /// with [`job::JobWorld`] answers with [`job::run`].
    fn run_job(&self, job: &RoutingJob<'_>) -> Result<JobResult, Unsupported>;
    /// `0x74A8F0(x, z, level, 1, level >= 0)`: height of a blocker that
    /// `0x752620` reports.
    fn blocker_height(
        &self,
        x: f32,
        z: f32,
        level: i32,
        on_level: bool,
    ) -> Result<f32, Unsupported>;
}

/// Answer of `0x82C6E0`.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct PlannerOutput {
    /// Return value.
    pub(crate) planned: bool,
    /// `None` when the planner returned before running a job; the subpath
    /// list then stays as the caller left it.
    pub(crate) job: Option<JobResult>,
}

/// `0x82C6E0`: the planner frame.
///
/// `run` is argument 5 (always 1 from `0x7606E0`); without it the planner
/// only refreshes the lots under the world lock (`+0x918`).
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

/// `SearchWorld::plan` over the TS3W planner: the frame `0x82C6E0` with the
/// starts and the accepted goals, then the route length `0x74FEF0` and the
/// failure details `0x752620` of the first subpath.
///
/// The frame returns before running a job only for suspended planning;
/// `0x7606E0` never asks with empty starts or goals.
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
        subpaths: result.subpaths.iter().map(RoutingPath::points).collect(),
        length: path::route_length(&result.subpaths),
        failure,
    })
}
