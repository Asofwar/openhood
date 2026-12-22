//! Radial goal checks and lot restrictions.
//!
//! [`check`] compares each ring point and the zero-length candidate to the
//! destination center after any rotation, using the destination level. It
//! applies the pool, platform, level, bridge, water, footprint and visibility
//! rules in order. The result carries a rejection flag and a score factor. If
//! no point is accepted, generation may also report the blocking object
//! recorded at `+0x20`.
//!
//! [`CandidateWorld`] supplies world queries. See
//! `docs/scriptcore/RouteSearch.md`.

use crate::route_plan::Unsupported;

use super::{
    options::{primary, secondary, RouteOptions},
    point::RoutePoint,
    radial::RadialWorld,
};

/// Score factor for another level and radius of the nearby footprint query.
const OTHER_LEVEL_SCORE: f32 = 0.1;
/// Score factor for a goal near a dynamic footprint.
const FOOTPRINT_SCORE: f32 = 0.001;
/// Radius of the footprint coverage test.
const COVER_RADIUS: f32 = 0.123;
/// Half the side of the occupancy square at the goal.
const CELL_MARGIN: f32 = 0.01;
/// Fixed `EndAsBoat` water margins for [`is_shallow_boat_path`] and other
/// paths, respectively.
const BOAT_MARGIN: [f32; 2] = [1.5, 0.75];
/// Deep water margins for path types with any of the `0x70` bits set and for
/// those with none.
const DEEP_MARGIN: [f32; 2] = [1.39, 0.977];
/// Object flags (`+0xD0`) that make an object occupy the goal square.
pub(super) const OCCUPYING_OBJECT: u32 = 0x5_0000;

/// Option bits read here that `options` does not name yet.
mod bits {
    /// `RouteOption.CheckForFootprintsNearGoals`.
    pub(super) const CHECK_FOR_FOOTPRINTS_NEAR_GOALS: u64 = 0x80_0000;
    /// `RouteOption.ForcePhysicsBasedRaycast`.
    pub(super) const FORCE_PHYSICS_BASED_RAYCAST: u64 = 0x200_0000;
    /// `RouteOption.ConstrainGoalsToSingleLevel`.
    pub(super) const CONSTRAIN_GOALS_TO_SINGLE_LEVEL: u64 = 0x400_0000;
    /// `RouteOption.PenalizeGoalsOnDifferentLevels`.
    pub(super) const PENALIZE_GOALS_ON_DIFFERENT_LEVELS: u64 = 0x2000_0000;
    /// `RouteOption.DoLineOfSightCheckUserOverride`.
    pub(super) const DO_LINE_OF_SIGHT_CHECK_USER_OVERRIDE: u64 = 0x1_0000;
    /// `RouteOption.AllowGoalsToLeavePlatforms`.
    pub(super) const ALLOW_GOALS_TO_LEAVE_PLATFORMS: u64 = 0x2_0000_0000;
    /// `RouteOption.DisallowGoalsOnThisPlatform`.
    pub(super) const DISALLOW_GOALS_ON_THIS_PLATFORM: u64 = 0x10_0000_0000;
    /// `RouteOption2.EndAsBoat`.
    pub(super) const END_AS_BOAT: u64 = 0x10;
    /// `RouteOption2.DestinationMustBeOnLand`.
    pub(super) const DESTINATION_MUST_BE_ON_LAND: u64 = 0x100;
}

/// Rejection and score adjustment for a candidate.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct CandidateCheck {
    /// The candidate goes to the rejected list.
    pub(crate) rejected: bool,
    /// Score factor written through the last argument (starts at one).
    pub(crate) score: f32,
}

/// Restrictions from `goal+0x20`. The first trailing object identifies the lot
/// (`+0x38`) and the trailing values list its rooms (`+0x20`).
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct LotRestriction {
    /// `+8`: the goal names a lot.
    pub(crate) active: bool,
    /// Resolved lot (`+4`), or `None` when it is not loaded.
    pub(crate) lot: Option<u64>,
    /// `+9`: the lot is loaded and the room list is not empty.
    pub(crate) rooms_active: bool,
    /// Goal `+0x20`: allowed room ids.
    pub(crate) rooms: Vec<i32>,
    /// Goal `+0x30` (saved trailing word): region kind of the room lookup.
    pub(crate) room_kind: u32,
}

