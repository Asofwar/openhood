//! A configurable world for the tests of the candidate test and the filter.

use std::cell::RefCell;

use super::{
    candidate::{CandidateWorld, LotRestriction},
    filter::{FilterWorld, Refused},
    filter_trace::write_refused,
    point::RoutePoint,
    radial::{LotProbe, RadialWorld},
};
use crate::route_plan::{SearchRequest, Unsupported};

type Lot = Box<dyn Fn(f32, f32) -> Option<u64>>;
type LotPoint<T> = Box<dyn Fn(u64, &RoutePoint) -> T>;
type Near = Box<dyn Fn(&RoutePoint) -> Option<Vec<u64>>>;
type Between = Box<dyn Fn(&RoutePoint, &RoutePoint) -> Option<Vec<u64>>>;
type Search = Box<dyn Fn(u32, &[u32]) -> i32>;

/// One footprint handle.
#[derive(Clone, Debug, Default)]
pub(crate) struct Footprint {
    /// Vslot `4`.
    pub(crate) id: u64,
    /// Owner vslot `0x84`.
    pub(crate) owner_id: u64,
    pub(crate) kind: u32,
    /// Vslot `0x1C(0)`.
    pub(crate) flag: bool,
    pub(crate) c0: bool,
    pub(crate) f620: bool,
    pub(crate) covers: bool,
    pub(crate) five_c: bool,
    pub(crate) unbound: bool,
    /// Per part: whether the part contains any point.
    pub(crate) parts: Vec<bool>,
}

pub(crate) struct Mock {
    pub(crate) lot: Lot,
    pub(crate) lot_by_id: Box<dyn Fn(u64) -> Option<u64>>,
    pub(crate) room: LotPoint<u16>,
    pub(crate) special: Box<dyn Fn(u64) -> bool>,
    pub(crate) tile: LotPoint<bool>,
    pub(crate) platform: Box<dyn Fn(u64, f32, i32) -> bool>,
    pub(crate) platform_id: LotPoint<u16>,
    pub(crate) bridge: Option<Box<dyn Fn(f32) -> bool>>,
    pub(crate) terrain: f32,
    pub(crate) water: f32,
    pub(crate) deep_water: bool,
    pub(crate) cell_open: bool,
    pub(crate) pond: Option<f32>,
    pub(crate) obstacle: bool,
    pub(crate) host: bool,
    pub(crate) footprints: Vec<Footprint>,
    pub(crate) near: Near,
    pub(crate) between: Between,
    pub(crate) objects: Vec<u64>,
    pub(crate) raycast: (bool, u64),
    pub(crate) occupied: Vec<u32>,
    pub(crate) start_routable: bool,
    pub(crate) land: Box<dyn Fn(f32) -> u8>,
    pub(crate) on_grid: LotPoint<bool>,
    pub(crate) above: LotPoint<bool>,
    pub(crate) level_above: LotPoint<bool>,
    pub(crate) pool: LotPoint<bool>,
    pub(crate) host_flag: bool,
    pub(crate) people: Box<dyn Fn(&RoutePoint) -> bool>,
    pub(crate) surface: u32,
    pub(crate) ground: f64,
    pub(crate) nodes: Option<u32>,
    pub(crate) portals: Box<dyn Fn(u64, u16) -> Vec<u16>>,
    pub(crate) search: Search,
    /// Every portal search: lot, start key and goal keys.
    pub(crate) searches: RefCell<Vec<(u64, u32, Vec<u32>)>>,
    /// The route trace of refused goals.
    pub(crate) trace: RefCell<String>,
}

impl Default for Mock {
    fn default() -> Self {
        Self {
            lot: Box::new(|_, _| None),
            lot_by_id: Box::new(|_| None),
            room: Box::new(|_, _| 0),
            special: Box::new(|_| false),
            tile: Box::new(|_, _| false),
            platform: Box::new(|_, _, _| false),
            platform_id: Box::new(|_, _| 0),
            bridge: None,
            terrain: 0.0,
            water: -100.0,
            deep_water: false,
            cell_open: true,
            pond: None,
            obstacle: false,
            host: true,
            footprints: Vec::new(),
            near: Box::new(|_| Some(Vec::new())),
            between: Box::new(|_, _| Some(Vec::new())),
            objects: Vec::new(),
            raycast: (true, 0),
            occupied: Vec::new(),
            start_routable: true,
            land: Box::new(|_| 0),
            on_grid: Box::new(|_, _| true),
            above: Box::new(|_, _| false),
            level_above: Box::new(|_, _| false),
            pool: Box::new(|_, _| false),
            host_flag: false,
            people: Box::new(|_| false),
            surface: 0,
            ground: 0.0,
            nodes: Some(64),
            portals: Box::new(|_, _| Vec::new()),
            search: Box::new(|_, _| 0),
            searches: RefCell::new(Vec::new()),
            trace: RefCell::default(),
        }
    }
}

