//! Route planning and the search interface for TS3W 1.67.2.
//!
//! `Route_Plan` and both replan entries share the route reset, start
//! record, option translation and `RoutePlanResult` assembly. [`RouteSearch`]
//! supplies candidate generation and filtering, path planning and failure
//! details.

use std::sync::Arc;

use oh_formats::save_native::route::{Filter, RouteGoal};

use crate::route_search::planner::path::RoutingPath;

/// `RoutePlanResultType` codes the frame writes itself.
pub(crate) mod status {
    pub(crate) const SUCCEEDED: u32 = 1;
    pub(crate) const FAILED: u32 = 2;
    pub(crate) const START_OBJECT_NOT_FOUND: u32 = 5;
    pub(crate) const NO_DESTINATION: u32 = 10;
    pub(crate) const NO_PATH: u32 = 16;
    pub(crate) const DESTINATION_PORTAL_LOCKED: u32 = 0x12;
}

/// Size of the managed `RoutePlanResult`.
pub(crate) const RESULT_SIZE: usize = 72;

/// Primary option `BlockedByPeople`, copied into the goal byte `+0x48`.
const BLOCKED_BY_PEOPLE: u64 = 4;
/// Secondary `UseFollowerStartOrientation` and its opposite.
const FOLLOWER_ORIENTATION: u64 = 0x200;
const OPPOSITE_FOLLOWER_ORIENTATION: u64 = 0x400;
/// Per-axis tolerance for snapping the start (2^-16).
const SNAP_TOLERANCE: f32 = 1.0 / 65536.0;

/// The search could not answer as TS3W would; the native records the call as
/// unsupported and returns the stock failure.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Unsupported;

/// One 64-byte start record of the vector the frame passes to the core.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct PlanStart {
    /// `+0x00`, world position.
    pub(crate) position: [f32; 3],
    /// `+0x10`, preferred start facing; zero means none.
    pub(crate) direction: [f32; 3],
    /// `+0x20`, always 1.0 from both replans.
    pub(crate) weight: f32,
    /// `+0x24`, routing level of the start.
    pub(crate) level: i32,
    /// `+0x28`, start slot name hash; 0 for a point start.
    pub(crate) slot_hash: u32,
}

impl PlanStart {
    fn point(position: [f32; 3], direction: [f32; 3], level: i32) -> Self {
        Self {
            position,
            direction,
            weight: 1.0,
            level,
            slot_hash: 0,
        }
    }
}

/// Everything the core hands to the search for one replan.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) struct SearchRequest<'a> {
    /// Follower GUID, route `+0x40`.
    pub(crate) follower: u64,
    pub(crate) starts: &'a [PlanStart],
    /// The route goal, route `+0x144`; never empty here.
    pub(crate) goal: &'a RouteGoal,
    /// Route `+0x3C` after the option translation of the core.
    pub(crate) path_type: u32,
    /// Primary and secondary option banks of the filter `+0x158`.
    pub(crate) options: [u64; 2],
    /// Goal byte `+0x48`, primary option `BlockedByPeople`.
    pub(crate) blocked_by_people: bool,
    /// Lock keys, ignored owners, preferred portal and end-turn ignores.
    pub(crate) filter: &'a Filter,
    /// Filter list `+0x68` in insertion order.
    pub(crate) forbidden_portals: &'a [u64],
}

/// An accepted goal point (64-byte element of the search output).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct GoalCandidate {
    /// `+0x00`
    pub(crate) position: [f32; 3],
    /// `+0x10`, facing at the goal; zero means none.
    pub(crate) direction: [f32; 3],
    /// `+0x20`, the candidate weight; the planner job picks the goal by it.
    pub(crate) weight: f32,
    /// `+0x24`, routing level of the goal.
    pub(crate) level: i32,
    /// `+0x28`, written to `mDestSlotNameHash`.
    pub(crate) slot_hash: u32,
    /// `+0x2C`, written to `mDestinationTag`.
    pub(crate) tag: u32,
}

/// A rejected goal point; only the first one is inspected by the core.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct RejectedCandidate {
    /// `+0x30 == 1`: rejected behind a locked portal.
    pub(crate) portal_locked: bool,
}

