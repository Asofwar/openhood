//! Portal graph edge costs, endpoint selection by path type, permission masks
//! and point distances.

use super::portal_search::{NodePoint, PortalContext, GOAL_PORTAL, START_PORTAL};

/// Cost marking an edge closed.
const CLOSED: f64 = 1.0e6;
/// Penalty for portal state 3.
const PENALTY: f32 = 500.0;
/// Factor applied when the nonzero cost key differs from the owner.
const KEYED_FACTOR: f32 = 4.0;
/// Weight of the squared level difference.
const LEVEL_WEIGHT: f64 = 9.0;

/// A path-type variant of the portal ends (0x38-byte records of
/// `+0x5C..+0x60`).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct PortalVariant {
    /// `+0x00`, `+0x0C`, `+0x18`, `+0x24`.
    pub(crate) points: [NodePoint; 4],
    /// `+0x30`: path types the variant serves.
    pub(crate) mask: u64,
}

/// The fields of a portal object the cost reads.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct PortalObject {
    /// Identity of the object; two nodes can name the same portal.
    pub(crate) id: u64,
    /// `+0x08`/`+0x0C`: compared with the cost key.
    pub(crate) owner: u64,
    /// Serial number used to identify this portal's navigation footprints.
    pub(crate) number: u32,
    /// `+0x14` (first side) and `+0x20` (second side).
    pub(crate) ends: [NodePoint; 2],
    /// `+0x2C`
    pub(crate) cost: f32,
    /// Metadata published on an entry node of a planned route.
    pub(crate) extra: u32,
    pub(crate) other_extra: u32,
    pub(crate) tag: u16,
    /// Packed world-routing vertex key and world coordinates of a boundary exit.
    pub(crate) waypoint: u32,
    pub(crate) waypoint_position: [f32; 2],
    /// `+0x48`, `+0x4A`: the two areas the portal joins.
    pub(crate) sides: [u16; 2],
    /// `+0x58`: bit 0 — entry only from the first side, bit 1 — both ends
    /// count as the first side.
    pub(crate) flags: u8,
    /// `+0x6C`: which of its owner's doors the portal passes, by the owner's
    /// horse entry slots.
    pub(crate) door: Option<u32>,
    /// `+0x78`: path types the default ends serve.
    pub(crate) permissions: u64,
    pub(crate) variants: Vec<PortalVariant>,
}

impl PortalObject {
    pub(crate) fn one_way(&self) -> bool {
        self.flags & 1 != 0
    }

    pub(crate) fn shared_ends(&self) -> bool {
        self.flags & 2 != 0
    }

    /// Choose the side's default end if no path type is supplied or the
    /// defaults cover it. Otherwise use the first matching variant, falling
    /// back to the default. For `side`, `second` selects `+0x24` when true or
    /// `+0x00` when false. On the opposite side it selects `+0x0C` or `+0x18`
    /// respectively.
    pub(crate) fn end(&self, path_type: Option<u32>, side: bool, second: bool) -> NodePoint {
        let fallback = self.ends[usize::from(!side)];
        let Some(path_type) = path_type else {
            return fallback;
        };
        let mask = path_type_mask(path_type);
        if self.permissions & mask == mask {
            return fallback;
        }
        let Some(variant) = self.variants.iter().find(|v| v.mask & mask == mask) else {
            return fallback;
        };
        let slot = match (side, second) {
            (true, false) => 0,
            (false, true) => 1,
            (false, false) => 2,
            (true, true) => 3,
        };
        variant.points[slot]
    }
}

