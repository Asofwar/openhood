//! Connect the saved lot geometry to the planner.

mod boundary;

use super::{LotPortalWorld, LotPortals, PortalObject};
use crate::{
    route_plan::{SearchRequest, Unsupported},
    route_search::{
        geometry::LotGeometry,
        options::RouteOptions,
        planner::{
            components::{self, ComponentWorld},
            connectivity::{refresh_area, ConnectivityWorld, LotConnectivity, PortalGoal},
            find_link::find_link,
            job::{self, PlanPoint},
            path::{PathObstacle, PlanNode},
            point_check::{open_class, point_open},
            portal_cost::PortalTable,
            portal_graph::SearchGraph,
            portal_search::NodePoint,
            portal_state::{self, PlanParams, PortalCheckCache, PortalStateWorld, PORTAL_SEARCH},
            portal_walk::{Bounds, WalkWorld},
            quadtree::{self, Cell, CellStart, CellWorld},
            tunnels,
        },
        world_candidate::{request_cache, Probe},
        world_lot::{LotPoint, LotView},
    },
};
use std::{borrow::Cow, collections::BTreeSet};

impl LotPortalWorld<'_> {
    fn id(&self) -> u64 {
        self.lot.connectivity.lot_id
    }
    fn geometry(&self) -> Result<&LotGeometry, Unsupported> {
        self.lot.geometry.as_ref().ok_or(Unsupported)
    }
    fn view(&self) -> Result<&LotView, Unsupported> {
        self.world.lot(self.id()).ok_or(Unsupported)
    }

    /// `OPENHOOD_ROUTE_TRACE` lists the first checks of a lot that a plan
    /// could not make. The search only learns that one of them failed.
    #[cfg(native_stubs)]
    fn trace_refused(&self, cause: std::fmt::Arguments<'_>) {
        use std::fmt::Write;
        const LIMIT: usize = 4;
        let Some(trace) = &self.world.plan_trace else {
            return;
        };
        let mut trace = trace.borrow_mut();
        let field = format!(" lot_refused=lot:{:016X},cause:{cause}", self.id());
        if trace.matches(" lot_refused=").count() < LIMIT && !trace.contains(&field) {
            let _ = trace.write_str(&field);
        }
    }

    #[cfg(not(native_stubs))]
    fn trace_refused(&self, _: std::fmt::Arguments<'_>) {}

    #[cfg(native_stubs)]
    fn trace_cell_refused(&self, cache: &PortalCheckCache, point: NodePoint) {
        if self.world.plan_trace.is_none() {
            return;
        }
        let NodePoint { x, z, level } = point;
        match self
            .geometry()
            .map(|geometry| geometry.unreadable_owner(point, cache))
        {
            Ok(Some(owner)) => {
                self.trace_refused(format_args!("shape:{owner:016X},at:{x},{z},{level}"));
            }
            Ok(None) => self.trace_refused(format_args!("cell,at:{x},{z},{level}")),
            Err(Unsupported) => self.trace_refused(format_args!("no_geometry")),
        }
    }

    #[cfg(not(native_stubs))]
    fn trace_cell_refused(&self, _: &PortalCheckCache, _: NodePoint) {}

    pub(crate) fn plan_cache(&self, params: &job::PlanParams) -> PortalCheckCache {
        self.search_cache(Some(params))
    }

    fn search_cache(&self, params: Option<&job::PlanParams>) -> PortalCheckCache {
        let mut cache = PortalCheckCache::new(params.map(|params| PlanParams {
            path_type: self.path_type.unwrap_or(params.path_type),
            router: params.follower,
        }));
        cache.flags = PORTAL_SEARCH;
        self.configure(&mut cache);
        self.lot.connectivity.seed_geometry(&mut cache);
        cache
    }

    #[cfg(native_stubs)]
    pub(crate) fn refresh_entrance(&self, lot: &mut LotConnectivity) -> Result<(), Unsupported> {
        if lot.edge_count == 0 {
            lot.main_entrance = -1;
            return Ok(());
        }
        boundary::refresh(self, lot)
    }

    pub(crate) fn rebuild(&self, lot: &mut LotConnectivity) -> Result<bool, Unsupported> {
        if lot.lot_id != self.id() {
            return Err(Unsupported);
        }
        self.build_tunnels(lot)
    }

    /// Whether the areas of the table are those of the lot's rooms.
    #[cfg(native_stubs)]
    pub(crate) fn fits_rooms(&self) -> Result<bool, Unsupported> {
        let saved = &*self.lot.connectivity;
        let mut current = saved.clone();
        current.tunnels_built = false;
        // Their links do not matter here.
        for area in &mut current.areas {
            area.connected = true;
        }
        if !self.rebuild(&mut current)? {
            return Err(Unsupported);
        }
        let sides = |lot: &LotConnectivity| -> Vec<_> {
            lot.portal_list.iter().map(|portal| portal.sides).collect()
        };
        Ok(current.areas.len() <= saved.areas.len() && sides(&current) == sides(saved))
    }

    fn current(&self, area: u16) -> Result<Cow<'_, LotConnectivity>, Unsupported> {
        let mut lot = Cow::Borrowed(&*self.lot.connectivity);
        if !self.lot.area_current(area) {
            refresh_area(self, lot.to_mut(), area)?;
            if !lot.tunnels_built {
                return Err(Unsupported);
            }
        }
        Ok(lot)
    }

    /// Expose a consistent area table to consumers of the full lot record.
    pub(crate) fn prepared(&self, area: u16) -> Result<Cow<'_, LotPortals>, Unsupported> {
        match self.current(area)? {
            Cow::Borrowed(_) => Ok(Cow::Borrowed(self.lot)),
            Cow::Owned(connectivity) => Ok(Cow::Owned(LotPortals {
                main_entrance: connectivity.main_entrance,
                connectivity: connectivity.into(),
                geometry: self.lot.geometry.clone(),
                local_to_world: self.lot.local_to_world,
                lot_area: self.lot.lot_area,
            })),
        }
    }

    pub(crate) fn connectivity_nodes(&self) -> u32 {
        self.lot.connectivity.areas.len() as u32
    }

    pub(crate) fn node_portals(&self, area: u16) -> Result<Vec<u16>, Unsupported> {
        Ok(self
            .current(area)?
            .areas
            .get(usize::from(area))
            .map_or_else(Vec::new, |a| a.components.clone()))
    }

    pub(crate) fn portal_search(
        &self,
        request: &SearchRequest<'_>,
        from: u32,
        goals: &[u32],
    ) -> Result<i32, Unsupported> {
        let lot = self.current((from >> 16) as u16)?;
        let mut cache = request_cache(request);
        cache.flags = PORTAL_SEARCH;
        cache.forbidden.extend_from_slice(request.forbidden_portals);
        lot.seed_geometry(&mut cache);
        let targets = goals.iter().copied().collect();
        let graph = SearchGraph::new(self, &lot, &mut cache);
        let answer = graph.flood(
            from,
            &targets,
            &mut BTreeSet::new(),
            request.filter.trailing_object,
        )?;
        #[cfg(native_stubs)]
        if answer == -1 {
            self.trace_filter_closed(request, from, goals);
        }
        Ok(answer)
    }

    /// `OPENHOOD_ROUTE_TRACE` lists the first room searches of the goal
    /// filter that a closed portal stopped, with the follower's start.
    #[cfg(native_stubs)]
    fn trace_filter_closed(&self, request: &SearchRequest<'_>, from: u32, goals: &[u32]) {
        if let Some(trace) = &self.world.plan_trace {
            write_filter_closed(
                &mut trace.borrow_mut(),
                self.lot.connectivity.lot_id,
                from,
                goals,
                request.starts.first().map(|start| start.position),
            );
        }
    }

    pub(crate) fn point_area(&self, point: PlanPoint) -> Result<u16, Unsupported> {
        self.area(self.lot.connectivity.local(point))
    }

    pub(crate) fn edge_keys(&self) -> Result<Vec<[u16; 2]>, Unsupported> {
        let shared = self.lot.connectivity.shared_area;
        let lot = self.current(shared)?;
        Ok(lot
            .areas
            .get(usize::from(shared))
            .into_iter()
            .flat_map(|a| a.portals.iter().flatten())
            .filter(|p| p.shared_ends())
            .map(|p| {
                [
                    (p.waypoint & 0x3fff) as u16,
                    ((p.waypoint >> 14) & 0x3ff) as u16,
                ]
            })
            .collect())
    }

    pub(crate) fn exit_root(&self, index: u16) -> Result<u16, Unsupported> {
        let index = u16::from(index as u8);
        let area = self.lot.connectivity.shared_area;
        let lot = self
            .current(area)
            .inspect_err(|_| self.trace_refused(format_args!("area:{area}")))?;
        let Some(group) = lot
            .areas
            .get(usize::from(area))
            .and_then(|a| a.links.get(usize::from(index)))
        else {
            return Ok(u16::MAX);
        };
        let door = lot.portal(area, index).ok_or_else(|| {
            self.trace_refused(format_args!("exit:{index}"));
            Unsupported
        })?;
        let mut cache = PortalCheckCache::new(None);
        cache.flags = PORTAL_SEARCH;
        lot.seed_geometry(&mut cache);
        for (side, &room) in door.sides.iter().enumerate() {
            let point = door.ends[if door.shared_ends() { 0 } else { side }];
            if room != u16::MAX
                && !point_open(self.lot, &cache, lot.lot_id, point)
                    .inspect_err(|_| self.trace_cell_refused(&cache, point))?
            {
                return Ok(u16::MAX);
            }
        }
        Ok(group.first().map_or(index, |link| index.min(link.portal)))
    }

    /// The exits that the point reaches. A search that belongs to no plan has
    /// no parameters: it passes every door and asks no script about one.
    pub(crate) fn reached_exits(
        &self,
        params: Option<&job::PlanParams>,
        point: PlanPoint,
        strict: bool,
    ) -> Result<Vec<u16>, Unsupported> {
        let shared = self.lot.connectivity.shared_area;
        let mut lot = self.current(shared)?;
        let roots = lot
            .areas
            .get(usize::from(shared))
            .map_or(&[][..], |a| a.components.as_slice());
        if roots.len() == 1 {
            return Ok(vec![0]);
        }
        let Some(containing) = self.world.lot_containing(point.x, point.z)? else {
            return Ok(Vec::new());
        };
        let targets = roots
            .iter()
            .map(|root| (u32::from(shared) << 16) | u32::from(*root))
            .collect();
        let local = lot.local(point);
        let area = self.world.grids(containing.id)?.portal_area(local)?;
        if lot
            .areas
            .get(usize::from(area))
            .is_some_and(|a| !a.connected)
        {
            refresh_area(self, lot.to_mut(), area)?;
        }
        let mut cache = self.search_cache(params);
        lot.seed_geometry(&mut cache);
        let link = find_link(self, cache.params, &lot, area, local, strict)?;
        if link == u16::MAX {
            return Ok(Vec::new());
        }
        let mut found = BTreeSet::new();
        let graph = SearchGraph::new(self, &lot, &mut cache);
        graph.flood(
            (u32::from(area) << 16) | u32::from(link),
            &targets,
            &mut found,
            self.cost_key(),
        )?;
        Ok(found.into_iter().map(|node| node as u16).collect())
    }

    /// Whether open cells lead from one point to the other. The walk uses no
    /// portal and belongs to no plan.
    pub(crate) fn walkable(&self, from: PlanPoint, to: PlanPoint) -> Result<bool, Unsupported> {
        let lot = &self.lot.connectivity;
        let start = lot.local(from);
        let lot = self.current(self.area(start)?)?;
        let mut cache = self.search_cache(None);
        Ok(components::leg(self, &lot, &mut cache, start, lot.local(to))?.status == 0)
    }
}