impl LotRestriction {
    /// Resolve the lot in the loaded world and enable the applicable room
    /// restriction.
    pub(crate) fn new<W: CandidateWorld + ?Sized>(
        world: &W,
        lot_id: u64,
        rooms: Vec<i32>,
        room_kind: u32,
    ) -> Result<Self, Unsupported> {
        let active = lot_id != 0;
        let lot = if active {
            world.lot_by_id(lot_id)?
        } else {
            None
        };
        Ok(Self {
            active,
            lot,
            rooms_active: lot.is_some() && !rooms.is_empty(),
            rooms,
            room_kind,
        })
    }

    /// Check the lot and room restrictions. Levels outside `-4..=12` never
    /// pass.
    pub(crate) fn admits<W: CandidateWorld + ?Sized>(
        &self,
        world: &W,
        point: &RoutePoint,
    ) -> Result<bool, Unsupported> {
        Ok(self.refusal(world, point)?.is_none())
    }

    /// The restriction that turns the point down.
    pub(crate) fn refusal<W: CandidateWorld + ?Sized>(
        &self,
        world: &W,
        point: &RoutePoint,
    ) -> Result<Option<Refusal>, Unsupported> {
        if !(-4..=12).contains(&point.level) {
            return Ok(Some(Refusal::Level));
        }
        if !self.active {
            return Ok(None);
        }
        let here = world.lot_at(point.position[0], point.position[2]);
        if here != self.lot {
            return Ok(Some(Refusal::Lot(here)));
        }
        match (self.rooms_active, self.lot) {
            // When rooms are listed for a loaded lot, compare the sign-extended
            // room number.
            (true, Some(lot)) => {
                let room = world.lot_room(lot, point.level, point, self.room_kind)?;
                let room = i32::from(room as i16);
                Ok((!self.rooms.contains(&room)).then_some(Refusal::Room(room)))
            }
            _ => Ok(None),
        }
    }
}

/// What turned a goal down, for the route trace.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Refusal {
    /// The level is outside `-4..=12`.
    Level,
    /// The goal list names another lot. This one is under the point.
    Lot(Option<u64>),
    /// The goal list names other rooms of the lot. The point is in this one.
    Room(i32),
    /// The start has another land code.
    Land,
    /// Below the ground without a basement or a pool.
    Underground,
    /// In a pool that the options do not let the follower leave.
    Pool,
    /// The lot's portals do not connect these graph nodes.
    Disconnected {
        lot: u64,
        from: u16,
        to: u16,
        locked: bool,
    },
    People,
    /// Inside a footprint of this object.
    Footprint(u64),
    Road,
    Bridge,
}

/// What the candidate test knows besides the two points.
#[derive(Clone, Copy, Debug)]
pub(crate) struct CandidateContext<'a> {
    /// Path type of the route (`Route+0x3C`), the first argument.
    pub(crate) path_type: u32,
    /// Option banks of the route filter.
    pub(crate) options: RouteOptions,
    /// Owners ignored by the filter (`+0x38`).
    pub(crate) ignored: &'a [u64],
    /// Goal `+0x40` (saved as the second trailing object): the object the
    /// goal belongs to; its footprints never block.
    pub(crate) goal_owner: u64,
    /// Lot and room restrictions of the goal.
    pub(crate) restriction: &'a LotRestriction,
    /// Destination `+0x50`: target object of the raycast.
    pub(crate) target: u64,
    /// Destination `+0x70`: height added to the candidate for the raycast.
    pub(crate) raycast_offset: f32,
}

