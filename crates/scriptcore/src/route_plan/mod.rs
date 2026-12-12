//! Replanning frame of TS3W 1.67.2 routes and the interface to the path search.
//!
//! The frame covers `Route_Replan` (`0x765490` -> `0x7641D0`),
//! `Route_ReplanFromPosition` (`0x765550` -> `0x7642C0`) and their common core
//! `0x7606E0`: the route state they reset, the start record they build, the
//! option bits they translate and the `RoutePlanResult` they compose. Goal
//! candidate search (`0x751FF0`, `0x74FCC0`, `0x75C2D0`) and the path planner
//! (`0x82C6E0`, failure details `0x752620`) stay behind [`RouteSearch`].

use oh_formats::save_native::route::{Filter, RouteGoal};

#[cfg(native_stubs)]
pub(crate) mod walk_search;

/// `RoutePlanResultType` codes the frame writes itself.
pub(crate) mod status {
    pub(crate) const SUCCEEDED: u32 = 1;
    pub(crate) const FAILED: u32 = 2;
    pub(crate) const START_OBJECT_NOT_FOUND: u32 = 5;
    pub(crate) const NO_DESTINATION: u32 = 10;
    pub(crate) const DESTINATION_PORTAL_LOCKED: u32 = 0x12;
}

/// Size of the managed `RoutePlanResult`.
pub(crate) const RESULT_SIZE: usize = 72;

/// Primary option `BlockedByPeople`, copied into the goal byte `+0x48`.
const BLOCKED_BY_PEOPLE: u64 = 4;
/// Secondary `UseFollowerStartOrientation` and its opposite.
const FOLLOWER_ORIENTATION: u64 = 0x200;
const OPPOSITE_FOLLOWER_ORIENTATION: u64 = 0x400;
/// Per-axis tolerance `[0x100412C]` (2^-16) of the start snap.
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
// The walk fallback reads only part of the request; the TS3W search reads all.
#[allow(dead_code)]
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

/// Answer of the goal search (`0x751FF0`, `0x74FCC0`, `0x75C2D0`).
// The walk fallback never rejects a start; the TS3W search does.
#[allow(dead_code)]
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum GoalSearch {
    /// The start preparation `0x751FF0` failed; the core returns this code
    /// (2 with no alternate start becomes 10 on the search side).
    Rejected { status: u32 },
    Found {
        /// `mNumCandidatePointsGenerated`, length of the generated list.
        generated: u32,
        accepted: Vec<GoalCandidate>,
        rejected: Vec<RejectedCandidate>,
        /// `0x751FF0` returned 2 with an alternate start list (`[esp+0x13]`).
        alternate_start: bool,
    },
}

/// Failure details derived from the planned subpaths (`0x752620`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct PlanFailure {
    pub(crate) status: u32,
    pub(crate) blocker: u64,
    pub(crate) blocker_type: u32,
    pub(crate) blocker_location: [f32; 3],
}

/// Answer of the path planner `0x82C6E0`.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct PathPlan {
    /// Return value of `0x82C6E0`.
    pub(crate) planned: bool,
    /// Chosen start (`[esp+0x74]`) and accepted candidate (`[esp+0x70]`).
    pub(crate) start_index: usize,
    pub(crate) candidate_index: usize,
    /// New subpath list `+0xE0`, each as world points.
    pub(crate) subpaths: Vec<Vec<[f32; 3]>>,
    /// Route length `+0xA4` after `0x750260`.
    pub(crate) length: f32,
    /// Read only when the plan is not a plain success and subpaths exist.
    pub(crate) failure: Option<PlanFailure>,
}

/// The search the frame dispatches into. Implemented by the walk fallback
/// until the TS3W search (`route_search`) replaces it.
pub(crate) trait RouteSearch {
    /// Level `+0x24` of a start: `0x74BE50` for a point, or `0x74BFB0` for
    /// the follower when `follower` is given.
    fn start_level(
        &mut self,
        follower: Option<u64>,
        position: [f32; 3],
    ) -> Result<i32, Unsupported>;
    /// Goal candidates for the starts (`0x751FF0`, `0x74FCC0`, `0x75C2D0`).
    fn find_goals(&mut self, request: &SearchRequest<'_>) -> Result<GoalSearch, Unsupported>;
    /// Paths from the starts to the accepted candidates (`0x82C6E0`).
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

/// Planning state of a route that the frame owns.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct PlanState {
    /// Subpath list `+0xE0`.
    pub(crate) subpaths: Vec<Vec<[f32; 3]>>,
    /// `+0xF4`/`+0xEC`: subpath being followed. OpenHood never starts
    /// following a route, so this stays empty.
    pub(crate) following: Option<usize>,
    /// `+0x3C`, zero from the route constructor `0x7601A0`; the save reader
    /// does not restore it.
    pub(crate) path_type: u32,
    /// `+0x60`, `Route_IsActive`.
    pub(crate) active: bool,
    /// `+0x1F4`, incremented by both replan natives.
    pub(crate) replan_count: u32,
    /// `+0x100..+0x141`.
    pub(crate) end: Option<RouteEnd>,
}

impl PlanState {
    /// `Route_GetDestPoint` (`0x753950` -> `0x7532D0`): end point of the
    /// last subpath of the leading run of valid subpaths, starting at the
    /// followed subpath or the first one. A subpath is valid (vslot `0x128`)
    /// when it has points.
    pub(crate) fn dest_point(&self) -> Option<[f32; 3]> {
        let first = self.following.unwrap_or(0);
        self.subpaths
            .get(first..)?
            .iter()
            .map_while(|path| path.last().copied())
            .last()
    }

