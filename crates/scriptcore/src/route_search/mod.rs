//! Route search for the replan frame in `route_plan`.
//!
//! [`TsRouteSearch`] obtains the start level, generates and filters goal
//! candidates, then asks [`SearchWorld`] to plan the route. A mounted
//! [`world::SavedSearchWorld`] supplies native objects, terrain, portal and
//! street data. A missing service propagates [`Unsupported`] to the caller.
//!
//! See `docs/scriptcore/RouteSearch.md` for the search algorithms and
//! `docs/scriptcore/SavedRoutePlanner.md` for the saved-world adapters.

// Some planner queries are only used by specific world adapters.
#![allow(dead_code)]

pub(crate) mod candidate;
pub(crate) mod filter;
#[cfg(any(native_stubs, test))]
mod filter_trace;
pub(crate) mod geometry;
pub(crate) mod goal_adjustment;
pub(crate) mod goal_lot;
pub(crate) mod goal_point;
pub(crate) mod goal_slot;
pub(crate) mod height;
#[cfg(native_stubs)]
mod landing;
pub(crate) mod options;
pub(crate) mod planner;
pub(crate) mod point;
pub(crate) mod portal_edits;
pub(crate) mod radial;
pub(crate) mod scoring;
#[cfg(native_stubs)]
mod shoreline;
#[cfg(native_stubs)]
pub(crate) mod swim;
pub(crate) mod unreadable;
pub(crate) mod world;
pub(crate) mod world_callbacks;
pub(crate) mod world_candidate;
pub(crate) mod world_filter;
#[cfg(native_stubs)]
mod world_job;
pub(crate) mod world_lot;
pub(crate) mod world_lot_goals;
#[cfg(native_stubs)]
mod world_path;
mod world_portal_area;
pub(crate) mod world_portal_sync;
pub(crate) mod world_portals;
pub(crate) mod world_slots;
pub(crate) mod world_space;

#[cfg(test)]
mod mock;

use oh_formats::save_native::route::{DestinationShape, RouteGoal};

use crate::route_plan::{
    GoalCandidate, GoalSearch, PathPlan, PlanFailure, RejectedCandidate, RouteSearch,
    SearchRequest, Unsupported,
};
use candidate::{CandidateContext, LotRestriction};
use filter::FilterWorld;
use goal_adjustment::GoalLocation;
use goal_lot::LotGoalPoints;
use goal_slot::{SlotGoalCheck, SlotGoalVerdict};
use options::{primary, RouteOptions};
use point::RoutePoint;
use radial::{Candidates, RadialDestination};
use scoring::NativeRandom;

/// Goal candidates after filtering.
#[derive(Debug, Default, PartialEq)]
pub(crate) struct FilteredGoals {
    pub(crate) accepted: Vec<RoutePoint>,
    pub(crate) rejected: Vec<RoutePoint>,
}

