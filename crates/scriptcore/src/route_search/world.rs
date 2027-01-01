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

#[cfg(all(test, native_stubs))]
thread_local! {
    /// How often this thread read every lot of a mounted world.
    pub(crate) static FULL_READS: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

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

    /// The lots whose saved shapes are not those of their walls and floors.
    pub(crate) fn built_lots(
        package: &Package,
        lot_ids: impl IntoIterator<Item = u64>,
    ) -> Option<Vec<u64>> {
        let mut data = SavedLots::read(package, lot_ids)?;
        let tables = Arc::get_mut(&mut data.portals)?.iter_mut();
        let built = tables.filter_map(|(id, lot)| {
            let changed = super::geometry::rebuild(lot.geometry.as_mut()?, package, *id);
            (!changed.is_empty()).then_some(*id)
        });
        Some(built.collect())
    }

    /// Reads one lot again after its walls, floors or ground changed. The
    /// others stay. While a search holds the tables, or when the lot cannot be
    /// read, the cache is emptied instead and the next search reads them all.
    pub(crate) fn renew_lot(
        &mut self,
        package: &Package,
        id: u64,
        routing: &crate::saved_world_routing::SavedWorldRouting,
    ) {
        let Some(Some(data)) = self.0.get_mut() else {
            return;
        };
        if data.renew(package, id, routing).is_none() {
            self.0.take();
        }
    }

    /// Notes that the ground of a lot moved. Its shapes are made anew before
    /// the next route search and not here, since a script moves many vertices
    /// in a row.
    pub(crate) fn move_ground(&mut self, id: u64) {
        if let Some(Some(data)) = self.0.get_mut() {
            let ground = data.ground.get_mut();
            let ground = ground.unwrap_or_else(std::sync::PoisonError::into_inner);
            ground.stale.insert(id);
        }
    }

    fn renew_ground(
        &self,
        package: &Package,
        routing: &crate::saved_world_routing::SavedWorldRouting,
    ) {
        let Some(Some(data)) = self.0.get() else {
            return;
        };
        let mut ground = data
            .ground
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let stale = std::mem::take(&mut ground.stale);
        if stale.is_empty() {
            return;
        }
        let tables = ground
            .tables
            .get_or_insert_with(|| Arc::clone(&data.portals));
        let mut read: Vec<_> = data
            .lots
            .iter()
            .filter(|lot| stale.contains(&lot.id))
            .filter_map(|lot| Some((lot.id, read_portals(package, lot, &data.lots)?)))
            .collect();
        complete(&mut read, &data.lots, package, routing);
        let tables = Arc::make_mut(tables);
        for (id, table) in read {
            if let Some((_, old)) = tables.iter_mut().find(|(lot, _)| *lot == id) {
                *old = table;
                data.forget_edits(id);
            }
        }
    }

    /// Whether the edited tables are those that a full read gives.
    #[cfg(all(test, native_stubs))]
    pub(crate) fn is_current(
        &self,
        package: &Package,
        routing: &crate::saved_world_routing::SavedWorldRouting,
    ) -> bool {
        let ids = routing.lots.iter().map(|lot| lot.id());
        let all = SavedLots::read_mounted(package, ids, routing);
        let fresh = Self(OnceLock::from(all)).edited_portals(routing);
        self.renew_ground(package, routing);
        fresh.is_some() && self.edited_portals(routing) == fresh
    }

    /// The grid of heights that the searches have of a lot.
    #[cfg(all(test, native_stubs))]
    pub(crate) fn heights(&self, id: u64) -> Option<&[u8]> {
        let mut grids = self.0.get()?.as_ref()?.grids.iter();
        grids.find(|grid| grid.id == id)?.heights.as_deref()
    }

    /// The lot tables with the routing's shape edits applied. The edits
    /// only change with [`SavedWorldRouting::shape_revisions`], so searches
    /// share one copy until a revision or this cache changes. Where an owner
    /// without a registered shape may be is laid over that copy.
    pub(crate) fn edited_portals(
        &self,
        routing: &crate::saved_world_routing::SavedWorldRouting,
    ) -> Option<Arc<[(u64, LotPortals)]>> {
        let data = self.0.get()?.as_ref()?;
        let base = {
            let ground = data.ground.lock();
            let ground = ground.unwrap_or_else(std::sync::PoisonError::into_inner);
            Arc::clone(ground.tables.as_ref().unwrap_or(&data.portals))
        };
        let revisions = routing.shape_revisions();
        let mut edited = data
            .edited
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let current = match edited.take() {
            Some(current) if current.revisions == Some(revisions) => {
                crate::native_profile::tally("cache.edited.hit");
                current
            }
            last => {
                crate::native_profile::tally("cache.edited.miss");
                let mut portals = base;
                let last = last.as_ref().map(|last| (&*last.portals, &last.edits));
                let edits = super::geometry::apply_updates(&mut portals, last, routing);
                EditedPortals {
                    revisions: Some(revisions),
                    portals,
                    edits,
                    overlaid: None,
                }
            }
        };
        let current = edited.insert(current);
        let reach = routing.reach_revision();
        if let Some((_, portals)) = current.overlaid.as_ref().filter(|(at, _)| *at == reach) {
            return Some(Arc::clone(portals));
        }
        let mut portals = Arc::clone(&current.portals);
        super::geometry::apply_unknown(&mut portals, routing);
        current.overlaid = Some((reach, Arc::clone(&portals)));
        Some(portals)
    }

    fn refreshed(&self) -> Option<&super::world_portal_sync::LastRefreshed> {
        Some(&self.0.get()?.as_ref()?.refreshed)
    }

    /// The Location of a moved object. Like the lot query, take the first
    /// lot in cell order whose closed rectangle in its own LDES frame holds
    /// the point; `None` outside every lot. Then select the level without the
    /// floor test, and read the room from the definition every Location uses.
    /// The room grid does not hold the far edges of the lot: a point there is
    /// in room 0. `extents` are the world extents whose X/Z minimum anchors
    /// the lot cells.
    pub(crate) fn movement_location(
        &self,
        extents: Option<[f32; 4]>,
        position: [f32; 3],
    ) -> Result<Option<LotLocation>, LocationFailure> {
        let data = self
            .0
            .get()
            .and_then(Option::as_ref)
            .ok_or(LocationFailure {
                step: "cache",
                lot: None,
                local: None,
            })?;
        let origin = extents.map_or([0., 0.], |[x, z, _, _]| [x, z]);
        let cells = data
            .cells
            .get_or_init(|| super::height::LotCells::new(&data.lots, origin));
        let [x, _, z] = position;
        let Some(view) = cells
            .near([x, z])
            .map(|index| &data.lots[index])
            .find(|lot| lot.contains(lot.local([x, 0., z])))
        else {
            return Ok(None);
        };
        let local = view.local(position);
        let failure = |step| LocationFailure {
            step,
            lot: Some(view.id),
            local: Some([local.x, local.y, local.z]),
        };
        let level = view
            .floor_level_checked(local, false)
            .map_err(|Unsupported| failure("level"))?;
        let point = [local.x, local.z];
        let grids = data
            .grids
            .iter()
            .find(|g| g.id == view.id)
            .ok_or_else(|| failure("grids"))?;
        let room = grids
            .room_grid(oh_formats::lot::rooms::LOCATION as u32)
            .ok()
            .map(|rooms| {
                view.layer(level)
                    .and_then(|layer| rooms.room(point, layer))
                    .unwrap_or(0)
            });
        Ok(Some(LotLocation {
            lot: view.id,
            point,
            level,
            room,
        }))
    }

    /// Whether an object on this level of the lot can stand in water: on the
    /// ground of a submerged lot and on the lower deck of a houseboat. `None`
    /// for a lot without a view.
    pub(crate) fn reaches_water(&self, lot: u64, level: i32) -> Option<bool> {
        let lots = &self.0.get()?.as_ref()?.lots;
        let view = lots.iter().find(|view| view.id == lot)?;
        Some(level == 0 && view.submerged || level == 1 && view.special)
    }

    /// Whether the ground floor at a world point lies below the sea. A lot may
    /// have raised it above the sea bed. `None` when it cannot be read.
    #[cfg(native_stubs)]
    pub(crate) fn below_sea(
        &self,
        terrain: &super::height::terrain::Terrain,
        extents: Option<[f32; 4]>,
        sea: f32,
        [x, z]: [f32; 2],
    ) -> Option<bool> {
        let data = self.0.get()?.as_ref()?;
        let origin = extents.map_or([0., 0.], |[x, z, _, _]| [x, z]);
        let cells = data
            .cells
            .get_or_init(|| super::height::LotCells::new(&data.lots, origin));
        for index in cells.near([x, z]) {
            let view = &data.lots[index];
            let floor = view.routing_floor(view.local([x, 0., z]), 0, false).ok()?;
            if !super::height::missing(floor) {
                return Some(floor < sea);
            }
        }
        Some((terrain.height(x, z).ok()? as f32) < sea)
    }

    /// The level of the lot nearest to a world position, without the floor
    /// test. The outer `None` means that the lot's view is not read yet.
    #[cfg(native_stubs)]
    pub(crate) fn nearest_level(&self, lot: u64, position: [f32; 3]) -> Option<Option<i32>> {
        let data = self.0.get()?.as_ref()?;
        let view = data.lots.iter().find(|view| view.id == lot)?;
        Some(view.nearest_level(view.local(position), false).ok())
    }

    /// Read the lot views of the routing lots once, as the lot queries of a
    /// mounted reader do. The package is requested only while none are read,
    /// and a world without routing lots needs none.
    pub(crate) fn fill(
        &self,
        routing: &crate::saved_world_routing::SavedWorldRouting,
        package: impl FnOnce() -> Option<Arc<Package>>,
    ) {
        if self.0.get().is_some() {
            return;
        }
        if routing.lots.is_empty() {
            self.0.get_or_init(|| Some(SavedLots::empty()));
        } else if let Some(package) = package() {
            let ids = routing.lots.iter().map(|lot| lot.id());
            self.0
                .get_or_init(|| SavedLots::read_mounted(&package, ids, routing));
        }
    }

    /// A cache holding only the given lots, as a mounted reader fills it.
    #[cfg(test)]
    pub(crate) fn of_lots(package: &Package, lot_ids: impl IntoIterator<Item = u64>) -> Self {
        Self(OnceLock::from(SavedLots::read(package, lot_ids)))
    }
}