impl LotPortalWorld<'_> {
    /// The owner was sold or its placement undone. The scripts that made its
    /// passages do not hear of an undo, so these wait here for its return.
    fn off_its_lot(&self, owner: u64) -> bool {
        #[cfg(native_stubs)]
        return self.world.reader.is_some_and(|r| r.is_unmanaged(owner));
        #[cfg(not(native_stubs))]
        {
            let _ = owner;
            false
        }
    }
}

impl PortalStateWorld for LotPortalWorld<'_> {
    fn portal_forbidden(&self, _: &PlanParams, owner: u64) -> bool {
        self.world
            .filter
            .forbidden_portals
            .binary_search(&owner)
            .is_ok()
            || self.off_its_lot(owner)
    }

    fn portal_lot(&self, owner: u64) -> Option<u64> {
        if self.off_its_lot(owner) {
            return None;
        }
        let handle = self.world.objects.handle_for_guid(owner)?;
        let object = self.world.objects.get(handle)?;
        object.location?;
        #[cfg(native_stubs)]
        if let Some(location) = self.world.reader.and_then(|r| r.locations.get(&owner)) {
            return Some(location.lot);
        }
        Some(object.group)
    }

    fn lock_callbacks(&self, lot: u64) -> Option<bool> {
        let map = self.world.lot_portals(lot, None)?;
        Some(map.lot.connectivity.lock_callbacks && !self.world.portal_callbacks_disabled(lot))
    }

    fn disable_lock_callbacks(&self, lot: u64) {
        self.world.disable_portal_callbacks(lot);
    }

    fn portal_locked(
        &self,
        lot: u64,
        router: u64,
        owner: u64,
        from: u16,
        to: u16,
        locked: bool,
    ) -> Result<u32, Unsupported> {
        self.world
            .portal_locked(lot, router, owner, from, to, locked)
            .map_err(|err| self.world.fail(err))
    }

    /// `OPENHOOD_ROUTE_TRACE` lists the first locked portals of a plan with
    /// the reason, to tell forbidden lists, permissions and callbacks apart.
    #[cfg(native_stubs)]
    fn trace_locked(&self, portal: &PortalObject, cause: &'static str, mask: u64) {
        use std::fmt::Write;
        const LIMIT: usize = 4;
        let Some(trace) = &self.world.plan_trace else {
            return;
        };
        let mut trace = trace.borrow_mut();
        let owner = format!("owner:{:016X},", portal.owner);
        let listed = trace.matches(" portal_locked=").count();
        if listed < LIMIT && !trace.contains(&owner) {
            let _ = write!(
                trace,
                " portal_locked={owner}lot:{:016X},cause:{cause},mask:{mask:X},permissions:{:X},variants:{}",
                self.lot.connectivity.lot_id,
                portal.permissions,
                portal.variants.len(),
            );
        }
    }
}

