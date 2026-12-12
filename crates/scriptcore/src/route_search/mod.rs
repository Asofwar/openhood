//! TS3W 1.67.2 route search behind the replan frame of `route_plan`.
//!
//! `route_plan` ports the replan core `0x7606E0` and asks [`RouteSearch`]
//! for three things: the start level (`0x74BE50`), the goal candidates
//! (`0x751FF0` -> `0x74FCC0` -> `0x75C2D0`) and the path (`0x82C6E0`, failure
//! details `0x752620`). [`TsRouteSearch`] answers them as TS3W does for the
//! parts that are ported and returns [`Unsupported`] for every part that is
//! not, so a caller never sees an approximated answer:
//!
//! * ported: radial range destinations (`0x75BE60`, `0x75B610`, `0x75AFA0`),
//!   their score functions and random source (`0x74F760`, `0x74F8E0`,
//!   `0x4FAA70`), point, lot and slot array destinations (`0x759560`,
//!   `0x74FB00`, `0x7596E0`), the collection and fallback of `0x751FF0`, the
//!   option tests (`0x81C880`) and the failure mapping of `0x752620`;
//! * behind [`SearchWorld`]: the world queries, answered over the saved world
//!   by [`world::SavedSearchWorld`] where OpenHood has the data;
//! * not yet ported: the candidate test `0x759B20`, the goal filter
//!   `0x74FCC0`/`0x75C2D0`, the planner `0x82C6E0`, the routing surface
//!   `0xC6A540`, the lot goal points `0x63D880` and the slot test `0x831530`.
//!
//! The Russian specification is `docs/scriptcore/RouteSearch.md`.

// Nothing outside the tests drives the search until a world view exists.
#![allow(dead_code)]

pub(crate) mod goal_lot;
pub(crate) mod goal_point;
pub(crate) mod goal_slot;
pub(crate) mod options;
pub(crate) mod planner;
pub(crate) mod point;
pub(crate) mod radial;
pub(crate) mod scoring;
pub(crate) mod world;
pub(crate) mod world_lot;
pub(crate) mod world_lot_goals;
pub(crate) mod world_portals;
pub(crate) mod world_space;

use oh_formats::save_native::route::DestinationShape;

use crate::route_plan::{
    GoalCandidate, GoalSearch, PathPlan, PlanFailure, RejectedCandidate, RouteSearch,
    SearchRequest, Unsupported,
};
use goal_lot::LotGoalPoints;
use goal_slot::{SlotGoalCheck, SlotGoalVerdict};
use options::RouteOptions;
use point::RoutePoint;
use radial::{Candidates, RadialDestination, RadialWorld};
use scoring::NativeRandom;

/// Goal candidates after the filter `0x75C2D0`.
#[derive(Debug, Default, PartialEq)]
pub(crate) struct FilteredGoals {
    pub(crate) accepted: Vec<RoutePoint>,
    pub(crate) rejected: Vec<RoutePoint>,
}

/// The world and the stages of the search that are not ported yet.
pub(crate) trait SearchWorld: RadialWorld {
    /// `0x74BFB0`: level of the follower object.
    fn follower_level(&self, follower: u64) -> Result<i32, Unsupported>;
    /// `0x74FCC0` and `0x75C2D0`: goal flags and the goal filter.
    fn filter_goals(
        &self,
        request: &SearchRequest<'_>,
        candidates: &[RoutePoint],
    ) -> Result<FilteredGoals, Unsupported>;
    /// `0x82C6E0` with the failure details of `0x752620`.
    fn plan(
        &self,
        request: &SearchRequest<'_>,
        accepted: &[GoalCandidate],
    ) -> Result<PathPlan, Unsupported>;
    /// Reports, once, that an infallible [`RadialWorld`] query could not
    /// answer as TS3W does since the last call.
    fn world_failure(&self) -> Result<(), Unsupported> {
        Ok(())
    }
    /// `0xB01390(lot, position, null, 1)`: the point lies in a pool of the lot.
    fn lot_point_in_pool(&self, _lot: u64, _position: [f32; 4]) -> Result<bool, Unsupported> {
        Err(Unsupported)
    }
    /// `Lot+0x408 == 1 && Lot+0x40C == 0x50`.
    fn lot_is_special(&self, _lot: u64) -> Result<bool, Unsupported> {
        Err(Unsupported)
    }
    /// `0xC6A250(x, z, 0, 1, 0, 0, 0, 0, 1)`: the ground height on level 0.
    fn ground_height(&self, _x: f32, _z: f32) -> Result<f32, Unsupported> {
        Err(Unsupported)
    }
    /// `0xC62D40`, `0x8292D0`, `0x829C00` and `0x63D880(lot, .., on_land)`:
    /// the goal points of a lot, `None` without the lot or its graph.
    fn lot_goal_points(
        &self,
        _lot: u64,
        _on_land: bool,
    ) -> Result<Option<LotGoalPoints>, Unsupported> {
        Err(Unsupported)
    }
    /// `0x935770(0x11E9114)`: the object has the slot component.
    fn has_slots(&self, _object: u64) -> Result<bool, Unsupported> {
        Err(Unsupported)
    }
    /// `0x951420` and slot vslot `0x14`: the object-space matrix of a slot,
    /// `None` without the slot or with its flag bit 0.
    fn slot_matrix(&self, _object: u64, _slot: u32) -> Result<Option<[[f32; 4]; 4]>, Unsupported> {
        Err(Unsupported)
    }
    /// `0x76F0A0(point, object, slot_type, 0)`.
    fn snap_slot_point(
        &self,
        _point: [f32; 4],
        _object: u64,
        _slot_type: u32,
    ) -> Result<[f32; 4], Unsupported> {
        Err(Unsupported)
    }
    /// `0x831530`: the slot test.
    fn check_slot_goal(&self, _check: &SlotGoalCheck) -> Result<SlotGoalVerdict, Unsupported> {
        Err(Unsupported)
    }
}