/// The lot part of a moved object's Location.
#[cfg(native_stubs)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct LotLocation {
    pub(crate) lot: u64,
    /// Lot-local X and Z.
    pub(crate) point: [f32; 2],
    pub(crate) level: i32,
    /// `None` without a readable room grid.
    pub(crate) room: Option<i16>,
}

/// The step of [`SearchCache::movement_location`] that could not be
/// answered, with the lot and the lot-local point when they are known.
#[cfg(native_stubs)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct LocationFailure {
    /// `cache` (no lot views: routing lots without a mounted package, or a
    /// lot whose LDES or placement order could not be read), `level` or
    /// `grids`.
    pub(crate) step: &'static str,
    pub(crate) lot: Option<u64>,
    pub(crate) local: Option<[f32; 3]>,
}

#[cfg(native_stubs)]
impl std::fmt::Display for LocationFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "step={}", self.step)?;
        if let Some(lot) = self.lot {
            write!(f, " lot={lot:016X}")?;
        }
        if let Some(local) = self.local {
            write!(f, " local={local:?}")?;
        }
        Ok(())
    }
}

struct SavedLots {
    lots: Arc<[LotView]>,
    cells: Arc<OnceLock<super::height::LotCells>>,
    portals: PortalTables,
    grids: Arc<[LotGrids]>,
    #[cfg(native_stubs)]
    ground: std::sync::Mutex<MovedGround>,
    /// `portals` with the routing's shape edits, for those revisions.
    #[cfg(native_stubs)]
    edited: std::sync::Mutex<Option<EditedPortals>>,
    /// What the last search made of its tables and the portal edits.
    #[cfg(native_stubs)]
    refreshed: super::world_portal_sync::LastRefreshed,
}

