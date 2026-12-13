//! The search world over OpenHood's saved world: native objects, saved lots
//! and the world water. Implements [`RadialWorld`] and [`SearchWorld`].
//!
//! The radial queries cannot fail by signature, so a query that would need
//! data OpenHood does not model records the failure and answers a neutral
//! value; [`SearchWorld::world_failure`] then turns the whole search into
//! [`Unsupported`]. A mounted reader supplies the world graph, live portal
//! changes and terrain for the planner. The Russian specification is the
//! "Мир поиска" section of
//! `docs/scriptcore/RouteSearch.md`.

use std::{
    cell::{Cell, RefCell},
    sync::{Arc, OnceLock},
};

use oh_dbpf::{Package, Tgi};
use oh_formats::types;
use oh_world::native_objects::NativeObjects;

use super::{
    goal_lot::LotGoalPoints,
    radial::{LotProbe, RadialWorld},
    world_candidate::{CandidateData, LotGrids},
    world_lot::LotView,
    world_lot_goals,
    world_portals::{LotPortalWorld, LotPortals},
    world_space, SearchWorld,
};
use crate::route_plan::{GoalCandidate, PathPlan, SearchRequest, Unsupported};

/// Fallback world water height when the world has no water object.
const NO_WATER_HEIGHT: f32 = -100.0;

/// Ground height for `(x, z, 0, 1, 0, 0, 0, 0, 1)`. Prefer the floor of the lot
/// at the point, then the terrain. Return `None` if neither is available.
pub(crate) type GroundHeight<'a> = &'a dyn Fn(f32, f32) -> Option<f32>;

/// World rotation quaternion and position of a Transform.
type Pose = ([f32; 4], [f32; 4]);

/// The immutable part of one mounted package. Never retain object or filter
/// state here; both change during managed post-load.
#[derive(Default)]
pub(crate) struct SearchCache(OnceLock<Option<SavedLots>>);

#[cfg(native_stubs)]
impl SearchCache {
    /// Lot cells and portal geometry do not depend on the edited vertex.
    /// Keep both copies of the elevation grids in sync. An outstanding
    /// search owns its previous snapshot, so rebuild lazily in that case.
    pub(crate) fn update_elevations(&mut self, id: u64, heights: &[u8], water: Option<&[u8]>) {
        let Some(Some(data)) = self.0.get_mut() else {
            return;
        };
        let (Some(lots), Some(grids)) =
            (Arc::get_mut(&mut data.lots), Arc::get_mut(&mut data.grids))
        else {
            self.0.take();
            return;
        };
        if let Some(lot) = lots.iter_mut().find(|lot| lot.id == id) {
            lot.heights = Some(heights.to_vec());
            lot.water = Ok(water.map(<[u8]>::to_vec));
        }
        if let Some(grid) = grids.iter_mut().find(|grid| grid.id == id) {
            grid.heights = Some(heights.to_vec());
            grid.water = water.map(<[u8]>::to_vec);
        }
    }

    /// Use the standard room definition also used to mount saved objects.
    pub(crate) fn movement_location(
        &self,
        lot: u64,
        position: [f32; 3],
    ) -> Result<([f32; 2], i32, Option<i16>), Unsupported> {
        let data = self.0.get().and_then(Option::as_ref).ok_or(Unsupported)?;
        let view = data.lots.iter().find(|l| l.id == lot).ok_or(Unsupported)?;
        let local = view.local(position);
        let level = view.floor_level_checked(local, false)?;
        let point = [local.x, local.z];
        let grids = data.grids.iter().find(|g| g.id == lot).ok_or(Unsupported)?;
        let room = grids
            .room_grid(0)
            .ok()
            .and_then(|rooms| rooms.room(point, view.layer(level)?));
        Ok((point, level, room))
    }
}

struct SavedLots {
    lots: Arc<[LotView]>,
    cells: Arc<OnceLock<super::height::LotCells>>,
    portals: Arc<[(u64, LotPortals)]>,
    grids: Arc<[LotGrids]>,
}

/// The routing job's private, sorted copy of the route's lists.
#[derive(Default)]
pub(crate) struct RouteFilter {
    pub(crate) options: [u64; 2],
    pub(crate) follower: u64,
    pub(crate) lock_keys: Vec<u64>,
    pub(crate) ignored: Vec<u64>,
    pub(crate) preferred_portal: u64,
    pub(crate) end_turn_ignored: Vec<u64>,
    pub(crate) forbidden_portals: Vec<u64>,
}

