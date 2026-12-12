//! The TS3W path planner `0x82C6E0` and the pieces of it that are ported.
//!
//! `0x7606E0` calls `0x82C6E0` on the planner world (`0x8292D0`) with the
//! subpath list `+0xE0`, the starts, the accepted goals, the path type, the
//! route filter and the follower. The planner builds a routing job
//! (`0x819D50`), runs it (`0x81B2A0`) and destroys it (`0x819AE0`). The job
//! itself — portal planning, quadtree cell A*, local planning, streets, lot
//! connectivity and object footprints — is not ported yet and stays behind
//! [`PlannerWorld::run_job`].
//!
//! Ported here:
//!
//! * [`plan`] — the frame of `0x82C6E0`;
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

// Nothing drives the planner until the job is ported.
#![allow(dead_code)]

pub(crate) mod connectivity;
pub(crate) mod find_link;
pub(crate) mod open_list;
pub(crate) mod path;
pub(crate) mod point_check;
pub(crate) mod portal_cost;
pub(crate) mod portal_neighbors;
pub(crate) mod portal_search;
pub(crate) mod portal_state;

#[cfg(test)]
mod tests;

use crate::route_plan::Unsupported;

use super::point::RoutePoint;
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
pub(crate) trait PlannerWorld {
    /// World bytes `+0x97E` and `+0x976` both set: the planner answers
    /// false without locking or planning.
    fn planning_suspended(&self) -> bool;
    /// `0x82C420`: when the planner flag `+0x10E` is set, rebuild every lot
    /// of the world list (`0xC68960`) that `0x631A60` reports changed
    /// (`0x82B590`), then clear the flag. Also copies world `+0x97D` to
    /// planner `+0x88`.
    fn refresh_lots(&mut self);
    /// `0x819D50` -> `0x81B2A0` -> `0x819AE0`: run the routing job.
    fn run_job(&mut self, job: &RoutingJob<'_>) -> Result<JobResult, Unsupported>;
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
    world: &mut W,
    job: &RoutingJob<'_>,
    run: bool,
) -> Result<PlannerOutput, Unsupported> {
    if world.planning_suspended() || job.starts.is_empty() || job.goals.is_empty() {
        return Ok(PlannerOutput::default());
    }
    world.refresh_lots();
    if !run {
        return Ok(PlannerOutput::default());
    }
    let result = world.run_job(job)?;
    Ok(PlannerOutput {
        planned: path::planned(&result.subpaths),
        job: Some(result),
    })
}
