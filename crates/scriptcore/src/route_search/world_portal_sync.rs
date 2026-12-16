//! Update the request's portal table without mutating the mounted package.

use std::{collections::BTreeMap, sync::Arc};

use oh_formats::lot_routing::PortalEndpoint;

use super::{
    planner::{
        connectivity::LotConnectivity,
        portal_cost::{PortalObject, PortalVariant},
        portal_search::NodePoint,
        tunnels::{footprint_id, LOCK, TUNNEL},
    },
    portal_edits::{AddedPortal, Change, LotEdits, PortalEdits},
};
use crate::route_plan::Unsupported;

#[cfg(native_stubs)]
impl super::world::SavedSearchWorld<'_> {
    /// Apply edits to this search only. The next search may observe a different
    /// set of live portals, costs or lock callbacks over the same saved lots.
    pub(super) fn refresh_portals(&mut self) -> Result<(), Unsupported> {
        let edits = &self.reader.ok_or(Unsupported)?.portal_edits;
        let locks = &self.routing.ok_or(Unsupported)?.portal_locks;
        let mut updated = Arc::clone(&self.portals);
        for (index, (id, tables)) in self.portals.iter().enumerate() {
            let enabled = *locks.get(id).ok_or(Unsupported)?;
            let changes = edits.lots.get(id);
            if changes.is_none() && enabled == tables.connectivity.lock_callbacks {
                continue;
            }
            let (_, current) = &mut Arc::make_mut(&mut updated)[index];
            let lot = &mut current.connectivity;
            lot.lock_callbacks = enabled;
            if let Some(changes) = changes {
                if let Some(snapshot) = &changes.rebuilt {
                    lot.clone_from(snapshot.as_ref());
                    lot.lock_callbacks = enabled;
                    current.main_entrance = lot.main_entrance;
                    continue;
                }
                let structural = replay(lot, edits, changes, |node| {
                    self.grids(*id)?.portal_area(node)
                })?;
                changes.entrance.apply(lot);
                if structural || changes.entrance.refresh_boundary {
                    let view = self.lot_portals(*id, None).ok_or(Unsupported)?;
                    if structural {
                        if !view.rebuild(lot)? {
                            return Err(Unsupported);
                        }
                    } else {
                        view.refresh_entrance(lot)?;
                    }
                    current.main_entrance = lot.main_entrance;
                }
            }
        }
        self.portals = updated;
        self.updated_exits.take();
        Ok(())
    }
}

fn point(endpoint: PortalEndpoint) -> NodePoint {
    NodePoint {
        x: endpoint.x,
        z: endpoint.z,
        level: endpoint.level,
    }
}

fn instantiate(
    source: &AddedPortal,
    index: usize,
    shared: u16,
    locate: &impl Fn(NodePoint) -> Result<u16, Unsupported>,
) -> Result<PortalObject, Unsupported> {
    let ends = [source.portal.start, source.portal.end].map(point);
    let sides = if source.flags & 2 != 0 {
        [shared; 2]
    } else {
        [locate(ends[0])?, locate(ends[1])?]
    };
    let number = u32::try_from(index + 1).map_err(|_| Unsupported)?;
    Ok(PortalObject {
        // Serialized identities are u32. Keep new objects in a separate range.
        id: (1u64 << 32) | u64::from(number),
        number,
        owner: source.portal.owner,
        cost: source.portal.cost,
        ends,
        sides,
        flags: source.flags,
        tag: source.tag,
        permissions: source.permissions,
        variants: source
            .variants
            .iter()
            .map(|&(points, mask)| PortalVariant {
                points: points.map(point),
                mask,
            })
            .collect(),
        ..PortalObject::default()
    })
}

/// A portal is shared by the lot list and up to two area tables. Preserve
/// this identity even when the serialized table and lot list differ in order.
fn update_properties(lot: &mut LotConnectivity, edits: &LotEdits) {
    if edits.costs.is_empty() && edits.permissions.is_empty() {
        return;
    }
    let mut replacements = BTreeMap::new();
    let mut update = |reference: &mut Arc<PortalObject>| {
        let cost = edits.costs.get(&reference.owner);
        let permissions = edits.permissions.get(&reference.owner);
        if cost.is_some() || permissions.is_some() {
            let replacement = replacements.entry(reference.id).or_insert_with(|| {
                Arc::new(PortalObject {
                    cost: cost.copied().unwrap_or(reference.cost),
                    permissions: permissions.copied().unwrap_or(reference.permissions),
                    ..(**reference).clone()
                })
            });
            *reference = Arc::clone(replacement);
        }
    };
    for portal in &mut lot.portal_list {
        update(portal);
    }
    for area in &mut lot.areas {
        for portal in area.portals.iter_mut().flatten().chain(&mut area.internal) {
            update(portal);
        }
    }
}

