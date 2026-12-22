//! Slot obstruction tests. A higher cause replaces the entire previous
//! result, including its owner. Equal causes retain the first owner.

use std::collections::hash_map::Entry;

#[cfg(test)]
mod tests;

use oh_dbpf::Tgi;
use oh_formats::lot::managers;
use oh_world::native_objects::FootprintRouteContext;

use crate::{
    route_plan::Unsupported,
    route_search::{
        candidate::CandidateWorld,
        goal_slot::{object_matrix, transform_row, SlotGoalCheck, SlotGoalVerdict},
        options::{primary, RouteOptions},
        planner::portal_state::{PlanParams, PortalCheckCache},
        point::RoutePoint,
        radial::RadialWorld,
        world::SavedSearchWorld,
        world_candidate::contours::nearest_contour_point,
        world_lot_goals::lot_to_world,
    },
};

const OVERRIDE: u64 = 0x40000;
const PASS_THROUGH_OBJECTS: u64 = 2;
const IGNORE_PARENT: u64 = 0x80000;
const IGNORE_CHILDREN: u64 = 0x100000;
const PLATFORMS_NOT_BLOCKING: u64 = 0x4_0000_0000;
const INCLUDE_LOT_TERRAIN: u64 = 0x800_0000_0000;
const APPROACH_SLOT: u32 = 0x3122_9a4c;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Obstruction {
    code: u8,
    owner: u64,
}

impl Obstruction {
    const CLEAR: Self = Self { code: 0, owner: 0 };
    const WALL: Self = Self { code: 4, owner: 0 };

