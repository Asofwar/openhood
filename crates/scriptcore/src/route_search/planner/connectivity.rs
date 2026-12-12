//! Lot connectivity of the TS3W planner: the per-lot object built by
//! `0x62AA60`, its area table (resized by `0x6234D0`) and the lazy
//! connectivity of an area (`0x63D2F0`). The cell test `0x6339F0` and the
//! tunnel footprints `0x63CB90` stay behind [`ConnectivityWorld`].
//!
//! An area lists its portals; `0x63D2F0` groups the portals of an area into
//! components that reach each other through the quadtree cells. The first
//! portal of each component is its root: the root's link group lists every
//! other member, each member's group lists only the root. The portal
//! neighbor walk (`portal_neighbors`, `0x63DF60`) reads exactly that shape.

use std::collections::BTreeSet;

use super::portal_cost::{PortalObject, PortalTable};
use super::portal_search::NodePoint;
use super::portal_state::PortalCheckCache;
use crate::route_plan::Unsupported;

/// `0x6234D0`/`0x63D2F0` cap the portal count of an area at `0xFFFE`.
const MAX_PORTALS: usize = 0xFFFE;

/// An 8-byte entry of a link group ("Routing/PathPlan/PortalTransitions"):
/// the other portal and a weight (always 1.0 from `0x63D2F0`).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct PortalLink {
    pub(crate) portal: u16,
    pub(crate) weight: f32,
}

/// A 0x44-byte area record of the table `+0x90`.
///
/// `+0x14..+0x20` ("Routing/PathPlan/InternalPortals") is not read by the
/// ported functions and is not modelled.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Area {
    /// `+0x00`: the connectivity is computed.
    pub(crate) connected: bool,
    /// `+0x04..+0x0C` ("Routing/PathPlan/Portals"): portal pointers.
    pub(crate) portals: Vec<Option<PortalObject>>,
    /// `+0x24..+0x2C` ("…/ConnectivityComponents"): root portal of each
    /// component.
    pub(crate) components: Vec<u16>,
    /// `+0x34..+0x3C` ("…/PortalConnectivity"): a link group per portal.
    pub(crate) links: Vec<Vec<PortalLink>>,
}

/// The lot connectivity object (`0x62AA60`, "Routing/PathPlanner/…").
///
/// Only the fields the ported functions use are modelled; the constructor
/// also sets `+0x08`, `+0x14`, `+0x18` and `+0x1C` to −1, the portal lists
/// `+0x44` (mPortalList), `+0x54` (mPortalsToAdd), `+0x64`
/// (mPortalsToRemove), two hash tables `+0x124` (LotEdgeWaypointIndices) and
/// `+0x144` (LotEdgeFlags) and reserves five quadtree slots.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct LotConnectivity {
    /// `+0x00`/`+0x04`
    pub(crate) lot_id: u64,
    /// `+0x40`: level of the first quadtree (−1).
    pub(crate) base_level: i32,
    /// `+0x8C`: the portal tunnel footprints (`0x63CB90`) are built.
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
    /// `0x62AA60`.
    fn default() -> Self {
        Self {
            lot_id: 0,
            base_level: -1,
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
    /// `0x6234D0(n)`: grow the area table with empty records or truncate
    /// it to `n`.
    pub(crate) fn resize_areas(&mut self, n: usize) {
        self.areas.resize_with(n, Area::default);
    }

    /// The end of `portal` seen from `area`, as `0x63D2F0` and `0x633FA0`
    /// pick it: the first end (`+0x14`) when the portal's first area is
    /// `area`, or when `area` is [`Self::shared_area`] and bit 1 of the
    /// portal flags is set; the second end (`+0x20`) otherwise.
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
            .as_ref()
    }
}

/// A 0x1C-byte goal record ("Routing/portalGoals",
/// "Routing/FindConnectivityComponent/goalPt").
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct PortalGoal {
    /// `+0x00..+0x08`
    pub(crate) point: NodePoint,
    /// `+0x0C`: 0 from `0x63D2F0`, 1 from `0x633FA0`.
    pub(crate) weight: f32,
    /// `+0x10`: always 0.
    pub(crate) extra: f32,
    /// `+0x14`: portal index (`0x63D2F0`) or component index (`0x633FA0`).
    pub(crate) index: u32,
    /// `+0x18`: 0, or the component size (`0x633FA0`).
    pub(crate) size: f32,
}

/// The planner (`this` of `0x63D2F0`) as the area connectivity sees it.
pub(crate) trait ConnectivityWorld {
    /// `0x63CB90(lot)`: build the portal tunnel footprints; sets
    /// [`LotConnectivity::tunnels_built`] on success.
    fn build_tunnels(&self, lot: &mut LotConnectivity) -> Result<bool, Unsupported>;
    /// `0x61E320(release)` on the cell A* object `+0xBC`, when there is
    /// one: called with 0 before and 1 after the component loop.
    fn reset_cell_search(&self, release: bool);
    /// `0x6339F0(cache, lot, start, records, out)` ("Routing/connected"):
    /// which records the start record reaches through the quadtree cells.
    /// `Some` with the reached record indices (`+0x14`, ascending) when it
    /// answers true.
    fn connected(
        &self,
        cache: &mut PortalCheckCache,
        lot: u64,
        start: &PortalGoal,
        records: &[PortalGoal],
    ) -> Result<Option<BTreeSet<u32>>, Unsupported>;
}

/// `0x63D2F0(lot, area)`: compute the connectivity of an area once.
///
/// 1. Tunnels not built and `0x63CB90` fails — false.
/// 2. Area outside the table — false; already connected — true.
/// 3. A check cache without plan parameters is built. An area with no link
///    groups at all is only marked connected.
/// 4. Otherwise, for at most `0xFFFE` portals, a goal record per portal
///    (its [`LotConnectivity::area_end`], index = portal number); the
///    components are cleared and the link groups reset to one empty group
///    per portal.
/// 5. Each portal whose group is still empty becomes a component root;
///    unless it is the last portal, [`ConnectivityWorld::connected`] from its record to all
///    records links it with every reached portal of a higher number (the
///    reached set in ascending order): the member is appended to the
///    root's group and the root to the member's group, weight 1.
/// 6. The area is marked connected; the answer is true.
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
    let mut cache = PortalCheckCache::new(None);
    if record.links.is_empty() {
        lot.areas[index].connected = true;
        return Ok(true);
    }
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
        let Some(reached) = world.connected(&mut cache, lot_id, &goals[root], &goals)? else {
            continue;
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
            assert_eq!(lot, 9);
            self.searches.set(self.searches.get() + 1);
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

    fn portal(x: f32, sides: [u16; 2]) -> Option<PortalObject> {
        Some(PortalObject {
            ends: [point(x), point(x + 100.0)],
            sides,
            ..PortalObject::default()
        })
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
        let mut p = portal(1.0, [3, 4]).unwrap();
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
