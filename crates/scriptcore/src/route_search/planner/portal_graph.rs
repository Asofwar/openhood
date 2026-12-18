//! A portal graph over immutable saved objects with lazy area connectivity.

use std::{
    borrow::Cow,
    cell::{Cell, RefCell},
    collections::BTreeSet,
};

use crate::route_plan::Unsupported;

use super::{
    components::ComponentWorld,
    connectivity::{refresh_area, ConnectivityWorld, LotConnectivity},
    find_link::find_link,
    point_check::open_class,
    portal_cost::{PortalCostWorld, PortalObject, PortalTable},
    portal_neighbors::PortalAreas,
    portal_search::{self, AreaGraph, NodePoint, PortalContext, PortalPath, PortalRequest},
    portal_state::{PortalCheckCache, LOCKED, PORTAL_SEARCH},
};

/// Only stale link groups need a private copy. Portal objects remain stable
/// while the search expands nodes and discovers areas on demand.
pub(crate) struct SearchGraph<'a, W> {
    world: &'a W,
    base: &'a LotConnectivity,
    links: RefCell<Cow<'a, LotConnectivity>>,
    cache: RefCell<&'a mut PortalCheckCache>,
    failed: Cell<bool>,
}

impl<'a, W: ComponentWorld + ConnectivityWorld> SearchGraph<'a, W> {
    pub(crate) fn new(
        world: &'a W,
        lot: &'a LotConnectivity,
        cache: &'a mut PortalCheckCache,
    ) -> Self {
        Self {
            world,
            base: lot,
            links: RefCell::new(Cow::Borrowed(lot)),
            cache: RefCell::new(cache),
            failed: Cell::new(!lot.tunnels_built),
        }
    }

    /// The low-level A* uses infallible graph queries. Never publish a
    /// path, a blocker or a negative answer after a geometry error.
    fn resolve<T>(&self, result: Result<T, Unsupported>, fallback: T) -> T {
        result.unwrap_or_else(|_| {
            self.failed.set(true);
            fallback
        })
    }

    pub(crate) fn path(
        &self,
        request: &PortalRequest,
        nodes: &mut Vec<u32>,
    ) -> Result<PortalPath, Unsupported> {
        let mut transitions = std::mem::take(nodes);
        let result = portal_search::find_path(&AreaGraph(self), request, &mut transitions);
        if self.failed.get() {
            return Err(Unsupported);
        }
        *nodes = transitions;
        Ok(result)
    }

    pub(crate) fn flood(
        &self,
        start: u32,
        targets: &BTreeSet<u32>,
        found: &mut BTreeSet<u32>,
        cost_key: u64,
    ) -> Result<i32, Unsupported> {
        let mut reached = found.clone();
        let count = portal_search::flood(&AreaGraph(self), start, targets, &mut reached, cost_key);
        if self.failed.get() {
            return Err(Unsupported);
        }
        *found = reached;
        Ok(count)
    }
}

impl<W> PortalTable for SearchGraph<'_, W> {
    fn portal(&self, area: u16, index: u16) -> Option<&PortalObject> {
        self.base.portal(area, index)
    }
}

impl<W: ComponentWorld + ConnectivityWorld> PortalAreas for SearchGraph<'_, W> {
    fn refresh_area(&self, _: &PortalContext, area: u16) {
        if self.failed.get() {
            return;
        }
        let mut links = self.links.borrow_mut();
        if links
            .areas
            .get(usize::from(area))
            .is_some_and(|a| !a.connected)
        {
            self.resolve(refresh_area(self.world, links.to_mut(), area), false);
        }
    }
    fn area_count(&self) -> usize {
        if self.failed.get() {
            0
        } else {
            self.base.area_count()
        }
    }
    fn link_group_count(&self, area: u16) -> usize {
        self.links.borrow().link_group_count(area)
    }
    fn links(&self, area: u16, portal: u16) -> Vec<u16> {
        self.links.borrow().links(area, portal)
    }
    fn portal_count(&self, area: u16) -> usize {
        self.base.portal_count(area)
    }
    fn find_link(&self, _: &PortalContext, area: u16, point: NodePoint) -> u16 {
        let params = self.cache.borrow().params;
        self.resolve(
            find_link(self.world, params, &self.links.borrow(), area, point, false),
            u16::MAX,
        )
    }
}

impl<W: ComponentWorld + ConnectivityWorld> PortalCostWorld for SearchGraph<'_, W> {
    fn path_type(&self) -> Option<u32> {
        self.cache.borrow().params.map(|p| p.path_type)
    }
    fn portal_state(&self, portal: &PortalObject, second: bool) -> u32 {
        self.resolve(
            self.world
                .query_state(&mut self.cache.borrow_mut(), portal, second),
            LOCKED,
        )
    }
    fn point_open(&self, _: &PortalContext, point: NodePoint) -> bool {
        let mut cache = self.cache.borrow_mut();
        let original = std::mem::replace(&mut cache.flags, PORTAL_SEARCH);
        let result = self.world.cell_class(&cache, point);
        cache.flags = original;
        self.resolve(result, None).is_some_and(open_class)
    }
    fn trace_closed(&self, portal: &PortalObject, cause: &'static str, point: Option<NodePoint>) {
        self.world.trace_closed(portal, cause, point);
    }
}
