//! Goal flags `0x74FCC0`, the goal filter `0x75C2D0` and the room
//! connectivity test `0x63F490`.
//!
//! After the destinations produced their candidates, `0x74FCC0` derives two
//! goal flags from the destination list and `0x75C2D0` sorts the candidates
//! (the accepted ones, or the rejected ones when nothing was accepted) into
//! accepted and rejected goals: goal lot and rooms, land cells, levels below
//! the ground, pools, room connectivity through the lot portals, people,
//! footprints, roads, bridges and the visibility of the goal from a start
//! inside the radius of a single radial destination. The Russian
//! specification is `docs/scriptcore/RouteSearch.md`.

use std::{
    cmp::Ordering,
    collections::{BTreeSet, HashMap},
};

use oh_formats::save_native::route::{DestinationShape, RouteGoal};

use crate::route_plan::{SearchRequest, Unsupported};

use super::{
    candidate::{room_node, CandidateWorld, LotRestriction},
    options::{primary, secondary, RouteOptions},
    point::RoutePoint,
    FilteredGoals,
};

/// `0x106D6CC`: squared horizontal distance under which a candidate on the
/// start level skips every test.
const SAME_POINT: f32 = 0.01;
/// `0xF9D504`: radius of the people test.
const PEOPLE_RADIUS: f32 = 0.3;
/// `0xFEC6DC`: radius of the footprint query.
const FOOTPRINT_RADIUS: f32 = 0.123;
/// Region kind of the room lookups of the filter.
const ROOM_KIND: u32 = 2;
/// `0x789890` answer for a road.
const ROAD: u32 = 4;

/// Option bits read here that `options` does not name yet.
mod bits {
    /// `RouteOption.CreateSubPaths`.
    pub(super) const CREATE_SUB_PATHS: u64 = 0x20_0000;
    /// `RouteOption.DisallowGoalsOnRoads`.
    pub(super) const DISALLOW_GOALS_ON_ROADS: u64 = 0x800_0000;
    /// `RouteOption.DisallowGoalsOnBridges`.
    pub(super) const DISALLOW_GOALS_ON_BRIDGES: u64 = 0x40_0000_0000;
    /// `RouteOption.IgnorePortalTunnelFootprintsAtDestination`.
    pub(super) const IGNORE_PORTAL_TUNNEL_FOOTPRINTS: u64 = 0x80_0000_0000_0000;
    /// `RouteOption.EnableWaterPlanning`.
    pub(super) const ENABLE_WATER_PLANNING: u64 = 0x1000_0000_0000_0000;
}

