//! Update the request's portal table without mutating the mounted package.

#[cfg(native_stubs)]
use std::borrow::Cow;
#[cfg(native_stubs)]
use std::sync::{Mutex, PoisonError};
use std::{collections::BTreeMap, sync::Arc};

use oh_formats::lot_routing::PortalEndpoint;

#[cfg(native_stubs)]
use super::{planner::connectivity::refresh_area, world::PortalTables, world_portals::LotPortals};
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

/// The tables that a search brought up to date, for the searches after it.
#[cfg(native_stubs)]
pub(super) struct RefreshedPortals {
    before: PortalTables,
    after: PortalTables,
    /// In the order of the tables.
    lots: Vec<RefreshedLot>,
}

#[cfg(native_stubs)]
pub(super) type LastRefreshed = Mutex<Option<Arc<RefreshedPortals>>>;

/// What a lot was made of besides its table: the revision of its edits, if it
/// has some, and its lock callbacks.
#[cfg(native_stubs)]
type LotInputs = (Option<u64>, Option<bool>);

#[cfg(native_stubs)]
#[derive(Clone, Copy)]
struct RefreshedLot {
    inputs: LotInputs,
    /// The table follows from the inputs alone. That of a lot which still
    /// waits for its areas depends on the live objects too.
    settled: bool,
}

#[cfg(native_stubs)]
impl RefreshedPortals {
    /// The table of a lot, if it would come out the same.
    fn lot(&self, index: usize, before: &(u64, LotPortals), now: LotInputs) -> Option<&LotPortals> {
        let lot = self.lots.get(index)?;
        let (id, old) = self.before.get(index)?;
        let same = lot.settled
            && lot.inputs == now
            && *id == before.0
            && old.main_entrance == before.1.main_entrance
            && Arc::ptr_eq(&old.connectivity, &before.1.connectivity);
        self.after
            .get(index)
            .filter(|_| same)
            .map(|(_, table)| table)
    }
}