    /// `Route_StopFollowingRoute` (`0x757640` -> `0x753230`). The stop
    /// succeeds only when the follower's routing component is following a
    /// route (`0x956100`). No route is ever followed in OpenHood, so every
    /// stop mode takes the failure branch: `+0x60` is cleared and the answer
    /// is false.
    pub(crate) fn stop_following(&mut self, _stop_mode: i32) -> bool {
        self.active = false;
        false
    }
}

/// The route fields `0x7606E0` reads and writes.
pub(crate) struct ReplanRoute<'a> {
    pub(crate) state: &'a mut PlanState,
    /// Route `+0x40`.
    pub(crate) follower: u64,
    /// Route `+0x48`, cleared by every replan.
    pub(crate) second_object: &'a mut u64,
    /// Route `+0xA0..+0xA8`; `+0xA4` holds the length and `+0xA8` is cleared.
    pub(crate) route_words: &'a mut [u32; 3],
    pub(crate) goal: Option<&'a RouteGoal>,
    pub(crate) filter: &'a Filter,
    pub(crate) forbidden_portals: &'a [u64],
}

/// Follower position and world forward axis (`0x959000`, `0x959060`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct FollowerPose {
    pub(crate) position: [f32; 3],
    pub(crate) forward: [f32; 3],
}

impl ReplanRoute<'_> {
    fn option(&self, mask: u64, secondary: bool) -> bool {
        self.filter.leading_objects[usize::from(secondary)] & mask != 0
    }

    /// Start facing from `0x752480`: the follower forward axis for option2
    /// `0x200`, its negation for `0x400`, otherwise zero.
    fn follower_direction(&self, pose: &FollowerPose) -> [f32; 3] {
        if self.option(FOLLOWER_ORIENTATION, true) {
            pose.forward
        } else if self.option(OPPOSITE_FOLLOWER_ORIENTATION, true) {
            pose.forward.map(|axis| 0.0 - axis)
        } else {
            [0.0; 3]
        }
    }

    /// `Route_ReplanFromPosition` (`0x7642C0`). `follower` is `None` when the
    /// follower object does not exist (`0x752480` answers 5); it is read only
    /// when option2 `0x200` or `0x400` asks for the follower facing.
    pub(crate) fn replan_from_position(
        mut self,
        position: [f32; 3],
        follower: Result<Option<FollowerPose>, Unsupported>,
        search: &mut dyn RouteSearch,
    ) -> Result<[u8; RESULT_SIZE], Unsupported> {
        self.state.replan_count = self.state.replan_count.wrapping_add(1);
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
        self.core(&[start], search)
    }

    /// `Route_Replan` (`0x7641D0`): the start is the follower itself
    /// (`0x75D920`); a missing follower answers 5.
    pub(crate) fn replan(
        mut self,
        follower: Result<Option<FollowerPose>, Unsupported>,
        search: &mut dyn RouteSearch,
    ) -> Result<[u8; RESULT_SIZE], Unsupported> {
        self.state.replan_count = self.state.replan_count.wrapping_add(1);
        let Some(pose) = follower? else {
            return Ok(result_with_status(status::START_OBJECT_NOT_FOUND));
        };
        let level = search.start_level(Some(self.follower), pose.position)?;
        let start = PlanStart::point(pose.position, self.follower_direction(&pose), level);
        self.core(&[start], search)
    }

    /// Replan core `0x7606E0`.
    fn core(
        &mut self,
        starts: &[PlanStart],
        search: &mut dyn RouteSearch,
    ) -> Result<[u8; RESULT_SIZE], Unsupported> {
        self.state.subpaths.clear();
        self.state.following = None;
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
        state.subpaths = plan.subpaths;
        if plan.planned && !alternate_start {
            let candidate = accepted.get(plan.candidate_index).ok_or(Unsupported)?;
            result.status = status::SUCCEEDED;
            if let Some(start) = starts.get(plan.start_index) {
                result.start_slot = start.slot_hash;
            }
            result.tag = candidate.tag;
            result.dest_slot = candidate.slot_hash;
            result.destination = candidate.position;
            state.end = Some(RouteEnd {
                position: candidate.position,
                forward: (candidate.direction != [0.0; 3])
                    .then(|| flat_forward(candidate.direction)),
            });
            self.route_words[1] = plan.length.to_bits();
            result.distance = plan.length;
        } else if !state.subpaths.is_empty() {
            if let Some(failure) = plan.failure {
                result.status = failure.status;
                result.blocker = failure.blocker;
                result.blocker_type = failure.blocker_type;
                result.blocker_location = failure.blocker_location;
            }
        }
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