/// Build the permission mask. Type bits 12–13 and 20–21 become mask bits 7–8
/// and 9–10. The family (`type & 0xCF00`) and member (`type & 0x7F`) select an
/// additional bit.
pub(crate) fn path_type_mask(path_type: u32) -> u64 {
    let base = (((path_type >> 20) & 3) << 9) | (((path_type >> 12) & 3) << 7);
    let member = path_type & 0x7F;
    let by_member = |bits: [(u32, u32); 3]| {
        bits.iter()
            .find(|&&(value, _)| value == member)
            .map_or(0, |&(_, bit)| bit)
    };
    let (low, high): (u32, u32) = match path_type & 0xCF00 {
        0x100 => (member, 0),
        0x200 => (by_member([(4, 0x1000), (0x20, 0x2000), (0x40, 0x4000)]), 0),
        0x300 => (
            by_member([(4, 0x8000), (0x20, 0x1_0000), (0x40, 0x2_0000)]),
            0,
        ),
        0x400 => (
            by_member([(4, 0x4_0000), (0x20, 0x8_0000), (0x40, 0x10_0000)]),
            0,
        ),
        0x500 => (
            by_member([(4, 0x20_0000), (0x20, 0x40_0000), (0x40, 0x80_0000)]),
            0,
        ),
        0x600 => (0x100_0000, 0),
        0x700 => (0x200_0000, 0),
        0x800 => (0x400_0000, 0),
        0x900 => (0x800_0000, 0),
        0xA00 => (0x1000_0000, 0),
        0xB00 => (0x2000_0000, 0),
        0xC00 => (0x4000_0000, 0),
        0xD00 => (0x8000_0000, 0),
        0xE00 => (0, 1),
        0xF00 => (0, 2),
        0x4100 => (
            0,
            match member {
                4 => 0x200,
                8 => 0x400,
                0x40 => 0x800,
                _ => 4,
            },
        ),
        0x4200 => (0, 8),
        0x4300 => (0, 0x10),
        0x4400 => (0, 0x20),
        0x4500 => (0, 0x40),
        0x4600 => (0, by_member([(4, 0x80), (0x20, 0x100), (0, 0)])),
        _ => (0, 0),
    };
    (u64::from(high) << 32) | u64::from(base | low)
}

/// Distance from `b` to `a` in x87 precision, `sqrt(dx² + dz² + 9·dlevel²)`.
pub(crate) fn distance(a: NodePoint, b: NodePoint) -> f64 {
    let level = f64::from(a.level.wrapping_sub(b.level));
    let dz = f64::from(a.z) - f64::from(b.z);
    let dx = f64::from(a.x) - f64::from(b.x);
    (dx * dx + dz * dz + level * level * LEVEL_WEIGHT).sqrt()
}

/// The portal pointers of the area table (`+0x90`, `area.+0x04[index]`).
pub(crate) trait PortalTable {
    /// The portal object of `area.+0x04[index]`; `None` when the index is
    /// past the area's portals or the pointer is null. Reserved low halves
    /// (`0xFFF0..`) never ask.
    fn portal(&self, area: u16, index: u16) -> Option<&PortalObject>;
}

/// Test portal flag bit 1. Reserved low halves and missing portals return
/// false.
pub(crate) fn shared_ends<W: PortalTable>(world: &W, node: u32) -> bool {
    lookup(world, node).is_some_and(PortalObject::shared_ends)
}

/// World queries required for portal edge costs.
pub(crate) trait PortalCostWorld: PortalTable {
    /// Path type at `+0x00` of the plan parameters (`cache+0x40`); `None`
    /// when there are none.
    fn path_type(&self) -> Option<u32>;
    /// Route-specific state for the requested portal direction. State 1 closes
    /// the portal and 3 adds a penalty.
    fn portal_state(&self, portal: &PortalObject, second: bool) -> u32;
    /// Test the endpoint in this search context. A closed point closes the
    /// edge.
    fn point_open(&self, context: &PortalContext, point: NodePoint) -> bool;
    /// Diagnostics: `portal` closed an edge without a locked state; `cause`
    /// is `one_way`, `entry` or `exit` and `point` the closed end.
    fn trace_closed(
        &self,
        _portal: &PortalObject,
        _cause: &'static str,
        _point: Option<NodePoint>,
    ) {
    }
}

fn lookup<W: PortalTable>(world: &W, node: u32) -> Option<&PortalObject> {
    if node & 0xFFF0 == 0xFFF0 {
        return None;
    }
    world.portal((node >> 16) as u16, (node & 0xFFFF) as u16)
}