#[cfg(native_stubs)]
impl super::world::SavedSearchWorld<'_> {
    /// Apply edits to this search only. The next search may observe a different
    /// set of live portals, costs or lock callbacks over the same saved lots.
    /// Lots without a change since the `last` search are taken from it.
    pub(super) fn refresh_portals(
        &mut self,
        last: Option<&LastRefreshed>,
    ) -> Result<(), Unsupported> {
        let edits = &self.reader.ok_or(Unsupported)?.portal_edits;
        let locks = &self.routing.ok_or(Unsupported)?.portal_locks;
        let inputs_of = |id: &u64| -> LotInputs {
            let revision = edits.lots.get(id).map(|changes| changes.revision);
            (revision, locks.get(id).copied())
        };
        // Bringing a lot up to date asks the world, so the lock is not held.
        let known = last.and_then(|last| {
            let last = last.lock().unwrap_or_else(PoisonError::into_inner);
            last.clone()
        });
        let known = known.as_deref();
        if let Some(known) = known.filter(|known| {
            let mut lots = known.lots.iter().zip(self.portals.iter());
            Arc::ptr_eq(&known.before, &self.portals)
                && lots.all(|(lot, (id, _))| lot.settled && lot.inputs == inputs_of(id))
        }) {
            crate::native_profile::tally("cache.portals.hit");
            self.portals = Arc::clone(&known.after);
            self.updated_exits.take();
            self.searches.take();
            return Ok(());
        }
        crate::native_profile::tally("cache.portals.miss");
        let mut lots = Vec::with_capacity(self.portals.len());
        let mut updated = Arc::clone(&self.portals);
        for (index, saved) in self.portals.iter().enumerate() {
            let (id, tables) = saved;
            let inputs = inputs_of(id);
            let enabled = inputs.1.ok_or(Unsupported)?;
            let changes = edits.lots.get(id);
            let settled = if changes.is_none() && enabled == tables.connectivity.lock_callbacks {
                true
            } else if let Some(same) = known.and_then(|known| known.lot(index, saved, inputs)) {
                let (_, current) = &mut Arc::make_mut(&mut updated)[index];
                current.connectivity = Arc::clone(&same.connectivity);
                current.main_entrance = same.main_entrance;
                true
            } else {
                let (_, current) = &mut Arc::make_mut(&mut updated)[index];
                self.refresh_lot(*id, current, enabled, edits, changes)?
            };
            lots.push(RefreshedLot { inputs, settled });
        }
        let before = std::mem::replace(&mut self.portals, Arc::clone(&updated));
        if let Some(last) = last {
            let refreshed = RefreshedPortals {
                before,
                after: updated,
                lots,
            };
            *last.lock().unwrap_or_else(PoisonError::into_inner) = Some(Arc::new(refreshed));
        }
        self.updated_exits.take();
        self.searches.take();
        Ok(())
    }

    /// Returns whether the table follows from the edits alone.
    fn refresh_lot(
        &self,
        id: u64,
        current: &mut LotPortals,
        enabled: bool,
        edits: &PortalEdits,
        changes: Option<&LotEdits>,
    ) -> Result<bool, Unsupported> {
        let lot = Arc::make_mut(&mut current.connectivity);
        lot.lock_callbacks = enabled;
        let Some(changes) = changes else {
            return Ok(true);
        };
        if let Some(snapshot) = changes.rebuilt.get() {
            lot.clone_from(snapshot.as_ref());
            lot.lock_callbacks = enabled;
            current.main_entrance = lot.main_entrance;
            return Ok(true);
        }
        let replayed = self.replay_lot(id, lot, edits, changes);
        if replayed.is_err() && std::env::var_os("OPENHOOD_QUERY_TRACE").is_some() {
            let shape = crate::route_search::unreadable::suffix();
            eprintln!(
                "PORTAL_FAIL lot={id:016X} stage={}{shape}",
                self.last_stage()
            );
        }
        let rebuilt = replayed?;
        if rebuilt {
            current.main_entrance = lot.main_entrance;
        }
        // Building changes the lot again and again, so there the areas
        // wait until they are needed, or until it ends.
        let ready = lot.tunnels_built && lot.areas.iter().all(|area| area.connected);
        if !ready && edits.editing() != Some(id) && self.connect_lot(id, lot).is_ok() {
            current.main_entrance = lot.main_entrance;
            let _ = changes.rebuilt.set(Box::new(lot.clone()));
            return Ok(true);
        }
        Ok(ready && !rebuilt)
    }

    /// Connect all areas of the table that are not ready yet.
    pub(crate) fn connect_lot(
        &self,
        id: u64,
        lot: &mut LotConnectivity,
    ) -> Result<(), Unsupported> {
        let view = self.lot_portals(id, None).ok_or(Unsupported)?;
        if !view.rebuild(lot)? {
            return Err(Unsupported);
        }
        for index in 0..lot.areas.len() {
            let area = u16::try_from(index).map_err(|_| Unsupported)?;
            if !refresh_area(&view, lot, area)? {
                return Err(Unsupported);
            }
        }
        Ok(())
    }

    /// Bring one lot up to date. Returns whether its boundary was rebuilt.
    fn replay_lot(
        &self,
        id: u64,
        lot: &mut LotConnectivity,
        edits: &PortalEdits,
        changes: &LotEdits,
    ) -> Result<bool, Unsupported> {
        self.trace_stage("portals.changes");
        let structural = replay(lot, edits, changes, |node| {
            self.trace_stage("portals.grids");
            let grids = self.grids(id)?;
            self.trace_stage("portals.area");
            grids.portal_area(node)
        })?;
        changes.entrance.apply(lot);
        if !changes.awaits_rebuild() {
            return Ok(false);
        }
        let view = self.lot_portals(id, None).ok_or(Unsupported)?;
        self.trace_stage("portals.build");
        if !structural {
            view.refresh_entrance(lot)?;
        } else if !view.rebuild(lot)? {
            return Err(Unsupported);
        }
        Ok(true)
    }

    /// The tables of a lot without the passages of these owners, before any
    /// edit says so. A lot that cannot be built this way keeps what it has.
    pub(crate) fn without_owners(
        &self,
        lot: u64,
        owners: &std::collections::BTreeSet<u64>,
    ) -> Result<LotConnectivity, Unsupported> {
        let view = self.lot_portals(lot, None).ok_or(Unsupported)?;
        let mut current = LotConnectivity::clone(&view.lot.connectivity);
        for &owner in owners {
            remove(&mut current, owner, None);
        }
        Ok(current)
    }

    /// Whether the lot's portals changed since its tables were last built.
    pub(super) fn awaits_rebuild(&self, lot: u64) -> bool {
        let edits = self.reader.map(|reader| &reader.portal_edits.lots);
        let changes = edits.and_then(|lots| lots.get(&lot));
        changes.is_some_and(LotEdits::awaits_rebuild)
    }

    /// The portals of a lot as [`Self::refresh_portals`] would leave them,
    /// without copying the tables of every edited lot. Unlike there, only a
    /// failed rebuild of this lot refuses: its slots do not depend on others.
    pub(crate) fn current_lot(&self, lot: u64) -> Result<CurrentLot<'_>, Unsupported> {
        let edits = &self.reader.ok_or(Unsupported)?.portal_edits;
        let locks = &self.routing.ok_or(Unsupported)?.portal_locks;
        let enabled = *locks.get(&lot).ok_or(Unsupported)?;
        let tables = self.lot_portals(lot, None).ok_or(Unsupported)?.lot;
        let saved = Cow::Borrowed(&*tables.connectivity);
        let (connectivity, permissions) = match edits.lots.get(&lot) {
            None => (saved, None),
            Some(changes) if changes.awaits_rebuild() => {
                let mut current = saved.into_owned();
                current.lock_callbacks = enabled;
                self.replay_lot(lot, &mut current, edits, changes)?;
                (Cow::Owned(current), None)
            }
            Some(changes) => match changes.rebuilt.get().map(|table| &**table) {
                Some(snapshot) => (Cow::Borrowed(snapshot), None),
                None => (saved, Some(&changes.permissions)),
            },
        };
        Ok(CurrentLot {
            connectivity,
            permissions,
            local_to_world: &tables.local_to_world,
        })
    }
}

