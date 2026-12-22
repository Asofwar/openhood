//! Goal flags, candidate filtering and room connectivity.
//!
//! The destination list sets two flags. The filter checks accepted candidates
//! first, falling back to rejected candidates if none were accepted. It
//! considers lot and room limits, land cells, levels, pools, portal
//! connectivity, people, footprints, roads and bridges. For a single radial
//! destination it also checks visibility from a start inside the radius. See
//! `docs/scriptcore/RouteSearch.md`.

use std::{
    cmp::Ordering,
    collections::{BTreeSet, HashMap},
};

use oh_formats::save_native::route::{DestinationShape, RouteGoal};

use crate::route_plan::{SearchRequest, Unsupported};

use super::{
    candidate::{room_node, CandidateWorld, LotRestriction, Refusal},
    goal_adjustment::GoalLocation,
    options::{primary, secondary, RouteOptions},
    point::RoutePoint,
    FilteredGoals,
};

/// Maximum squared horizontal distance for skipping local checks on the start
/// level.
const SAME_POINT: f32 = 0.01;
/// Radius of the nearby people query.
const PEOPLE_RADIUS: f32 = 0.3;
/// Radius of the nearby footprint query.
const FOOTPRINT_RADIUS: f32 = 0.123;
/// Region kind of the room lookups of the filter.
const ROOM_KIND: u32 = 2;
/// Surface kind identifying a road.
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
    /// Test whether the follower can start routing here using the context in
    /// `request`.
    fn start_routable(
        &self,
        _request: &SearchRequest<'_>,
        _start: &RoutePoint,
    ) -> Result<bool, Unsupported> {
        Err(Unsupported)
    }
    /// Land code for `(x, 1.0, z)` in `host+0x8C`. Read byte `cell * 2` from
    /// `+0x1C` when the index is below `+0xC`, otherwise return zero.
    fn land_code(&self, _x: f32, _z: f32) -> Result<u8, Unsupported> {
        Err(Unsupported)
    }
    /// Pool test with flag 1 on the floor-level tile, initially `(-1, -1, 0)`.
    fn tile_level_above(&self, _lot: u64, _point: &RoutePoint) -> Result<bool, Unsupported> {
        Err(Unsupported)
    }
    /// Basement test on the nearest floor tile, initially `(-1, -1, 0)`, as for
    /// radial ring points.
    fn tile_on_grid(&self, _lot: u64, _point: &RoutePoint) -> Result<bool, Unsupported> {
        Err(Unsupported)
    }
    /// Pool test with flag 1 on the nearest floor tile, initially
    /// `(-1, -1, 0)`.
    fn tile_above(&self, _lot: u64, _point: &RoutePoint) -> Result<bool, Unsupported> {
        Err(Unsupported)
    }
    /// Whether lot water covers the point's floor at or below level zero.
    fn pool_at(&self, _lot: u64, _point: &RoutePoint) -> Result<bool, Unsupported> {
        Err(Unsupported)
    }
    /// `[host+0x30] != 0`.
    fn host_sub_path_footprints(&self) -> Result<bool, Unsupported> {
        Err(Unsupported)
    }
    /// Find a person within the radius using the people mask, flag 1 and
    /// `owner` as the only excluded object.
    fn people_near(
        &self,
        _point: &RoutePoint,
        _radius: f32,
        _owner: u64,
    ) -> Result<bool, Unsupported> {
        Err(Unsupported)
    }
    /// Surface kind at X/Z with flag 0. A road has kind `4`.
    fn surface_kind(&self, _x: f32, _z: f32) -> Result<u32, Unsupported> {
        Err(Unsupported)
    }
    /// Surface height for `(x, z, 0, 0, 0, 0, 0, 0, 0, 0, 1)` in x87 precision.
    /// The filter adds one before rounding to `f32`.
    fn ground_height(&self, _x: f32, _z: f32) -> Result<f64, Unsupported> {
        Err(Unsupported)
    }
    /// Node count of a ready lot graph, `(+0x94 - +0x90) / 0x44`. A missing or
    /// unready graph gives `None`.
    fn connectivity_nodes(&self, _lot: u64) -> Result<Option<u32>, Unsupported> {
        Err(Unsupported)
    }
    /// Portal IDs of a refreshed connectivity node (the `u16` list at `+0x24`).
    fn node_portals(&self, _lot: u64, _node: u16) -> Result<Vec<u16>, Unsupported> {
        Err(Unsupported)
    }
    /// Flood the lot graph from `from` (`node << 16 | portal`) to the sorted
    /// goal keys. Return the count reached or `-1` if a locked or forbidden
    /// portal prevented reaching any goal.
    fn portal_search(
        &self,
        _request: &SearchRequest<'_>,
        _lot: u64,
        _from: u32,
        _goals: &[u32],
    ) -> Result<i32, Unsupported> {
        Err(Unsupported)
    }
    /// Whether `goals_refused` reports anything.
    fn names_refused_goals(&self) -> bool {
        false
    }
    /// The filter accepted none of the candidates.
    fn goals_refused(
        &self,
        _request: &SearchRequest<'_>,
        _start: &RoutePoint,
        _limit: &LotRestriction,
        _refused: &[Refused],
    ) {
    }
}