/// The world and the stages of the search that are not ported yet.
///
/// The generator queries [`radial::RadialWorld`], the candidate test
/// [`candidate::CandidateWorld`], the goal filter [`FilterWorld`].
pub(crate) trait SearchWorld: FilterWorld {
    /// Last search operation reached, for the saved-route trace.
    fn stage(&self, _name: &'static str) {}
    /// Candidate generation sees the existing goal. The final filter can
    /// follow the first destination target to its current lot and room.
    fn goal_location(
        &self,
        goal: &RouteGoal,
        target: Option<u64>,
    ) -> Result<GoalLocation, Unsupported> {
        if target.is_some() {
            return Err(Unsupported);
        }
        Ok(GoalLocation::from_goal(goal))
    }
    /// Level of the follower object.
    fn follower_level(&self, follower: u64) -> Result<i32, Unsupported>;
    /// Plan the path and include failure details from the resulting subpaths.
    fn plan(
        &self,
        request: &SearchRequest<'_>,
        accepted: &[GoalCandidate],
    ) -> Result<PathPlan, Unsupported>;
    /// Reports, once, that an infallible [`radial::RadialWorld`] query could not
    /// answer as TS3W does since the last call.
    fn world_failure(&self) -> Result<(), Unsupported> {
        Ok(())
    }
    /// Check for a pool under the point on this lot with no output tile and
    /// flag 1.
    fn lot_point_in_pool(&self, _lot: u64, _position: [f32; 4]) -> Result<bool, Unsupported> {
        Err(Unsupported)
    }
    /// `Lot+0x408 == 1 && Lot+0x40C == 0x50`.
    fn lot_is_special(&self, _lot: u64) -> Result<bool, Unsupported> {
        Err(Unsupported)
    }
    /// Query the lot graph for goals with the `on_land` restriction. A known
    /// absence of the lot or graph gives `None`. If the graph cannot be read
    /// from a save, report `Unsupported`.
    fn lot_goal_points(
        &self,
        _lot: u64,
        _on_land: bool,
    ) -> Result<Option<LotGoalPoints>, Unsupported> {
        Err(Unsupported)
    }
    /// Whether the target object has a slot component.
    fn has_slots(&self, _object: u64) -> Result<bool, Unsupported> {
        Err(Unsupported)
    }
    /// Read a slot's object-space matrix via vslot `0x14`. Missing slots and
    /// those with flag bit 0 set give `None`.
    fn slot_matrix(&self, _object: u64, _slot: u32) -> Result<Option<[[f32; 4]; 4]>, Unsupported> {
        Err(Unsupported)
    }
    /// Snap the point to the object's portal for `slot_type` with flag 0.
    fn snap_slot_point(
        &self,
        _point: [f32; 4],
        _object: u64,
        _slot_type: u32,
    ) -> Result<[f32; 4], Unsupported> {
        Err(Unsupported)
    }
    /// Check whether the slot goal is obstructed.
    fn check_slot_goal(&self, _check: &SlotGoalCheck) -> Result<SlotGoalVerdict, Unsupported> {
        Err(Unsupported)
    }
}

/// The TS3W search over a world view.
pub(crate) struct TsRouteSearch<'a, W: SearchWorld> {
    pub(crate) world: &'a W,
    /// Shared generator seeded from `rdtsc` in TS3W.
    pub(crate) random: &'a mut NativeRandom,
}