impl RouteFilter {
    pub(crate) fn new(filter: &oh_formats::save_native::route::Filter, forbidden: &[u64]) -> Self {
        fn unique(values: &[u64]) -> Vec<u64> {
            let mut copy = values.to_vec();
            copy.sort_unstable();
            copy.dedup();
            copy
        }
        let [primary, secondary, follower] = filter.leading_objects;
        Self {
            options: [primary, secondary],
            follower,
            lock_keys: unique(&filter.leading_lists[0]),
            ignored: unique(&filter.leading_lists[1]),
            preferred_portal: filter.trailing_object,
            end_turn_ignored: unique(&filter.trailing_list),
            forbidden_portals: unique(forbidden),
        }
    }
}

/// The saved world as the route search sees it.
pub(crate) struct SavedSearchWorld<'a> {
    pub(super) objects: &'a NativeObjects,
    /// Supplemental lot resources, including wall graphs and platforms.
    pub(super) package: &'a Package,
    pub(super) lots: Arc<[LotView]>,
    pub(super) cells: Arc<OnceLock<super::height::LotCells>>,
    /// The saved portal tables of the lots that have readable ones.
    pub(super) portals: Arc<[(u64, LotPortals)]>,
    /// World water `+0x60`, field `+0x14`.
    pub(super) sea_level: Option<f32>,
    pub(super) ground: GroundHeight<'a>,
    failed: Cell<bool>,
    stage: Cell<&'static str>,
    #[cfg(native_stubs)]
    pub(crate) plan_trace: Option<RefCell<String>>,
    pub(super) callbacks: Option<&'a super::world_callbacks::PortalCalls>,
    pub(crate) adjustment: RefCell<Option<super::GoalLocation>>,
    pub(super) filter: RouteFilter,
    #[cfg(native_stubs)]
    pub(super) routing: Option<&'a crate::saved_world_routing::SavedWorldRouting>,
    /// Access changes for this search, indexed by dense street vertex.
    #[cfg(native_stubs)]
    pub(super) updated_exits: OnceLock<Result<super::planner::streets::UpdatedExits, Unsupported>>,
    #[cfg(native_stubs)]
    pub(super) reader: Option<&'a crate::saved_native_reader::Reader>,
    /// What the candidate test and the goal filter read besides the above.
    pub(super) candidate: CandidateData<'a>,
    pub(super) slots: super::world_slots::SlotData,
}

impl SavedLots {
    fn read(package: &Package, lot_ids: impl IntoIterator<Item = u64>) -> Option<Self> {
        let ids = super::height::ordered_lots(package, lot_ids)?;
        let lots = ids
            .into_iter()
            .map(|id| LotView::read(package, id))
            .collect::<Option<Vec<_>>>()?;
        let portals = lots
            .iter()
            .filter_map(|lot| {
                let key = Tgi {
                    type_id: types::LOT_LOCATION,
                    group: 0,
                    instance: lot.id,
                };
                let entry = package.entries().iter().find(|entry| entry.tgi == key)?;
                let bytes = package.read(entry).ok()?;
                let mut portals = LotPortals::read(&bytes, lot.special)?;
                if let Some(geometry) = &mut portals.geometry {
                    geometry.set_houseboats(&lots);
                }
                Some((lot.id, portals))
            })
            .collect();
        let grids = lots
            .iter()
            .filter_map(|lot| LotGrids::read(package, lot.id))
            .collect();
        Some(Self {
            lots: lots.into(),
            cells: Default::default(),
            portals,
            grids,
        })
    }
}

impl<'a> SavedSearchWorld<'a> {
    fn from_lots(
        objects: &'a NativeObjects,
        package: &'a Package,
        data: &SavedLots,
        sea_level: Option<f32>,
        ground: GroundHeight<'a>,
    ) -> Self {
        Self {
            objects,
            package,
            lots: Arc::clone(&data.lots),
            cells: Arc::clone(&data.cells),
            portals: Arc::clone(&data.portals),
            sea_level,
            ground,
            failed: Cell::new(false),
            stage: Cell::new("start.follower"),
            #[cfg(native_stubs)]
            plan_trace: None,
            callbacks: None,
            adjustment: RefCell::new(None),
            filter: RouteFilter::default(),
            #[cfg(native_stubs)]
            routing: None,
            #[cfg(native_stubs)]
            updated_exits: OnceLock::new(),
            #[cfg(native_stubs)]
            reader: None,
            slots: Default::default(),
            candidate: CandidateData {
                lots: Arc::clone(&data.grids),
                ..CandidateData::default()
            },
        }
    }

