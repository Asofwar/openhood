//! Neighbors of a portal-graph node (`0x63DF60`).
//!
//! The planner world keeps a table of areas (`+0x90`, 0x44-byte records).
//! An area lists its portals (`+0x04..+0x08`, pointers) and, per portal, a
//! group of internal links (`+0x34`, 16-byte vectors of 8-byte entries whose
//! first `u16` is another portal index of the same area). A portal object
//! knows the two areas it joins (`+0x48`, `+0x4A`).
//!
//! [`neighbors`] walks that data through [`PortalAreas`]; the connectivity
//! refresh `0x63D2F0` and the link resolution `0x633FA0` stay behind the
//! trait. The candidate test `0x6264E0` is [`shared_ends`].

use super::portal_cost::{shared_ends, PortalTable};
use super::portal_search::{NodePoint, PortalContext, GOAL_PORTAL, START_PORTAL};

/// No area / no linked portal.
const NONE: u16 = 0xFFFF;
/// A link of the context that is not resolved yet.
const UNRESOLVED: u16 = 0xFFFE;

/// The area data `0x63DF60` reads.
pub(crate) trait PortalAreas: PortalTable {
    /// `0x63D2F0(world, area)` with the search context as `this`: refresh
    /// the connectivity of the area. Its answer is not used here.
    fn refresh_area(&self, context: &PortalContext, area: u16);
    /// Number of area records, `(+0x94 − +0x90) / 0x44`.
    fn area_count(&self) -> usize;
    /// Number of link groups of an area, `(+0x38 − +0x34) / 16`.
    fn link_group_count(&self, area: u16) -> usize;
    /// First `u16` of each 8-byte entry of the link group of `portal`.
    fn links(&self, area: u16, portal: u16) -> Vec<u16>;
    /// Number of portal pointers of an area, `(+0x08 − +0x04) / 4`.
    fn portal_count(&self, area: u16) -> usize;
    /// `0x633FA0(job, world, area, point, 0)`: the portal of `area` a start
    /// or goal point connects to, `0xFFFF` for none.
    fn find_link(&self, context: &PortalContext, area: u16, point: NodePoint) -> u16;
}

fn node(area: u16, portal: u16) -> u32 {
    (u32::from(area) << 16) | u32::from(portal)
}