/// The first start as a route point.
fn first_start(request: &SearchRequest<'_>) -> Result<RoutePoint, Unsupported> {
    let start = request.starts.first().ok_or(Unsupported)?;
    Ok(RoutePoint {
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
}

impl<W: SearchWorld> TsRouteSearch<'_, W> {
    /// Generate candidates in destination order and return the recorded blocker
    /// (`+0x20`). Each destination (vslot `+0x10`) appends to the accepted and
    /// rejected lists and reports whether it has accepted points. No accepted
    /// point and no blocker gives status 2.
    fn generate(&mut self, request: &SearchRequest<'_>) -> Result<(Candidates, u64), Unsupported> {
        let start = first_start(request)?;
        let options = RouteOptions {
            primary: request.options[0],
            secondary: request.options[1],
        };
        let goal = request.goal;
        self.world.stage("goal.restriction");
        let restriction = self
            .world
            .goal_location(goal, None)?
            .restriction(self.world, goal.trailing_word)?;
        let mut recorded = 0;
        let mut out = Candidates::default();
        for destination in &request.goal.destinations {
            match &destination.shape {
                DestinationShape::Point {
                    position,
                    direction,
                } => {
                    self.world.stage("goal.point");
                    let point = goal_point::PointDestination {
                        tag: destination.tag,
                        weight: destination.weight,
                        position: [position[0], position[1], position[2], 0.0],
                        facing: [direction[0], direction[1], direction[2], 0.0],
                    };
                    out.accepted
                        .push(goal_point::generate(&point, options, self.world)?);
                }
                DestinationShape::Lot { lot_id } => {
                    self.world.stage("goal.lot");
                    out.accepted
                        .extend(goal_lot::generate(*lot_id, options, self.world)?);
                }
                DestinationShape::SlotArray {
                    object_fields,
                    slot_type,
                    flag,
                    slots,
                } => {
                    self.world.stage("goal.slots");
                    let slots = goal_slot::SlotDestination {
                        tag: destination.tag,
                        weight: destination.weight,
                        slots,
                        reference: object_fields[0],
                        object: object_fields[1],
                        slot_type: *slot_type,
                        snap: *flag,
                    };
                    let candidates =
                        goal_slot::generate(&slots, request.path_type, options, self.world)?;
                    out.accepted.extend(candidates.accepted);
                    out.rejected.extend(candidates.rejected);
                    if out.accepted.is_empty() {
                        recorded = candidates.blocker.unwrap_or(recorded);
                    }
                }
                DestinationShape::Radial { .. } => {
                    let context = Radial {
                        options,
                        start: &start,
                        restriction: &restriction,
                    };
                    let candidates = self.radial(request, destination, &context, &mut recorded)?;
                    out.accepted.extend(candidates.accepted);
                    out.rejected.extend(candidates.rejected);
                }
            }
            self.world.world_failure()?;
        }
        if !out.accepted.is_empty() {
            recorded = 0;
        }
        Ok((out, recorded))
    }

    /// Generate one radial range and check every point against its reference.
    fn radial(
        &mut self,
        request: &SearchRequest<'_>,
        destination: &oh_formats::save_native::route::Destination,
        context: &Radial<'_>,
        recorded: &mut u64,
    ) -> Result<Candidates, Unsupported> {
        let DestinationShape::Radial {
            cone_vector,
            center_point,
            target_id,
            facing_preference,
            cone_angle_radians,
            min_radius,
            max_radius,
            preferred_radius,
            preferred_spacing,
            vertical_raycast_offset,
        } = destination.shape
        else {
            return Err(Unsupported);
        };
        self.world.stage("goal.radial.weights");
        let score_weights: [f32; 7] = destination
            .score_function_weights
            .as_slice()
            .try_into()
            .map_err(|_| Unsupported)?;
        self.world.stage("goal.radial");
        let radial = RadialDestination {
            weight: destination.weight,
            score_weights,
            cone_vector: [cone_vector[0], cone_vector[1], cone_vector[2], 0.0],
            center: [center_point[0], center_point[1], center_point[2], 0.0],
            target: target_id,
            facing: facing_preference,
            cone_angle: cone_angle_radians,
            min_radius,
            max_radius,
            preferred_radius,
            spacing: preferred_spacing,
        };
        let candidate_context = CandidateContext {
            path_type: request.path_type,
            options: context.options,
            ignored: &request.filter.leading_lists[1],
            goal_owner: request.goal.trailing_objects[1],
            restriction: context.restriction,
            target: target_id,
            raycast_offset: vertical_raycast_offset,
        };
        let world = self.world;
        let check_failed = std::cell::Cell::new(false);
        let mut check = |reference: &RoutePoint, point: &RoutePoint| {
            world.stage("goal.candidate");
            let result = candidate::check(world, &candidate_context, reference, point, recorded);
            check_failed.set(result.is_err());
            result
        };
        radial::generate(
            &radial,
            context.options,
            context.start,
            world,
            self.random,
            &mut check,
        )
        .inspect_err(|_| {
            // Not a candidate failure: the OpenHood sample bound refused it.
            if !check_failed.get() {
                world.stage("goal.radial.limit");
            }
        })
    }
}

/// What every radial destination of one search shares.
struct Radial<'a> {
    options: RouteOptions,
    start: &'a RoutePoint,
    restriction: &'a LotRestriction,
}

