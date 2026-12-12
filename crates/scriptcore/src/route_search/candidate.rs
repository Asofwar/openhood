//! The shared goal candidate test `0x759B20` and the goal lot restriction
//! (`0x74CA60`, `0x74CB80`).
//!
//! Every radial goal point (`0x75B610`) and the zero-length candidate
//! (`0x75AFA0`) pass through [`check`]. It compares the candidate with the
//! destination's reference point (the possibly rotated center with the
//! destination level), applies the option driven rules for pools, platforms,
//! levels, bridges, boats, footprints, line of sight and the physics raycast,
//! and answers whether the candidate is rejected and which score factor it
//! carries. On the way it may record a blocking object in the generation
//! result (`+0x20`), which `0x751FF0` reports when no candidate is accepted.
//!
//! The control flow is a port of the native function; every query of the
//! world goes through [`CandidateWorld`], whose methods name the TS3W function
//! they stand for. The Russian specification is
//! `docs/scriptcore/RouteSearch.md`.

use crate::route_plan::Unsupported;

use super::{
    options::{primary, secondary, RouteOptions},
    point::RoutePoint,
    radial::RadialWorld,
};

/// `0x106E33C`: score factor of a goal on another level and radius of the
/// footprint query of the candidate test.
const OTHER_LEVEL_SCORE: f32 = 0.1;
/// `0x1010960`: score factor of a goal next to a dynamic footprint.
const FOOTPRINT_SCORE: f32 = 0.001;
/// `0xFEC6DC`: radius of the footprint coverage test.
const COVER_RADIUS: f32 = 0.123;
/// `0x106D6CC`: half size of the occupancy square at the goal.
const CELL_MARGIN: f32 = 0.01;
/// `0x118353C`, `0x1183538`: water margins of a boat goal (`EndAsBoat`) for
/// the path types of [`is_shallow_boat_path`] and for the others. Both are
/// data words that no code writes.
const BOAT_MARGIN: [f32; 2] = [1.5, 0.75];
/// `0x100464C`, `0x1004648`: water margins of a deep water goal for path
/// types with any of the bits `0x70` and without.
const DEEP_MARGIN: [f32; 2] = [1.39, 0.977];
/// Object flags (`+0xD0`) that make an object occupy the goal square.
const OCCUPYING_OBJECT: u32 = 0x5_0000;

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

/// Outcome of the shared candidate test `0x759B20`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct CandidateCheck {
    /// The candidate goes to the rejected list.
    pub(crate) rejected: bool,
    /// Score factor written through the last argument (starts at one).
    pub(crate) score: f32,
}

/// The goal lot restriction `0x74CA60` builds from the goal (`goal+0x20`):
/// the goal's lot (`+0x38`, saved as the first trailing object) and its room
/// list (`+0x20`, saved as the trailing values).
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct LotRestriction {
    /// `+8`: the goal names a lot.
    pub(crate) active: bool,
    /// `+4`: that lot (`0xC62D40`), `None` when it is not loaded.
    pub(crate) lot: Option<u64>,
    /// `+9`: the lot is loaded and the room list is not empty.
    pub(crate) rooms_active: bool,
    /// Goal `+0x20`: allowed room ids.
    pub(crate) rooms: Vec<i32>,
    /// Goal `+0x30` (saved trailing word): region kind of the room lookup.
    pub(crate) room_kind: u32,
}

impl LotRestriction {
    /// `0x74CA60`. TS3W also requires the world (`[0x11ECBC4]`) for a lot
    /// lookup; OpenHood always has one while it searches.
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