/// Cost of the edge from `from` to `to` in x87 precision. Costs at or above
/// `1e6` close the edge.
///
/// Crossing the same portal from side two is forbidden for a one-way portal.
/// State 1 on entry from or exit to side one also closes the edge.
/// [`PortalCostWorld::point_open`] must pass at entry and, unless the ends are
/// shared, at exit. A nonzero key matching the owner gives cost 1. Otherwise
/// use `cost·4 + penalty` for a nonzero key or `cost + penalty` for zero.
/// Either direction in state 3 adds a single penalty of 500.
///
/// Between different portals, add the penalty to the distance from the first
/// exit to the second entry. Edges from the start or to the goal use the
/// corresponding point and portal end. Other cases cost 0. Neighbor enumeration
/// never connects two reserved or unknown nodes.
pub(crate) fn edge_cost<W: PortalCostWorld>(
    world: &W,
    context: &PortalContext,
    from: u32,
    to: u32,
    key: u64,
) -> f64 {
    let from_area = (from >> 16) as u16;
    let to_area = (to >> 16) as u16;
    let path_type = world.path_type();
    let state = |portal: &PortalObject, second: bool| world.portal_state(portal, second);
    // Query the second state only when the first is not 3.
    let penalty = |first: (&PortalObject, bool), second: Option<(&PortalObject, bool)>| {
        let hit = state(first.0, first.1) == 3
            || second.is_some_and(|(portal, side)| state(portal, side) == 3);
        if hit {
            PENALTY
        } else {
            0.0
        }
    };
    match (lookup(world, from), lookup(world, to)) {
        (Some(a), Some(b)) if a.id == b.id => {
            let portal = a;
            let entered_first = from_area == portal.sides[0];
            if !entered_first && portal.one_way() {
                world.trace_closed(portal, "one_way", None);
                return CLOSED;
            }
            if entered_first && state(portal, false) == 1 {
                return CLOSED;
            }
            let leaves_first = to_area == portal.sides[0];
            if leaves_first && state(portal, true) == 1 {
                return CLOSED;
            }
            let entry = portal.end(path_type, entered_first, false);
            let exit = portal.end(path_type, leaves_first, true);
            if !world.point_open(context, entry) {
                world.trace_closed(portal, "entry", Some(entry));
                return CLOSED;
            }
            if !portal.shared_ends() && !world.point_open(context, exit) {
                world.trace_closed(portal, "exit", Some(exit));
                return CLOSED;
            }
            let extra = penalty((portal, false), Some((portal, true)));
            if key != 0 {
                if portal.owner == key {
                    return 1.0;
                }
                return f64::from(portal.cost) * f64::from(KEYED_FACTOR) + f64::from(extra);
            }
            f64::from(portal.cost) + f64::from(extra)
        }
        (Some(a), Some(b)) => {
            let exit = a.end(path_type, a.sides[0] == from_area || a.shared_ends(), true);
            let entry = b.end(path_type, b.sides[0] == to_area || b.shared_ends(), false);
            let extra = penalty((a, true), Some((b, false)));
            distance(exit, entry) + f64::from(extra)
        }
        (None, Some(b)) if (from & 0xFFFF) as u16 == START_PORTAL => {
            let entry = b.end(path_type, b.sides[0] == to_area || b.shared_ends(), false);
            let extra = penalty((b, false), None);
            distance(context.start, entry) + f64::from(extra)
        }
        (Some(a), None) if (to & 0xFFFF) as u16 == GOAL_PORTAL => {
            let exit = a.end(path_type, a.sides[0] == from_area || a.shared_ends(), true);
            let extra = penalty((a, true), None);
            distance(exit, context.goal) + f64::from(extra)
        }
        _ => 0.0,
    }
}