impl Mock {
    fn footprint(&self, handle: u64) -> Result<&Footprint, Unsupported> {
        usize::try_from(handle)
            .ok()
            .and_then(|index| self.footprints.get(index))
            .ok_or(Unsupported)
    }
}

impl RadialWorld for Mock {
    fn object_transform(&self, _: u64) -> Option<([f32; 4], [f32; 4])> {
        None
    }
    fn object_exists(&self, object: u64) -> bool {
        self.objects.contains(&object)
    }
    fn object_level(&self, _: u64) -> i32 {
        0
    }
    fn point_level(&self, _: [f32; 4]) -> i32 {
        0
    }
    fn lot_at(&self, x: f32, z: f32) -> Option<u64> {
        (self.lot)(x, z)
    }
    fn lot_probe(&self, _: u64, _: [f32; 4]) -> LotProbe {
        LotProbe::default()
    }
    fn routing_height(&self, _: f32, _: f32, _: i32, _: bool, _: bool) -> f32 {
        0.0
    }
    fn water_height(&self) -> f32 {
        self.water
    }
}

impl CandidateWorld for Mock {
    fn lot_by_id(&self, lot_id: u64) -> Result<Option<u64>, Unsupported> {
        Ok((self.lot_by_id)(lot_id))
    }
    fn lot_room(&self, lot: u64, _: i32, point: &RoutePoint, _: u32) -> Result<u16, Unsupported> {
        Ok((self.room)(lot, point))
    }
    fn special_lot(&self, lot: u64) -> Result<bool, Unsupported> {
        Ok((self.special)(lot))
    }
    fn lot_tile_test(&self, lot: u64, point: &RoutePoint) -> Result<bool, Unsupported> {
        Ok((self.tile)(lot, point))
    }
    fn on_platform(&self, lot: u64, x: f32, _: f32, level: i32) -> Result<bool, Unsupported> {
        Ok((self.platform)(lot, x, level))
    }
    fn platform_id(&self, lot: u64, point: &RoutePoint) -> Result<u16, Unsupported> {
        Ok((self.platform_id)(lot, point))
    }
    fn bridge_layer(&self) -> Result<bool, Unsupported> {
        Ok(self.bridge.is_some())
    }
    fn bridge_at(&self, x: f32, _: f32) -> Result<bool, Unsupported> {
        Ok(self.bridge.as_ref().is_some_and(|bridge| bridge(x)))
    }
    fn terrain_height(&self, _: f32, _: f32, _: i32) -> Result<f32, Unsupported> {
        Ok(self.terrain)
    }
    fn deep_water_at(&self, _: f32, _: f32) -> Result<bool, Unsupported> {
        Ok(self.deep_water)
    }
    fn deep_water_cell(&self, _: f32, _: f32, _: f32) -> Result<u32, Unsupported> {
        Ok(0)
    }
    fn deep_water_cell_open(&self, _: u32, _: u32) -> Result<bool, Unsupported> {
        Ok(self.cell_open)
    }
    fn pond_level_at(&self, _: f32, _: f32) -> Result<Option<f32>, Unsupported> {
        Ok(self.pond)
    }
    fn routing_host_present(&self) -> Result<bool, Unsupported> {
        Ok(self.host)
    }
    fn lot_routing_present(&self) -> Result<bool, Unsupported> {
        Ok(true)
    }
    fn route_obstacle_at(
        &self,
        _: (f32, f32, i32),
        _: &[u64],
        _: u64,
        _: u32,
    ) -> Result<bool, Unsupported> {
        Ok(self.obstacle)
    }
    fn footprints_near(
        &self,
        point: &RoutePoint,
        _: f32,
        _: u32,
    ) -> Result<Option<Vec<u64>>, Unsupported> {
        Ok((self.near)(point))
    }
    fn footprints_between(
        &self,
        from: &RoutePoint,
        to: &RoutePoint,
        _: u32,
    ) -> Result<Option<Vec<u64>>, Unsupported> {
        Ok((self.between)(from, to))
    }
    fn footprint_id(&self, footprint: u64) -> Result<u64, Unsupported> {
        Ok(self.footprint(footprint)?.id)
    }
    fn footprint_kind(&self, footprint: u64) -> Result<u32, Unsupported> {
        Ok(self.footprint(footprint)?.kind)
    }
    fn footprint_flag(&self, footprint: u64) -> Result<bool, Unsupported> {
        Ok(self.footprint(footprint)?.flag)
    }
    fn footprint_owner_id(&self, footprint: u64) -> Result<u64, Unsupported> {
        Ok(self.footprint(footprint)?.owner_id)
    }
    fn footprint_owner_c0(&self, footprint: u64) -> Result<bool, Unsupported> {
        Ok(self.footprint(footprint)?.c0)
    }
    fn footprint_owner_5c(&self, footprint: u64) -> Result<bool, Unsupported> {
        Ok(self.footprint(footprint)?.five_c)
    }
    fn footprint_owner_traversable(&self, footprint: u64) -> Result<bool, Unsupported> {
        Ok(self.footprint(footprint)?.f620)
    }
    fn footprint_owner_covers(
        &self,
        footprint: u64,
        _: f32,
        _: f32,
        _: f32,
    ) -> Result<bool, Unsupported> {
        Ok(self.footprint(footprint)?.covers)
    }
    fn footprint_owner_unbound(&self, footprint: u64) -> Result<bool, Unsupported> {
        Ok(self.footprint(footprint)?.unbound)
    }
    fn footprint_owner_parts(&self, footprint: u64) -> Result<u32, Unsupported> {
        Ok(u32::try_from(self.footprint(footprint)?.parts.len()).unwrap_or(u32::MAX))
    }
    fn footprint_owner_part_contains(
        &self,
        footprint: u64,
        part: u32,
        _: [f32; 4],
    ) -> Result<bool, Unsupported> {
        let parts = &self.footprint(footprint)?.parts;
        Ok(usize::try_from(part)
            .ok()
            .and_then(|part| parts.get(part))
            .copied()
            .unwrap_or(false))
    }
    fn lot_local(&self, _: u64, point: [f32; 4]) -> Result<[f32; 4], Unsupported> {
        Ok(point)
    }
    fn physics_raycast(&self, _: [f32; 4], _: u64, _: &[u64]) -> Result<(bool, u64), Unsupported> {
        Ok(self.raycast)
    }
    fn lot_cell(&self, _: u64, point: &RoutePoint) -> Result<[f32; 2], Unsupported> {
        Ok([point.position[0], point.position[2]])
    }
    fn lot_object_flags(&self, _: u64, _: &[[f32; 2]; 4], _: i32) -> Result<Vec<u32>, Unsupported> {
        Ok(self.occupied.clone())
    }
}