impl ComponentWorld for LotPortalWorld<'_> {
    fn configure(&self, cache: &mut PortalCheckCache) {
        if cache.params.is_some() {
            let [primary, secondary] = self.world.filter.options;
            cache.options = Some(RouteOptions { primary, secondary });
            cache.ignored.clone_from(&self.world.filter.ignored);
        }
    }

    fn area(&self, p: NodePoint) -> Result<u16, Unsupported> {
        self.world.grids(self.id())?.portal_area(p)
    }

    fn cell_class(
        &self,
        cache: &PortalCheckCache,
        p: NodePoint,
    ) -> Result<Option<i8>, Unsupported> {
        let cell = self
            .geometry()
            .and_then(|geometry| geometry.cell(p, cache))
            .inspect_err(|_| self.trace_cell_refused(cache, p))?;
        Ok(cell.map(|c| c.class))
    }

    fn has_tree(&self, level: i32) -> bool {
        self.lot
            .geometry
            .as_ref()
            .and_then(|g| g.root(level))
            .is_some()
    }

    /// `OPENHOOD_ROUTE_TRACE` lists the first portals that closed an edge
    /// without a locked state: crossed against one-way, or a closed end.
    /// The goal filter and each plan have their own list.
    #[cfg(native_stubs)]
    fn trace_closed(&self, portal: &PortalObject, cause: &'static str, point: Option<NodePoint>) {
        use std::fmt::Write;
        const LIMIT: usize = 4;
        let Some(trace) = &self.world.plan_trace else {
            return;
        };
        let mut trace = trace.borrow_mut();
        let entry = format!(" portal_closed=owner:{:016X},cause:{cause}", portal.owner);
        let listed = current_plan(&trace);
        if listed.matches(" portal_closed=").count() >= LIMIT || listed.contains(&entry) {
            return;
        }
        let _ = write!(trace, "{entry},lot:{:016X}", self.lot.connectivity.lot_id);
        if let Some(p) = point {
            let _ = write!(trace, ",at:{},{},{}", p.x, p.z, p.level);
        }
    }

    fn query_state(
        &self,
        cache: &mut PortalCheckCache,
        portal: &PortalObject,
        second: bool,
    ) -> Result<u32, Unsupported> {
        portal_state::portal_state(self, Some(cache), portal, second).inspect_err(|_| {
            self.trace_refused(format_args!("portal:{:016X}", portal.owner));
        })
    }

    fn saved_class(&self, id: u64, level: i32) -> Result<Option<i8>, Unsupported> {
        Ok(self
            .geometry()?
            .footprint(id, level)?
            .map(|shape| shape.flags as i8))
    }

    fn search_cells(
        &self,
        cache: &PortalCheckCache,
        starts: &[CellStart],
        focus: NodePoint,
        weight: f32,
        goals: &[PortalGoal],
        cells: Option<&mut Vec<Cell>>,
    ) -> Result<Option<(usize, Vec<PlanNode>)>, Unsupported> {
        quadtree::search(self.geometry()?, cache, starts, focus, weight, goals, cells)
    }
}