/// World queries of the goal filter besides those of the candidate test.
///
/// Every method defaults to [`Unsupported`].
pub(crate) trait FilterWorld: CandidateWorld {
    /// `0xC73820(start, context)`: the start lies where the follower can
    /// begin a route; `request` stands for the path context.
    fn start_routable(
        &self,
        _request: &SearchRequest<'_>,
        _start: &RoutePoint,
    ) -> Result<bool, Unsupported> {
        Err(Unsupported)
    }
    /// The land code of the cell `0x66D850(world, x, 1.0, z)` on the grid
    /// `host+0x8C`: byte `cell * 2` of `+0x1C` when the cell is below the
    /// count `+0xC`, else zero.
    fn land_code(&self, _x: f32, _z: f32) -> Result<u8, Unsupported> {
        Err(Unsupported)
    }
    /// `0xB01060(lot, 0xADD800(lot, point, (-1, -1, 0)), 1)`.
    fn tile_level_above(&self, _lot: u64, _point: &RoutePoint) -> Result<bool, Unsupported> {
        Err(Unsupported)
    }
    /// `0xB015B0(lot, 0xADD7A0(lot, point, (-1, -1, 0)))` (the probe of the
    /// ring points).
    fn tile_on_grid(&self, _lot: u64, _point: &RoutePoint) -> Result<bool, Unsupported> {
        Err(Unsupported)
    }
    /// `0xB01060(lot, 0xADD7A0(lot, point, (-1, -1, 0)), 1)`.
    fn tile_above(&self, _lot: u64, _point: &RoutePoint) -> Result<bool, Unsupported> {
        Err(Unsupported)
    }
    /// `0xB01550(lot, point)`: the point lies in a pool of the lot.
    fn pool_at(&self, _lot: u64, _point: &RoutePoint) -> Result<bool, Unsupported> {
        Err(Unsupported)
    }
    /// `[host+0x30] != 0`.
    fn host_sub_path_footprints(&self) -> Result<bool, Unsupported> {
        Err(Unsupported)
    }
    /// `0x83B3A0(point, radius, [0x11D9140], 1, [owner])` is not zero: a
    /// person other than `owner` stands within the radius.
    fn people_near(
        &self,
        _point: &RoutePoint,
        _radius: f32,
        _owner: u64,
    ) -> Result<bool, Unsupported> {
        Err(Unsupported)
    }
    /// `0x789890(x, z, 0)`: surface kind (`4` is a road).
    fn surface_kind(&self, _x: f32, _z: f32) -> Result<u32, Unsupported> {
        Err(Unsupported)
    }
    /// `0xC6A540(x, z, 0, 0, 0, 0, 0, 0, 0, 0, 1)` as the x87 value it
    /// returns (the filter adds one before rounding to `f32`).
    ///
    /// TODO(0xC6A540): the saved world answers it once the routing surface
    /// height lands (assigned to the search world stream).
    fn ground_height(&self, _x: f32, _z: f32) -> Result<f64, Unsupported> {
        Err(Unsupported)
    }
    /// `0x628A90(lot id)` and `0x62EAB0`: the connectivity graph of the lot
    /// is ready; its node count (`(+0x94 - +0x90) / 0x44`), `None` when it
    /// is not.
    fn connectivity_nodes(&self, _lot: u64) -> Result<Option<u32>, Unsupported> {
        Err(Unsupported)
    }
    /// The portal ids (`u16` list at node `+0x24`, count `0x6255B0`) of a
    /// connectivity node after `0x63D2F0` built it.
    fn node_portals(&self, _lot: u64, _node: u16) -> Result<Vec<u16>, Unsupported> {
        Err(Unsupported)
    }
    /// `0x63EC40`: portal search over the lot graph from the portal key
    /// `from` (`node << 16 | portal`) to the sorted goal keys; the number of
    /// goal keys reached, or `-1` when none is reached because a portal is
    /// locked (the forbidden portals of `request` included).
    fn portal_search(
        &self,
        _request: &SearchRequest<'_>,
        _lot: u64,
        _from: u32,
        _goals: &[u32],
    ) -> Result<i32, Unsupported> {
        Err(Unsupported)
    }
}

/// The goal flags `0x74FCC0` writes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct GoalFlags {
    /// `+0x49`: no slot array destination precedes the end of the list.
    pub(crate) no_slot_array: bool,
    /// `+0x4A`: the goal is a single radial destination whose minimum
    /// radius reaches the start.
    pub(crate) start_within_radius: bool,
}

/// `0x74FCC0`: goal flags for the first start.
///
/// A slot array destination clears `+0x49` and ends the walk; a radial
/// destination that is the only destination sets `+0x4A` when the stored
/// (unrotated) center lies no farther than its minimum radius.
pub(crate) fn goal_flags(goal: &RouteGoal, start: &RoutePoint) -> GoalFlags {
    let mut flags = GoalFlags {
        no_slot_array: true,
        start_within_radius: false,
    };
    let single = goal.destinations.len() == 1;
    for destination in &goal.destinations {
        match destination.shape {
            DestinationShape::SlotArray { .. } => {
                flags.no_slot_array = false;
                return flags;
            }
            DestinationShape::Radial {
                center_point,
                min_radius,
                ..
            } if single => {
                let d: [f32; 3] = std::array::from_fn(|i| start.position[i] - center_point[i]);
                let distance = (d[2] * d[2] + d[1] * d[1] + d[0] * d[0]).sqrt();
                if min_radius >= distance {
                    flags.start_within_radius = true;
                }
            }
            _ => {}
        }
    }
    flags
}

