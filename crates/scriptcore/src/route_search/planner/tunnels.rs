//! Internal portals and their quadtree geometry. See docs/scriptcore/RoutePortals.md.

use std::{collections::HashMap, sync::Arc};

pub(crate) mod edges;

use crate::route_plan::Unsupported;

use super::{
    connectivity::{Area, LotConnectivity},
    portal_cost::PortalObject,
    portal_search::NodePoint,
};

/// The passable region of an internal portal.
pub(crate) const TUNNEL: u8 = 19;
/// The landing strip of a boundary portal.
pub(crate) const EDGE: u8 = 18;
/// The one-way restriction over the second half of a tunnel.
pub(crate) const LOCK: u8 = 24;

/// One local polygon registered in the routing space of a lot.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct TunnelFootprint {
    pub(crate) id: u64,
    pub(crate) kind: u8,
    /// The low-byte class selected by the access check for this route.
    pub(crate) class: i8,
    pub(crate) lot_id: u64,
    pub(crate) level: i32,
    pub(crate) cost: f32,
    pub(crate) polygon: [[f32; 2]; 4],
}

/// Routing footprint IDs are independent of the portal's table index.
pub(crate) fn footprint_id(number: u32, kind: u8) -> u64 {
    (u64::from(number) << 16) | (u64::from(kind) << 8) | 5
}

/// The four corners are inset along the passage by the same distance as
/// their lateral offset. The length uses unrounded coordinate differences.
pub(crate) fn footprint(lot_id: u64, p: &PortalObject, kind: u8) -> TunnelFootprint {
    const INSET: f32 = 0.123;
    let [start, end] = p.ends;
    let dx = f64::from(end.x) - f64::from(start.x);
    let dz = f64::from(end.z) - f64::from(start.z);
    let length = (dx * dx + dz * dz).sqrt();
    let [a, b] = if length > 0.0 {
        let inv = (length as f32).recip();
        [inv * dz as f32 * INSET, inv * (-dx) as f32 * INSET]
    } else {
        [INSET; 2]
    };
    let (x, z, first_z) = if kind == LOCK {
        let mid_x = start.x + (end.x - start.x) * 0.5;
        let mid_z = start.z + (end.z - start.z) * 0.5;
        (mid_x, mid_z, (mid_z + b) + a)
    } else {
        (start.x, start.z, (b + a) + start.z)
    };
    TunnelFootprint {
        lot_id,
        id: footprint_id(p.number, kind),
        kind,
        level: i32::from(start.level as i8),
        cost: p.cost,
        class: 0,
        polygon: [
            [(x + a) - b, first_z],
            [(x - a) - b, (z - b) + a],
            [(end.x - a) + b, (end.z - b) - a],
            [(end.x + b) + a, (end.z + b) - a],
        ],
    }
}

fn insert(lot: &mut LotConnectivity, shape: TunnelFootprint, replace: bool) -> bool {
    if let Some(previous) = lot.footprints.iter_mut().find(|old| old.id == shape.id) {
        if !replace {
            return false;
        }
        *previous = shape;
    } else {
        lot.footprints.push(shape);
    }
    true
}

/// Add a one-way restriction only over an existing passage.
pub(crate) fn add_lock(lot: &mut LotConnectivity, p: &PortalObject, replace: bool) -> bool {
    let main = footprint_id(p.number, TUNNEL);
    if !p.one_way()
        || p.sides[0] != p.sides[1]
        || !lot.footprints.iter().any(|shape| shape.id == main)
    {
        return false;
    }
    insert(lot, footprint(lot.lot_id, p, LOCK), replace)
}

fn add_tunnel(lot: &mut LotConnectivity, p: &PortalObject) {
    insert(lot, footprint(lot.lot_id, p, TUNNEL), true);
    add_lock(lot, p, true);
}

fn classify(
    portal: &mut PortalObject,
    shared: u16,
    locate: &mut impl FnMut(NodePoint) -> Result<u16, Unsupported>,
) -> Result<(), Unsupported> {
    let external = [portal.extra == 1, portal.other_extra == 1];
    let boundary = portal.shared_ends();
    let mut side = |i: usize, point| {
        if external[i] {
            Ok(u16::MAX)
        } else if boundary {
            Ok(shared)
        } else {
            locate(point)
        }
    };
    portal.sides = [side(0, portal.ends[0])?, side(1, portal.ends[1])?];
    // A variation cannot change the areas connected by the portal.
    let mut keep = 0;
    for i in 0..portal.variants.len() {
        let [a, b, c, d] = portal.variants[i].points;
        let actual = [side(0, a)?, side(0, d)?, side(1, b)?, side(1, c)?];
        let [left, right] = portal.sides;
        if actual == [left, left, right, right] {
            portal.variants[keep] = portal.variants[i];
            keep += 1;
        }
    }
    portal.variants.truncate(keep);
    Ok(())
}