/// `0x63DF60`: append the neighbors of `of` to `out`; returns how many were
/// appended. Candidates marked "checked" below are dropped when `check` is
/// set and their portal shares its ends ([`shared_ends`], `0x6264E0`).
///
/// * Start node (`0xFFFE`): the linked portal (resolved through
///   `find_link` while the context holds `0xFFFE`; none — nothing), checked,
///   then every link of its group, checked.
/// * Portal node of the goal area: the goal link is resolved the same way;
///   when it equals the portal, or the portal's group is exactly one entry
///   equal to it, the goal node (`0xFFFF`) is appended unchecked.
/// * Portal node: with exactly one link, that link (checked) and then every
///   link of the linked portal's group except the node itself (checked);
///   with more links, every link of its own group except itself (checked).
///   Finally the same portal in the other area it joins — every index of
///   that area holding the same portal object, unchecked. (TS3W reads the
///   portal pointer without a null test; a missing portal ends the walk.)
pub(crate) fn neighbors<A: PortalAreas>(
    areas: &A,
    context: &mut PortalContext,
    of: u32,
    check: bool,
    out: &mut Vec<u32>,
) -> usize {
    let before = out.len();
    let area = (of >> 16) as u16;
    let portal = (of & 0xFFFF) as u16;
    areas.refresh_area(context, area);
    if usize::from(area) >= areas.area_count() {
        return out.len() - before;
    }
    let push_checked = |_: &PortalContext, out: &mut Vec<u32>, candidate: u32| {
        if !check || !shared_ends(areas, candidate) {
            out.push(candidate);
        }
    };
    if portal == START_PORTAL {
        if context.start_link == UNRESOLVED {
            context.start_link = areas.find_link(context, area, context.start);
        }
        let link = context.start_link;
        if link == NONE {
            return out.len() - before;
        }
        push_checked(context, out, node(area, link));
        for entry in areas.links(area, link) {
            push_checked(context, out, node(area, entry));
        }
        return out.len() - before;
    }
    if usize::from(portal) >= areas.link_group_count(area) {
        return out.len() - before;
    }
    let links = areas.links(area, portal);
    if area == context.goal_area {
        if context.goal_link == UNRESOLVED {
            context.goal_link = areas.find_link(context, area, context.goal);
        }
        let goal = context.goal_link;
        if goal != NONE && (portal == goal || (links.len() == 1 && links[0] == goal)) {
            out.push(node(area, GOAL_PORTAL));
        }
    }
    if !links.is_empty() {
        let mut expanded = portal;
        if links.len() == 1 {
            expanded = links[0];
            push_checked(context, out, node(area, expanded));
        }
        for entry in areas.links(area, expanded) {
            if entry != portal {
                push_checked(context, out, node(area, entry));
            }
        }
    }
    let Some(object) = areas.portal(area, portal) else {
        return out.len() - before;
    };
    let [first, second] = object.sides;
    let other = if first == area { second } else { first };
    if other == NONE {
        return out.len() - before;
    }
    for index in 0..areas.portal_count(other) {
        let Ok(index) = u16::try_from(index) else {
            break;
        };
        if areas
            .portal(other, index)
            .is_some_and(|p| p.id == object.id)
        {
            out.push(node(other, index));
        }
    }
    out.len() - before
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::collections::HashMap;

    use super::super::portal_cost::PortalObject;
    use super::*;

    /// Areas 0 and 1 joined by portal object 100 (area 0 index 1, area 1
    /// index 0); area 0 also has portals 0 and 2.
    struct Areas {
        refreshed: Cell<u32>,
        portals: HashMap<(u16, u16), PortalObject>,
    }

    fn areas() -> Areas {
        let object = |id: u64, sides: [u16; 2]| PortalObject {
            id,
            sides,
            ..PortalObject::default()
        };
        Areas {
            refreshed: Cell::new(0),
            portals: HashMap::from([
                ((0, 0), object(0, [0, NONE])),
                ((0, 1), object(100, [0, 1])),
                ((0, 2), object(2, [0, NONE])),
                ((1, 0), object(100, [0, 1])),
                ((1, 1), object(11, [1, NONE])),
            ]),
        }
    }

    impl PortalTable for Areas {
        fn portal(&self, area: u16, index: u16) -> Option<&PortalObject> {
            self.portals.get(&(area, index))
        }
    }

    impl PortalAreas for Areas {
        fn refresh_area(&self, _: &PortalContext, _: u16) {
            self.refreshed.set(self.refreshed.get() + 1);
        }
        fn area_count(&self) -> usize {
            2
        }
        fn link_group_count(&self, area: u16) -> usize {
            [3, 2][usize::from(area)]
        }
        fn links(&self, area: u16, portal: u16) -> Vec<u16> {
            match (area, portal) {
                (0, 0) => vec![1, 2],
                (0, 1) => vec![0, 2],
                (0, 2) => vec![0],
                (1, 0) => vec![1],
                (1, 1) => vec![0],
                _ => Vec::new(),
            }
        }
        fn portal_count(&self, area: u16) -> usize {
            [3, 2][usize::from(area)]
        }
        fn find_link(&self, _: &PortalContext, area: u16, point: NodePoint) -> u16 {
            if point.level < 0 {
                NONE
            } else {
                [2, 1][usize::from(area)]
            }
        }
    }

    fn context() -> PortalContext {
        PortalContext {
            start_link: UNRESOLVED,
            goal_link: UNRESOLVED,
            goal_area: 1,
            ..PortalContext::default()
        }
    }

    fn run(areas: &Areas, context: &mut PortalContext, of: u32, check: bool) -> Vec<u32> {
        let mut out = vec![0xDEAD];
        let added = neighbors(areas, context, of, check, &mut out);
        assert_eq!(added, out.len() - 1);
        out.split_off(1)
    }

    #[test]
    fn the_start_resolves_its_link_once() {
        let areas = areas();
        let mut context = context();
        assert_eq!(run(&areas, &mut context, 0x0000_FFFE, false), [2, 0]);
        assert_eq!(context.start_link, 2);
        context.start.level = -1;
        assert_eq!(run(&areas, &mut context, 0x0000_FFFE, false), [2, 0]);
        assert_eq!(areas.refreshed.get(), 2);
        // An unresolvable link gives no neighbors.
        let mut context = PortalContext {
            start: NodePoint {
                level: -1,
                ..NodePoint::default()
            },
            ..self::context()
        };
        assert!(run(&areas, &mut context, 0x0000_FFFE, false).is_empty());
        assert_eq!(context.start_link, NONE);
    }

    #[test]
    fn portals_expand_links_and_cross_to_the_other_area() {
        let mut areas = areas();
        let mut context = context();
        // Two links, then the same object in area 1.
        assert_eq!(
            run(&areas, &mut context, 0x0000_0001, false),
            [0, 2, 0x0001_0000]
        );
        // The check drops candidates whose portal shares its ends.
        areas.portals.get_mut(&(0, 2)).unwrap().flags = 2;
        assert_eq!(
            run(&areas, &mut context, 0x0000_0001, true),
            [0, 0x0001_0000]
        );
        // One link: the link, then its group without the node itself.
        assert_eq!(run(&areas, &mut context, 0x0000_0002, false), [0, 1]);
        // Out of the group range or the area table: nothing.
        assert!(run(&areas, &mut context, 0x0000_0003, false).is_empty());
        assert!(run(&areas, &mut context, 0x0002_0000, false).is_empty());
    }

    #[test]
    fn the_goal_area_adds_the_goal_node() {
        let areas = areas();
        let mut context = context();
        // Goal link of area 1 resolves to portal 1; portal 0 has the single
        // link 1, so the goal node comes first.
        assert_eq!(
            run(&areas, &mut context, 0x0001_0000, false),
            [0x0001_FFFF, 0x0001_0001, 0x0000_0001]
        );
        assert_eq!(context.goal_link, 1);
        assert_eq!(
            run(&areas, &mut context, 0x0001_0001, false),
            [0x0001_FFFF, 0x0001_0000]
        );
    }
}