fn invalidate(lot: &mut LotConnectivity, sides: [u16; 2]) {
    lot.tunnels_built = false;
    for area in sides {
        if let Some(data) = lot.areas.get_mut(usize::from(area)) {
            data.connected = false;
        }
    }
}

fn remove(
    lot: &mut LotConnectivity,
    owner: u64,
    pair: Option<oh_formats::lot_routing::PortalCost>,
) {
    let mut index = 0;
    while index < lot.portal_list.len() {
        let portal = &lot.portal_list[index];
        if portal.owner != owner
            || pair.is_some_and(|p| {
                portal
                    .ends
                    .iter()
                    .zip([p.start, p.end])
                    .any(|(a, b)| a.level != b.level || a.x != b.x || a.z != b.z)
            })
        {
            index += 1;
            continue;
        }
        let removed = lot.portal_list.swap_remove(index);
        for door in &mut lot.front_doors {
            if usize::try_from(*door) == Ok(index) {
                *door = -1;
            }
        }
        invalidate(lot, removed.sides);
        if removed.sides[0] != u16::MAX && removed.sides[0] == removed.sides[1] {
            let ids = [TUNNEL, LOCK].map(|kind| footprint_id(removed.number, kind));
            lot.footprints.retain(|f| !ids.contains(&f.id));
            lot.removed_footprints.extend(ids);
        }
        if pair.is_some() {
            break;
        }
    }
}

/// A structural change requires a tunnel rebuild before exposing the table.
fn replay(
    lot: &mut LotConnectivity,
    edits: &PortalEdits,
    changes: &LotEdits,
    locate: impl Fn(NodePoint) -> Result<u16, Unsupported>,
) -> Result<bool, Unsupported> {
    update_properties(lot, changes);
    for &area in &changes.dirty_areas {
        if let Some(record) = lot.areas.get_mut(usize::from(area)) {
            record.connected = false;
            lot.tunnels_built = false;
        }
    }
    for &change in &changes.changes {
        match change {
            Change::Remove(owner) => remove(lot, owner, None),
            Change::RemovePair(pair) => remove(lot, pair.owner, Some(pair)),
            Change::Add(index) => {
                let source = edits.added.get(index).ok_or(Unsupported)?;
                let portal = instantiate(source, index, lot.shared_area, &locate)?;
                invalidate(lot, portal.sides);
                lot.portal_list.push(Arc::new(portal));
            }
        }
    }
    Ok(!changes.changes.is_empty())
}

#[cfg(test)]
mod tests {
    use super::super::planner::{connectivity::Area, tunnels};
    use super::*;
    use oh_formats::lot_routing::PortalCost;

    fn portal(id: u64, owner: u64, sides: [u16; 2]) -> Arc<PortalObject> {
        Arc::new(PortalObject {
            id,
            owner,
            sides,
            number: id as u32,
            cost: 2.0,
            ..PortalObject::default()
        })
    }

    fn lot() -> LotConnectivity {
        let first = portal(17, 88, [4, 5]);
        let second = portal(19, 88, [5, 5]);
        let mut third = portal(22, 99, [5, 7]);
        Arc::make_mut(&mut third).ends[1].x = 3.;
        let mut lot = LotConnectivity {
            lot_id: 9,
            portal_list: vec![first.clone(), second.clone(), third.clone()],
            tunnels_built: true,
            areas: vec![
                Area {
                    connected: true,
                    ..Area::default()
                };
                17
            ],
            ..LotConnectivity::default()
        };
        lot.areas[4].portals = vec![Some(first.clone())];
        lot.areas[5].portals = vec![Some(third.clone()), Some(first)];
        lot.areas[5].internal = vec![second];
        lot.areas[7].portals = vec![Some(third)];
        lot
    }