impl FilterWorld for Mock {
    fn start_routable(&self, _: &SearchRequest<'_>, _: &RoutePoint) -> Result<bool, Unsupported> {
        Ok(self.start_routable)
    }
    fn names_refused_goals(&self) -> bool {
        true
    }
    fn goals_refused(
        &self,
        request: &SearchRequest<'_>,
        start: &RoutePoint,
        limit: &LotRestriction,
        refused: &[Refused],
    ) {
        write_refused(&mut self.trace.borrow_mut(), request, start, limit, refused);
    }
    fn land_code(&self, x: f32, _: f32) -> Result<u8, Unsupported> {
        Ok((self.land)(x))
    }
    fn tile_level_above(&self, lot: u64, point: &RoutePoint) -> Result<bool, Unsupported> {
        Ok((self.level_above)(lot, point))
    }
    fn tile_on_grid(&self, lot: u64, point: &RoutePoint) -> Result<bool, Unsupported> {
        Ok((self.on_grid)(lot, point))
    }
    fn tile_above(&self, lot: u64, point: &RoutePoint) -> Result<bool, Unsupported> {
        Ok((self.above)(lot, point))
    }
    fn pool_at(&self, lot: u64, point: &RoutePoint) -> Result<bool, Unsupported> {
        Ok((self.pool)(lot, point))
    }
    fn host_sub_path_footprints(&self) -> Result<bool, Unsupported> {
        Ok(self.host_flag)
    }
    fn people_near(&self, point: &RoutePoint, _: f32, _: u64) -> Result<bool, Unsupported> {
        Ok((self.people)(point))
    }
    fn surface_kind(&self, _: f32, _: f32) -> Result<u32, Unsupported> {
        Ok(self.surface)
    }
    fn ground_height(&self, _: f32, _: f32) -> Result<f64, Unsupported> {
        Ok(self.ground)
    }
    fn connectivity_nodes(&self, _: u64) -> Result<Option<u32>, Unsupported> {
        Ok(self.nodes)
    }
    fn node_portals(&self, lot: u64, node: u16) -> Result<Vec<u16>, Unsupported> {
        Ok((self.portals)(lot, node))
    }
    fn portal_search(
        &self,
        _: &SearchRequest<'_>,
        lot: u64,
        from: u32,
        goals: &[u32],
    ) -> Result<i32, Unsupported> {
        self.searches.borrow_mut().push((lot, from, goals.to_vec()));
        Ok((self.search)(from, goals))
    }
}