/// Result of generating and filtering goal candidates.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum GoalSearch {
    /// Candidate generation failed. Status 2 becomes 10 without alternate
    /// starts.
    Rejected { status: u32 },
    /// A destination named a blocker with a known world position.
    Blocked { object: u64, position: [f32; 3] },
    Found {
        /// `mNumCandidatePointsGenerated`, length of the generated list.
        generated: u32,
        accepted: Vec<GoalCandidate>,
        rejected: Vec<RejectedCandidate>,
        /// Generation returned 2 with an alternate start list (`[esp+0x13]`).
        alternate_start: bool,
    },
}

/// Failure details derived from the planned subpaths.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct PlanFailure {
    pub(crate) status: u32,
    pub(crate) blocker: u64,
    pub(crate) blocker_type: u32,
    pub(crate) blocker_location: [f32; 3],
}

/// Result of path planning.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct PathPlan {
    /// Whether the planner produced a usable first subpath.
    pub(crate) planned: bool,
    /// Chosen start (`[esp+0x74]`) and accepted candidate (`[esp+0x70]`).
    pub(crate) start_index: usize,
    pub(crate) candidate_index: usize,
    /// Completed segments with distances, transition data and movement flags.
    pub(crate) subpaths: Vec<RoutingPath>,
    /// Route length (`+0xA4`) summed over the planned subpaths.
    pub(crate) length: f32,
    /// Read only when the plan is not a plain success and subpaths exist.
    pub(crate) failure: Option<PlanFailure>,
}

/// The search the frame dispatches into.
pub(crate) trait RouteSearch {
    /// Start level (`+0x24`) of the supplied follower, or of the position when
    /// no follower is given.
    fn start_level(
        &mut self,
        follower: Option<u64>,
        position: [f32; 3],
    ) -> Result<i32, Unsupported>;
    /// Generate candidates, set the goal flags and filter the results for these
    /// starts.
    fn find_goals(&mut self, request: &SearchRequest<'_>) -> Result<GoalSearch, Unsupported>;
    /// Plan paths from the starts to the accepted candidates.
    fn plan_path(
        &mut self,
        request: &SearchRequest<'_>,
        accepted: &[GoalCandidate],
    ) -> Result<PathPlan, Unsupported>;
}

/// Route end written by a successful plan (`+0x100..+0x141`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct RouteEnd {
    /// Translation row `+0x130`.
    pub(crate) position: [f32; 3],
    /// Flat unit facing (row `+0x120`) when the goal has a direction;
    /// `+0x140` is set only then.
    pub(crate) forward: Option<[f32; 3]>,
}

/// Each path retains its own controller state when a script moves the loop cursor.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct PathProgress {
    pub(crate) completed_segment: Option<u32>,
    pub(crate) announced: bool,
    pub(crate) distance: f32,
    /// Sampling an exact junction keeps the side preferred by this path.
    #[cfg(native_stubs)]
    pub(crate) cursor: crate::route_search::planner::path::advance::Cursor,
}

/// Planning state of a route that the frame owns.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct PlanState {
    /// A running follower and a suspended replan may retain the old path.
    pub(crate) subpaths: Arc<[RoutingPath]>,
    /// The explicit cursor takes effect only for a cyclic route.
    pub(crate) following: Option<usize>,
    pub(crate) loop_start: Option<usize>,
    pub(crate) progress: Vec<PathProgress>,
    /// Only lists populated by cross-route insertion have shared entries.
    #[cfg(native_stubs)]
    pub(crate) shared_paths: Vec<Option<Arc<()>>>,
    /// Loading leaves the path type zero. `Route_CreateRoute` supplies age,
    /// gender and species flags.
    pub(crate) path_type: u32,
    /// `+0x60`, `Route_IsActive`.
    pub(crate) active: bool,
    /// `+0x1F4`, incremented by both replan natives.
    pub(crate) replan_count: u32,
    /// `+0x100..+0x141`.
    pub(crate) end: Option<RouteEnd>,
}