pub(super) type PortalTables = Arc<[(u64, LotPortals)]>;

/// Lots whose ground a script moved since the tables were read.
#[cfg(native_stubs)]
#[derive(Default)]
struct MovedGround {
    /// Those that still have the shapes from before.
    stale: std::collections::BTreeSet<u64>,
    /// What replaces [`SavedLots::portals`] once some were made anew.
    tables: Option<PortalTables>,
}

#[cfg(native_stubs)]
struct EditedPortals {
    /// `None` once a lot below the edits changed.
    revisions: Option<[u64; 5]>,
    portals: PortalTables,
    /// The edits that made them, to keep the lots that a change leaves alone.
    edits: super::geometry::AppliedEdits,
    /// `portals` with the places of misplaced owners, at that revision.
    overlaid: Option<(u64, PortalTables)>,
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
    /// Cell searches of this view, whose lot geometry never changes.
    pub(super) searches: RefCell<super::geometry::searches::Searches>,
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
    #[cfg(native_stubs)]
    fn empty() -> Self {
        Self {
            lots: Arc::new([]),
            cells: Default::default(),
            portals: Arc::new([]),
            grids: Arc::new([]),
            ground: Default::default(),
            edited: std::sync::Mutex::default(),
            refreshed: std::sync::Mutex::default(),
        }
    }

    /// The lots of a loaded world, whose passages saved without variants
    /// were completed when it finished loading.
    #[cfg(native_stubs)]
    fn read_mounted(
        package: &Package,
        lot_ids: impl IntoIterator<Item = u64>,
        routing: &crate::saved_world_routing::SavedWorldRouting,
    ) -> Option<Self> {
        #[cfg(test)]
        FULL_READS.with(|reads| reads.set(reads.get() + 1));
        let mut data = Self::read(package, lot_ids)?;
        if let Some(tables) = Arc::get_mut(&mut data.portals) {
            complete(tables, &data.lots, package, routing);
        }
        Some(data)
    }