    #[test]
    fn masks_are_shared_by_lot_and_area_views_without_changing_other_owners() {
        let mut current = lot();
        let mut edits = PortalEdits::default();
        edits.set_cost(9, 88, 9.);
        edits.set_permissions(9, 88, 0x100);
        let other = current.portal_list[2].permissions;
        assert_eq!(
            replay(&mut current, &edits, &edits.lots[&9], |_| panic!()),
            Ok(false)
        );
        assert_eq!(current.portal_list[0].permissions, 0x100);
        assert_eq!(current.portal_list[0].cost, 9.);
        assert_eq!(current.areas[5].internal[0].permissions, 0x100);
        assert_eq!(current.portal_list[2].permissions, other);
        assert!(Arc::ptr_eq(
            &current.portal_list[0],
            current.areas[4].portals[0].as_ref().unwrap()
        ));
    }

    #[test]
    fn a_cost_edit_preserves_identity_and_does_not_invalidate_the_cache() {
        let saved = lot();
        let mut current = saved.clone();
        let mut edits = PortalEdits::default();
        edits.set_cost(9, 88, 17.0);
        assert_eq!(
            replay(&mut current, &edits, &edits.lots[&9], |_| panic!()),
            Ok(false)
        );
        let first = &current.portal_list[0];
        assert_eq!(first.cost, 17.0);
        assert_eq!(saved.portal_list[0].cost, 2.0);
        assert!(current.tunnels_built);
        assert!(Arc::ptr_eq(
            first,
            current.areas[4].portals[0].as_ref().unwrap()
        ));
        assert!(Arc::ptr_eq(
            first,
            current.areas[5].portals[1].as_ref().unwrap()
        ));
        assert!(Arc::ptr_eq(
            &current.portal_list[1],
            &current.areas[5].internal[0]
        ));
        assert!(Arc::ptr_eq(&saved.portal_list[2], &current.portal_list[2]));
    }

    #[test]
    fn replacing_an_owner_rebuilds_the_affected_areas_and_removes_old_footprints() {
        let mut current = lot();
        current.front_doors = [0, 1];
        let mut edits = PortalEdits::default();
        edits.remove(9, 88);
        let source = PortalCost {
            owner: 88,
            cost: 6.0,
            start: PortalEndpoint {
                x: 1.0,
                ..PortalEndpoint::default()
            },
            end: PortalEndpoint {
                x: 2.0,
                ..PortalEndpoint::default()
            },
        };
        let handle = edits.add(9, source, 23, 1, 0x10);
        edits.add_variant(
            handle,
            [source.start, source.end, source.end, source.start],
            0x40,
        );
        edits.destroy_handle(handle);
        let area = |point: NodePoint| Ok(if point.x < 1.5 { 4 } else { 5 });
        assert_eq!(
            replay(&mut current, &edits, &edits.lots[&9], area),
            Ok(true)
        );
        assert!(!current.tunnels_built);
        assert!(!current.areas[4].connected && !current.areas[5].connected);
        assert!(current.areas[7].connected);
        assert_eq!(
            current.removed_footprints,
            [footprint_id(19, TUNNEL), footprint_id(19, LOCK)]
        );
        assert_eq!(current.portal_list[0].owner, 99);
        assert_eq!(current.front_doors, [-1, -1]);
        let portal = &current.portal_list[1];
        assert_eq!(portal.ends, [point(source.start), point(source.end)]);
        assert_eq!(portal.sides, [4, 5]);
        assert_eq!(portal.permissions, 0x10);
        assert_eq!(portal.variants[0].mask, 0x40);
        assert!(portal.one_way());
        assert_eq!(portal.tag, 23);
        assert_eq!(portal.cost, 6.0);
        let locate = |p: NodePoint| match p.x {
            0.0 => Ok(5),
            3.0 => Ok(7),
            _ => area(p),
        };
        assert_eq!(
            tunnels::build_tunnels(&mut current, Some(0), locate, |_| Ok(())),
            Ok(true)
        );
        assert!(current.tunnels_built);
        assert_eq!(current.areas[4].portals[0].as_ref().unwrap().owner, 88);
        assert_eq!(current.areas[5].portals[0].as_ref().unwrap().sides, [5, 7]);
        assert_eq!(current.areas[7].portals[0].as_ref().unwrap().owner, 99);
    }
}