/// World queries of the candidate test and the goal filter.
///
/// `lot` arguments are keys returned by [`RadialWorld::lot_at`] or
/// [`CandidateWorld::lot_by_id`]; a key must identify the lot as its id
/// (`+0x48`) does. Footprint arguments are handles the footprint queries
/// return. Every method defaults to [`Unsupported`], so a world answers only
/// what it really implements.
pub(crate) trait CandidateWorld: RadialWorld {
    /// Look up a loaded lot by ID with lookup flag 0.
    fn lot_by_id(&self, _lot_id: u64) -> Result<Option<u64>, Unsupported> {
        Err(Unsupported)
    }
    /// Region of the lot-local point on the specified level, using `lot+0x298`,
    /// `kind` and flag 1.
    fn lot_room(
        &self,
        _lot: u64,
        _level: i32,
        _point: &RoutePoint,
        _kind: u32,
    ) -> Result<u16, Unsupported> {
        Err(Unsupported)
    }
    /// Whether the lot satisfies `lot+0x408 == 1 && lot+0x40C == 0x50`.
    fn special_lot(&self, _lot: u64) -> Result<bool, Unsupported> {
        Err(Unsupported)
    }
    /// Check that the local floor tile is inside the lot and in a pool (pool
    /// query with no output tile and flag 1).
    fn lot_tile_test(&self, _lot: u64, _point: &RoutePoint) -> Result<bool, Unsupported> {
        Err(Unsupported)
    }
    /// Test for a platform at the given world coordinates and level.
    fn on_platform(&self, _lot: u64, _x: f32, _z: f32, _level: i32) -> Result<bool, Unsupported> {
        Err(Unsupported)
    }
    /// Platform ID from `lot+0x298` using the nearest floor tile, definition 3
    /// and flag 1.
    fn platform_id(&self, _lot: u64, _point: &RoutePoint) -> Result<u16, Unsupported> {
        Err(Unsupported)
    }
    /// Whether the bridge layer exists (`[world+0x5C] != 0`).
    fn bridge_layer(&self) -> Result<bool, Unsupported> {
        Err(Unsupported)
    }
    /// Test for a deck in `[world+0x5C]` at X/Z with arguments
    /// `1, 0, null, null, 0`.
    fn bridge_at(&self, _x: f32, _z: f32) -> Result<bool, Unsupported> {
        Err(Unsupported)
    }
    /// Ground height for X/Z and level with flags `1, 0, 0, 0, 0, 1`, rounded
    /// to `f32`.
    fn terrain_height(&self, _x: f32, _z: f32, _level: i32) -> Result<f32, Unsupported> {
        Err(Unsupported)
    }
    /// Diagnostics: the part of the candidate check that was refused.
    fn refused_in(&self, _part: &'static str) {}
    /// Check for deep water at X/Z on the planner's grid (`+0x14`).
    fn deep_water_at(&self, _x: f32, _z: f32) -> Result<bool, Unsupported> {
        Err(Unsupported)
    }
    /// Cell index of the world position on the same water grid.
    fn deep_water_cell(&self, _x: f32, _y: f32, _z: f32) -> Result<u32, Unsupported> {
        Err(Unsupported)
    }
    /// Test water-grid passage with arguments `(0, cell, path_type, 0)`.
    fn deep_water_cell_open(&self, _cell: u32, _path_type: u32) -> Result<bool, Unsupported> {
        Err(Unsupported)
    }
    /// Surface height (`+0x218`) of the first pond under the point with bridge
    /// exclusion 0, or `None`.
    fn pond_level_at(&self, _x: f32, _z: f32) -> Result<Option<f32>, Unsupported> {
        Err(Unsupported)
    }
    /// Whether a routing host exists (handle `!= 0`).
    fn routing_host_present(&self) -> Result<bool, Unsupported> {
        Err(Unsupported)
    }
    /// Whether the host has a lot routing world (handle `!= 0`).
    fn lot_routing_present(&self) -> Result<bool, Unsupported> {
        Err(Unsupported)
    }
    /// Test a world obstacle at X/Z and level for this owner and path type.
    /// `ignored` lists owners excluded by the filter.
    fn route_obstacle_at(
        &self,
        _position: (f32, f32, i32),
        _ignored: &[u64],
        _owner: u64,
        _path_type: u32,
    ) -> Result<bool, Unsupported> {
        Err(Unsupported)
    }
    /// Query nearby footprints with the supplied radius, flag 0 and path type.
    /// A failed query gives `None`. Skip null entries.
    fn footprints_near(
        &self,
        _point: &RoutePoint,
        _radius: f32,
        _path_type: u32,
    ) -> Result<Option<Vec<u64>>, Unsupported> {
        Err(Unsupported)
    }
    /// Query footprints along the segment with flag 1, the path type and radius
    /// 0.0001. A failed query gives `None`. Skip null entries.
    fn footprints_between(
        &self,
        _from: &RoutePoint,
        _to: &RoutePoint,
        _path_type: u32,
    ) -> Result<Option<Vec<u64>>, Unsupported> {
        Err(Unsupported)
    }
    /// Footprint vslot `4`: owner id.
    fn footprint_id(&self, _footprint: u64) -> Result<u64, Unsupported> {
        Err(Unsupported)
    }
    /// Footprint vslot `8`: kind.
    fn footprint_kind(&self, _footprint: u64) -> Result<u32, Unsupported> {
        Err(Unsupported)
    }
    /// Footprint vslot `0x1C(0)`.
    fn footprint_flag(&self, _footprint: u64) -> Result<bool, Unsupported> {
        Err(Unsupported)
    }
    /// Owner object (footprint `-4`) vslot `0x84`: id.
    fn footprint_owner_id(&self, _footprint: u64) -> Result<u64, Unsupported> {
        Err(Unsupported)
    }
    /// Owner object vslot `0xC0`.
    fn footprint_owner_c0(&self, _footprint: u64) -> Result<bool, Unsupported> {
        Err(Unsupported)
    }
    /// Owner object vslot `0x5C`.
    fn footprint_owner_5c(&self, _footprint: u64) -> Result<bool, Unsupported> {
        Err(Unsupported)
    }
    /// Whether the owner's class from vslot 8 for group 0 allows passage.
    fn footprint_owner_traversable(&self, _footprint: u64) -> Result<bool, Unsupported> {
        Err(Unsupported)
    }
    /// Owner object vslot `0xD4(x, z, radius, 0)` with a lot-local point.
    fn footprint_owner_covers(
        &self,
        _footprint: u64,
        _x: f32,
        _z: f32,
        _radius: f32,
    ) -> Result<bool, Unsupported> {
        Err(Unsupported)
    }
    /// Owner object `(+0x18 & +0x1C) == 0xFFFFFFFF`.
    fn footprint_owner_unbound(&self, _footprint: u64) -> Result<bool, Unsupported> {
        Err(Unsupported)
    }
    /// Owner object vslot `0`: number of parts.
    fn footprint_owner_parts(&self, _footprint: u64) -> Result<u32, Unsupported> {
        Err(Unsupported)
    }
    /// Owner object vslot `0xB8(part, &point)` with a lot-local point.
    fn footprint_owner_part_contains(
        &self,
        _footprint: u64,
        _part: u32,
        _point: [f32; 4],
    ) -> Result<bool, Unsupported> {
        Err(Unsupported)
    }
    /// Transform the world point to lot-local coordinates.
    fn lot_local(&self, _lot: u64, _point: [f32; 4]) -> Result<[f32; 4], Unsupported> {
        Err(Unsupported)
    }
    /// Cast toward the target with flag 0 and the ignore list. Return true for
    /// a clear ray, otherwise the hit object (zero if unknown).
    fn physics_raycast(
        &self,
        _from: [f32; 4],
        _target: u64,
        _ignored: &[u64],
    ) -> Result<(bool, u64), Unsupported> {
        Err(Unsupported)
    }
    /// First two coordinates of the nearest tile, starting with `(-1, -1, 0)`.
    fn lot_cell(&self, _lot: u64, _point: &RoutePoint) -> Result<[f32; 2], Unsupported> {
        Err(Unsupported)
    }
    /// Query the polygon at the given level with flags `0, 0`. Return `+0xD0`
    /// flags of existing objects. Only occupying categories matter.
    fn lot_object_flags(
        &self,
        _lot: u64,
        _polygon: &[[f32; 2]; 4],
        _level: i32,
    ) -> Result<Vec<u32>, Unsupported> {
        Err(Unsupported)
    }
}

/// Boat and swimmer families selected by `path_type & 0xCF00`.
pub(crate) fn is_water_path(masked: u32) -> bool {
    matches!(
        masked,
        0xC00 | 0xD00 | 0xE00 | 0xF00 | 0x4100 | 0x4200 | 0x4300 | 0x4500 | 0x4600
    )
}

/// Shallow boat families selected by `path_type & 0xCF00`.
pub(crate) fn is_shallow_boat_path(masked: u32) -> bool {
    matches!(masked, 0x4100 | 0x4200 | 0x4300)
}

/// Connectivity node for the room. Positive IDs add `0x10`, room zero uses
/// `level + 4`, negative rooms have no node (`0xFFFF`).
pub(crate) fn room_node(room: u16, level: i32) -> u16 {
    let signed = room as i16;
    if signed > 0 {
        room.wrapping_add(0x10)
    } else if signed == 0 {
        level.wrapping_add(4) as u16
    } else {
        0xFFFF
    }
}

/// Result of a footprint entry in one of the footprint loops.
enum Footprint {
    Skip,
    Reject,
}

/// Compare `candidate` with `reference`, the destination center at the
/// destination level with weight 1. The test may set or clear the generation
/// result's blocking object (`recorded` at `+0x20`).
pub(crate) fn check<W: CandidateWorld + ?Sized>(
    world: &W,
    context: &CandidateContext<'_>,
    reference: &RoutePoint,
    candidate: &RoutePoint,
    recorded: &mut u64,
) -> Result<CandidateCheck, Unsupported> {
    Check {
        world,
        context,
        reference,
        candidate,
        recorded,
        score: 1.0,
        path_type: context.path_type,
    }
    .run()
}

struct Check<'a, W: CandidateWorld + ?Sized> {
    world: &'a W,
    context: &'a CandidateContext<'a>,
    reference: &'a RoutePoint,
    candidate: &'a RoutePoint,
    recorded: &'a mut u64,
    score: f32,
    /// Initial path type. A boat destination can replace it for footprint
    /// checks.
    path_type: u32,
}