    /// The tables below the shape edits of this lot are others now. The next
    /// search lays its edits over them and takes the other lots as they are.
    #[cfg(native_stubs)]
    fn forget_edits(&self, id: u64) {
        let mut edited = self
            .edited
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(edited) = &mut *edited {
            edited.revisions = None;
            edited.edits.forget(id);
        }
    }

    #[cfg(native_stubs)]
    fn renew(
        &mut self,
        package: &Package,
        id: u64,
        routing: &crate::saved_world_routing::SavedWorldRouting,
    ) -> Option<()> {
        let ground = self.ground.get_mut();
        let ground = ground.unwrap_or_else(std::sync::PoisonError::into_inner);
        ground.stale.remove(&id);
        if let Some(tables) = ground.tables.take() {
            self.portals = tables;
        }
        let at = self.lots.iter().position(|lot| lot.id == id)?;
        Arc::get_mut(&mut self.lots)?[at] = LotView::read(package, id)?;
        let lots = &self.lots;
        let read = read_portals(package, &lots[at], lots);
        let mut table = read.map(|portals| (id, portals));
        complete(table.as_mut_slice(), lots, package, routing);
        // A table or grid that comes or goes changes the lists.
        let place = self.portals.iter().position(|(lot, _)| *lot == id);
        match (place, table) {
            (Some(place), Some(table)) => Arc::make_mut(&mut self.portals)[place] = table,
            (None, None) => {}
            _ => return None,
        }
        let place = self.grids.iter().position(|grid| grid.id == id);
        match (place, LotGrids::read(package, id)) {
            (Some(place), Some(grid)) => Arc::get_mut(&mut self.grids)?[place] = grid,
            (None, None) => {}
            _ => return None,
        }
        self.cells = Default::default();
        self.forget_edits(id);
        Some(())
    }

    fn read(package: &Package, lot_ids: impl IntoIterator<Item = u64>) -> Option<Self> {
        let ids = super::height::ordered_lots(package, lot_ids)?;
        let lots = ids
            .into_iter()
            .map(|id| LotView::read(package, id))
            .collect::<Option<Vec<_>>>()?;
        let portals = lots
            .iter()
            .filter_map(|lot| Some((lot.id, read_portals(package, lot, &lots)?)))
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
            #[cfg(native_stubs)]
            ground: Default::default(),
            #[cfg(native_stubs)]
            edited: std::sync::Mutex::default(),
            #[cfg(native_stubs)]
            refreshed: std::sync::Mutex::default(),
        })
    }
}

/// The routing tables of one lot as they were saved.
fn read_portals(package: &Package, lot: &LotView, lots: &[LotView]) -> Option<LotPortals> {
    let key = Tgi {
        type_id: types::LOT_LOCATION,
        group: 0,
        instance: lot.id,
    };
    let entry = package.entries().iter().find(|entry| entry.tgi == key)?;
    let bytes = package.read(entry).ok()?;
    let mut portals = LotPortals::read(&bytes, lot.special)?;
    if let Some(geometry) = &mut portals.geometry {
        geometry.set_houseboats(lots);
    }
    Some(portals)
}

/// Brings tables just read from the package up to date with the session.
#[cfg(native_stubs)]
fn complete(
    tables: &mut [(u64, LotPortals)],
    lots: &[LotView],
    package: &Package,
    routing: &crate::saved_world_routing::SavedWorldRouting,
) {
    routing.portal_fills.apply(tables, lots);
    for (id, lot) in tables {
        if let Some(geometry) = lot.geometry.as_mut() {
            if routing.built_lots.contains(id) {
                super::geometry::rebuild(geometry, package, *id);
            }
        }
    }
}

