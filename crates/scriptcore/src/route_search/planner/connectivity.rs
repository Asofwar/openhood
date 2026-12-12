//! Per-lot connectivity, area tables and lazy component updates.
//!
//! [`ConnectivityWorld`] supplies tunnel footprints and quadtree reachability.
//! Within an area the first portal in each connected component becomes the
//! root. Its link group lists the other members, and each member links only to
//! the root. The neighbor walk in `portal_neighbors` relies on this layout.

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

use super::portal_cost::{PortalObject, PortalTable};
use super::portal_search::NodePoint;
use super::portal_state::{PortalCheckCache, PORTAL_SEARCH};
use super::tunnels::TunnelFootprint;
use crate::route_plan::Unsupported;

/// An area holds at most `0xFFFE` portals.
const MAX_PORTALS: usize = 0xFFFE;

/// An 8-byte transition record identifies the other portal and its weight.
/// Rebuilt links have weight 1.0.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct PortalLink {
    pub(crate) portal: u16,
    pub(crate) weight: f32,
}

/// A 0x44-byte area record of the table `+0x90`.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Area {
    /// `+0x00`: the connectivity is computed.
    pub(crate) connected: bool,
    /// `+0x04..+0x0C` ("Routing/PathPlan/Portals"): portal pointers.
    pub(crate) portals: Vec<Option<Arc<PortalObject>>>,
    /// Internal portals join two points within this area.
    pub(crate) internal: Vec<Arc<PortalObject>>,
    /// `+0x24..+0x2C` ("…/ConnectivityComponents"): root portal of each
    /// component.
    pub(crate) components: Vec<u16>,
    /// `+0x34..+0x3C` ("…/PortalConnectivity"): a link group per portal.
    pub(crate) links: Vec<Vec<PortalLink>>,
}

/// Connectivity data for one lot. Construction initializes `+0x08`, `+0x14`,
/// `+0x18` and `+0x1C` to −1, sets up portal lists at `+0x44` (current),
/// `+0x54` (pending additions) and `+0x64` (pending removals), and reserves
/// five quadtree slots. Edge waypoint indices and flags use tables at `+0x124`
/// and `+0x144`. Only fields needed by the planner are modelled here.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct LotConnectivity {
    /// `+0x00`/`+0x04`
    pub(crate) lot_id: u64,
    /// Total number of internal portals.
    pub(crate) internal_count: u32,
    /// Number of links between the lot's exterior area and the world.
    pub(crate) edge_count: u32,
    /// World network keys to exit indices, followed by per-edge flags.
    pub(crate) edge_waypoints: BTreeMap<u32, u8>,
    pub(crate) edge_flags: BTreeMap<u32, u32>,
    /// The local exit masks supersede the saved street access bits.
    pub(crate) exits_refreshed: bool,
    /// Entrance among the exterior portals, or -1 if no entrance was selected.
    pub(crate) main_entrance: i32,
    /// Calculated and overridden front door indices in the lot-wide portal list.
    pub(crate) front_doors: [i32; 2],
    /// `+0x40`: level of the first quadtree (−1).
    pub(crate) base_level: i32,
    /// The lot-wide order can differ from the serialized object table order.
    pub(crate) portal_list: Vec<Arc<PortalObject>>,
    /// Rebuilt footprints override the saved quadtree geometry by ID.
    pub(crate) footprints: Vec<TunnelFootprint>,
    pub(crate) removed_footprints: Vec<u64>,
    /// Whether portal tunnel footprints have been built (`+0x8C`).
    pub(crate) tunnels_built: bool,
    /// `+0x8D` (0) and `+0x8E` (1); meaning not established.
    pub(crate) flags_8d: [bool; 2],
    /// `+0x8F`: portal state asks the managed `OnPortalLocked` callback.
    pub(crate) lock_callbacks: bool,
    /// `+0x90..+0x98` ("…/LotConnectivity").
    pub(crate) areas: Vec<Area>,
    /// `+0xA0` and `+0xE0`: two 4×4 matrices, identity at construction.
    pub(crate) matrices: [[[f32; 4]; 4]; 2],
    /// `+0x16C` (4): the only area in which bit 1 of the portal flags
    /// selects the first end.
    pub(crate) shared_area: u16,
}

const IDENTITY: [[f32; 4]; 4] = [
    [1.0, 0.0, 0.0, 0.0],
    [0.0, 1.0, 0.0, 0.0],
    [0.0, 0.0, 1.0, 0.0],
    [0.0, 0.0, 0.0, 1.0],
];