/// The lot under a point, `None` for none.
fn lot_under<W: RadialWorld + ?Sized>(world: &W, point: &RoutePoint) -> Option<u64> {
    world.lot_at(point.position[0], point.position[2])
}

impl<W: CandidateWorld + ?Sized> Check<'_, W> {
    fn result(&self, rejected: bool) -> Result<CandidateCheck, Unsupported> {
        Ok(CandidateCheck {
            rejected,
            score: self.score,
        })
    }

    fn primary(&self, mask: u64) -> bool {
        self.context.options.primary(mask)
    }

    fn secondary(&self, mask: u64) -> bool {
        self.context.options.secondary(mask)
    }

    fn tile_test(&self, lot: Option<u64>, point: &RoutePoint) -> Result<bool, Unsupported> {
        match lot {
            Some(lot) => self.world.lot_tile_test(lot, point),
            None => Ok(false),
        }
    }

    fn platform(&self, lot: Option<u64>, point: &RoutePoint) -> Result<bool, Unsupported> {
        match lot {
            Some(lot) => {
                self.world
                    .on_platform(lot, point.position[0], point.position[2], point.level)
            }
            None => Ok(false),
        }
    }

    fn special(&self, lot: Option<u64>) -> Result<bool, Unsupported> {
        match lot {
            Some(lot) => self.world.special_lot(lot),
            None => Ok(false),
        }
    }

    fn run(mut self) -> Result<CandidateCheck, Unsupported> {
        let world = self.world;
        let reference = self.reference;
        let candidate = self.candidate;

        // Check whether the goal leaves the reference pool.
        if candidate.level > reference.level {
            let lot = lot_under(world, reference);
            if !self.primary(primary::ALLOW_GOALS_TO_LEAVE_POOLS) {
                return self.result(true);
            }
            if candidate.level != 0 && !self.tile_test(lot, reference)? {
                return self.result(true);
            }
        } else if candidate.level == reference.level {
            let lot = lot_under(world, reference);
            if !self.primary(primary::ALLOW_GOALS_TO_LEAVE_POOLS)
                && self.tile_test(lot, reference)?
                && !self.tile_test(lot, candidate)?
            {
                return self.result(true);
            }
        }

        // Exclude the reference platform when requested.
        if self.primary(bits::DISALLOW_GOALS_ON_THIS_PLATFORM) {
            let lot = lot_under(world, reference);
            if self.platform(lot, reference)? && self.platform(lot, candidate)? {
                // Both tests passed, so the lot exists.
                let lot = lot.ok_or(Unsupported)?;
                if world.platform_id(lot, reference)? == world.platform_id(lot, candidate)? {
                    return self.result(true);
                }
            }
        }
        if !self.primary(bits::ALLOW_GOALS_TO_LEAVE_PLATFORMS)
            && !self.primary(bits::DISALLOW_GOALS_ON_THIS_PLATFORM)
        {
            let lot = lot_under(world, reference);
            if self.platform(lot, reference)? && !self.platform(lot, candidate)? {
                return self.result(true);
            }
        }

        // Keep the candidate on the reference level.
        if self.primary(bits::CONSTRAIN_GOALS_TO_SINGLE_LEVEL) && self.single_level()? {
            return self.result(true);
        }

        // Penalize a different level or platform state.
        if self.primary(bits::PENALIZE_GOALS_ON_DIFFERENT_LEVELS) {
            if candidate.level != reference.level {
                self.score = OTHER_LEVEL_SCORE;
            }
            let lot = lot_under(world, reference);
            if self.platform(lot, candidate)? != self.platform(lot, reference)?
                && !self.primary(bits::DISALLOW_GOALS_ON_THIS_PLATFORM)
                && !self.primary(bits::ALLOW_GOALS_TO_LEAVE_PLATFORMS)
            {
                self.score = OTHER_LEVEL_SCORE;
            }
        }

        // Both points must agree on bridge coverage.
        if world.bridge_layer()? {
            let at_reference = world.bridge_at(reference.position[0], reference.position[2])?;
            let at_candidate = world.bridge_at(candidate.position[0], candidate.position[2])?;
            if at_reference != at_candidate {
                return self.result(true);
            }
        }

        // Use the masked family for water and boat rules.
        let masked = self.path_type & 0xCF00;
        let water_path = is_water_path(masked);
        let mut underwater = false;
        let refused_in = |part| move |_: &Unsupported| world.refused_in(part);
        if let Some(rejected) = self
            .water(masked, water_path, &mut underwater)
            .inspect_err(refused_in("candidate.water"))?
        {
            return self.result(rejected);
        }

        // Check nearby footprints before testing the sight line.
        if self.primary(bits::CHECK_FOR_FOOTPRINTS_NEAR_GOALS) {
            if self.secondary(bits::END_AS_BOAT) && !water_path {
                self.path_type = 0xE00;
            }
            let refused = refused_in("candidate.footprints_near");
            if let Some(footprints) = world
                .footprints_near(candidate, OTHER_LEVEL_SCORE, self.path_type)
                .inspect_err(refused)?
            {
                for footprint in footprints {
                    if let Footprint::Reject = self
                        .near_footprint(footprint, water_path, underwater)
                        .inspect_err(refused)?
                    {
                        return self.result(true);
                    }
                }
            }
        }

        // Test the segment from the reference to the goal.
        if self.primary(bits::DO_LINE_OF_SIGHT_CHECK_USER_OVERRIDE) {
            let mut end = *candidate;
            end.level = reference.level;
            let refused = refused_in("candidate.footprints_between");
            if let Some(footprints) = world
                .footprints_between(reference, &end, self.path_type)
                .inspect_err(refused)?
            {
                for footprint in footprints {
                    if let Footprint::Reject = self
                        .sight_footprint(footprint, water_path, underwater)
                        .inspect_err(refused)?
                    {
                        return self.result(true);
                    }
                }
            }
        }

        // Cast a physics ray toward the target.
        if self.primary(bits::FORCE_PHYSICS_BASED_RAYCAST)
            && self.context.restriction.admits(world, candidate)?
        {
            let offset = [0.0, self.context.raycast_offset, 0.0, 0.0];
            let from: [f32; 4] =
                std::array::from_fn(|lane| offset[lane] + candidate.position[lane]);
            let (clear, hit) =
                world.physics_raycast(from, self.context.target, self.context.ignored)?;
            if !clear {
                if hit != 0 && *self.recorded == 0 && world.object_exists(hit) {
                    *self.recorded = hit;
                }
                return self.result(true);
            }
        }

        // Check occupancy of the goal square on the reference lot.
        let Some(lot) = lot_under(world, reference) else {
            return self.result(false);
        };
        let [x, z] = world.lot_cell(lot, candidate)?;
        let square = [
            [x - CELL_MARGIN, z - CELL_MARGIN],
            [x - CELL_MARGIN, z + CELL_MARGIN],
            [x + CELL_MARGIN, z + CELL_MARGIN],
            [x + CELL_MARGIN, z - CELL_MARGIN],
        ];
        let occupied = world
            .lot_object_flags(lot, &square, candidate.level)?
            .iter()
            .any(|flags| flags & OCCUPYING_OBJECT != 0);
        self.result(occupied)
    }

    /// Return true if the one-level restriction rejects the candidate.
    fn single_level(&self) -> Result<bool, Unsupported> {
        let world = self.world;
        let reference = self.reference;
        let candidate = self.candidate;
        let lot_reference = lot_under(world, reference);
        let lot_candidate = lot_under(world, candidate);
        let (reference_level, candidate_level) = (reference.level, candidate.level);
        // A step between the ground (0) and the first floor of a special lot
        // counts as one level when the other point lies off the lots.
        let one_level = (reference_level == 1
            && candidate_level == 0
            && lot_reference.is_some()
            && self.special(lot_reference)?
            && lot_candidate.is_none())
            || (candidate_level == 1
                && reference_level == 0
                && lot_candidate.is_some()
                && self.special(lot_candidate)?
                && lot_reference.is_none());
        if !one_level {
            // Leaving a special lot at level zero is forbidden even when both
            // levels match.
            if reference_level == 0
                && candidate_level == 0
                && lot_reference.is_some()
                && self.special(lot_reference)?
                && lot_candidate.is_none()
            {
                return Ok(true);
            }
            if candidate_level != reference_level {
                return Ok(true);
            }
        }
        // Resolve both platform states on the reference lot.
        let on_candidate = self.platform(lot_reference, candidate)?;
        let on_reference = self.platform(lot_reference, reference)?;
        Ok(on_candidate != on_reference
            && !self.primary(bits::DISALLOW_GOALS_ON_THIS_PLATFORM)
            && !self.primary(bits::ALLOW_GOALS_TO_LEAVE_PLATFORMS))
    }

    /// Water checks return `Some(true)` for rejection and `None` to continue.
    fn water(
        &self,
        masked: u32,
        water_path: bool,
        underwater: &mut bool,
    ) -> Result<Option<bool>, Unsupported> {
        let world = self.world;
        let candidate = self.candidate;
        let [x, y, z, _] = candidate.position;
        let end_as_boat = self.secondary(bits::END_AS_BOAT);
        let deep_water = self.secondary(secondary::DESTINATION_MUST_BE_IN_DEEP_WATER);
        let on_land = self.secondary(bits::DESTINATION_MUST_BE_ON_LAND);
        let no_land = self.secondary(secondary::DISABLE_PLANNING_ON_LAND);
        let boat = deep_water || end_as_boat || on_land || no_land;
        if !boat && !water_path {
            return Ok(None);
        }
        // The water check needs a world. Searches run with one loaded.
        let lot_reference = lot_under(world, self.reference);
        // The first floor of a special lot counts as covered by water.
        let mut covered =
            lot_reference.is_some() && self.special(lot_reference)? && candidate.level == 1;
        let height = world.terrain_height(x, z, candidate.level)?;
        let water = world.water_height();
        *underwater = water >= height || covered;
        if boat {
            let high = y - 1.0 > water;
            if lot_reference.is_none() {
                if world.deep_water_at(x, z)? {
                    if on_land && !high {
                        return Ok(Some(true));
                    }
                } else if end_as_boat || deep_water || no_land {
                    return Ok(Some(true));
                }
            }
            let cell = world.deep_water_cell(x, y, z)?;
            if !on_land && !world.deep_water_cell_open(cell, masked)? {
                return Ok(Some(true));
            }
            let margin = if end_as_boat {
                BOAT_MARGIN[usize::from(!is_shallow_boat_path(masked))]
            } else if deep_water {
                DEEP_MARGIN[usize::from(self.path_type & 0x70 == 0)]
            } else {
                0.0
            };
            if *underwater {
                if on_land && !high {
                    return Ok(Some(true));
                }
            } else if no_land {
                return Ok(Some(true));
            }
            covered = water - margin >= height || covered;
            let mut pond = false;
            if !*underwater {
                if let Some(level) = world.pond_level_at(x, z)? {
                    pond = level - margin > height;
                }
            }
            if !covered && !pond {
                if end_as_boat || deep_water {
                    return Ok(Some(true));
                }
                return Ok(None);
            }
        }
        // Off-lot boat goals must be clear of routing obstacles.
        if (deep_water || end_as_boat)
            && lot_under(world, candidate).is_none()
            && world.lot_routing_present()?
            && world.route_obstacle_at(
                (x, z, candidate.level),
                self.context.ignored,
                self.context.goal_owner,
                self.path_type,
            )?
        {
            return Ok(Some(true));
        }
        Ok(None)
    }

    /// Evaluate one footprint near the goal.
    fn near_footprint(
        &mut self,
        footprint: u64,
        water_path: bool,
        underwater: bool,
    ) -> Result<Footprint, Unsupported> {
        let world = self.world;
        let candidate = self.candidate;
        let id = world.footprint_owner_id(footprint)?;
        if id == self.context.goal_owner
            || id == self.context.target
            || self.context.ignored.contains(&id)
        {
            return Ok(Footprint::Skip);
        }
        match world.footprint_kind(footprint)? {
            1 => {
                if id == 0 || !world.object_exists(id) {
                    return Ok(Footprint::Skip);
                }
                if world.footprint_owner_c0(footprint)? {
                    if world.footprint_owner_traversable(footprint)? {
                        return Ok(Footprint::Skip);
                    }
                    let Some(lot) = lot_under(world, candidate) else {
                        return Ok(Footprint::Skip);
                    };
                    let local = world.lot_local(lot, candidate.position)?;
                    if world.footprint_owner_covers(footprint, local[0], local[2], COVER_RADIUS)? {
                        if *self.recorded == 0 {
                            *self.recorded = id;
                        }
                        return Ok(Footprint::Reject);
                    }
                } else if world.footprint_owner_5c(footprint)?
                    && !world.footprint_owner_traversable(footprint)?
                {
                    return Ok(Footprint::Reject);
                }
                self.score = FOOTPRINT_SCORE;
                Ok(Footprint::Skip)
            }
            9 | 0x14 => {
                if id != 0 && *self.recorded == 0 && world.object_exists(id) {
                    *self.recorded = id;
                }
                self.blocking(footprint, water_path, underwater)
            }
            2 | 0xC | 0xD | 0x11 | 0x17 => self.blocking(footprint, water_path, underwater),
            _ => Ok(Footprint::Skip),
        }
    }

    /// Evaluate one footprint on the sight line.
    fn sight_footprint(
        &mut self,
        footprint: u64,
        water_path: bool,
        underwater: bool,
    ) -> Result<Footprint, Unsupported> {
        let id = self.world.footprint_id(footprint)?;
        if id == self.context.goal_owner || self.context.ignored.contains(&id) {
            return Ok(Footprint::Skip);
        }
        match self.world.footprint_kind(footprint)? {
            2 | 4 | 9 | 0xC | 0xD | 0x11 | 0x15 | 0x17 => {
                self.blocking(footprint, water_path, underwater)
            }
            _ => Ok(Footprint::Skip),
        }
    }

    /// Blocking footprints can pass only for water routes above water. Passing
    /// clears the recorded blocker.
    fn blocking(
        &mut self,
        footprint: u64,
        water_path: bool,
        underwater: bool,
    ) -> Result<Footprint, Unsupported> {
        if !water_path
            || underwater
            || !self.world.footprint_owner_5c(footprint)?
            || self.world.footprint_owner_unbound(footprint)?
        {
            return Ok(Footprint::Reject);
        }
        *self.recorded = 0;
        Ok(Footprint::Skip)
    }
}

#[cfg(test)]
mod tests;