impl<'a> SavedSearchWorld<'a> {
    /// The mounted reader behind a saved-world search, when there is one.
    #[cfg(native_stubs)]
    pub(crate) fn reader(&self) -> Option<&'a crate::saved_native_reader::Reader> {
        self.reader
    }

    /// The package that supplies the lots' resources.
    #[cfg(native_stubs)]
    pub(crate) fn package(&self) -> &'a Package {
        self.package
    }

    /// World sea height, or the dry-world value without world water.
    #[cfg(native_stubs)]
    pub(crate) fn sea_height(&self) -> f32 {
        self.sea_level.unwrap_or(NO_WATER_HEIGHT)
    }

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
            searches: RefCell::default(),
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
            .get_or_init(|| {
                let ids = routing.lots.iter().map(|lot| lot.id());
                SavedLots::read_mounted(package, ids, routing)
            })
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
        if let Some(calls) = calls {
            world.share(&mut calls.learned.borrow_mut());
        }
        cache.renew_ground(package, routing);
        world.portals = cache.edited_portals(routing)?;
        if world.refresh_portals(cache.refreshed()).is_err() {
            world.trace_stage("portal.refresh");
            world.fail(());
        }
        Some(world)
    }

    /// A world for questions about the slots of objects on `lot`. Its portal
    /// tables stay as saved; [`Self::current_lot`] reads the edited ones.
    #[cfg(native_stubs)]
    pub(crate) fn for_slot_queries(
        reader: &'a crate::saved_native_reader::Reader,
        package: &'a Package,
        cache: &SearchCache,
        ground: GroundHeight<'a>,
        lot: u64,
    ) -> Option<Self> {
        let mut world = Self::for_lot_queries(reader, package, cache, ground)?;
        // Only a rebuild reads the shapes, and these take long to update.
        if world.awaits_rebuild(lot) {
            let routing = world.routing?;
            cache.renew_ground(package, routing);
            world.portals = cache.edited_portals(routing)?;
        }
        Some(world)
    }

    /// Retain the first failed operation when a query must return a neutral value.
    pub(crate) fn trace_stage(&self, stage: &'static str) {
        crate::native_profile::stage(stage);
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

    /// The level by which TS3W compares a body with an area of `lot`: that of
    /// the highest floor below the point. The body can stand beside the lot,
    /// where the floors follow the world terrain.
    #[cfg(native_stubs)]
    pub(crate) fn body_level(&self, lot: &LotView, at: [f32; 3]) -> Result<i32, Unsupported> {
        let point = lot.local(at);
        if lot.contains(point) {
            return lot.floor_level(point);
        }
        let terrain = self.ground_sample([at[0], at[2]], 0, false, false, false)?;
        lot.floor_level_over_terrain(point, terrain)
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

    /// Level of a point on a smoothed path: the floor below in a pool, else
    /// the nearest level with a floor, or 0 outside all lots.
    pub(super) fn level_of_curve(&self, position: [f32; 3]) -> Result<i32, Unsupported> {
        let Some(lot) = self.lot_containing(position[0], position[2])? else {
            return Ok(0);
        };
        let point = lot.local(position);
        let level = lot.floor_level(point)?;
        if lot.in_pool(point, level)? {
            return Ok(level);
        }
        lot.nearest_level(point, true)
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
            .current_rigid_transform(object)
            .ok_or(Unsupported)?;
        let [x, y, z] = transform.position;
        Ok(Some((transform.rotation, [x, y, z, 0.0])))
    }
}

#[cfg(native_stubs)]
impl SavedSearchWorld<'_> {
    /// `OPENHOOD_ROUTE_TRACE` lists the first objects a plan ranges around.
    fn trace_target(&self, object: u64) {
        use std::fmt::Write;
        const LIMIT: usize = 4;
        let Some(trace) = &self.plan_trace else {
            return;
        };
        let mut trace = trace.borrow_mut();
        let field = format!(" goal_target={object:016X}");
        if trace.matches(" goal_target=").count() < LIMIT && !trace.contains(&field) {
            let _ = trace.write_str(&field);
        }
    }
}