    /// A standalone world for a package without a mounted reader.
    pub(crate) fn new(
        objects: &'a NativeObjects,
        package: &'a Package,
        lot_ids: impl IntoIterator<Item = u64>,
        sea_level: Option<f32>,
        ground: GroundHeight<'a>,
    ) -> Option<Self> {
        let data = SavedLots::read(package, lot_ids)?;
        Some(Self::from_lots(objects, package, &data, sea_level, ground))
    }

    /// The world of a mounted reader: its objects, its routing lots and sea
    /// level, and the reader's ground height.
    #[cfg(native_stubs)]
    pub(crate) fn for_lot_queries(
        reader: &'a crate::saved_native_reader::Reader,
        package: &'a Package,
        cache: &SearchCache,
        ground: GroundHeight<'a>,
    ) -> Option<Self> {
        let routing = reader.routing.as_ref()?;
        let data = cache
            .0
            .get_or_init(|| SavedLots::read(package, routing.lots.iter().map(|lot| lot.id())))
            .as_ref()?;
        let mut world = Self::from_lots(&reader.world, package, data, routing.sea_level, ground);
        world.reader = Some(reader);
        world.routing = Some(routing);
        Some(world)
    }

    /// Route searches additionally need the live portal state and callbacks.
    #[cfg(native_stubs)]
    pub(crate) fn from_routing(
        reader: &'a crate::saved_native_reader::Reader,
        package: &'a Package,
        cache: &SearchCache,
        ground: GroundHeight<'a>,
        sources: super::world_candidate::WorldSources<'a>,
        filter: RouteFilter,
        calls: Option<&'a super::world_callbacks::PortalCalls>,
    ) -> Option<Self> {
        let mut world = Self::for_lot_queries(reader, package, cache, ground)?;
        let routing = world.routing?;
        world.candidate.sources = sources;
        world.filter = filter;
        world.callbacks = calls;
        super::geometry::apply_updates(&mut world.portals, routing);
        if world.refresh_portals().is_err() {
            world.trace_stage("portal.refresh");
            world.fail(());
        }
        Some(world)
    }

    /// Retain the first failed operation when a query must return a neutral value.
    pub(crate) fn trace_stage(&self, stage: &'static str) {
        if !self.failed.get() {
            self.stage.set(stage);
        }
    }