    /// `0x74CB80`: the point lies on the goal's lot and in one of its rooms.
    /// Levels outside `-4..=12` never pass.
    pub(crate) fn admits<W: CandidateWorld + ?Sized>(
        &self,
        world: &W,
        point: &RoutePoint,
    ) -> Result<bool, Unsupported> {
        if !(-4..=12).contains(&point.level) {
            return Ok(false);
        }
        if !self.active {
            return Ok(true);
        }
        let here = world.lot_at(point.position[0], point.position[2]);
        if here != self.lot {
            return Ok(false);
        }
        match (self.rooms_active, self.lot) {
            // `0x74BCF0` with a lot and a non-empty list: the room of the
            // point, sign-extended, must be listed.
            (true, Some(lot)) => {
                let room = world.lot_room(lot, point.level, point, self.room_kind)?;
                let room = i32::from(room as i16);
                Ok(self.rooms.contains(&room))
            }
            _ => Ok(true),
        }
    }
}

/// What the candidate test knows besides the two points.
#[derive(Clone, Copy, Debug)]
pub(crate) struct CandidateContext<'a> {
    /// Path type of the route (`Route+0x3C`), the first argument.
    pub(crate) path_type: u32,
    /// Option banks of the route filter.
    pub(crate) options: RouteOptions,
    /// Owners the filter ignores (`+0x38`, `0x81C970`).
    pub(crate) ignored: &'a [u64],
    /// Goal `+0x40` (saved as the second trailing object): the object the
    /// goal belongs to; its footprints never block.
    pub(crate) goal_owner: u64,
    /// The goal lot restriction (`0x74CA60`).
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
    /// `0xC62D40(id, 0)`: the loaded lot with this id.
    fn lot_by_id(&self, _lot_id: u64) -> Result<Option<u64>, Unsupported> {
        Err(Unsupported)
    }
    /// `0x74BC60(lot, level, point, kind)` for a lot: region id (`0xB499D0`
    /// over `lot+0x298`, `kind`, 1) of the lot-local point (`0xAB88A0`).
    fn lot_room(
        &self,
        _lot: u64,
        _level: i32,
        _point: &RoutePoint,
        _kind: u32,
    ) -> Result<u16, Unsupported> {
        Err(Unsupported)
    }
    /// `0x6243D0`/`0xAB1F00`: `lot+0x408 == 1 && lot+0x40C == 0x50`.
    fn special_lot(&self, _lot: u64) -> Result<bool, Unsupported> {
        Err(Unsupported)
    }
    /// `0xB01390(lot, point, null, 1)` for a lot: the lot-local tile of the
    /// point lies inside the lot and `0xB01060(lot, tile, 1)` holds.
    fn lot_tile_test(&self, _lot: u64, _point: &RoutePoint) -> Result<bool, Unsupported> {
        Err(Unsupported)
    }
    /// `0xB06A10(lot, x, z, level)` for a lot (platform test).
    fn on_platform(&self, _lot: u64, _x: f32, _z: f32, _level: i32) -> Result<bool, Unsupported> {
        Err(Unsupported)
    }
    /// `0xB499D0(lot+0x298, 0xADD7A0(lot, point), 3, 1)`: platform id.
    fn platform_id(&self, _lot: u64, _point: &RoutePoint) -> Result<u16, Unsupported> {
        Err(Unsupported)
    }
    /// `[world+0x5C] != 0`: the layer `0xB793F0` searches exists.
    fn bridge_layer(&self) -> Result<bool, Unsupported> {
        Err(Unsupported)
    }
    /// `0xB793F0(x, z, 1, 0, null, null, 0)` on `[world+0x5C]`.
    fn bridge_at(&self, _x: f32, _z: f32) -> Result<bool, Unsupported> {
        Err(Unsupported)
    }
    /// `0xC6A250(x, z, level, 1, 0, 0, 0, 0, 1)` rounded to `f32`.
    fn terrain_height(&self, _x: f32, _z: f32, _level: i32) -> Result<f32, Unsupported> {
        Err(Unsupported)
    }
    /// `0x66DA10(world, x, z)` on the grid `0x829C00(host)+0x14`.
    fn deep_water_at(&self, _x: f32, _z: f32) -> Result<bool, Unsupported> {
        Err(Unsupported)
    }
    /// `0x66D850(world, x, y, z)` on the same grid: cell index.
    fn deep_water_cell(&self, _x: f32, _y: f32, _z: f32) -> Result<u32, Unsupported> {
        Err(Unsupported)
    }
    /// `0x66DD20(0, cell, path_type, 0)` on the same grid.
    fn deep_water_cell_open(&self, _cell: u32, _path_type: u32) -> Result<bool, Unsupported> {
        Err(Unsupported)
    }
    /// `0xC60E70(x, z, 0)`: the water body under the point and its surface
    /// height (`+0x218`), `None` without one.
    fn pond_level_at(&self, _x: f32, _z: f32) -> Result<Option<f32>, Unsupported> {
        Err(Unsupported)
    }
    /// `0x8292D0() != 0`: the routing host exists.
    fn routing_host_present(&self) -> Result<bool, Unsupported> {
        Err(Unsupported)
    }
    /// `0x829BC0(host) != 0`: the lot routing world exists.
    fn lot_routing_present(&self) -> Result<bool, Unsupported> {
        Err(Unsupported)
    }
    /// `0x627540(&(x, z, level), filter, owner, path_type)` on the lot routing
    /// world; `ignored` is the filter list `0x81C970` reads.
    fn route_obstacle_at(
        &self,
        _position: (f32, f32, i32),
        _ignored: &[u64],
        _owner: u64,
        _path_type: u32,
    ) -> Result<bool, Unsupported> {
        Err(Unsupported)
    }
    /// `0x82EDB0(point, radius, &list, 0, path_type)` on the routing host:
    /// footprints around the point, `None` when the query fails. Null
    /// entries are left out.
    fn footprints_near(
        &self,
        _point: &RoutePoint,
        _radius: f32,
        _path_type: u32,
    ) -> Result<Option<Vec<u64>>, Unsupported> {
        Err(Unsupported)
    }
    /// `0x82F0B0(from, &to, &list, 1, path_type, 0.0001)` on the routing
    /// host: footprints between the points, `None` when the query fails.
    /// Null entries are left out.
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
    /// `0x620CA0(owner vslot 8(&buffer, 0))`.
    fn footprint_owner_620ca0(&self, _footprint: u64) -> Result<bool, Unsupported> {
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
    /// `0xAB88A0(lot, point)`: the point in lot-local coordinates.
    fn lot_local(&self, _lot: u64, _point: [f32; 4]) -> Result<[f32; 4], Unsupported> {
        Err(Unsupported)
    }
    /// `0x789DD0(&from, target, 0, ignored, &hit)`: true when the ray is
    /// clear, else the hit object (zero when none).
    fn physics_raycast(
        &self,
        _from: [f32; 4],
        _target: u64,
        _ignored: &[u64],
    ) -> Result<(bool, u64), Unsupported> {
        Err(Unsupported)
    }
    /// `0xADD7A0(lot, point, &cell)` with the cell starting at `(-1, -1, 0)`:
    /// the first two lanes of the cell.
    fn lot_cell(&self, _lot: u64, _point: &RoutePoint) -> Result<[f32; 2], Unsupported> {
        Err(Unsupported)
    }
    /// `0xAC8E80(lot, &polygon, level, &ids, 0, 0)`, then `0xB01770(id)` of
    /// every id: the flags `+0xD0` of the objects that exist, in list order.
    fn lot_object_flags(
        &self,
        _lot: u64,
        _polygon: &[[f32; 2]; 4],
        _level: i32,
    ) -> Result<Vec<u32>, Unsupported> {
        Err(Unsupported)
    }
}