/// The TS3W search over a world view.
pub(crate) struct TsRouteSearch<'a, W: SearchWorld> {
    pub(crate) world: &'a W,
    /// The generator at `0x11D41B8`; TS3W seeds it from `rdtsc`.
    pub(crate) random: NativeRandom,
}

impl<W: SearchWorld> TsRouteSearch<'_, W> {
    /// `0x751FF0`: candidates of every destination, in goal order.
    ///
    /// The destination vslot `+0x10` appends to the shared accepted and
    /// rejected lists and answers whether its accepted list is non-empty.
    /// With no accepted candidate and no object recorded in the result
    /// (radial destinations never record one) the answer is status 2.
    fn generate(&mut self, request: &SearchRequest<'_>) -> Result<Candidates, Unsupported> {
        let start = request.starts.first().ok_or(Unsupported)?;
        let start = RoutePoint {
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
        };
        let options = RouteOptions {
            primary: request.options[0],
            secondary: request.options[1],
        };
        let mut out = Candidates::default();
        // The last blocker a slot array destination recorded (`+0x20`).
        let mut blocker = None;
        for destination in &request.goal.destinations {
            match &destination.shape {
                DestinationShape::Point {
                    position,
                    direction,
                } => {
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
                    out.accepted
                        .extend(goal_lot::generate(*lot_id, options, self.world)?);
                }
                DestinationShape::SlotArray {
                    object_fields,
                    slot_type,
                    flag,
                    slots,
                } => {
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
                    blocker = candidates.blocker.or(blocker);
                }
                DestinationShape::Radial { .. } => {
                    let candidates = self.radial(destination, options, &start)?;
                    out.accepted.extend(candidates.accepted);
                    out.rejected.extend(candidates.rejected);
                }
            }
            self.world.world_failure()?;
        }
        // With no accepted candidate a recorded blocker becomes status 0x10
        // with blocker type 3 at its position, which the frame cannot carry.
        if out.accepted.is_empty() && blocker.is_some() {
            return Err(Unsupported);
        }
        Ok(out)
    }

    /// `0x75BE60` for one radial range destination.
    fn radial(
        &mut self,
        destination: &oh_formats::save_native::route::Destination,
        options: RouteOptions,
        start: &RoutePoint,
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
            ..
        } = destination.shape
        else {
            return Err(Unsupported);
        };
        let score_weights: [f32; 7] = destination
            .score_function_weights
            .as_slice()
            .try_into()
            .map_err(|_| Unsupported)?;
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
        radial::generate(&radial, options, start, self.world, &mut self.random)
    }
}

impl<W: SearchWorld> RouteSearch for TsRouteSearch<'_, W> {
    fn start_level(
        &mut self,
        follower: Option<u64>,
        position: [f32; 3],
    ) -> Result<i32, Unsupported> {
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
        let generated = self.generate(request)?;
        // `0x7606E0` swaps in the rejected list when nothing was accepted.
        let (candidates, alternate_start) = if !generated.accepted.is_empty() {
            (generated.accepted, false)
        } else if !generated.rejected.is_empty() {
            (generated.rejected, true)
        } else {
            return Ok(GoalSearch::Rejected { status: 10 });
        };
        let filtered = self.world.filter_goals(request, &candidates)?;
        Ok(GoalSearch::Found {
            generated: u32::try_from(candidates.len()).unwrap_or(u32::MAX),
            accepted: filtered
                .accepted
                .iter()
                .map(|point| GoalCandidate {
                    position: point.xyz(),
                    direction: [point.facing[0], point.facing[1], point.facing[2]],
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
        self.world.plan(request, accepted)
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

/// `0x752620`: result status and blocker of a failed plan from the status of
/// the representative subpath (vslot `0x20`) and its blocking records.
///
/// `height` is `0x74A8F0(x, z, level, 1, level >= 0)`; the first record whose
/// kind is known decides the blocker, records of the follower are skipped.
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