    pub(crate) fn last_stage(&self) -> &'static str {
        self.stage.get()
    }

    /// The planner's portal tables of a lot (`LotRouting+0x90`) for a plan
    /// with `path_type`; `None` when the lot has no readable LOT_LOCATION.
    /// Failures of the tables land in [`SearchWorld::world_failure`].
    pub(crate) fn lot_portals(
        &self,
        lot: u64,
        path_type: Option<u32>,
    ) -> Option<LotPortalWorld<'_>> {
        let (_, lot) = self.portals.iter().find(|(id, _)| *id == lot)?;
        Some(LotPortalWorld {
            lot,
            path_type,
            world: self,
        })
    }

    /// [`world_space::point_class`] on a lot's tables; unsupported for a
    /// lot without readable tables.
    pub(crate) fn point_class(
        &self,
        lot: u64,
        x: f32,
        z: f32,
        level: i32,
    ) -> Result<Option<i8>, Unsupported> {
        let (_, portals) = self
            .portals
            .iter()
            .find(|(id, _)| *id == lot)
            .ok_or(Unsupported)?;
        world_space::point_class(portals, x, z, level)
    }

    pub(super) fn fail<T>(&self, value: T) -> T {
        self.failed.set(true);
        value
    }

    pub(super) fn settle<T>(&self, result: Result<T, Unsupported>, value: T) -> T {
        result.unwrap_or_else(|Unsupported| self.fail(value))
    }

    pub(crate) fn lot(&self, id: u64) -> Option<&LotView> {
        self.lots.iter().find(|lot| lot.id == id)
    }

    /// First lot in hierarchy order whose closed bounds contain the point.
    pub(crate) fn lot_containing(&self, x: f32, z: f32) -> Result<Option<&LotView>, Unsupported> {
        Ok(self
            .lots_near(x, z)
            .find(|lot| lot.contains(lot.local([x, 0., z]))))
    }

    /// Level on the lot under the point, or 0 outside all lots.
    pub(super) fn level_of_point(&self, position: [f32; 3]) -> Result<i32, Unsupported> {
        match self.lot_containing(position[0], position[2])? {
            Some(lot) => lot.point_level(position),
            None => Ok(0),
        }
    }

    /// Use the object's Location level at `+0x18`, treating `INT_MAX` as 0.
    /// Fall back to the level at its Transform position, then to 0.
    fn level_of_object(&self, object: u64) -> Result<i32, Unsupported> {
        let state = self
            .objects
            .handle_for_guid(object)
            .and_then(|handle| self.objects.get(handle))
            .ok_or(Unsupported)?;
        if let Some(location) = state.location {
            return Ok(if location.level == i32::MAX {
                0
            } else {
                location.level
            });
        }
        match self.transform(object)? {
            Some((_, position)) => self.level_of_point([position[0], position[1], position[2]]),
            None => Ok(0),
        }
    }

    /// Keep the world quaternion. Reconstructing it from the basis of a
    /// resolved pose would round it again before building the slot matrix.
    pub(super) fn transform(&self, object: u64) -> Result<Option<Pose>, Unsupported> {
        let Some(state) = self
            .objects
            .handle_for_guid(object)
            .and_then(|handle| self.objects.get(handle))
        else {
            return Ok(None);
        };
        if state.transform.is_none() {
            return Ok(None);
        }
        let transform = self
            .objects
            .saved_world_transform(object)
            .or_else(|| state.world_transform())
            .ok_or(Unsupported)?;
        let [x, y, z] = transform.position;
        Ok(Some((transform.rotation, [x, y, z, 0.0])))
    }
}

impl RadialWorld for SavedSearchWorld<'_> {
    fn object_transform(&self, object: u64) -> Option<([f32; 4], [f32; 4])> {
        let result = self.transform(object);
        self.settle(result, None)
    }

    fn object_exists(&self, object: u64) -> bool {
        self.objects.handle_for_guid(object).is_some()
    }

    fn object_level(&self, object: u64) -> i32 {
        let result = self.level_of_object(object);
        self.settle(result, 0)
    }

    fn point_level(&self, position: [f32; 4]) -> i32 {
        let result = self.level_of_point([position[0], position[1], position[2]]);
        self.settle(result, 0)
    }

    fn lot_at(&self, x: f32, z: f32) -> Option<u64> {
        let result = self.lot_containing(x, z).map(|lot| lot.map(|lot| lot.id));
        self.settle(result, None)
    }

    fn lot_probe(&self, lot: u64, position: [f32; 4]) -> LotProbe {
        let probe = || -> Result<LotProbe, Unsupported> {
            let view = self.lot(lot).ok_or(Unsupported)?;
            let point = view.local([position[0], position[1], position[2]]);
            // Find the nearest level that passes the floor test.
            let level = view.nearest_level(point, true)?;
            Ok(LotProbe {
                level,
                on_grid: view.basement_tile(point, level)?,
                level_above: view.in_pool(point, level)?,
                special_kind: view.special,
            })
        };
        let result = probe();
        self.settle(result, LotProbe::default())
    }

    /// A surface lookup can fail even when the same point has a known floor.
    fn routing_height(&self, x: f32, z: f32, level: i32, water: bool, objects: bool) -> f32 {
        self.trace_stage("goal.height");
        self.settle(self.route_height_at(x, z, level, water, objects), 0.0)
    }

    /// Read the world water height with the dry-world fallback.
    fn water_height(&self) -> f32 {
        self.sea_level.unwrap_or(NO_WATER_HEIGHT)
    }
}