impl Default for LotConnectivity {
    /// Initialize an empty lot with identity transforms and no computed links.
    fn default() -> Self {
        Self {
            lot_id: 0,
            internal_count: 0,
            edge_count: 0,
            edge_waypoints: BTreeMap::new(),
            edge_flags: BTreeMap::new(),
            exits_refreshed: false,
            main_entrance: -1,
            front_doors: [-1; 2],
            base_level: -1,
            portal_list: Vec::new(),
            footprints: Vec::new(),
            removed_footprints: Vec::new(),
            tunnels_built: false,
            flags_8d: [false, true],
            lock_callbacks: false,
            areas: Vec::new(),
            matrices: [IDENTITY; 2],
            shared_area: 4,
        }
    }
}

impl LotConnectivity {
    /// Apply the lot's changes to a fresh search cache.
    pub(crate) fn seed_geometry(&self, cache: &mut PortalCheckCache) {
        cache.footprints.clone_from(&self.footprints);
        cache
            .removed_footprints
            .clone_from(&self.removed_footprints);
    }

    /// Grow the area table with empty records or truncate it to `n`.
    pub(crate) fn resize_areas(&mut self, n: usize) {
        self.areas.resize_with(n, Area::default);
    }

    /// Pick the portal end for connectivity and point queries. Use the first
    /// end (`+0x14`) in the portal's first area or in [`Self::shared_area`]
    /// with flag bit 1 set. Otherwise use the second end (`+0x20`).
    pub(crate) fn area_end(&self, portal: &PortalObject, area: u16) -> NodePoint {
        let shared = area == self.shared_area && portal.shared_ends();
        if portal.sides[0] == area || shared {
            portal.ends[0]
        } else {
            portal.ends[1]
        }
    }

    /// Number of area records.
    pub(crate) fn area_count(&self) -> usize {
        self.areas.len()
    }

    /// Number of link groups of an area.
    pub(crate) fn link_group_count(&self, area: u16) -> usize {
        self.areas
            .get(usize::from(area))
            .map_or(0, |a| a.links.len())
    }

    /// The portals of the link group of `portal`.
    pub(crate) fn links(&self, area: u16, portal: u16) -> Vec<u16> {
        self.areas
            .get(usize::from(area))
            .and_then(|a| a.links.get(usize::from(portal)))
            .map_or_else(Vec::new, |g| g.iter().map(|l| l.portal).collect())
    }

    /// Number of portal pointers of an area.
    pub(crate) fn portal_count(&self, area: u16) -> usize {
        self.areas
            .get(usize::from(area))
            .map_or(0, |a| a.portals.len())
    }
}

impl PortalTable for LotConnectivity {
    fn portal(&self, area: u16, index: u16) -> Option<&PortalObject> {
        self.areas
            .get(usize::from(area))?
            .portals
            .get(usize::from(index))?
            .as_deref()
    }
}

/// A 0x1C-byte goal record ("Routing/portalGoals",
/// "Routing/FindConnectivityComponent/goalPt").
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct PortalGoal {
    /// `+0x00..+0x08`
    pub(crate) point: NodePoint,
    /// Weight (`+0x0C`) is 0 for area refresh and 1 for point lookup.
    pub(crate) weight: f32,
    /// `+0x10`: always 0.
    pub(crate) extra: f32,
    /// Portal index for area refresh or component index for point lookup
    /// (`+0x14`).
    pub(crate) index: u32,
    /// Size (`+0x18`) is 0 for area refresh or the component size for point
    /// lookup.
    pub(crate) size: f32,
}

/// Planner operations needed to refresh an area's connectivity.
pub(crate) trait ConnectivityWorld {
    /// Build tunnel footprints and set [`LotConnectivity::tunnels_built`] on
    /// success.
    fn build_tunnels(&self, lot: &mut LotConnectivity) -> Result<bool, Unsupported>;
    /// Reset the cell search (`+0xBC`) when present. Pass 0 before the
    /// component loop and 1 after it.
    fn reset_cell_search(&self, release: bool);
    /// Flood the lot's quadtree cells from `start`. On success return the
    /// reached positions in `records` in ascending order. During area refresh
    /// these positions coincide with the portal indices (`+0x14`).
    fn connected(
        &self,
        cache: &mut PortalCheckCache,
        lot: u64,
        start: &PortalGoal,
        records: &[PortalGoal],
    ) -> Result<Option<BTreeSet<u32>>, Unsupported>;
}