    fn record(&mut self, other: Self) {
        if other.code > self.code {
            *self = other;
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Tests {
    geometry: bool,
    line_of_sight: bool,
    people: bool,
}

impl Tests {
    fn select(options: RouteOptions, wall_mounted: bool) -> Self {
        if options.primary(OVERRIDE) {
            let geometry = options.primary(0x8000);
            Self {
                geometry,
                line_of_sight: options.primary(0x10000),
                people: !geometry && options.primary(0x20000),
            }
        } else {
            Self {
                geometry: !wall_mounted,
                line_of_sight: wall_mounted,
                people: wall_mounted,
            }
        }
    }
}

/// The native point transform for this test adds the translation directly
/// after the X contribution. Projecting the segment uses the normal row order.
fn position([x, y, z, _]: [f32; 4], matrix: &[[f32; 4]; 4]) -> [f32; 4] {
    std::array::from_fn(|i| x * matrix[0][i] + matrix[3][i] + y * matrix[1][i] + z * matrix[2][i])
}

fn wall_check_end([x, z]: [f32; 2], [bx, bz]: [f32; 2]) -> Option<[f32; 2]> {
    let dx = f64::from(x) - f64::from(bx);
    let dz = f64::from(z) - f64::from(bz);
    let distance = (dx * dx + dz * dz).sqrt();
    if distance <= f64::from(0.9f32) {
        return None;
    }
    let f = 0.5 / distance as f32;
    Some([(1.0 - f) * bx + f * x, (1.0 - f) * bz + f * z])
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Segment {
    Normal,
    ThroughWall,
    WallsOnly,
    /// Two points of a script, not a slot and its owner.
    Points,
}

impl SavedSearchWorld<'_> {
    /// A caller-provided point already has world coordinates. Its lot and
    /// level belong to that point, even if the target is across a lot edge.
    #[cfg(any(native_stubs, test))]
    pub(crate) fn direct_point(
        &self,
        object: u64,
        point: [f32; 3],
        reference: u64,
        path_type: u32,
    ) -> Result<i32, Unsupported> {
        if !self.object_exists(object) {
            return Ok(0);
        }
        let [primary, secondary] = self.filter.options;
        let lot = self.lot_containing(point[0], point[2])?.map(|l| l.id);
        let level = self.level_of_point(point)?;
        let result = self.slot_obstruction(&SlotGoalCheck {
            object,
            point: RoutePoint::at(point, level),
            lot,
            reference,
            path_type,
            options: RouteOptions { primary, secondary },
            blocking: false,
        })?;
        Ok(i32::from(result.code))
    }

    /// Whatever crosses the ground segment between two points of one level.
    /// The lot under the first point owns the query, and without a lot there
    /// is no answer. People count within 0.15 m of five even samples on the
    /// segment, at the floor height of its start.
    #[cfg(any(native_stubs, test))]
    pub(crate) fn segment_blocker(
        &self,
        [start, end]: [[f32; 2]; 2],
        level: i32,
        [first, second]: [u64; 2],
        path_type: u32,
    ) -> Result<i32, Unsupported> {
        let [x, z] = start;
        let Some(lot) = self.lot_containing(x, z)?.map(|lot| lot.id) else {
            return Ok(8);
        };
        let [primary, secondary] = self.filter.options;
        let options = RouteOptions { primary, secondary };
        let y = if options.primary(primary::BLOCKED_BY_PEOPLE) {
            self.terrain_height(x, z, level)?
        } else {
            0.0
        };
        let check = SlotGoalCheck {
            object: if self.object_exists(first) { first } else { 0 },
            point: RoutePoint::at([x, y, z], level),
            lot: Some(lot),
            reference: second,
            path_type,
            options,
            blocking: false,
        };
        let result = self.slot_segment(&check, lot, end, Segment::Points)?;
        Ok(i32::from(result.code))
    }

    /// Standalone query. Its level comes from the position, but the sector
    /// and pool checks belong to the slot owner's current group.
    #[cfg(any(native_stubs, test))]
    pub(crate) fn direct_slot(
        &self,
        object: u64,
        name: u32,
        check_for_sims: bool,
        reference: u64,
        path_type: u32,
        is_exit: bool,
    ) -> Result<i32, Unsupported> {
        use crate::route_search::SearchWorld;

        let Some(matrix) = self.slot_matrix(object, name)? else {
            return Ok(8);
        };
        let Some((rotation, origin)) = self.transform(object)? else {
            return Ok(8);
        };
        let raw = position(matrix[3], &object_matrix(rotation, origin));
        let [x, y, z, _] = self.portal_slot(raw, object, path_type, is_exit)?;
        let level = self.level_of_point([x, y, z])?;
        let lot = self
            .objects
            .handle_for_guid(object)
            .and_then(|handle| self.objects.get(handle))
            .and_then(|state| self.lot(state.group));
        let [primary, secondary] = self.filter.options;
        let options = RouteOptions { primary, secondary };
        if let Some(lot) = lot {
            let local = lot.local([x, y, z]);
            if !lot.supports_slot(local, level)? {
                return Ok(8);
            }
            if self.is_pool_owner(lot.id, object)? {
                return Ok(0);
            }
            if options.primary(primary::DISABLE_PLANNING_AS_PEDESTRIAN)
                && lot.in_pool(local, level)?
            {
                return Ok(8);
            }
        }
        let result = self.slot_obstruction(&SlotGoalCheck {
            object,
            point: RoutePoint {
                position: [x, y, z, 1.],
                weight: 100.,
                level,
                slot_hash: name,
                ..Default::default()
            },
            lot: lot.map(|lot| lot.id),
            path_type,
            options,
            blocking: check_for_sims,
            reference,
        })?;
        Ok(i32::from(result.code))
    }

    #[cfg(any(native_stubs, test))]
    pub(super) fn is_pool_owner(&self, lot: u64, object: u64) -> Result<bool, Unsupported> {
        let key = Tgi {
            type_id: managers::POOLS_TYPE,
            group: 0,
            instance: lot,
        };
        let Some(entry) = self.package.entries().iter().find(|entry| entry.tgi == key) else {
            return Ok(false);
        };
        let bytes = self.package.read(entry).map_err(|_| Unsupported)?;
        let owners = managers::pool_owners(&bytes).map_err(|_| Unsupported)?;
        Ok(owners.contains(&object))
    }

    pub(in crate::route_search) fn slot_goal(
        &self,
        check: &SlotGoalCheck,
    ) -> Result<SlotGoalVerdict, Unsupported> {
        let result = self.slot_obstruction(check)?;
        Ok(SlotGoalVerdict {
            blocked: result.code != 0,
            blocker: result.owner,
        })
    }

    fn slot_obstruction(&self, check: &SlotGoalCheck) -> Result<Obstruction, Unsupported> {
        if !self.object_exists(check.object) {
            return Ok(Obstruction::CLEAR);
        }
        self.trace_stage("goal.slots.check");
        let wall_mounted = !check.options.primary(OVERRIDE)
            && self
                .catalog(check.object)?
                .is_some_and(|obj| obj.wall_placement & 0x4000 != 0);
        let tests = Tests::select(check.options, wall_mounted);
        let mut result = Obstruction::CLEAR;
        if tests.geometry {
            result.record(self.slot_geometry(check)?);
        }
        if tests.line_of_sight {
            self.trace_stage("goal.slots.visibility");
            if let Some(owner) = self.slot_visibility(check)? {
                result.record(Obstruction { code: 5, owner });
            }
        }
        if tests.people {
            result.record(self.slot_people(check, None)?);
        }
        Ok(result)
    }

    fn slot_geometry(&self, check: &SlotGoalCheck) -> Result<Obstruction, Unsupported> {
        let Some(lot) = check.lot else {
            return Ok(Obstruction::CLEAR);
        };
        self.trace_stage("goal.slots.near");
        let slot = &check.point;
        if let Some(nearby) = self.route_footprints_near(slot, 0.123, true, check.path_type)? {
            for handle in nearby {
                if self.footprint_id(handle)? != check.object
                    && matches!(self.footprint_kind(handle)?, 2 | 4 | 12 | 13 | 17 | 21 | 23)
                {
                    return Ok(Obstruction::WALL);
                }
            }
        }

        self.trace_stage("goal.slots.approach");
        let Some((rotation, mut approach)) = self.transform(check.object)? else {
            return Ok(Obstruction::CLEAR);
        };
        let catalog = self.catalog(check.object)?.unwrap_or_default();
        if catalog.build_categories & 0x20000 != 0 && catalog.object_flags & 0x0200_0000 == 0 {
            let Some(local) = self.routing_slot(check.object, APPROACH_SLOT)? else {
                return Ok(Obstruction { code: 8, owner: 0 });
            };
            let world = position(local[3], &object_matrix(rotation, approach));
            approach = self.snap_slot(world, check.object, check.path_type)?;
        }
        let mut end = [approach[0], approach[2]];
        let mut mode = Segment::Normal;
        let mut walls_only = None;

        let tables = self.lot_portals(lot, None).ok_or(Unsupported)?.lot;
        let geometry = tables.geometry.as_ref().ok_or(Unsupported)?;
        if let Some(shape) = geometry.footprint(check.object, slot.level)? {
            let handle = self.footprint_handle(lot, shape.index)?;
            let local = position(slot.position, &tables.connectivity.matrices[0]);
            if self.footprint_owner_part_contains(handle, 0, local)? {
                return Ok(Obstruction::CLEAR);
            }
            let kind = self.footprint_kind(handle)?;
            if matches!(kind, 1 | 9) {
                if let Some(group) = shape
                    .groups
                    .first()
                    .filter(|part| part.cached && !part.contours.is_empty())
                {
                    let [x, z] = nearest_contour_point(&group.contours, [local[0], local[2]]);
                    end = lot_to_world(&tables.local_to_world, x, z);
                    if kind == 9 || catalog.build_categories & 0x10000 != 0 {
                        mode = Segment::ThroughWall;
                    }
                    if kind == 9 {
                        walls_only = wall_check_end([slot.position[0], slot.position[2]], end);
                    }
                }
            }
        }
        let mut result = self.slot_segment(check, lot, end, mode)?;
        if result.code < Obstruction::WALL.code {
            if let Some(shorter) = walls_only {
                result.record(self.slot_segment(check, lot, shorter, Segment::WallsOnly)?);
            }
        }
        Ok(result)
    }

    fn slot_segment(
        &self,
        check: &SlotGoalCheck,
        lot: u64,
        [x, z]: [f32; 2],
        mode: Segment,
    ) -> Result<Obstruction, Unsupported> {
        self.trace_stage("goal.slots.segment");
        let start = &check.point;
        let end = RoutePoint::at([x, start.position[1], z], start.level);
        let mut cache = PortalCheckCache::new(Some(PlanParams {
            path_type: check.path_type,
            router: check.reference,
        }))
        .excepting([&check.object]);
        let mut options = check.options;
        if mode != Segment::WallsOnly && check.blocking {
            options.primary |= primary::BLOCKED_BY_PEOPLE;
        }
        cache.options = Some(options);
        cache.ignored.clone_from(&self.filter.ignored);
        let handles = self.lot_footprints_between(lot, start, &end, 0.25, true, &cache)?;
        let tables = self.lot_portals(lot, None).ok_or(Unsupported)?.lot;
        let local = |point: &RoutePoint| {
            let [x, _, z, _] = point.position;
            let [x, _, z, _] = transform_row([x, 0.0, z, 1.0], &tables.connectivity.matrices[0]);
            [x, z]
        };
        let (from, to) = (local(start), local(&end));
        let mut result = Obstruction::CLEAR;
        for handle in handles {
            let owner = self.footprint_owner_id(handle)?;
            if self.slot_excludes(check, owner)
                || (options.primary(PLATFORMS_NOT_BLOCKING)
                    && self.is_platform_owner(lot, owner)?)
                || !self.footprint_owner_c0(handle)?
            {
                continue;
            }
            let padding = self.route_shape_padding(handle)?;
            if !self.route_shape_intersects(handle, 0, from, to, padding)? {
                continue;
            }
            let kind = self.footprint_kind(handle)?;
            if mode == Segment::WallsOnly {
                if matches!(kind, 12 | 23) {
                    return Ok(Obstruction::WALL);
                }
                continue;
            }
            let record = match kind {
                1 => {
                    let context = FootprintRouteContext {
                        special_key: self.filter.follower,
                        keys: &self.filter.lock_keys,
                        ignored_owners: &self.filter.ignored,
                    };
                    if options.primary(PASS_THROUGH_OBJECTS)
                        || !self.objects.footprint_blocks_category_one(owner, context)
                    {
                        continue;
                    }
                    Obstruction { code: 3, owner }
                }
                20 if !options.primary(primary::BLOCKED_BY_PEOPLE) => continue,
                20 => Obstruction { code: 1, owner: 0 },
                12 | 23
                    if mode == Segment::ThroughWall
                        || options.primary(primary::PASS_THROUGH_WALLS) =>
                {
                    continue
                }
                12 | 23 => Obstruction::WALL,
                9 => Obstruction {
                    code: 6,
                    owner: self.footprint_id(handle)?,
                },
                16 | 29 if !options.primary(INCLUDE_LOT_TERRAIN) => continue,
                19 | 24 if mode != Segment::Points => continue,
                _ => Obstruction { code: 7, owner: 0 },
            };
            result.record(record);
        }

        if result.code == 0 && mode != Segment::WallsOnly {
            return self.slot_people(check, Some([x, z]));
        }
        Ok(result)
    }

    fn slot_excludes(&self, check: &SlotGoalCheck, owner: u64) -> bool {
        if (check.object != 0 && owner == check.object)
            || (check.reference != 0 && owner == check.reference)
            || self.filter.ignored.contains(&owner)
        {
            return true;
        }
        let object = |id| {
            self.objects
                .handle_for_guid(id)
                .and_then(|handle| self.objects.get(handle))
        };
        let parent = |id| object(id)?.transform?.parent.map(|parent| parent.guid);
        check.options.primary(IGNORE_PARENT) && parent(check.object) == Some(owner)
            || check.options.primary(IGNORE_CHILDREN)
                && object(check.object).is_some_and(|state| state.has_slots())
                && parent(owner) == Some(check.object)
    }

    pub(super) fn is_platform_owner(&self, lot: u64, owner: u64) -> Result<bool, Unsupported> {
        let mut records = self.slots.platforms.borrow_mut();
        let owners = match records.entry(lot) {
            Entry::Occupied(entry) => entry.into_mut(),
            Entry::Vacant(entry) => {
                let key = Tgi {
                    type_id: managers::PLATFORMS_TYPE,
                    group: 0,
                    instance: lot,
                };
                let ids =
                    if let Some(resource) = self.package.entries().iter().find(|e| e.tgi == key) {
                        let data = self.package.read(resource).map_err(|_| Unsupported)?;
                        managers::platform_owners(&data).map_err(|_| Unsupported)?
                    } else {
                        Vec::new()
                    };
                entry.insert(ids)
            }
        };
        Ok(owners.contains(&owner))
    }

    fn slot_people(
        &self,
        check: &SlotGoalCheck,
        end: Option<[f32; 2]>,
    ) -> Result<Obstruction, Unsupported> {
        if !check.blocking && !check.options.primary(primary::BLOCKED_BY_PEOPLE) {
            return Ok(Obstruction::CLEAR);
        }
        self.trace_stage("goal.slots.people");
        let [x, y, z] = check.point.xyz();
        let steps = if end.is_some() { 4 } else { 0 };
        let [dx, dz] = match end {
            Some([a, b]) => [(a - x) * 0.25, (b - z) * 0.25],
            None => [0.0; 2],
        };
        for step in 0..=steps {
            let p = [x + step as f32 * dx, y, z + step as f32 * dz];
            if let Some(owner) =
                self.person_in_range(p, 0.15, check.object, Some(check.reference))?
            {
                return Ok(Obstruction { code: 1, owner });
            }
        }
        Ok(Obstruction::CLEAR)
    }
}