/// A pending stop belongs to the follower even if the caller has replanned.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct StopRequest {
    pub(crate) mode: Option<i32>,
}

impl PlanState {
    pub(crate) fn current_index(&self) -> Option<usize> {
        let index = if self.loop_start.is_some() {
            self.following?
        } else {
            0
        };
        (index < self.subpaths.len()).then_some(index)
    }

    /// `Route_GetDestPoint` returns the end of the last consecutive valid
    /// subpath, starting at the followed subpath or the first one. A valid
    /// subpath (vslot `0x128`) has points.
    pub(crate) fn dest_point(&self) -> Option<[f32; 3]> {
        let first = self.current_index()?;
        self.subpaths
            .get(first..)?
            .iter()
            .map_while(RoutingPath::end_point)
            .last()
    }

    /// `Route_StopFollowingRoute` succeeds only while the follower's routing
    /// component follows a route. Movement handles the request later. Lower
    /// signed values take priority over the initial soft mode (2).
    pub(crate) fn stop_following(
        &mut self,
        request: Option<&mut StopRequest>,
        stop_mode: i32,
    ) -> bool {
        if let Some(request) = request {
            request.mode = Some(request.mode.unwrap_or(2).min(stop_mode));
            return true;
        }
        self.active = false;
        false
    }
}

/// Route fields read and updated during replanning.
pub(crate) struct ReplanRoute<'a> {
    pub(crate) state: &'a mut PlanState,
    /// Route `+0x40`.
    pub(crate) follower: u64,
    /// Route `+0x48`, cleared by every replan.
    pub(crate) second_object: &'a mut u64,
    /// Saved route word, total length and remaining distance.
    pub(crate) route_words: &'a mut [u32; 3],
    pub(crate) goal: Option<&'a RouteGoal>,
    pub(crate) filter: &'a Filter,
    pub(crate) forbidden_portals: &'a [u64],
}

/// Follower position and forward axis in world coordinates.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct FollowerPose {
    pub(crate) position: [f32; 3],
    pub(crate) forward: [f32; 3],
}