/// A retained area keeps its list and link indices, but the portal records
/// referred to by these lists may have changed during classification.
fn update_references(lot: &mut LotConnectivity) {
    let portals: HashMap<_, _> = lot.portal_list.iter().map(|p| (p.id, p)).collect();
    for area in &mut lot.areas {
        let ends = area.portals.iter_mut().flatten();
        for portal in ends.chain(&mut area.internal) {
            if let Some(&current) = portals.get(&portal.id) {
                if !Arc::ptr_eq(portal, current) {
                    *portal = Arc::clone(current);
                }
            }
        }
    }
}

/// Rebuild stale areas from the lot's portal list. The edge refresh sees
/// the new table, but a failed query must not leave it marked as usable.
pub(crate) fn build_tunnels(
    lot: &mut LotConnectivity,
    max_room: Option<u16>,
    mut locate: impl FnMut(NodePoint) -> Result<u16, Unsupported>,
    refresh_edges: impl FnOnce(&mut LotConnectivity) -> Result<(), Unsupported>,
) -> Result<bool, Unsupported> {
    if lot.tunnels_built {
        return Ok(true);
    }
    let Some(max_room) = max_room else {
        return Ok(false);
    };
    let mut updated = lot.clone();
    updated.resize_areas(usize::from(max_room) + 17);
    updated.flags_8d[1] = true;
    updated.edge_count = 0;
    for area in &mut updated.areas {
        if !area.connected {
            *area = Area::default();
        }
    }
    let mut portals = std::mem::take(&mut updated.portal_list);
    for portal in &mut portals {
        let old = portal.sides;
        classify(Arc::make_mut(portal), updated.shared_area, &mut locate)?;
        let [a, b] = portal.sides;
        if portal.sides != old && old[0] != u16::MAX && old[0] == old[1] {
            let obsolete = [TUNNEL, LOCK].map(|k| footprint_id(portal.number, k));
            updated.footprints.retain(|f| !obsolete.contains(&f.id));
            updated.removed_footprints.extend(obsolete);
        }
        if a == b {
            let area = updated.areas.get_mut(usize::from(a)).ok_or(Unsupported)?;
            if !area.connected {
                area.internal.push(Arc::clone(portal));
                add_tunnel(&mut updated, portal);
            }
            continue;
        }
        for area in [a, b].into_iter().filter(|&i| i != u16::MAX) {
            let area = updated
                .areas
                .get_mut(usize::from(area))
                .ok_or(Unsupported)?;
            if !area.connected {
                area.portals.push(Some(Arc::clone(portal)));
            }
        }
        if portal.sides.contains(&u16::MAX) && portal.sides.contains(&updated.shared_area) {
            updated.edge_count += 1;
        }
    }
    updated.portal_list = portals;
    update_references(&mut updated);
    updated.internal_count = 0;
    for area in &mut updated.areas {
        if !area.connected {
            area.links.resize_with(area.portals.len(), Vec::new);
        }
        updated.internal_count += area.internal.len() as u32;
    }
    if !updated
        .areas
        .get(usize::from(updated.shared_area))
        .ok_or(Unsupported)?
        .connected
    {
        refresh_edges(&mut updated)?;
    }
    updated.tunnels_built = true;
    *lot = updated;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn point(x: f32) -> NodePoint {
        NodePoint {
            x,
            z: 0.0,
            level: 0,
        }
    }

    fn portal(number: u32, ends: [f32; 2]) -> Arc<PortalObject> {
        Arc::new(PortalObject {
            id: u64::from(number + 100),
            number,
            ends: ends.map(point),
            sides: [17, 17],
            cost: 2.5,
            ..PortalObject::default()
        })
    }

    #[test]
    fn normal_and_lock_use_different_starts_and_share_the_far_end() {
        let mut passage = portal(7, [0.0, 2.0]);
        let p = Arc::make_mut(&mut passage);
        p.flags = 1;
        let mut lot = LotConnectivity {
            lot_id: 9,
            ..LotConnectivity::default()
        };
        assert!(!add_lock(&mut lot, p, true));
        add_tunnel(&mut lot, p);
        let [main, lock] = &lot.footprints[..] else {
            panic!()
        };
        assert_eq!((main.kind, lock.kind), (19, 24));
        assert_eq!((main.id, lock.id), (0x7_1305, 0x7_1805));
        assert_eq!(
            main.polygon,
            [
                [0.123, -0.123],
                [0.123, 0.123],
                [1.877, 0.123],
                [1.877, -0.123]
            ]
        );
        assert_eq!(lock.polygon[..2], [[1.123, -0.123], [1.123, 0.123]]);
        assert_eq!(lock.polygon[2..], main.polygon[2..]);
        assert_eq!((main.lot_id, lock.level, lock.cost), (9, 0, 2.5));
        p.cost = 5.0;
        assert!(!add_lock(&mut lot, p, false));
        assert_eq!(lot.footprints[1].cost, 2.5);
        assert!(add_lock(&mut lot, p, true));
        assert_eq!(lot.footprints[1].cost, 5.0);
        p.flags = 0;
        assert!(!add_lock(&mut lot, p, true));
        p.flags = 1;
        p.sides[1] = 18;
        assert!(!add_lock(&mut lot, p, true));
    }

    #[test]
    fn coincident_ends_keep_the_nonzero_fallback() {
        let p = portal(1, [0.0, 0.0]);
        assert_eq!(
            footprint(9, &p, TUNNEL).polygon,
            [[0.0, 0.246], [-0.246, 0.0], [0.0, -0.246], [0.246, 0.0]]
        );
    }

    #[test]
    fn rebuild_classifies_sides_and_preserves_ready_areas() {
        use super::super::portal_cost::PortalVariant;
        let mut door = portal(3, [1.0, 5.0]);
        let valid = PortalVariant {
            points: [1.0, 6.0, 5.0, 2.0].map(point),
            mask: 1,
        };
        Arc::make_mut(&mut door).variants = vec![PortalVariant::default(), valid];
        let mut edge = portal(1, [2.0, 7.0]);
        let p = Arc::make_mut(&mut edge);
        p.other_extra = 1;
        p.flags = 2;
        let mut lot = LotConnectivity {
            lot_id: 7,
            portal_list: vec![edge, portal(2, [0.0, 2.0]), door],
            ..LotConnectivity::default()
        };
        lot.resize_areas(19);
        lot.areas[18].connected = true;
        lot.areas[18].components.push(12);
        lot.areas[17].components.push(11);
        let classify = |p: NodePoint| Ok(if p.x < 4.0 { 17 } else { 18 });
        let edges = |lot: &mut LotConnectivity| {
            assert_eq!(lot.edge_count, 1);
            assert_eq!(
                lot.areas[4].portals[0].as_ref().unwrap().sides,
                [4, u16::MAX]
            );
            Ok(())
        };
        assert!(build_tunnels(&mut lot, Some(2), classify, edges).unwrap());
        assert_eq!(lot.area_count(), 19);
        assert_eq!(lot.internal_count, 1);
        assert_eq!(lot.footprints.len(), 1);
        assert_eq!(lot.footprints[0].id, 0x2_1305);
        assert_eq!(lot.areas[18].components, [12]);
        assert!(lot.areas[17].components.is_empty());
        assert_eq!(lot.areas[17].links.len(), 1);
        assert_eq!(lot.areas[17].internal[0].number, 2);
        assert_eq!(lot.portal_list[2].variants, [valid]);
        assert_eq!(
            lot.removed_footprints,
            [0x1_1305, 0x1_1805, 0x3_1305, 0x3_1805]
        );
        assert!(build_tunnels(&mut lot, None, |_| panic!(), |_| panic!()).unwrap());
    }

    #[test]
    fn ready_areas_see_updated_variants_without_losing_their_links() {
        use super::super::portal_cost::PortalVariant;
        let mut portal = portal(1, [1.0, 9.0]);
        let p = Arc::make_mut(&mut portal);
        p.sides = [17, 18];
        p.variants = vec![PortalVariant::default()];
        let mut lot = LotConnectivity {
            portal_list: vec![portal.clone()],
            ..LotConnectivity::default()
        };
        lot.resize_areas(19);
        lot.areas[4].connected = true;
        let ready = &mut lot.areas[18];
        ready.connected = true;
        ready.components = vec![0];
        ready.portals = vec![Some(portal)];
        ready.links = vec![vec![]];
        let classify = |p: NodePoint| Ok(if p.x < 4.0 { 17 } else { 18 });
        assert!(build_tunnels(&mut lot, Some(2), classify, |_| panic!()).unwrap());
        assert!(lot.portal_list[0].variants.is_empty());
        for room in [17, 18] {
            let reference = lot.areas[room].portals[0].as_ref().unwrap();
            assert!(Arc::ptr_eq(reference, &lot.portal_list[0]));
        }
        assert_eq!(lot.areas[18].components, [0]);
    }

    #[test]
    fn failed_rebuild_publishes_no_partial_tables() {
        let mut lot = LotConnectivity {
            lot_id: 4,
            portal_list: vec![portal(1, [0.0, 2.0])],
            ..LotConnectivity::default()
        };
        let saved = lot.clone();
        assert!(!build_tunnels(&mut lot, None, |_| panic!(), |_| panic!()).unwrap());
        assert_eq!(
            build_tunnels(&mut lot, Some(1), |_| Ok(17), |_| Err(Unsupported)),
            Err(Unsupported)
        );
        assert_eq!(lot, saved);
    }

    #[test]
    fn footprint_keys_keep_high_portal_bits_and_separate_locks() {
        assert_eq!(footprint_id(0xfedc_ba98, TUNNEL), 0xfedc_ba98_1305);
        assert_eq!(footprint_id(0xfedc_ba98, LOCK), 0xfedc_ba98_1805);
    }
}