impl<W: SearchWorld> RouteSearch for TsRouteSearch<'_, W> {
    fn start_level(
        &mut self,
        follower: Option<u64>,
        position: [f32; 3],
    ) -> Result<i32, Unsupported> {
        self.world.stage("start.level");
        match follower {
            Some(follower) => self.world.follower_level(follower),
            None => {
                let level = self
                    .world
                    .point_level([position[0], position[1], position[2], 0.0]);
                self.world.world_failure()?;
                Ok(level)
            }
        }
    }

    fn find_goals(&mut self, request: &SearchRequest<'_>) -> Result<GoalSearch, Unsupported> {
        let (generated, recorded) = self.generate(request)?;
        if recorded != 0 {
            self.world.stage("goal.blocker");
            let pose = self.world.object_transform(recorded);
            self.world.world_failure()?;
            if let Some((_, [x, y, z, _])) = pose {
                return Ok(GoalSearch::Blocked {
                    object: recorded,
                    position: [x, y, z],
                });
            }
        }
        // Use rejected points as fallback candidates if none were accepted.
        let (candidates, alternate_start) = if !generated.accepted.is_empty() {
            (generated.accepted, false)
        } else if !generated.rejected.is_empty() {
            (generated.rejected, true)
        } else {
            return Ok(GoalSearch::Rejected { status: 10 });
        };
        let target = if request.options[0] & primary::MAKE_DYNAMIC_OBJECT_ADJUSTMENTS != 0 {
            goal_adjustment::target(request.goal)
        } else {
            None
        };
        if target.is_some() {
            self.world.stage("goal.dynamic");
        }
        let location = self.world.goal_location(request.goal, target)?;
        let start = first_start(request)?;
        let flags = filter::goal_flags(request.goal, &start);
        self.world.stage("goal.filter");
        let filtered =
            filter::filter_goals(self.world, request, flags, &start, &candidates, location)?;
        self.world.world_failure()?;
        Ok(GoalSearch::Found {
            generated: u32::try_from(candidates.len()).unwrap_or(u32::MAX),
            accepted: filtered
                .accepted
                .iter()
                .map(|point| GoalCandidate {
                    position: point.xyz(),
                    direction: [point.facing[0], point.facing[1], point.facing[2]],
                    weight: point.weight,
                    level: point.level,
                    slot_hash: point.slot_hash,
                    tag: point.tag,
                })
                .collect(),
            rejected: filtered
                .rejected
                .iter()
                .map(|point| RejectedCandidate {
                    portal_locked: point.reason == 1,
                })
                .collect(),
            alternate_start,
        })
    }

    fn plan_path(
        &mut self,
        request: &SearchRequest<'_>,
        accepted: &[GoalCandidate],
    ) -> Result<PathPlan, Unsupported> {
        self.world.stage("plan");
        let plan = self.world.plan(request, accepted)?;
        self.world.world_failure()?;
        Ok(plan)
    }
}

/// One blocking record of a failed subpath (vslots `0x160`/`0x164`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct PathBlocker {
    /// Internal blocker kind of the planner.
    pub(crate) kind: u32,
    pub(crate) object: u64,
    /// World X and Z of the block.
    pub(crate) x: f32,
    pub(crate) z: f32,
    pub(crate) level: i32,
}

/// Derive failure status and blocker from the representative subpath's status
/// (vslot `0x20`) and blocking records. Skip the follower's records and take
/// the first recognized kind. Query `height` with
/// `(x, z, level, 1, level >= 0)`.
pub(crate) fn plan_failure(
    path_status: u32,
    follower: u64,
    blockers: &[PathBlocker],
    height: impl Fn(f32, f32, i32, bool) -> f32,
) -> PlanFailure {
    let mut failure = PlanFailure {
        status: match path_status {
            0..=2 => 1,
            4 => 3,
            5 => 4,
            6 => 10,
            7 | 8 => 16,
            _ => 2,
        },
        blocker: 0,
        blocker_type: 0,
        blocker_location: [0.0; 3],
    };
    if failure.status != 16 {
        return failure;
    }
    for blocker in blockers {
        if blocker.object == follower {
            continue;
        }
        let (blocker_type, keeps_object) = match blocker.kind {
            0x14 => (1, true),
            1 | 9 => (3, true),
            4 | 0x15 => (4, false),
            8 => (5, false),
            0xC | 0x17 => (6, false),
            0xE | 0x10 => (7, false),
            _ => continue,
        };
        failure.blocker_type = blocker_type;
        if keeps_object {
            failure.blocker = blocker.object;
        }
        let y = height(blocker.x, blocker.z, blocker.level, blocker.level >= 0);
        failure.blocker_location = [blocker.x, y, blocker.z];
        break;
    }
    failure
}

#[cfg(test)]
mod tests;