impl ReplanRoute<'_> {
    fn option(&self, mask: u64, secondary: bool) -> bool {
        self.filter.leading_objects[usize::from(secondary)] & mask != 0
    }

    /// Start facing uses the follower's forward axis for option2 `0x200`, its
    /// negation for `0x400` and zero otherwise.
    fn follower_direction(&self, pose: &FollowerPose) -> [f32; 3] {
        if self.option(FOLLOWER_ORIENTATION, true) {
            pose.forward
        } else if self.option(OPPOSITE_FOLLOWER_ORIENTATION, true) {
            pose.forward.map(|axis| 0.0 - axis)
        } else {
            [0.0; 3]
        }
    }

    pub(crate) fn replan_from_position(
        self,
        position: [f32; 3],
        follower: Result<Option<FollowerPose>, Unsupported>,
        search: &mut dyn RouteSearch,
    ) -> Result<[u8; RESULT_SIZE], Unsupported> {
        self.state.replan_count = self.state.replan_count.wrapping_add(1);
        self.plan_from_point(position, follower, search)
    }

    /// The caller supplies the prepared point, with or without a height snap.
    /// A nearby follower can supply the facing. After a successful search its
    /// actual position is projected onto the first path.
    pub(crate) fn plan_from_point(
        mut self,
        position: [f32; 3],
        follower: Result<Option<FollowerPose>, Unsupported>,
        search: &mut dyn RouteSearch,
    ) -> Result<[u8; RESULT_SIZE], Unsupported> {
        let level = search.start_level(None, position)?;
        let mut direction = [0.0; 3];
        let snaps = self.option(FOLLOWER_ORIENTATION, true)
            || self.option(OPPOSITE_FOLLOWER_ORIENTATION, true);
        if let Some(pose) = if snaps { follower? } else { None } {
            let near = (0..3).all(|axis| {
                let delta = pose.position[axis] - position[axis];
                delta.abs() <= SNAP_TOLERANCE
            });
            if near {
                direction = self.follower_direction(&pose);
            }
        }
        let start = PlanStart::point(position, direction, level);
        self.core(&[start], follower, search)
    }

    /// A replan counts the request even if the follower is missing.
    pub(crate) fn replan(
        self,
        follower: Result<Option<FollowerPose>, Unsupported>,
        search: &mut dyn RouteSearch,
    ) -> Result<[u8; RESULT_SIZE], Unsupported> {
        self.state.replan_count = self.state.replan_count.wrapping_add(1);
        self.plan(follower, search)
    }

    /// `Route_Plan` starts at the follower's position and leaves the counter alone.
    pub(crate) fn plan(
        mut self,
        follower: Result<Option<FollowerPose>, Unsupported>,
        search: &mut dyn RouteSearch,
    ) -> Result<[u8; RESULT_SIZE], Unsupported> {
        let Some(pose) = follower? else {
            return Ok(result_with_status(status::START_OBJECT_NOT_FOUND));
        };
        let level = search.start_level(Some(self.follower), pose.position)?;
        let start = PlanStart::point(pose.position, self.follower_direction(&pose), level);
        self.core(&[start], follower, search)
    }

    /// Reset the route, search from the prepared start and assemble the result.
    fn core(
        &mut self,
        starts: &[PlanStart],
        follower: Result<Option<FollowerPose>, Unsupported>,
        search: &mut dyn RouteSearch,
    ) -> Result<[u8; RESULT_SIZE], Unsupported> {
        self.state.subpaths = Arc::default();
        self.state.following = None;
        self.state.loop_start = None;
        self.state.progress.clear();
        #[cfg(native_stubs)]
        self.state.shared_paths.clear();
        self.state.end = None;
        self.route_words[1] = 0;
        self.route_words[2] = 0;
        *self.second_object = 0;
        let mut result = PlanResult::failed();
        let Some(goal) = self.goal else {
            return Ok(result.bytes());
        };
        if goal.destinations.is_empty() {
            result.status = status::NO_DESTINATION;
            return Ok(result.bytes());
        }
        if let Some(path_type) = self.option_path_type() {
            self.state.path_type = path_type;
        }
        let request = SearchRequest {
            follower: self.follower,
            starts,
            goal,
            path_type: self.state.path_type,
            options: [0, 1].map(|bank| self.filter.leading_objects[bank]),
            blocked_by_people: self.option(BLOCKED_BY_PEOPLE, false),
            filter: self.filter,
            forbidden_portals: self.forbidden_portals,
        };
        let (generated, accepted, rejected, alternate_start) = match search.find_goals(&request)? {
            GoalSearch::Rejected { status } => {
                result.status = status;
                return Ok(result.bytes());
            }
            GoalSearch::Blocked { object, position } => {
                result.status = status::NO_PATH;
                result.blocker = object;
                result.blocker_type = 3;
                result.blocker_location = position;
                return Ok(result.bytes());
            }
            GoalSearch::Found {
                generated,
                accepted,
                rejected,
                alternate_start,
            } => (generated, accepted, rejected, alternate_start),
        };
        if accepted.is_empty() {
            result.status = match rejected.first() {
                Some(first) if first.portal_locked => status::DESTINATION_PORTAL_LOCKED,
                _ => status::NO_DESTINATION,
            };
            return Ok(result.bytes());
        }
        // A candidate at world X = Z = 0 marks an unusable goal.
        let at_origin = |axis: f32| axis.abs() <= SNAP_TOLERANCE;
        if accepted
            .iter()
            .any(|candidate| at_origin(candidate.position[0]) && at_origin(candidate.position[2]))
        {
            result.status = status::NO_DESTINATION;
            return Ok(result.bytes());
        }
        result.counts = [generated, count(accepted.len()), count(rejected.len())];
        let plan = search.plan_path(&request, &accepted)?;
        let state = &mut *self.state;
        // An unfinished job may still carry a planning status. Never
        // publish a successful result without a usable path and endpoints.
        if plan.planned
            && (plan.subpaths.is_empty() || plan.subpaths.iter().any(|p| p.nodes.is_empty()))
        {
            return Err(Unsupported);
        }
        if plan.planned && !alternate_start {
            let candidate = accepted.get(plan.candidate_index).ok_or(Unsupported)?;
            let start = starts.get(plan.start_index).ok_or(Unsupported)?;
            result.status = status::SUCCEEDED;
            result.start_slot = start.slot_hash;
            result.tag = candidate.tag;
            result.dest_slot = candidate.slot_hash;
            result.destination = candidate.position;
            state.end = Some(RouteEnd {
                position: candidate.position,
                forward: (candidate.direction != [0.0; 3])
                    .then(|| flat_forward(candidate.direction)),
            });
            self.route_words[1] = plan.length.to_bits();
            if let Some(follower) = follower? {
                let distance = plan.subpaths[0].event_distance(follower.position)?;
                self.route_words[2] = (plan.length - distance).to_bits();
            }
            result.distance = plan.length;
        } else if !plan.subpaths.is_empty() {
            if let Some(failure) = plan.failure {
                result.status = failure.status;
                result.blocker = failure.blocker;
                result.blocker_type = failure.blocker_type;
                result.blocker_location = failure.blocker_location;
            }
        }
        state.subpaths = plan.subpaths.into();
        Ok(result.bytes())
    }

    /// Route `+0x3C` from the options; `None` keeps the previous value.
    fn option_path_type(&self) -> Option<u32> {
        [
            (0x2_0000_0000_0000, false, 0x800),
            (0x4_0000_0000_0000, false, 0x900),
            (0x8_0000_0000_0000, false, 0xA00),
            (0x10_0000_0000_0000, false, 0xB00),
            (0x20, true, 0x4400),
        ]
        .into_iter()
        .find(|&(mask, secondary, _)| self.option(mask, secondary))
        .map(|(_, _, path_type)| path_type)
    }
}