/// `0x63F490`: whether the nodes `from` and `to` of the lot graph connect.
/// `1` connected, `0` not, `-1` not because of a locked portal.
pub(crate) fn connectivity<W: FilterWorld + ?Sized>(
    world: &W,
    request: &SearchRequest<'_>,
    lot: u64,
    from: u16,
    to: u16,
) -> Result<i32, Unsupported> {
    let Some(nodes) = world.connectivity_nodes(lot)? else {
        return Ok(0);
    };
    if u32::from(from.max(to)) >= nodes {
        return Ok(0);
    }
    let from_portals = world.node_portals(lot, from)?;
    if from == to {
        return Ok(1);
    }
    let to_portals = world.node_portals(lot, to)?;
    if from_portals.is_empty() || to_portals.is_empty() {
        return Ok(0);
    }
    // The search starts from the node with fewer portals.
    let ((start, starts), (goal, goals)) = if from_portals.len() <= to_portals.len() {
        ((from, from_portals), (to, to_portals))
    } else {
        ((to, to_portals), (from, from_portals))
    };
    let key = |node: u16, portal: u16| u32::from(node) << 16 | u32::from(portal);
    let goals: Vec<u32> = goals
        .iter()
        .map(|&portal| key(goal, portal))
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    let mut answer = 0;
    for portal in starts {
        match world.portal_search(request, lot, key(start, portal), &goals)? {
            0 => {}
            -1 => answer = -1,
            _ => return Ok(1),
        }
    }
    Ok(answer)
}

/// `0x75C2D0`: sorts `candidates` into accepted and rejected goals for the
/// first start.
pub(crate) fn filter_goals<W: FilterWorld + ?Sized>(
    world: &W,
    request: &SearchRequest<'_>,
    flags: GoalFlags,
    start: &RoutePoint,
    candidates: &[RoutePoint],
) -> Result<FilteredGoals, Unsupported> {
    let goal = request.goal;
    let options = RouteOptions {
        primary: request.options[0],
        secondary: request.options[1],
    };
    let rooms = goal
        .trailing_values
        .iter()
        .map(|value| value.to_bits() as i32)
        .collect();
    let restriction =
        LotRestriction::new(world, goal.trailing_objects[0], rooms, goal.trailing_word)?;
    let mut filter = Filter {
        world,
        request,
        options,
        restriction,
        owner: goal.trailing_objects[1],
        start,
        start_lot: lot_of(world, start),
        start_room: 0,
        start_routable: false,
        land_code: None,
        pond: options.primary(primary::ENABLE_POND_PLANNING)
            || options.primary(primary::PASS_THROUGH_WALLS),
        sub_path_footprints: true,
        flags,
        cache: HashMap::new(),
    };
    filter.start_room = match filter.start_lot {
        Some(lot) => match world.lot_room(lot, start.level, start, ROOM_KIND)? {
            0xFFFF => 0,
            room => room,
        },
        None => 0xFFFF,
    };
    filter.start_routable = world.start_routable(request, start)?;
    if options.secondary(secondary::DISABLE_PLANNING_ON_LAND) {
        filter.land_code = Some(world.land_code(start.position[0], start.position[2])?);
    }
    // TS3W keeps the default of one without a routing host.
    if world.routing_host_present()? {
        filter.sub_path_footprints = flags.no_slot_array && world.host_sub_path_footprints()?;
    }

    let mut out = FilteredGoals::default();
    let mut deferred = Vec::new();
    for candidate in candidates {
        let mut candidate = *candidate;
        match filter.sort(&mut candidate)? {
            Verdict::Accept => out.accepted.push(candidate),
            Verdict::Reject => out.rejected.push(candidate),
            Verdict::Defer => deferred.push(candidate),
        }
    }
    if !deferred.is_empty() {
        if out.accepted.is_empty() {
            out.accepted = deferred;
        } else {
            out.rejected.extend(deferred);
        }
    }
    Ok(out)
}

fn lot_of<W: CandidateWorld + ?Sized>(world: &W, point: &RoutePoint) -> Option<u64> {
    world.lot_at(point.position[0], point.position[2])
}

enum Verdict {
    Accept,
    Reject,
    /// Hidden from the start by a footprint: accepted only when nothing else is.
    Defer,
}

struct Filter<'a, W: FilterWorld + ?Sized> {
    world: &'a W,
    request: &'a SearchRequest<'a>,
    options: RouteOptions,
    restriction: LotRestriction,
    /// Goal `+0x40`.
    owner: u64,
    start: &'a RoutePoint,
    start_lot: Option<u64>,
    /// Room of the start, zero for `0xFFFF` on a lot.
    start_room: u16,
    /// `0xC73820` of the start.
    start_routable: bool,
    /// Land code of the start when `DisablePlanningOnLand` is set.
    land_code: Option<u8>,
    /// `EnablePondPlanning` or `PassThroughWalls`.
    pond: bool,
    /// Footprints of kind `0x12` block subpath goals.
    sub_path_footprints: bool,
    flags: GoalFlags,
    /// Connectivity answers by lot and room.
    cache: HashMap<(u64, u16), i32>,
}