/// Compute connectivity once per area.
///
/// If missing tunnels cannot be built or the area is outside the table, return
/// false. A ready area succeeds immediately. An area without link groups only
/// needs the ready flag.
///
/// Otherwise use a check cache without plan parameters. For up to `0xFFFE`
/// portals make one goal per [`LotConnectivity::area_end`], indexed by portal
/// number. Clear the components and reset each portal's link group. Each portal
/// whose group is still empty becomes a root. Except for the last portal, call
/// [`ConnectivityWorld::connected`] from its goal to all goals. In ascending
/// order link each reached higher-numbered member to the root in both
/// directions with weight 1. Mark the area connected on success.
pub(crate) fn refresh_area<W: ConnectivityWorld>(
    world: &W,
    lot: &mut LotConnectivity,
    area: u16,
) -> Result<bool, Unsupported> {
    if !lot.tunnels_built && !world.build_tunnels(lot)? {
        return Ok(false);
    }
    let index = usize::from(area);
    let Some(record) = lot.areas.get(index) else {
        return Ok(false);
    };
    if record.connected {
        return Ok(true);
    }
    if record.links.is_empty() {
        lot.areas[index].connected = true;
        return Ok(true);
    }
    let mut cache = PortalCheckCache::new(None);
    cache.flags = PORTAL_SEARCH | (1 << 20);
    lot.seed_geometry(&mut cache);
    world.reset_cell_search(false);
    let count = record.portals.len().min(MAX_PORTALS);
    let goals: Vec<PortalGoal> = (0..count)
        .map(|i| PortalGoal {
            // TS3W reads a null portal pointer here; OpenHood takes the
            // zero point.
            point: record.portals[i]
                .as_ref()
                .map_or_else(NodePoint::default, |p| lot.area_end(p, area)),
            index: i as u32,
            ..PortalGoal::default()
        })
        .collect();
    let lot_id = lot.lot_id;
    let mut components = Vec::new();
    let mut links: Vec<Vec<PortalLink>> = vec![Vec::new(); count];
    for root in 0..count {
        if !links[root].is_empty() {
            continue;
        }
        components.push(root as u16);
        if count - root <= 1 {
            continue;
        }
        let reached = match world.connected(&mut cache, lot_id, &goals[root], &goals) {
            Ok(Some(reached)) => reached,
            Ok(None) => continue,
            Err(error) => {
                world.reset_cell_search(true);
                return Err(error);
            }
        };
        for member in reached {
            let member = member as usize;
            if member <= root || member >= count {
                continue;
            }
            links[root].push(PortalLink {
                portal: member as u16,
                weight: 1.0,
            });
            links[member].push(PortalLink {
                portal: root as u16,
                weight: 1.0,
            });
        }
    }
    world.reset_cell_search(true);
    let record = &mut lot.areas[index];
    record.components = components;
    record.links = links;
    record.connected = true;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};
    use std::collections::HashSet;

    use super::*;

    fn point(x: f32) -> NodePoint {
        NodePoint {
            x,
            z: 0.0,
            level: 0,
        }
    }

    /// Cells keyed by x; components given as sets of x values; closed
    /// cells refuse to be start or goal.
    #[derive(Default)]
    struct World {
        fail: bool,
        components: Vec<HashSet<i32>>,
        closed: HashSet<i32>,
        no_tree: HashSet<i32>,
        tunnels: bool,
        searches: Cell<u32>,
        resets: RefCell<Vec<bool>>,
    }

    impl World {
        fn open(&self, x: f32) -> bool {
            !self.closed.contains(&(x as i32)) && !self.no_tree.contains(&(x as i32))
        }
    }

    impl ConnectivityWorld for World {
        fn build_tunnels(&self, lot: &mut LotConnectivity) -> Result<bool, Unsupported> {
            lot.tunnels_built = self.tunnels;
            Ok(self.tunnels)
        }
        fn reset_cell_search(&self, release: bool) {
            self.resets.borrow_mut().push(release);
        }
        fn connected(
            &self,
            cache: &mut PortalCheckCache,
            lot: u64,
            start: &PortalGoal,
            records: &[PortalGoal],
        ) -> Result<Option<BTreeSet<u32>>, Unsupported> {
            assert!(cache.params.is_none());
            assert_eq!(cache.flags, 0x11_0000);
            assert_eq!(lot, 9);
            self.searches.set(self.searches.get() + 1);
            if self.fail {
                return Err(Unsupported);
            }
            if !self.open(start.point.x) {
                return Ok(None);
            }
            let start = start.point.x as i32;
            let Some(component) = self.components.iter().find(|c| c.contains(&start)) else {
                return Ok(None);
            };
            Ok(Some(
                records
                    .iter()
                    .filter(|r| component.contains(&(r.point.x as i32)) && self.open(r.point.x))
                    .map(|r| r.index)
                    .collect(),
            ))
        }
    }

    fn portal(x: f32, sides: [u16; 2]) -> Option<Arc<PortalObject>> {
        Some(Arc::new(PortalObject {
            ends: [point(x), point(x + 100.0)],
            sides,
            ..PortalObject::default()
        }))
    }

    /// Area 1 with five portals at x = 0..4 seen from their first side.
    fn lot() -> LotConnectivity {
        let mut lot = LotConnectivity {
            lot_id: 9,
            ..LotConnectivity::default()
        };
        lot.resize_areas(2);
        let area = &mut lot.areas[1];
        area.portals = (0..5).map(|x| portal(x as f32, [1, 2])).collect();
        area.links = vec![Vec::new(); 1];
        lot
    }

    fn link(portal: u16) -> PortalLink {
        PortalLink {
            portal,
            weight: 1.0,
        }
    }

    #[test]
    fn construction_and_area_resize() {
        let mut lot = LotConnectivity::default();
        assert_eq!(lot.base_level, -1);
        assert_eq!(lot.shared_area, 4);
        assert_eq!(lot.flags_8d, [false, true]);
        assert_eq!(lot.matrices[1], IDENTITY);
        lot.resize_areas(3);
        lot.areas[2].connected = true;
        lot.resize_areas(2);
        lot.resize_areas(3);
        assert!(!lot.areas[2].connected);
    }

    #[test]
    fn ends_follow_the_area_and_the_shared_area() {
        let mut lot = LotConnectivity::default();
        let mut p = Arc::unwrap_or_clone(portal(1.0, [3, 4]).unwrap());
        assert_eq!(lot.area_end(&p, 3), point(1.0));
        assert_eq!(lot.area_end(&p, 4), point(101.0));
        p.flags = 2;
        assert_eq!(lot.area_end(&p, 4), point(1.0));
        assert_eq!(lot.area_end(&p, 5), point(101.0));
        lot.shared_area = 5;
        assert_eq!(lot.area_end(&p, 5), point(1.0));
        assert_eq!(lot.area_end(&p, 4), point(101.0));
    }

    #[test]
    fn components_link_roots_and_members() {
        let world = World {
            components: vec![HashSet::from([0, 2, 3]), HashSet::from([1, 4])],
            tunnels: true,
            ..World::default()
        };
        let mut lot = lot();
        assert!(refresh_area(&world, &mut lot, 1).unwrap());
        let area = &lot.areas[1];
        assert!(area.connected);
        assert!(lot.tunnels_built);
        assert_eq!(area.components, [0, 1]);
        assert_eq!(
            area.links,
            [
                vec![link(2), link(3)],
                vec![link(4)],
                vec![link(0)],
                vec![link(0)],
                vec![link(1)]
            ]
        );
        assert_eq!(lot.links(1, 0), [2, 3]);
        assert_eq!(*world.resets.borrow(), [false, true]);
        // Portals 0 and 1 search; 2, 3, 4 are members; no search runs for
        // the last portal.
        assert_eq!(world.searches.get(), 2);
        // Computed once.
        assert!(refresh_area(&world, &mut lot, 1).unwrap());
        assert_eq!(world.searches.get(), 2);
    }

    #[test]
    fn closed_cells_split_components() {
        let world = World {
            components: vec![HashSet::from([0, 1, 2, 3, 4])],
            closed: HashSet::from([1]),
            no_tree: HashSet::from([3]),
            tunnels: true,
            ..World::default()
        };
        let mut lot = lot();
        assert!(refresh_area(&world, &mut lot, 1).unwrap());
        // Portal 1 cannot start (closed), 3 has no goal node; each becomes
        // its own component. Portal 4 is reached from 0.
        assert_eq!(lot.areas[1].components, [0, 1, 3]);
        assert_eq!(lot.areas[1].links[0], [link(2), link(4)]);
        assert!(lot.areas[1].links[1].is_empty());
        assert!(lot.areas[1].links[3].is_empty());
    }

    #[test]
    fn releases_cell_search_after_unsupported_geometry() {
        let world = World {
            tunnels: true,
            fail: true,
            ..World::default()
        };
        let mut lot = lot();
        assert_eq!(refresh_area(&world, &mut lot, 1), Err(Unsupported));
        assert!(!lot.areas[1].connected);
        assert_eq!(*world.resets.borrow(), [false, true]);
    }

    #[test]
    fn early_exits() {
        let mut world = World::default();
        let mut lot = lot();
        // Tunnels fail.
        assert!(!refresh_area(&world, &mut lot, 1).unwrap());
        world.tunnels = true;
        assert!(!refresh_area(&world, &mut lot, 2).unwrap());
        // No link groups: marked without searching.
        lot.areas[0].portals = vec![portal(0.0, [0, 1]), portal(1.0, [0, 1])];
        assert!(refresh_area(&world, &mut lot, 0).unwrap());
        assert!(lot.areas[0].connected);
        assert!(lot.areas[0].components.is_empty());
        assert!(world.resets.borrow().is_empty());
    }
}