/// A lot's portals with the edits made since its tables were built.
#[cfg(native_stubs)]
pub(crate) struct CurrentLot<'a> {
    connectivity: Cow<'a, LotConnectivity>,
    /// Permission edits that `connectivity` does not hold yet.
    permissions: Option<&'a BTreeMap<u64, u64>>,
    pub(super) local_to_world: &'a [f32; 16],
}

#[cfg(native_stubs)]
impl CurrentLot<'_> {
    /// The owner's portals in list order.
    pub(super) fn portals_of(&self, owner: u64) -> impl Iterator<Item = Cow<'_, PortalObject>> {
        let edited = self.permissions.and_then(|edits| edits.get(&owner));
        let list = self.connectivity.portal_list.iter();
        list.filter(move |portal| portal.owner == owner)
            .map(move |portal| match edited {
                Some(&permissions) => Cow::Owned(PortalObject {
                    permissions,
                    ..(**portal).clone()
                }),
                None => Cow::Borrowed(&**portal),
            })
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
/// The tunnel of a portal inside one area has a copy of its cost.
pub(super) fn update_properties(
    lot: &mut LotConnectivity,
    costs: &BTreeMap<u64, f32>,
    permissions: &BTreeMap<u64, u64>,
) {
    if costs.is_empty() && permissions.is_empty() {
        return;
    }
    let mut replacements = BTreeMap::new();
    let mut update = |reference: &mut Arc<PortalObject>| {
        let cost = costs.get(&reference.owner);
        let permissions = permissions.get(&reference.owner);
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
    for portal in replacements.values() {
        let ids = [TUNNEL, LOCK].map(|kind| footprint_id(portal.number, kind));
        for shape in lot.footprints.iter_mut().filter(|f| ids.contains(&f.id)) {
            shape.cost = portal.cost;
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
    update_properties(lot, &changes.costs, &changes.permissions);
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
    for &owner in &changes.hidden {
        remove(lot, owner, None);
    }
    Ok(changes.structural())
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
    fn the_portals_of_a_hidden_owner_return_with_their_edits() {
        let mut edits = PortalEdits::default();
        edits.set_cost(9, 88, 9.);
        edits.hide(9, 88);
        let mut current = lot();
        let area = |_: NodePoint| panic!();
        assert_eq!(
            replay(&mut current, &edits, &edits.lots[&9], area),
            Ok(true)
        );
        let owners: Vec<_> = current.portal_list.iter().map(|p| p.owner).collect();
        assert_eq!(owners, [99]);
        assert!(!current.tunnels_built);
        edits.show(88);
        let mut current = lot();
        assert_eq!(
            replay(&mut current, &edits, &edits.lots[&9], area),
            Ok(false)
        );
        let costs: Vec<_> = current.portal_list.iter().map(|p| p.cost).collect();
        assert_eq!(costs, [9., 9., 2.]);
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