impl<W: FilterWorld + ?Sized> Filter<'_, W> {
    fn sort(&mut self, candidate: &mut RoutePoint) -> Result<Verdict, Unsupported> {
        let world = self.world;
        let start = self.start;
        let mut ok = self.restriction.admits(world, candidate)?;
        if ok {
            if let Some(code) = self.land_code {
                if world.land_code(candidate.position[0], candidate.position[2])? != code {
                    ok = false;
                }
            }
        }
        if !ok {
            return Ok(Verdict::Reject);
        }
        let dx = start.position[0] - candidate.position[0];
        let dz = start.position[2] - candidate.position[2];
        // `comiss`/`ja`: an unordered distance counts as the same point.
        let far = (dz * dz + 0.0 + dx * dx).partial_cmp(&SAME_POINT) == Some(Ordering::Greater);
        let same_point = !far && start.level == candidate.level;
        if !same_point && !self.local_tests(candidate)? {
            return Ok(Verdict::Reject);
        }
        self.global_tests(candidate)
    }

    /// `0x75C68F`..`0x75CDEA`: level, pool, connectivity, people and
    /// footprints; false rejects.
    fn local_tests(&mut self, candidate: &mut RoutePoint) -> Result<bool, Unsupported> {
        let world = self.world;
        let lot = lot_of(world, candidate);
        let mut ok = true;
        let mut level_link = false;
        // A level below the ground off the lot grid links up directly.
        let mut probe_above = true;
        if candidate.level < 0 {
            let Some(lot) = lot else {
                return Ok(false);
            };
            if !world.tile_on_grid(lot, candidate)? {
                if !world.tile_above(lot, candidate)? {
                    return Ok(false);
                }
                level_link = true;
                probe_above = false;
            }
        }
        if probe_above {
            if let Some(lot) = lot {
                if world.tile_level_above(lot, candidate)? {
                    level_link = true;
                }
            }
        }
        // `0x75C794`.
        let pool = !self.pond
            && candidate.level == 0
            && match lot {
                Some(lot) => !world.special_lot(lot)? && world.pool_at(lot, candidate)?,
                None => false,
            }
            && !self.options.primary(primary::ALLOW_GOALS_TO_LEAVE_POOLS);
        let connect = if pool {
            ok = false;
            level_link
        } else {
            !self.options.primary(primary::ROUTE_AS_GHOST) || level_link
        };
        if connect {
            ok = self.connect(candidate, lot, ok)?;
        }
        if !ok {
            return Ok(false);
        }
        self.footprints(candidate, lot)
    }

    /// `0x75C824`..`0x75CB87`: room connectivity of the start and the
    /// candidate through the portals of their lots.
    fn connect(
        &mut self,
        candidate: &mut RoutePoint,
        lot: Option<u64>,
        mut ok: bool,
    ) -> Result<bool, Unsupported> {
        let world = self.world;
        let start = self.start;
        if self.start_lot.is_none() && lot.is_none() {
            return Ok(ok);
        }
        let start_key = if self.start_lot.is_some() {
            self.start_room
        } else {
            0
        };
        let room = match lot {
            Some(lot) => match world.lot_room(lot, candidate.level, candidate, ROOM_KIND)? {
                0xFFFF => 0,
                room if (room as i16) < 0 => return Ok(ok),
                room => room,
            },
            None => 0,
        };
        let special = |lot: Option<u64>| -> Result<u16, Unsupported> {
            Ok(match lot {
                Some(lot) => u16::from(world.special_lot(lot)?),
                None => 0,
            })
        };
        let mut queries = Vec::with_capacity(2);
        match (self.start_lot, lot) {
            (Some(start_lot), Some(lot)) if start_lot != lot => {
                let exit = special(Some(start_lot))? + 4;
                queries.push((
                    (start_lot, start_key),
                    start_lot,
                    room_node(self.start_room, start.level),
                    exit,
                ));
                let entry = special(Some(lot))? + 4;
                queries.push(((lot, room), lot, entry, room_node(room, candidate.level)));
            }
            (start_lot, lot) => {
                let from = match start_lot {
                    Some(_) => room_node(self.start_room, start.level),
                    None => special(lot)? + 4,
                };
                let to = match lot {
                    Some(_) => room_node(room, candidate.level),
                    None => special(start_lot)? + 4,
                };
                let shared = lot.or(start_lot).ok_or(Unsupported)?;
                let key = if lot.is_some() { room } else { start_key };
                queries.push(((shared, key), shared, from, to));
            }
        }
        for (key, lot, from, to) in queries {
            let answer = match self.cache.get(&key) {
                Some(&answer) => answer,
                None => {
                    let answer = connectivity(world, self.request, lot, from, to)?;
                    self.cache.insert(key, answer);
                    answer
                }
            };
            ok &= answer == 1 || !self.start_routable;
            if answer == -1 {
                candidate.reason = 1;
            }
        }
        Ok(ok)
    }

    /// `0x75CB87`..`0x75CDEA`: people and footprints at the candidate.
    fn footprints(&self, candidate: &RoutePoint, lot: Option<u64>) -> Result<bool, Unsupported> {
        let world = self.world;
        if self.request.blocked_by_people
            && world.people_near(candidate, PEOPLE_RADIUS, self.owner)?
        {
            return Ok(false);
        }
        if !world.routing_host_present()? {
            return Ok(true);
        }
        let Some(footprints) =
            world.footprints_near(candidate, FOOTPRINT_RADIUS, self.request.path_type)?
        else {
            return Ok(true);
        };
        let sub_paths = self.options.primary(bits::CREATE_SUB_PATHS);
        for footprint in footprints {
            if world.footprint_id(footprint)? == self.owner {
                continue;
            }
            let blocks = match world.footprint_kind(footprint)? {
                2 | 4 | 0xC | 0xD | 0x15 | 0x17 | 0x19 => world.footprint_flag(footprint)?,
                0x12 => self.sub_path_footprints && sub_paths,
                0x13 if self.options.primary(bits::IGNORE_PORTAL_TUNNEL_FOOTPRINTS) => false,
                9 | 0x11 | 0x13 | 0x18 if sub_paths => {
                    if world.footprint_flag(footprint)? {
                        true
                    } else if let Some(lot) = lot {
                        let local = world.lot_local(lot, candidate.position)?;
                        world.footprint_owner_part_contains(footprint, 0, local)?
                    } else {
                        false
                    }
                }
                _ => false,
            };
            if blocks {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// `0x75CDEA`..: roads, bridges and the view from the start.
    fn global_tests(&self, candidate: &RoutePoint) -> Result<Verdict, Unsupported> {
        let world = self.world;
        let start = self.start;
        let [x, y, z, _] = candidate.position;
        if self.options.primary(bits::DISALLOW_GOALS_ON_ROADS) && world.surface_kind(x, z)? == ROAD
        {
            return Ok(Verdict::Reject);
        }
        if self.options.primary(bits::DISALLOW_GOALS_ON_BRIDGES)
            && world.bridge_layer()?
            && world.bridge_at(x, z)?
        {
            if !self.options.primary(bits::ENABLE_WATER_PLANNING) {
                return Ok(Verdict::Reject);
            }
            let limit = (world.ground_height(x, z)? + 1.0) as f32;
            // `comiss`/`jbe`: unordered heights reject.
            if limit.partial_cmp(&y) != Some(Ordering::Greater) {
                return Ok(Verdict::Reject);
            }
        }
        // `0x75CF64`: a goal hidden from a start inside the radius waits.
        let Some(start_lot) = self.start_lot else {
            return Ok(Verdict::Accept);
        };
        if !self.flags.start_within_radius
            || !world.routing_host_present()?
            || start.level != candidate.level
        {
            return Ok(Verdict::Accept);
        }
        let Some(footprints) =
            world.footprints_between(start, candidate, self.request.path_type)?
        else {
            return Ok(Verdict::Accept);
        };
        for footprint in footprints {
            if !world.footprint_flag(footprint)? {
                continue;
            }
            let local = world.lot_local(start_lot, start.position)?;
            let mut inside = false;
            for part in 0..world.footprint_owner_parts(footprint)? {
                inside |= world.footprint_owner_part_contains(footprint, part, local)?;
            }
            if !inside {
                return Ok(Verdict::Defer);
            }
        }
        Ok(Verdict::Accept)
    }
}

#[cfg(test)]
mod tests;