#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};
    use std::collections::HashMap;

    use super::*;

    fn point(x: f32, z: f32, level: i32) -> NodePoint {
        NodePoint { x, z, level }
    }

    #[test]
    fn path_types_map_to_permission_bits() {
        assert_eq!(path_type_mask(0x105), 5);
        assert_eq!(path_type_mask(0x204), 0x1000);
        assert_eq!(path_type_mask(0x240), 0x4000);
        assert_eq!(path_type_mask(0x205), 0);
        assert_eq!(path_type_mask(0x520), 0x40_0000);
        assert_eq!(path_type_mask(0x800), 0x400_0000);
        assert_eq!(path_type_mask(0xB00), 0x2000_0000);
        assert_eq!(path_type_mask(0xD00), 0x8000_0000);
        assert_eq!(path_type_mask(0xE00), 1 << 32);
        assert_eq!(path_type_mask(0x4100), 4 << 32);
        assert_eq!(path_type_mask(0x4108), 0x400 << 32);
        assert_eq!(path_type_mask(0x4400), 0x20 << 32);
        assert_eq!(path_type_mask(0x4620), 0x100 << 32);
        assert_eq!(path_type_mask(0x4601), 0);
        assert_eq!(path_type_mask(0x1000), 0x80);
        // Bits 12-13 and 20-21 land in bits 7-8 and 9-10, even with the
        // family bits 0x3000 masked out of the switch.
        assert_eq!(path_type_mask(0x30_3800), 0x600 | 0x180 | 0x400_0000);
    }

    fn portal() -> PortalObject {
        PortalObject {
            id: 1,
            owner: 77,
            ends: [point(1.0, 0.0, 0), point(2.0, 0.0, 0)],
            cost: 1.5,
            sides: [1, 2],
            flags: 0,
            permissions: 0x400_0000,
            variants: vec![PortalVariant {
                points: [
                    point(10.0, 0.0, 0),
                    point(11.0, 0.0, 0),
                    point(12.0, 0.0, 0),
                    point(13.0, 0.0, 0),
                ],
                mask: 0x800_0000,
            }],
            ..PortalObject::default()
        }
    }

    #[test]
    fn ends_follow_the_path_type() {
        let portal = portal();
        assert_eq!(portal.end(None, true, true), point(1.0, 0.0, 0));
        assert_eq!(portal.end(Some(0x800), false, true), point(2.0, 0.0, 0));
        assert_eq!(portal.end(Some(0x900), true, false), point(10.0, 0.0, 0));
        assert_eq!(portal.end(Some(0x900), false, true), point(11.0, 0.0, 0));
        assert_eq!(portal.end(Some(0x900), false, false), point(12.0, 0.0, 0));
        assert_eq!(portal.end(Some(0x900), true, true), point(13.0, 0.0, 0));
        // No variant serves the type: default end.
        assert_eq!(portal.end(Some(0xA00), false, false), point(2.0, 0.0, 0));
    }

    struct World {
        portals: HashMap<(u16, u16), PortalObject>,
        states: HashMap<(u64, bool), u32>,
        closed_point: Option<NodePoint>,
        state_calls: Cell<u32>,
        closed: RefCell<Vec<(u64, &'static str, Option<NodePoint>)>>,
    }

    impl PortalTable for World {
        fn portal(&self, area: u16, index: u16) -> Option<&PortalObject> {
            self.portals.get(&(area, index))
        }
    }

    impl PortalCostWorld for World {
        fn path_type(&self) -> Option<u32> {
            Some(0x800)
        }
        fn portal_state(&self, portal: &PortalObject, second: bool) -> u32 {
            self.state_calls.set(self.state_calls.get() + 1);
            self.states.get(&(portal.id, second)).copied().unwrap_or(0)
        }
        fn point_open(&self, _: &PortalContext, point: NodePoint) -> bool {
            self.closed_point != Some(point)
        }
        fn trace_closed(
            &self,
            portal: &PortalObject,
            cause: &'static str,
            point: Option<NodePoint>,
        ) {
            self.closed.borrow_mut().push((portal.owner, cause, point));
        }
    }

    fn world() -> World {
        let mut other = portal();
        other.id = 2;
        other.sides = [2, 3];
        other.ends = [point(5.0, 4.0, 1), point(6.0, 0.0, 0)];
        World {
            portals: HashMap::from([((1, 0), portal()), ((2, 0), portal()), ((2, 1), other)]),
            states: HashMap::new(),
            closed_point: None,
            state_calls: Cell::new(0),
            closed: RefCell::default(),
        }
    }

    fn context() -> PortalContext {
        PortalContext {
            start: point(0.0, 0.0, 0),
            goal: point(5.0, 0.0, 0),
            ..PortalContext::default()
        }
    }

    #[test]
    fn crossing_a_portal_uses_its_cost_and_states() {
        let mut world = world();
        let context = context();
        assert_eq!(
            edge_cost(&world, &context, 0x0001_0000, 0x0002_0000, 0),
            1.5
        );
        assert_eq!(
            edge_cost(&world, &context, 0x0001_0000, 0x0002_0000, 9),
            6.0
        );
        assert_eq!(
            edge_cost(&world, &context, 0x0001_0000, 0x0002_0000, 77),
            1.0
        );
        world.states.insert((1, true), 3);
        assert_eq!(
            edge_cost(&world, &context, 0x0001_0000, 0x0002_0000, 0),
            501.5
        );
        world.states.insert((1, false), 1);
        assert_eq!(
            edge_cost(&world, &context, 0x0001_0000, 0x0002_0000, 0),
            1.0e6
        );
        // Entered from the second side the state 1 is not read; leaving to
        // the first side reads the state 3, which only adds the penalty.
        assert_eq!(
            edge_cost(&world, &context, 0x0002_0000, 0x0001_0000, 0),
            501.5
        );
        world.states.clear();
        world.portals.get_mut(&(1, 0)).unwrap().flags = 1;
        world.portals.get_mut(&(2, 0)).unwrap().flags = 1;
        assert_eq!(
            edge_cost(&world, &context, 0x0002_0000, 0x0001_0000, 0),
            1.0e6
        );
        assert_eq!(
            edge_cost(&world, &context, 0x0001_0000, 0x0002_0000, 0),
            1.5
        );
        // A closed exit end closes the edge unless the ends are shared.
        world.closed_point = Some(point(2.0, 0.0, 0));
        assert_eq!(
            edge_cost(&world, &context, 0x0001_0000, 0x0002_0000, 0),
            1.0e6
        );
        world.portals.get_mut(&(1, 0)).unwrap().flags = 3;
        assert_eq!(
            edge_cost(&world, &context, 0x0001_0000, 0x0002_0000, 0),
            1.5
        );
    }

    #[test]
    fn edges_closed_without_a_locked_state_report_their_cause() {
        let mut world = world();
        let context = context();
        world.states.insert((1, false), 1);
        edge_cost(&world, &context, 0x0001_0000, 0x0002_0000, 0);
        world.states.clear();
        world.portals.get_mut(&(2, 0)).unwrap().flags = 1;
        edge_cost(&world, &context, 0x0002_0000, 0x0001_0000, 0);
        world.portals.get_mut(&(2, 0)).unwrap().flags = 0;
        world.closed_point = Some(point(2.0, 0.0, 0));
        edge_cost(&world, &context, 0x0002_0000, 0x0001_0000, 0);
        world.closed_point = Some(point(1.0, 0.0, 0));
        edge_cost(&world, &context, 0x0002_0000, 0x0001_0000, 0);
        // A locked state is reported by the state query, not here.
        assert_eq!(
            world.closed.take(),
            [
                (77, "one_way", None),
                (77, "entry", Some(point(2.0, 0.0, 0))),
                (77, "exit", Some(point(1.0, 0.0, 0))),
            ]
        );
    }

    #[test]
    fn walking_between_portals_and_points_uses_distances() {
        let world = world();
        let context = context();
        // Exit of portal 1 from area 2 (second side, end 2) to the entry of
        // portal 2 from area 2 (first side, end 1): dx 3, dz 4, level 1.
        assert_eq!(
            edge_cost(&world, &context, 0x0002_0000, 0x0002_0001, 0),
            34f64.sqrt()
        );
        assert_eq!(
            edge_cost(&world, &context, 0x0001_FFFE, 0x0001_0000, 0),
            1.0
        );
        assert_eq!(
            edge_cost(&world, &context, 0x0002_0001, 0x0002_FFFF, 0),
            5.0
        );
        // Other combinations cost nothing.
        assert_eq!(
            edge_cost(&world, &context, 0x0001_FFFF, 0x0001_0000, 0),
            0.0
        );
        assert_eq!(
            edge_cost(&world, &context, 0x0001_FFFE, 0x0001_FFFF, 0),
            0.0
        );
    }

    #[test]
    fn shared_ends_read_bit_one() {
        let mut world = world();
        world.portals.get_mut(&(1, 0)).unwrap().flags = 2;
        assert!(shared_ends(&world, 0x0001_0000));
        assert!(!shared_ends(&world, 0x0002_0000));
        assert!(!shared_ends(&world, 0x0001_FFF0));
        assert!(!shared_ends(&world, 0x0007_0000));
    }

    #[test]
    fn the_penalty_reads_the_second_state_only_when_needed() {
        let mut world = world();
        let context = context();
        world.states.insert((1, true), 3);
        world.state_calls.set(0);
        assert_eq!(
            edge_cost(&world, &context, 0x0002_0000, 0x0002_0001, 0),
            34f64.sqrt() + 500.0
        );
        assert_eq!(world.state_calls.get(), 1);
    }
}
