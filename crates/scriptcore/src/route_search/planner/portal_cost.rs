//! Edge cost of the portal graph (`0x634500`) and the portal data it reads:
//! portal ends by path type (`0x64E910`), the path type permission mask
//! (`0x624180`) and the point distance (`0x624810`).

use super::portal_search::{NodePoint, PortalContext, GOAL_PORTAL, START_PORTAL};

/// `0xFEB5B0`: the cost of a closed edge.
const CLOSED: f64 = 1.0e6;
/// `0xFEB5B4`: penalty when a portal state is 3.
const PENALTY: f32 = 500.0;
/// `0xFB2F6C`: factor of the portal cost when a cost key is given.
const KEYED_FACTOR: f32 = 4.0;
/// `0xFBBFF0`: weight of the squared level difference.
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
    /// `+0x14` (first side) and `+0x20` (second side).
    pub(crate) ends: [NodePoint; 2],
    /// `+0x2C`
    pub(crate) cost: f32,
    /// `+0x48`, `+0x4A`: the two areas the portal joins.
    pub(crate) sides: [u16; 2],
    /// `+0x58`: bit 0 — entry only from the first side, bit 1 — both ends
    /// count as the first side.
    pub(crate) flags: u8,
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

    /// `0x64E910(job, side, second)`: the end of the portal for the job's
    /// path type. Without a job, or when the default ends serve the type,
    /// the default end of the side; otherwise the first variant that serves
    /// it (`side`: second ? `+0x24` : `+0x00`; other side: second ?
    /// `+0x0C` : `+0x18`), falling back to the default end.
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

/// `0x624180`: the permission bit of a path type.
///
/// Bits 12–13 and 20–21 of the type go to bits 7–8 and 9–10 of the mask;
/// the family (`type & 0xCF00`) and the member (`type & 0x7F`) select one
/// more bit.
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

/// `0x624810`: `sqrt(dx² + dz² + 9·dlevel²)` from `b` to `a` on the x87
/// stack.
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

/// `0x6264E0(world, node)`: bit 1 of the flags of the node's portal; false
/// for reserved low halves and missing portals.
pub(crate) fn shared_ends<W: PortalTable>(world: &W, node: u32) -> bool {
    lookup(world, node).is_some_and(PortalObject::shared_ends)
}

/// The world data `0x634500` reads besides the portal objects.
pub(crate) trait PortalCostWorld: PortalTable {
    /// Path type at `+0x00` of the plan parameters (`cache+0x40`); `None`
    /// when there are none.
    fn path_type(&self) -> Option<u32>;
    /// `0x64F2C0(cache, second)`: the state of a portal for the route.
    /// 1 closes it, 3 adds the penalty.
    fn portal_state(&self, portal: &PortalObject, second: bool) -> u32;
    /// `0x6338A0(cache, lot id, point)` with the search context: false
    /// closes the edge.
    fn point_open(&self, context: &PortalContext, point: NodePoint) -> bool;
}

fn lookup<W: PortalTable>(world: &W, node: u32) -> Option<&PortalObject> {
    if node & 0xFFF0 == 0xFFF0 {
        return None;
    }
    world.portal((node >> 16) as u16, (node & 0xFFFF) as u16)
}

/// `0x634500(cache, world, from, to, key)`: the x87 cost of the edge
/// `from -> to`. Costs of `1e6` close the edge.
///
/// * Both nodes name the same portal object: crossing it. Entering from the
///   second side of a one-way portal, or a state 1 on the side entered from
///   or left to (first side only), closes the edge; so does
///   [`PortalCostWorld::point_open`] false for the entry end, and for the
///   exit end unless the portal shares its ends. The cost is `1` when the
///   key matches the portal owner, `cost·4 + penalty` with another non-zero
///   key, `cost + penalty` with a zero key; the penalty is 500 when either
///   state is 3.
/// * Different portals: the distance between the exit end of the first and
///   the entry end of the second, plus the penalty of their states.
/// * From the start point to a portal and from a portal to the goal point:
///   the distance to that point plus the penalty.
/// * Anything else costs 0. (Two reserved or unknown nodes would make TS3W
///   dereference a null portal; neighbors never produce such an edge.)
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
    // `0x64F570` is asked lazily: the second state only when the first is not 3.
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
                return CLOSED;
            }
            if !portal.shared_ends() && !world.point_open(context, exit) {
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
    use std::cell::Cell;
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