/// `0x55DA60(path_type & 0xCF00)`: water path types (boats and swimmers).
pub(crate) fn is_water_path(masked: u32) -> bool {
    matches!(
        masked,
        0xC00 | 0xD00 | 0xE00 | 0xF00 | 0x4100 | 0x4200 | 0x4300 | 0x4500 | 0x4600
    )
}

/// `0x624150(path_type & 0xCF00)`.
pub(crate) fn is_shallow_boat_path(masked: u32) -> bool {
    matches!(masked, 0x4100 | 0x4200 | 0x4300)
}

/// `0x624100(room, level)`: connectivity node of a room; rooms above zero are
/// offset by `0x10`, room zero is the level node `level + 4`, negative rooms
/// have none (`0xFFFF`).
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

/// `0x759B20`: tests `candidate` against `reference` (the destination
/// center with the destination level, weight 1).
///
/// `recorded` is the object field of the generation result (`+0x20`); the
/// test may set it to a blocking object or clear it.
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
    /// The first argument; `0x75A5E0` may overwrite it.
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

        // `0x759B44`: goals that leave a pool.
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

        // `0x759C26`: the reference platform.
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

        // `0x759E28`: one level only.
        if self.primary(bits::CONSTRAIN_GOALS_TO_SINGLE_LEVEL) && self.single_level()? {
            return self.result(true);
        }

        // `0x759FA5`: a penalty for another level or platform state.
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

        // `0x75A0A4`: both points on the layer, or neither.
        if world.bridge_layer()? {
            let at_reference = world.bridge_at(reference.position[0], reference.position[2])?;
            let at_candidate = world.bridge_at(candidate.position[0], candidate.position[2])?;
            if at_reference != at_candidate {
                return self.result(true);
            }
        }

        // `0x75A122`: water and boats.
        let masked = self.path_type & 0xCF00;
        let water_path = is_water_path(masked);
        let mut underwater = false;
        if let Some(rejected) = self.water(masked, water_path, &mut underwater)? {
            return self.result(rejected);
        }

        // `0x75A59C`: footprints around the goal.
        if self.primary(bits::CHECK_FOR_FOOTPRINTS_NEAR_GOALS) {
            if self.secondary(bits::END_AS_BOAT) && !water_path {
                self.path_type = 0xE00;
            }
            if let Some(footprints) =
                world.footprints_near(candidate, OTHER_LEVEL_SCORE, self.path_type)?
            {
                for footprint in footprints {
                    if let Footprint::Reject =
                        self.near_footprint(footprint, water_path, underwater)?
                    {
                        return self.result(true);
                    }
                }
            }
        }

        // `0x75A996`: footprints on the way from the reference.
        if self.primary(bits::DO_LINE_OF_SIGHT_CHECK_USER_OVERRIDE) {
            let mut end = *candidate;
            end.level = reference.level;
            if let Some(footprints) = world.footprints_between(reference, &end, self.path_type)? {
                for footprint in footprints {
                    if let Footprint::Reject =
                        self.sight_footprint(footprint, water_path, underwater)?
                    {
                        return self.result(true);
                    }
                }
            }
        }

        // `0x75AB93`: the physics raycast to the target.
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

        // `0x75ACBC`: objects that occupy the goal square on the reference lot.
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

    /// `0x759E40`..`0x759FA5`: true rejects.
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
            // `0x759EE9`.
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
        // `0x759F12`: the platform state seen from the reference lot.
        let on_candidate = self.platform(lot_reference, candidate)?;
        let on_reference = self.platform(lot_reference, reference)?;
        Ok(on_candidate != on_reference
            && !self.primary(bits::DISALLOW_GOALS_ON_THIS_PLATFORM)
            && !self.primary(bits::ALLOW_GOALS_TO_LEAVE_PLATFORMS))
    }

    /// `0x75A122`..`0x75A59C`; `Some(true)` rejects, `None` goes on.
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
        // TS3W rejects here without a world (`[0x11ECBC4]`); OpenHood always
        // has one while it searches.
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
        // `0x75A4E6`: boat goals off the lots must not hit a route obstacle.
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

    /// One entry of the footprint loop `0x75A672`.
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
                    if world.footprint_owner_620ca0(footprint)? {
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
                    && !world.footprint_owner_620ca0(footprint)?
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

    /// One entry of the line of sight loop `0x75AA40`.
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

    /// `0x75A8C0`/`0x75AAE7`: a blocking footprint passes only for water
    /// paths above water, and then clears the recorded object.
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