fn count(length: usize) -> u32 {
    u32::try_from(length).unwrap_or(u32::MAX)
}

/// Facing `+0x120`: the goal direction with Y dropped, normalized.
fn flat_forward([x, _, z]: [f32; 3]) -> [f32; 3] {
    let length = (x * x + z * z).sqrt();
    [x / length, 0.0, z / length]
}

/// The managed `RoutePlanResult` fields.
#[derive(Clone, Copy, Debug, PartialEq)]
struct PlanResult {
    status: u32,
    start_slot: u32,
    tag: u32,
    dest_slot: u32,
    destination: [f32; 3],
    distance: f32,
    blocker: u64,
    blocker_type: u32,
    blocker_location: [f32; 3],
    counts: [u32; 3],
}

impl PlanResult {
    fn failed() -> Self {
        Self {
            status: status::FAILED,
            start_slot: 0,
            tag: 0,
            dest_slot: 0,
            destination: [0.0; 3],
            distance: 0.0,
            blocker: 0,
            blocker_type: 0,
            blocker_location: [0.0; 3],
            counts: [0; 3],
        }
    }

    fn bytes(&self) -> [u8; RESULT_SIZE] {
        let mut bytes = [0; RESULT_SIZE];
        let mut put = |offset: usize, value: u32| {
            bytes[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
        };
        put(0, self.status);
        put(4, self.start_slot);
        put(8, self.tag);
        put(12, self.dest_slot);
        for (axis, value) in self.destination.iter().enumerate() {
            put(16 + axis * 4, value.to_bits());
        }
        put(28, self.distance.to_bits());
        put(32, self.blocker as u32);
        put(36, (self.blocker >> 32) as u32);
        put(40, self.blocker_type);
        for (axis, value) in self.blocker_location.iter().enumerate() {
            put(44 + axis * 4, value.to_bits());
        }
        for (index, value) in self.counts.iter().enumerate() {
            put(56 + index * 4, *value);
        }
        bytes
    }
}

/// A result carrying only a status code, as the natives return for an
/// unknown route (2) or the replan start check (5).
pub(crate) fn result_with_status(code: u32) -> [u8; RESULT_SIZE] {
    PlanResult {
        status: code,
        ..PlanResult::failed()
    }
    .bytes()
}

#[cfg(test)]
mod tests;