/// Goals turned down for the same reason.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Refused {
    pub(crate) reason: Refusal,
    pub(crate) goals: usize,
    /// The first of these goals.
    pub(crate) first: RoutePoint,
}

/// Flags derived from the destination list.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct GoalFlags {
    /// `+0x49`: no slot array destination precedes the end of the list.
    pub(crate) no_slot_array: bool,
    /// `+0x4A`: the goal is a single radial destination whose minimum
    /// radius reaches the start.
    pub(crate) start_within_radius: bool,
}

/// Compute flags for the first start. A slot array clears `+0x49` and ends the
/// walk. A lone radial destination sets `+0x4A` if the distance to its
/// unrotated center is at most its minimum radius.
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

/// Check connectivity between `from` and `to` in the lot graph. Return 1 for a
/// connection, 0 for none, or -1 for a locked portal.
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

/// Split candidates into accepted and rejected goals for the first start.
pub(crate) fn filter_goals<W: FilterWorld + ?Sized>(
    world: &W,
    request: &SearchRequest<'_>,
    flags: GoalFlags,
    start: &RoutePoint,
    candidates: &[RoutePoint],
    location: GoalLocation,
) -> Result<FilteredGoals, Unsupported> {
    let goal = request.goal;
    let options = RouteOptions {
        primary: request.options[0],
        secondary: request.options[1],
    };
    let restriction = location.restriction(world, goal.trailing_word)?;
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
    let mut refused = world.names_refused_goals().then(Vec::<Refused>::new);
    for candidate in candidates {
        let mut candidate = *candidate;
        match filter.sort(&mut candidate)? {
            Verdict::Accept => out.accepted.push(candidate),
            Verdict::Reject(reason) => {
                if let Some(refused) = &mut refused {
                    match refused.iter_mut().find(|r| r.reason == reason) {
                        Some(same) => same.goals += 1,
                        None => refused.push(Refused {
                            reason,
                            goals: 1,
                            first: candidate,
                        }),
                    }
                }
                out.rejected.push(candidate);
            }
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
    if let Some(refused) = refused.filter(|_| out.accepted.is_empty()) {
        world.goals_refused(request, start, &filter.restriction, &refused);
    }
    Ok(out)
}

fn lot_of<W: CandidateWorld + ?Sized>(world: &W, point: &RoutePoint) -> Option<u64> {
    world.lot_at(point.position[0], point.position[2])
}

enum Verdict {
    Accept,
    Reject(Refusal),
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
    /// Whether the follower can route from this start.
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
        if let Some(reason) = self.restriction.refusal(world, candidate)? {
            return Ok(Verdict::Reject(reason));
        }
        if let Some(code) = self.land_code {
            if world.land_code(candidate.position[0], candidate.position[2])? != code {
                return Ok(Verdict::Reject(Refusal::Land));
            }
        }
        let dx = start.position[0] - candidate.position[0];
        let dz = start.position[2] - candidate.position[2];
        // `comiss`/`ja`: an unordered distance counts as the same point.
        let far = (dz * dz + 0.0 + dx * dx).partial_cmp(&SAME_POINT) == Some(Ordering::Greater);
        let same_point = !far && start.level == candidate.level;
        if !same_point {
            if let Some(reason) = self.local_tests(candidate)? {
                return Ok(Verdict::Reject(reason));
            }
        }
        self.global_tests(candidate)
    }

    /// Check level, water, connectivity, people and footprints. A reason rejects
    /// the candidate.
    fn local_tests(&mut self, candidate: &mut RoutePoint) -> Result<Option<Refusal>, Unsupported> {
        let world = self.world;
        let lot = lot_of(world, candidate);
        let mut refusal = None;
        let mut level_link = false;
        // A level below the ground off the lot grid links up directly.
        let mut probe_above = true;
        if candidate.level < 0 {
            let Some(lot) = lot else {
                return Ok(Some(Refusal::Underground));
            };
            if !world.tile_on_grid(lot, candidate)? {
                if !world.tile_above(lot, candidate)? {
                    return Ok(Some(Refusal::Underground));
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
        // A ground-level pool can disqualify the goal while still requiring a
        // connectivity check.
        let pool = !self.pond
            && candidate.level == 0
            && match lot {
                Some(lot) => !world.special_lot(lot)? && world.pool_at(lot, candidate)?,
                None => false,
            }
            && !self.options.primary(primary::ALLOW_GOALS_TO_LEAVE_POOLS);
        let connect = if pool {
            refusal = Some(Refusal::Pool);
            level_link
        } else {
            !self.options.primary(primary::ROUTE_AS_GHOST) || level_link
        };
        if connect {
            refusal = self.connect(candidate, lot)?.or(refusal);
        }
        if refusal.is_some() {
            return Ok(refusal);
        }
        self.footprints(candidate, lot)
    }

    /// Check room connectivity from the start to the candidate through their
    /// lots' portals.
    fn connect(
        &mut self,
        candidate: &mut RoutePoint,
        lot: Option<u64>,
    ) -> Result<Option<Refusal>, Unsupported> {
        let world = self.world;
        let start = self.start;
        if self.start_lot.is_none() && lot.is_none() {
            return Ok(None);
        }
        let start_key = if self.start_lot.is_some() {
            self.start_room
        } else {
            0
        };
        let room = match lot {
            Some(lot) => match world.lot_room(lot, candidate.level, candidate, ROOM_KIND)? {
                0xFFFF => 0,
                room if (room as i16) < 0 => return Ok(None),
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
        let mut refusal = None;
        for (key, lot, from, to) in queries {
            let answer = match self.cache.get(&key) {
                Some(&answer) => answer,
                None => {
                    let answer = connectivity(world, self.request, lot, from, to)?;
                    self.cache.insert(key, answer);
                    answer
                }
            };
            if answer != 1 && self.start_routable {
                refusal = refusal.or(Some(Refusal::Disconnected {
                    lot,
                    from,
                    to,
                    locked: answer == -1,
                }));
            }
            if answer == -1 {
                candidate.reason = 1;
            }
        }
        Ok(refusal)
    }

    /// Check people and footprints at the candidate.
    fn footprints(
        &self,
        candidate: &RoutePoint,
        lot: Option<u64>,
    ) -> Result<Option<Refusal>, Unsupported> {
        let world = self.world;
        if self.request.blocked_by_people
            && world.people_near(candidate, PEOPLE_RADIUS, self.owner)?
        {
            return Ok(Some(Refusal::People));
        }
        if !world.routing_host_present()? {
            return Ok(None);
        }
        let Some(footprints) =
            world.footprints_near(candidate, FOOTPRINT_RADIUS, self.request.path_type)?
        else {
            return Ok(None);
        };
        let sub_paths = self.options.primary(bits::CREATE_SUB_PATHS);
        for footprint in footprints {
            let id = world.footprint_id(footprint)?;
            if id == self.owner {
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
                return Ok(Some(Refusal::Footprint(id)));
            }
        }
        Ok(None)
    }

    /// Check roads, bridges and the view from the start.
    fn global_tests(&self, candidate: &RoutePoint) -> Result<Verdict, Unsupported> {
        let world = self.world;
        let start = self.start;
        let [x, y, z, _] = candidate.position;
        if self.options.primary(bits::DISALLOW_GOALS_ON_ROADS) && world.surface_kind(x, z)? == ROAD
        {
            return Ok(Verdict::Reject(Refusal::Road));
        }
        if self.options.primary(bits::DISALLOW_GOALS_ON_BRIDGES)
            && world.bridge_layer()?
            && world.bridge_at(x, z)?
        {
            if !self.options.primary(bits::ENABLE_WATER_PLANNING) {
                return Ok(Verdict::Reject(Refusal::Bridge));
            }
            let limit = (world.ground_height(x, z)? + 1.0) as f32;
            // `comiss`/`jbe`: unordered heights reject.
            if limit.partial_cmp(&y) != Some(Ordering::Greater) {
                return Ok(Verdict::Reject(Refusal::Bridge));
            }
        }
        // Defer goals hidden from a start inside the radius.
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