impl ConnectivityWorld for LotPortalWorld<'_> {
    fn build_tunnels(&self, lot: &mut LotConnectivity) -> Result<bool, Unsupported> {
        if lot.tunnels_built {
            return Ok(true);
        }
        let grids = self.world.grids(lot.lot_id)?;
        tunnels::build_tunnels(
            lot,
            Some(grids.max_room()?),
            |p| grids.portal_area(p),
            |updated| boundary::refresh(self, updated),
        )
    }

    fn reset_cell_search(&self, _: bool) {
        // All working nodes and their adjacency lists belong to one flood.
    }

    fn connected(
        &self,
        cache: &mut PortalCheckCache,
        lot: u64,
        start: &PortalGoal,
        goals: &[PortalGoal],
    ) -> Result<Option<BTreeSet<u32>>, Unsupported> {
        if lot != self.id() {
            return Err(Unsupported);
        }
        self.geometry()?.connected(cache, start, goals)
    }
}

fn local(p: NodePoint) -> LotPoint {
    LotPoint {
        x: p.x,
        y: 0.0,
        z: p.z,
    }
}

/// The fields of the plan in progress, or those of the goal filter before it.
#[cfg(native_stubs)]
fn current_plan(trace: &str) -> &str {
    &trace[trace.rfind(" plan_start=").unwrap_or(0)..]
}