impl SearchWorld for SavedSearchWorld<'_> {
    fn goal_location(
        &self,
        goal: &super::RouteGoal,
        target: Option<u64>,
    ) -> Result<super::GoalLocation, Unsupported> {
        self.current_goal(goal, target)
    }

    fn stage(&self, name: &'static str) {
        self.trace_stage(name);
    }

    /// A missing follower has level 0, just like a null object.
    fn follower_level(&self, follower: u64) -> Result<i32, Unsupported> {
        if self.objects.handle_for_guid(follower).is_none() {
            return Ok(0);
        }
        self.level_of_object(follower)
    }

    #[cfg(native_stubs)]
    fn plan(
        &self,
        request: &SearchRequest<'_>,
        accepted: &[GoalCandidate],
    ) -> Result<PathPlan, Unsupported> {
        if self.reader.is_none() || self.routing.is_none() {
            return Err(Unsupported);
        }
        super::planner::plan_route(self, request, accepted)
    }

    #[cfg(not(native_stubs))]
    fn plan(&self, _: &SearchRequest<'_>, _: &[GoalCandidate]) -> Result<PathPlan, Unsupported> {
        Err(Unsupported)
    }

    fn world_failure(&self) -> Result<(), Unsupported> {
        if self.failed.replace(false) {
            Err(Unsupported)
        } else {
            Ok(())
        }
    }

    fn lot_point_in_pool(&self, lot: u64, position: [f32; 4]) -> Result<bool, Unsupported> {
        self.lot(lot)
            .ok_or(Unsupported)?
            .point_in_pool([position[0], position[1], position[2]])
    }

    fn lot_is_special(&self, lot: u64) -> Result<bool, Unsupported> {
        Ok(self.lot(lot).ok_or(Unsupported)?.special)
    }

    /// An unknown lot has no goals. For a saved lot, prepare its portal links
    /// and test boundary midpoints. Missing or unreadable `LOT_LOCATION` data
    /// yields `Unsupported`.
    fn lot_goal_points(
        &self,
        lot: u64,
        on_land: bool,
    ) -> Result<Option<LotGoalPoints>, Unsupported> {
        let Some(view) = self.lot(lot) else {
            return Ok(None);
        };
        let map = self.lot_portals(lot, None).ok_or(Unsupported)?;
        let portals = map.prepared(map.lot.lot_area)?;
        world_lot_goals::goal_points(&portals, view, on_land.then(|| self.water_height()))
    }

    fn has_slots(&self, object: u64) -> Result<bool, Unsupported> {
        Ok(self
            .objects
            .handle_for_guid(object)
            .and_then(|handle| self.objects.get(handle))
            .is_some_and(|state| state.has_slots()))
    }

    fn slot_matrix(&self, object: u64, slot: u32) -> Result<Option<[[f32; 4]; 4]>, Unsupported> {
        self.trace_stage("goal.slots.matrix");
        if !self.objects.slot_enabled(object, slot) {
            return Ok(None);
        }
        self.routing_slot(object, slot)
    }

    fn snap_slot_point(
        &self,
        point: [f32; 4],
        object: u64,
        slot_type: u32,
    ) -> Result<[f32; 4], Unsupported> {
        self.trace_stage("goal.slots.snap");
        self.snap_slot(point, object, slot_type)
    }

    fn check_slot_goal(
        &self,
        check: &super::goal_slot::SlotGoalCheck,
    ) -> Result<super::goal_slot::SlotGoalVerdict, Unsupported> {
        self.slot_goal(check)
    }
}

#[cfg(test)]
pub(super) mod tests {
    use oh_world::native_objects::{
        NativeGroupFrame, NativeLocation, NativeObjectState, NativeParent, NativeTransform,
    };

    use super::super::world_lot::tests::lot_package;
    use super::*;

    pub(in super::super) fn object(
        guid: u64,
        position: [f32; 3],
        level: Option<i32>,
    ) -> NativeObjectState {
        NativeObjectState {
            guid,
            group: 1,
            group_origin: [0.0; 3],
            group_heading: 0.0,
            destination_frame: Some(NativeGroupFrame::default()),
            spatial: Default::default(),
            lighting_dimmer: None,
            sacs: false,
            audio: false,
            catalog: None,
            preset: None,
            visual: None,
            slot_resource: None,
            managed_record: None,
            transform: Some(NativeTransform {
                position,
                rotation: [0.0, 0.0, 0.0, 1.0],
                parent: None,
            }),
            location: level.map(|level| NativeLocation {
                flags: 0,
                x: 0.0,
                z: 0.0,
                level,
            }),
        }
    }