impl RadialWorld for SavedSearchWorld<'_> {
    fn object_transform(&self, object: u64) -> Option<([f32; 4], [f32; 4])> {
        #[cfg(native_stubs)]
        self.trace_target(object);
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
pub(crate) mod tests {
    use oh_world::native_objects::{
        NativeGroupFrame, NativeLocation, NativeObjectState, NativeParent, NativeTransform,
        SlotAttachment,
    };

    use super::super::world_lot::tests::lot_package;
    use super::*;

    pub(crate) fn object(guid: u64, position: [f32; 3], level: Option<i32>) -> NativeObjectState {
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

    /// A plate put on a table during play is a route target like any other.
    #[test]
    fn an_object_created_in_play_stands_in_the_slot_that_holds_it() {
        let holder = |guid, position| {
            let mut state = object(guid, position, None);
            state.spatial.slots = true;
            state
        };
        let mut objects = NativeObjects::from_saved([holder(1, [3.0, 1.0, 2.0])]).unwrap();
        let frame = [
            [1.0, 0.0, 0.0, 0.0],
            [0.0, 1.0, 0.0, 0.75],
            [0.0, 0.0, 1.0, 0.5],
        ];
        for (guid, below) in [(2, 1), (3, 2)] {
            objects.insert_dynamic(holder(guid, [9.0; 3])).unwrap();
            let parent = NativeParent {
                guid: below,
                slot_hash: 7,
                flags: [1, 0],
            };
            assert_eq!(
                objects.attach_to_slot(guid, parent, frame, true),
                Some(SlotAttachment::Attached)
            );
        }
        let package = lot_package(0.0, [0, 0]);
        let world = SavedSearchWorld::new(&objects, &package, [0x77], None, &|_, _| None).unwrap();
        let place = |guid| RadialWorld::object_transform(&world, guid).map(|pose| pose.1);
        assert_eq!(place(2), Some([3.0, 1.75, 2.5, 0.0]));
        assert_eq!(place(3), Some([3.0, 2.5, 3.0, 0.0]));
        assert_eq!(world.world_failure(), Ok(()));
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

    #[cfg(native_stubs)]
    #[test]
    fn searches_share_the_edited_lot_tables_until_a_shape_edit() {
        use crate::route_search::geometry::tests::{changes::object_lot, Fixture};
        let mut lot = Fixture::default().lot();
        lot.geometry = Some(object_lot());
        let base: Arc<[(u64, LotPortals)]> = vec![(0x77, lot)].into();
        let cache = SearchCache(OnceLock::from(Some(SavedLots {
            portals: Arc::clone(&base),
            ..SavedLots::empty()
        })));
        let mut routing = crate::saved_world_routing::routing_fixture(1, false);
        let fresh = |routing: &crate::saved_world_routing::SavedWorldRouting| {
            let mut portals = Arc::clone(&base);
            super::super::geometry::apply_updates(&mut portals, None, routing);
            portals
        };
        let first = cache.edited_portals(&routing).unwrap();
        assert_eq!(first, fresh(&routing));
        assert!(Arc::ptr_eq(
            &first,
            &cache.edited_portals(&routing).unwrap()
        ));
        // Owner 102 has the object shape and its proxy on lot 0x77.
        routing.set_footprint_registration(102, false);
        let edited = cache.edited_portals(&routing).unwrap();
        assert_ne!(edited, first);
        assert_eq!(edited, fresh(&routing));
        assert!(Arc::ptr_eq(
            &edited,
            &cache.edited_portals(&routing).unwrap()
        ));
        // A repeated edit changes nothing and keeps the shared copy.
        routing.set_footprint_registration(102, false);
        assert!(Arc::ptr_eq(
            &edited,
            &cache.edited_portals(&routing).unwrap()
        ));
        // An owner that is not on the lot leaves its edited floors alone.
        routing.set_footprint_registration(555, false);
        let other = cache.edited_portals(&routing).unwrap();
        let floor = |tables: &PortalTables| {
            let geometry = tables[0].1.geometry.as_ref().unwrap();
            std::ptr::from_ref(geometry.levels().next().unwrap())
        };
        assert_eq!(floor(&other), floor(&edited));
        assert_ne!(floor(&fresh(&routing)), floor(&edited));
        assert_eq!(other, fresh(&routing));
        routing.set_footprint_registration(102, true);
        assert_eq!(cache.edited_portals(&routing).unwrap(), first);
    }

    /// The rebuilt walls of a lot reach the next search under the shape edits
    /// that were there before, without a new edit.
    #[cfg(native_stubs)]
    #[test]
    fn new_base_tables_of_a_lot_keep_the_shape_edits() {
        use crate::route_search::geometry::tests::{changes::object_lot, Fixture};
        let tables = |geometry| {
            let mut lot = Fixture::default().lot();
            lot.geometry = Some(geometry);
            lot
        };
        let mut cache = SearchCache(OnceLock::from(Some(SavedLots {
            portals: vec![(0x77, tables(object_lot())), (0x78, tables(object_lot()))].into(),
            ..SavedLots::empty()
        })));
        let mut routing = crate::saved_world_routing::routing_fixture(1, false);
        routing.set_footprint_registration(102, false);
        let before = cache.edited_portals(&routing).unwrap();
        // Another object of the lot is gone from the new tables.
        let mut rebuilt = object_lot();
        rebuilt.update(
            &[101].into(),
            &Default::default(),
            &Default::default(),
            &Default::default(),
        );
        assert_ne!(rebuilt, object_lot());
        let mut wanted: PortalTables = vec![
            (0x77, tables(rebuilt.clone())),
            (0x78, tables(object_lot())),
        ]
        .into();
        super::super::geometry::apply_updates(&mut wanted, None, &routing);
        let data = cache.0.get_mut().unwrap().as_mut().unwrap();
        Arc::make_mut(&mut data.portals)[0].1.geometry = Some(rebuilt);
        data.forget_edits(0x77);
        let after = cache.edited_portals(&routing).unwrap();
        assert_ne!(after, before);
        assert_eq!(after, wanted);
        // The other lot keeps its edited floors.
        let floor = |tables: &PortalTables| {
            let geometry = tables[1].1.geometry.as_ref().unwrap();
            std::ptr::from_ref(geometry.levels().next().unwrap())
        };
        assert_eq!(floor(&after), floor(&before));
    }

    /// The lots that an edit leaves alone share their portals with the tables
    /// before it, and the shapes of an edited lot are shared too.
    #[cfg(native_stubs)]
    #[test]
    fn an_edit_copies_neither_portals_nor_registered_shapes() {
        use crate::route_search::geometry::tests::{changes::object_lot, Fixture};
        let mut lot = Fixture::default().lot();
        lot.geometry = Some(object_lot());
        let base: PortalTables = vec![(0x77, lot)].into();
        let cache = SearchCache(OnceLock::from(Some(SavedLots {
            portals: Arc::clone(&base),
            ..SavedLots::empty()
        })));
        let mut routing = crate::saved_world_routing::routing_fixture(1, false);
        routing.set_footprint_registration(102, false);
        let edited = cache.edited_portals(&routing).unwrap();
        assert_ne!(edited, base);
        assert!(Arc::ptr_eq(
            &edited[0].1.connectivity,
            &base[0].1.connectivity
        ));
        let register = &edited[0].1.geometry.as_ref().unwrap().register;
        let mut longer = oh_formats::lot_routing::Geometry::clone(register);
        longer.append(register);
        let first = |register: &oh_formats::lot_routing::Geometry| {
            std::ptr::from_ref(register.object_shapes().next().unwrap())
        };
        assert_eq!(first(&longer), first(register));
        // A changed shape is the copy's own.
        let id = register.object_shapes().next().unwrap().index;
        longer.shape_mut(id).unwrap().flags ^= 1;
        assert_ne!(first(&longer), first(register));
        let base = &base[0].1.geometry.as_ref().unwrap().register;
        assert_eq!(register.shape(id), base.shape(id));
    }

    /// A created object that another edit leaves alone is not copied, and the
    /// tables are those of a fresh start.
    #[cfg(native_stubs)]
    #[test]
    fn an_edit_shares_the_shapes_from_elsewhere() {
        use crate::route_search::geometry::tests::{changes::object_lot, Fixture};
        let mut lot = Fixture::default().lot();
        lot.geometry = Some(object_lot());
        let base: PortalTables = vec![(5, lot)].into();
        let cache = SearchCache(OnceLock::from(Some(SavedLots {
            portals: Arc::clone(&base),
            ..SavedLots::empty()
        })));
        let mut routing =
            crate::saved_world_routing::SavedWorldRouting::shoreline_fixture().unwrap();
        let contour = |x: f32| vec![[x, 41.], [x + 0.5, 41.], [x + 0.5, 41.5], [x, 41.5]];
        for (sim, x) in [(900, 31.), (901, 32.), (900, 33.)] {
            routing
                .register_sim_contour(sim, (5, 0), 0, contour(x), false, None)
                .unwrap();
            let edited = cache.edited_portals(&routing).unwrap();
            let mut fresh = Arc::clone(&base);
            super::super::geometry::apply_updates(&mut fresh, None, &routing);
            assert_eq!(edited, fresh);
            assert_ne!(edited, base);
            for shape in routing.settled().values() {
                assert_eq!(Arc::strong_count(shape), 2);
            }
        }
    }

    /// A visitor without a registered shape walks across a lot.
    #[cfg(native_stubs)]
    #[test]
    fn the_place_of_an_unregistered_visitor_follows_it_through_the_lot_tables() {
        use crate::route_search::{
            geometry::tests::{at, changes::object_lot, Fixture},
            planner::{portal_state::PortalCheckCache, quadtree::CellWorld},
        };
        use crate::saved_world_routing::Reach;
        let mut lot = Fixture::default().lot();
        lot.geometry = Some(object_lot());
        let cache = SearchCache(OnceLock::from(Some(SavedLots {
            portals: vec![(0x77, lot)].into(),
            ..SavedLots::empty()
        })));
        let mut routing =
            crate::saved_world_routing::SavedWorldRouting::shoreline_fixture().unwrap();
        let mut step = |x: f32| {
            let tables = cache.edited_portals(&routing).unwrap();
            let placement = tables[0].1.geometry.as_ref().unwrap().placement;
            let [x, _, z] = placement.local_to_world([x, 0., 3.25]);
            let reach = Reach {
                center: [x, z],
                floors: None,
                lot: 0.4,
                world: 0.4,
            };
            routing.suspend_shapes(17, None, Some(reach));
            let base = cache.0.get().unwrap().as_ref().unwrap();
            let kept = base
                .edited
                .lock()
                .unwrap()
                .as_ref()
                .map(|e| Arc::clone(&e.portals));
            let tables = cache.edited_portals(&routing).unwrap();
            let again = cache.edited_portals(&routing).unwrap();
            assert!(Arc::ptr_eq(&tables, &again));
            let now = base
                .edited
                .lock()
                .unwrap()
                .as_ref()
                .map(|e| Arc::clone(&e.portals));
            let same = Arc::ptr_eq(&kept.unwrap(), &now.unwrap());
            let geometry = tables[0].1.geometry.as_ref().unwrap();
            let known = [0.5, 3.25].map(|x| {
                let point = at(x, 3.25);
                geometry.cell(point, &PortalCheckCache::default()).is_ok()
            });
            (known, same)
        };
        assert_eq!(step(0.5).0, [false, true], "at the entrance");
        // The edited tables below it are not built again.
        assert_eq!(step(3.25), ([true, false], true));
        assert_eq!(step(0.5), ([false, true], true));
    }

    #[cfg(native_stubs)]
    #[test]
    fn a_moved_object_takes_its_room_from_the_location_definition() {
        use oh_formats::lot::rooms;
        // `lot_package` writes room 5 of definition 0 only.
        let package = lot_package(0.0, [5, 0]);
        let key = rooms::resource_key(0x77);
        let entry = package.entries().iter().find(|e| e.tgi == key).unwrap();
        let mut grid = package.read(entry).unwrap().into_owned();
        grid[16..18].copy_from_slice(&9_i16.to_le_bytes());
        let package = package
            .with_overlay([(rooms::definition_key(0x77, 2), Some(grid))])
            .unwrap();
        let found = SearchCache::of_lots(&package, [0x77])
            .movement_location(None, [0.5, 4.0, 0.25])
            .unwrap()
            .unwrap();
        assert_eq!((found.level, found.room), (0, Some(9)));
    }

    /// A lot holds its edges, but its room grid ends before the far ones.
    #[cfg(native_stubs)]
    #[test]
    fn a_moved_object_on_the_far_edge_of_a_lot_is_in_room_0() {
        use crate::route_search::world_lot::tests::lot_package_at;
        let package = lot_package_at(0x77, [0., 5., 0.], 0., [5, 0], &[2]);
        let cache = SearchCache::of_lots(&package, [0x77]);
        for (point, level, room) in [
            ([0.5, 5., 0.25], 0, 5),
            ([2., 5., 0.25], 0, 0),
            ([0.25, 5., 2.], 0, 0),
            ([2., 5., 2.], 0, 0),
            ([2., 9., 2.], 1, 0),
        ] {
            let found = cache.movement_location(None, point).unwrap().unwrap();
            assert_eq!((found.level, found.room), (level, Some(room)), "{point:?}");
        }
        // Without the grid of the definition the room stays unknown.
        let bare = SearchCache::of_lots(&lot_package(0., [5, 0]), [0x77]);
        let found = bare.movement_location(None, [2., 5., 2.]).unwrap().unwrap();
        assert_eq!(found.room, None);
    }

    #[cfg(native_stubs)]
    #[test]
    fn movement_location_takes_the_lot_from_its_own_frame_and_names_a_failed_step() {
        let package = lot_package(0.0, [0; 2]);
        let cache = SearchCache::of_lots(&package, [0x77]);
        // The closed 2 by 2 rectangle includes its edge but not a point past it.
        assert_eq!(cache.movement_location(None, [1.0, 5.0, 2.001]), Ok(None));
        let edge = cache.movement_location(None, [1.0, 5.0, 2.0]).unwrap();
        assert_eq!(
            edge.map(|l| (l.lot, l.point, l.level)),
            Some((0x77, [1.0, 2.0], 0))
        );
        let empty = SearchCache::default().movement_location(None, [1.0, 5.0, 1.0]);
        assert_eq!(empty.unwrap_err().to_string(), "step=cache");
        // Without its floor heights the lot cannot select a level.
        let mut writer = oh_dbpf::PackageWriter::new();
        for entry in package.entries() {
            if entry.tgi != oh_formats::lot::floors::height_grid_key(0x77) {
                writer
                    .add(entry.tgi, &package.read(entry).unwrap(), false)
                    .unwrap();
            }
        }
        let package = Package::from_bytes(writer.finish().unwrap()).unwrap();
        let failure = SearchCache::of_lots(&package, [0x77])
            .movement_location(None, [1.0, 5.5, 1.5])
            .unwrap_err();
        assert_eq!(
            failure.to_string(),
            "step=level lot=0000000000000077 local=[1.0, 0.5, 1.5]"
        );
    }
}