impl WalkWorld for LotPortalWorld<'_> {
    /// `OPENHOOD_ROUTE_TRACE` names the step that ended each of the first
    /// attempts of a plan on a lot.
    #[cfg(native_stubs)]
    fn trace_failed(
        &self,
        step: crate::route_search::planner::portal_walk::FailedStep,
        from: NodePoint,
        to: NodePoint,
        areas: [u16; 2],
    ) {
        use std::fmt::Write;
        const LIMIT: usize = 4;
        let Some(trace) = &self.world.plan_trace else {
            return;
        };
        let mut trace = trace.borrow_mut();
        if current_plan(&trace).matches(" plan_failed=").count() >= LIMIT {
            return;
        }
        let _ = write!(
            trace,
            " plan_failed=step:{step},lot:{:016X},from:{},{},{},to:{},{},{},areas:{},{}",
            self.id(),
            from.x,
            from.z,
            from.level,
            to.x,
            to.z,
            to.level,
            areas[0],
            areas[1],
        );
    }

    fn bounds(&self) -> Result<Bounds, Unsupported> {
        let view = self.view()?;
        Ok(Bounds {
            size: [view.width as f32, view.depth as f32],
            margin: 2.0,
        })
    }
    fn cost_key(&self) -> u64 {
        self.world.filter.preferred_portal
    }
    fn wet(&self, p: NodePoint) -> Result<bool, Unsupported> {
        let view = self.view()?;
        if !view.submerged || p.level != self.lot.connectivity.ground_level() {
            return Ok(false);
        }
        let water = self.world.sea_level.unwrap_or(-100.0) - view.origin[1];
        Ok(f64::from(water) >= view.floor(local(p), p.level)?)
    }
    fn floor_present(&self, p: NodePoint) -> Result<bool, Unsupported> {
        self.view()?.floor_present(local(p), p.level)
    }
    fn start_open(&self, cache: &PortalCheckCache, p: NodePoint) -> Result<bool, Unsupported> {
        let mut probe = PortalCheckCache::new(cache.params);
        self.configure(&mut probe);
        probe.footprints.clone_from(&cache.footprints);
        probe
            .removed_footprints
            .clone_from(&cache.removed_footprints);
        Ok(self
            .geometry()?
            .active_footprints_in(p.level, Probe::circle([p.x, p.z], 0.01), true, &probe)?
            .is_empty())
    }
    fn segment_blocked(
        &self,
        cache: &PortalCheckCache,
        from: NodePoint,
        to: NodePoint,
    ) -> Result<bool, Unsupported> {
        let geometry = self.geometry()?;
        let level = from.level;
        Probe::segment([from.x, from.z], [to.x, to.z], 0.001).try_visit(
            geometry,
            level,
            cache,
            |[x, z]| {
                Ok(geometry
                    .tree_cell(NodePoint { x, z, level }, cache)?
                    .is_some_and(|cell| !open_class(cell.class)))
            },
        )
    }
    fn obstacles(
        &self,
        cache: &PortalCheckCache,
        cell: Cell,
        p: NodePoint,
        out: &mut Vec<PathObstacle>,
    ) -> Result<(), Unsupported> {
        for (kind, object, other) in self.geometry()?.obstacles(cell, cache)? {
            out.push(PathObstacle {
                kind,
                object,
                other,
                x: p.x,
                z: p.z,
                level: p.level,
            });
        }
        Ok(())
    }
}

/// Append one `filter_closed` field, at most four per trace.
#[cfg(native_stubs)]
fn write_filter_closed(
    trace: &mut String,
    lot: u64,
    from: u32,
    goals: &[u32],
    start: Option<[f32; 3]>,
) {
    use std::fmt::Write;
    const LIMIT: usize = 4;
    if trace.matches(" filter_closed=").count() >= LIMIT {
        return;
    }
    let _ = write!(
        trace,
        " filter_closed=lot:{lot:016X},from:{from:X},goals:{}",
        goals.len()
    );
    if let Some(goal) = goals.first() {
        let _ = write!(trace, ",goal:{goal:X}");
    }
    if let Some([x, y, z]) = start {
        let _ = write!(trace, ",start:{x},{y},{z}");
    }
}

#[cfg(test)]
mod tests;