    #[test]
    fn slot_owner_uses_the_moved_group_and_resolved_static_parent_chain() {
        let mut parent = object(1, [3.0, 5.0, 2.0], None);
        parent.group_origin = [2.0, 5.0, 1.0];
        parent.destination_frame = Some(NativeGroupFrame {
            origin: [10.0, 0.0, -1.0],
            heading: 0.0,
        });
        let attached = |guid, slot_hash, bone| {
            let mut child = object(guid, [0.5, 0.0, 0.0], None);
            child.transform.as_mut().unwrap().parent = Some(NativeParent {
                guid: 1,
                slot_hash,
                flags: [1, bone],
            });
            child
        };
        let slot = [
            [1.0, 0.0, 0.0, 0.0],
            [0.0, 1.0, 0.0, 2.0],
            [0.0, 0.0, 1.0, 1.0],
        ];
        let objects = NativeObjects::from_saved_with_slots(
            [
                parent,
                attached(2, 41, 0),
                attached(3, 42, 0),
                attached(4, 41, 1),
            ],
            [((1, 41), slot)],
        )
        .unwrap();
        let package = lot_package(0.0, [0, 0]);
        let world = SavedSearchWorld::new(&objects, &package, [0x77], None, &|_, _| None).unwrap();
        assert_eq!(
            world.transform(1).unwrap().unwrap().1,
            [11.0, 0.0, 0.0, 0.0]
        );
        assert_eq!(
            world.transform(2).unwrap().unwrap().1,
            [11.5, 2.0, 1.0, 0.0]
        );
        assert_eq!(world.transform(3), Err(Unsupported));
        assert_eq!(world.transform(4), Err(Unsupported));
        assert_eq!(world.transform(5), Ok(None));
    }

    #[test]
    fn levels_come_from_locations_lots_and_the_terrain() {
        let objects = NativeObjects::from_saved([
            object(10, [1.0, 8.0, 1.0], None),
            object(11, [50.0, 0.0, 50.0], Some(i32::MAX)),
            object(12, [1.0, 5.0, 1.0], Some(-1)),
        ])
        .unwrap();
        let package = lot_package(0.0, [0, 0]);
        let ground = |_: f32, _: f32| Some(4.0);
        let world = SavedSearchWorld::new(&objects, &package, [0x77], None, &ground).unwrap();
        assert!(std::ptr::eq(world.package, &package));
        // Object 10 has no Location: the lot level under its position.
        assert_eq!(world.object_level(10), 1);
        assert_eq!(world.object_level(11), 0);
        assert_eq!(world.object_level(12), -1);
        assert_eq!(world.follower_level(99), Ok(0));
        assert_eq!(world.lot_at(1.0, 1.0), Some(0x77));
        assert_eq!(world.lot_at(3.0, 1.0), None);
        assert_eq!(world.point_level([30.0, 9.0, 30.0, 0.0]), 0);
        assert_eq!(world.water_height(), -100.0);
        assert_eq!(world.world_failure(), Ok(()));
        assert_eq!(
            world.object_transform(10),
            Some(([0.0, 0.0, 0.0, 1.0], [1.0, 8.0, 1.0, 0.0]))
        );
        assert_eq!(world.routing_height(9.0, 9.0, 0, true, false), 4.0);
        assert_eq!(world.world_failure(), Ok(()));
    }

    #[test]
    fn unmodeled_queries_fail_the_search_once() {
        let objects = NativeObjects::from_saved([]).unwrap();
        let package = lot_package(0.0, [4, 0]);
        let ground = |_: f32, _: f32| None;
        let world = SavedSearchWorld::new(&objects, &package, [0x77], Some(2.0), &ground).unwrap();
        // A room with no deck has no pool.
        assert_eq!(world.point_level([0.5, 5.0, 0.5, 0.0]), 0);
        assert_eq!(world.world_failure(), Ok(()));
        // Neither terrain nor bridge information is available here.
        world.routing_height(9.0, 9.0, 0, true, true);
        assert_eq!(world.world_failure(), Err(Unsupported));
        assert_eq!(world.world_failure(), Ok(()));
        assert_eq!(world.water_height(), 2.0);
        assert_eq!(world.lot_goal_points(0x77, false), Err(Unsupported));
        assert_eq!(world.lot_goal_points(5, false), Ok(None));
        assert!(SavedSearchWorld::new(&objects, &package, [0x78], None, &ground).is_none());
    }
}
