//! Edits to the saved portal list that affect subsequent route searches.
//! Destroying an external handle releases access to the object, but does
//! not remove the portal from the lot.

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{
        atomic::{AtomicU64, Ordering},
        OnceLock,
    },
};

use oh_formats::lot_routing::{PortalCost, PortalEndpoint};

use super::world_portal_sync::update_properties;

const HANDLE_TYPE: u32 = 0x2800_0000;
const INDEX_MASK: u32 = 0x00ff_ffff;

#[derive(Default)]
pub(crate) struct PortalEdits {
    /// Only the lot selected when an editing session starts defers connectivity.
    editing: Option<u64>,
    pub(super) added: Vec<AddedPortal>,
    pub(super) lots: BTreeMap<u64, LotEdits>,
}

#[derive(Clone, Default)]
pub(crate) struct LotEdits {
    /// Another number after every edit of the lot, and never one of another
    /// world. A table built from the edits holds while it stays the same.
    pub(super) revision: u64,
    #[cfg(native_stubs)]
    pub(super) entrance: Entrance,
    pub(super) dirty_areas: BTreeSet<u16>,
    /// The tables with all edits below. The first search after an edit keeps
    /// what it had to build, so that the next ones need not build it again.
    pub(super) rebuilt: OnceLock<Box<super::planner::connectivity::LotConnectivity>>,
    /// Kept in order because removal swaps in the last portal.
    pub(super) changes: Vec<Change>,
    /// Only the last cost assigned to each saved owner matters.
    pub(super) costs: BTreeMap<u64, f32>,
    pub(super) permissions: BTreeMap<u64, u64>,
    /// Owners off the lot whose portals wait for their return.
    pub(super) hidden: BTreeSet<u64>,
}

/// The edits of a lot that is about to get one more.
fn edited(lots: &mut BTreeMap<u64, LotEdits>, lot: u64) -> &mut LotEdits {
    let edits = lots.entry(lot).or_default();
    edits.touch();
    edits
}

impl LotEdits {
    fn touch(&mut self) {
        static LAST: AtomicU64 = AtomicU64::new(0);
        self.revision = LAST.fetch_add(1, Ordering::Relaxed) + 1;
    }

    /// The list of portals differs from the saved one.
    pub(super) fn structural(&self) -> bool {
        !self.changes.is_empty() || !self.hidden.is_empty()
    }
}

#[cfg(native_stubs)]
impl LotEdits {
    /// The tables of the lot need more than new costs, permissions and doors.
    pub(super) fn awaits_rebuild(&self) -> bool {
        self.rebuilt.get().is_none() && (self.structural() || self.entrance.refresh_boundary)
    }
}

/// Door ownership survives a portal index change. A zero owner explicitly
/// clears a choice, whereas None retains the saved selection.
#[cfg(native_stubs)]
#[derive(Clone, Copy, Default)]
pub(crate) struct Entrance {
    pub(crate) point: [f32; 3],
    pub(crate) enabled: bool,
    pub(crate) refresh_boundary: bool,
    doors: [Option<u64>; 2],
}

#[cfg(native_stubs)]
impl Entrance {
    pub(crate) fn select(&mut self, mode: u32, owner: u64) -> bool {
        let slot = match mode {
            1 => 1,
            2 => 0,
            _ => return false,
        };
        self.doors[slot] = Some(owner);
        if owner != 0 {
            self.enabled = false;
        }
        true
    }

    pub(crate) fn apply(&self, lot: &mut super::planner::connectivity::LotConnectivity) {
        for (slot, owner) in self.doors.iter().enumerate() {
            let Some(owner) = owner else {
                continue;
            };
            lot.front_doors[slot] = lot
                .portal_list
                .iter()
                .position(|p| *owner != 0 && p.owner == *owner)
                .and_then(|index| i32::try_from(index).ok())
                .unwrap_or(-1);
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Change {
    Add(usize),
    Remove(u64),
    RemovePair(PortalCost),
}

pub(super) struct AddedPortal {
    lot: u64,
    handle_live: bool,
    pub(super) portal: PortalCost,
    pub(super) tag: u16,
    pub(super) flags: u8,
    pub(super) permissions: u64,
    pub(super) variants: Vec<([PortalEndpoint; 4], u64)>,
}

impl PortalEdits {
    #[cfg(native_stubs)]
    pub(crate) fn clear_building(&mut self, lot: u64) {
        // Handles are indices. Moving later rows here could revive an old handle.
        for added in self.added.iter_mut().filter(|added| added.lot == lot) {
            added.handle_live = false;
        }
        self.lots.remove(&lot);
    }

    #[cfg(native_stubs)]
    pub(crate) fn entrance(&self, lot: u64) -> Entrance {
        self.lots.get(&lot).map(|v| v.entrance).unwrap_or_default()
    }

    #[cfg(native_stubs)]
    pub(crate) fn set_entrance(&mut self, lot: u64, entrance: Entrance) {
        let edits = edited(&mut self.lots, lot);
        edits.entrance = entrance;
        edits.rebuilt = OnceLock::new();
    }

    /// Retain a completed boundary update without ending a build session.
    #[cfg(native_stubs)]
    pub(crate) fn cache_entrance(
        &mut self,
        lot: u64,
        current: super::planner::connectivity::LotConnectivity,
    ) {
        edited(&mut self.lots, lot).rebuilt = Box::new(current).into();
    }

    #[cfg(native_stubs)]
    pub(crate) fn forget_lot(&mut self, id: u64) {
        self.lots.remove(&id);
        if self.editing == Some(id) {
            self.editing = None;
        }
        // Handles index the vector. Keep all other portal indices stable.
        for portal in &mut self.added {
            if portal.lot == id {
                portal.handle_live = false;
            }
        }
    }

    /// The edits of a lot, for [`Self::take_back`].
    #[cfg(native_stubs)]
    pub(crate) fn lot_edits(&self, lot: u64) -> Option<LotEdits> {
        self.lots.get(&lot).cloned()
    }

    /// Forgets the edits of a lot since it had these. The rows that were added
    /// stay, since handles are indices.
    #[cfg(native_stubs)]
    pub(crate) fn take_back(&mut self, lot: u64, edits: Option<LotEdits>) {
        match edits {
            Some(mut edits) => {
                // The rows that stay may hold later costs and permissions.
                edits.touch();
                self.lots.insert(lot, edits)
            }
            None => self.lots.remove(&lot),
        };
    }

    pub(crate) fn mode(&mut self, editing: bool, active: u64) {
        if editing {
            self.editing.get_or_insert(active);
        } else {
            self.editing = None;
        }
    }

    pub(crate) fn mark_room(&mut self, lot: u64, room: i32) {
        if lot == 0 || self.editing != Some(lot) {
            return;
        }
        let room = room as i16;
        if room < 0 {
            return;
        }
        let edits = edited(&mut self.lots, lot);
        edits.rebuilt = OnceLock::new();
        if room == 0 {
            edits.dirty_areas.extend(0..16);
        } else {
            edits.dirty_areas.insert(room as u16 + 16);
        }
    }

    /// The saved tables of the whole lot, with this many areas, are of an
    /// earlier moment. Later edits must not start from them.
    #[cfg(native_stubs)]
    pub(crate) fn mark_lot(&mut self, lot: u64, areas: usize) {
        let edits = edited(&mut self.lots, lot);
        edits.rebuilt = OnceLock::new();
        edits.dirty_areas.extend((0..areas).map(|area| area as u16));
    }

    #[cfg(native_stubs)]
    pub(crate) fn lock_changed(&mut self, lot: u64, sides: &[u16]) {
        if sides.is_empty() {
            return;
        }
        let edits = edited(&mut self.lots, lot);
        edits.rebuilt = OnceLock::new();
        edits.dirty_areas.extend(sides.iter().copied());
    }

    #[cfg(native_stubs)]
    pub(crate) fn editing(&self) -> Option<u64> {
        self.editing.filter(|&lot| lot != 0)
    }

    #[cfg(native_stubs)]
    pub(crate) fn complete(
        &mut self,
        lot: u64,
        current: super::planner::connectivity::LotConnectivity,
    ) {
        self.publish(lot, current);
        self.editing = None;
    }

    #[cfg(native_stubs)]
    pub(crate) fn pending(&self) -> impl Iterator<Item = u64> + '_ {
        self.lots
            .iter()
            .filter_map(|(&id, edits)| edits.rebuilt.get().is_none().then_some(id))
    }

    /// Publishing a world rebuild does not end a Build/Buy session.
    #[cfg(native_stubs)]
    pub(crate) fn publish(
        &mut self,
        lot: u64,
        current: super::planner::connectivity::LotConnectivity,
    ) {
        edited(&mut self.lots, lot).rebuilt = Box::new(current).into();
    }

    pub(crate) fn add(
        &mut self,
        lot: u64,
        portal: PortalCost,
        tag: u32,
        flags: i32,
        permissions: u64,
    ) -> u32 {
        edited(&mut self.lots, lot).rebuilt = OnceLock::new();
        let index = self.added.len();
        let edge = portal.owner as u16 == 0x1205;
        self.added.push(AddedPortal {
            lot,
            handle_live: true,
            portal,
            tag: tag as u16,
            flags: (flags as u8 & 1) | (u8::from(edge) << 1),
            permissions,
            variants: Vec::new(),
        });
        self.lots
            .entry(lot)
            .or_default()
            .changes
            .push(Change::Add(index));
        u32::try_from(index + 1)
            .ok()
            .filter(|index| *index <= INDEX_MASK)
            .map_or(0, |index| HANDLE_TYPE | index)
    }

    pub(crate) fn remove_pair(&mut self, lot: u64, pair: PortalCost) {
        let edits = edited(&mut self.lots, lot);
        edits.rebuilt = OnceLock::new();
        edits.changes.push(Change::RemovePair(pair));
    }

    pub(crate) fn remove(&mut self, lot: u64, owner: u64) {
        let data = edited(&mut self.lots, lot);
        data.rebuilt = OnceLock::new();
        data.costs.remove(&owner);
        data.permissions.remove(&owner);
        data.changes.push(Change::Remove(owner));
    }

    /// The owner was sold or its placement undone. Its script made the portals
    /// and does not hear of an undo, so they are kept for [`Self::show`].
    #[cfg(any(native_stubs, test))]
    pub(crate) fn hide(&mut self, lot: u64, owner: u64) {
        let data = edited(&mut self.lots, lot);
        data.rebuilt = OnceLock::new();
        data.hidden.insert(owner);
    }

    #[cfg(any(native_stubs, test))]
    pub(crate) fn show(&mut self, owner: u64) {
        for data in self.lots.values_mut() {
            if data.hidden.remove(&owner) {
                data.touch();
                data.rebuilt = OnceLock::new();
            }
        }
    }

    pub(crate) fn set_permissions(&mut self, lot: u64, owner: u64, flags: u32) {
        let data = edited(&mut self.lots, lot);
        let mask = u64::from(flags);
        data.permissions.insert(owner, mask);
        if let Some(table) = data.rebuilt.get_mut() {
            let permissions = BTreeMap::from([(owner, mask)]);
            update_properties(table, &BTreeMap::new(), &permissions);
        }
        // The edit applies to the portals now on the lot. Keep previously
        // removed handles and any later additions independent of this write.
        for change in data.changes.iter().rev() {
            match *change {
                Change::Remove(id) if id == owner => break,
                Change::Add(index) if self.added[index].portal.owner == owner => {
                    self.added[index].permissions = mask;
                }
                _ => {}
            }
        }
    }

    pub(crate) fn set_cost(&mut self, lot: u64, owner: u64, cost: f32) {
        let data = edited(&mut self.lots, lot);
        data.costs.insert(owner, cost);
        if let Some(table) = data.rebuilt.get_mut() {
            let costs = BTreeMap::from([(owner, cost)]);
            update_properties(table, &costs, &BTreeMap::new());
        }
        for added in &mut self.added {
            if added.lot == lot && added.portal.owner == owner {
                added.portal.cost = cost;
            }
        }
    }

    fn handle_mut(&mut self, handle: u32) -> Option<&mut AddedPortal> {
        if handle & !INDEX_MASK != HANDLE_TYPE {
            return None;
        }
        let index = (handle & INDEX_MASK).checked_sub(1)? as usize;
        self.added.get_mut(index).filter(|added| added.handle_live)
    }

    pub(crate) fn destroy_handle(&mut self, handle: u32) {
        if let Some(added) = self.handle_mut(handle) {
            added.handle_live = false;
        }
    }

    pub(crate) fn handle_lot(&mut self, handle: u32) -> Option<u64> {
        self.handle_mut(handle).map(|added| added.lot)
    }

    pub(crate) fn add_variant(
        &mut self,
        handle: u32,
        points: [PortalEndpoint; 4],
        availability: u64,
    ) -> bool {
        let Some(added) = self.handle_mut(handle) else {
            return false;
        };
        added.variants.push((points, availability));
        let lot = added.lot;
        edited(&mut self.lots, lot).rebuilt = OnceLock::new();
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn changes_are_deferred_only_for_the_editor_lot() {
        let mut edits = PortalEdits::default();
        edits.mark_room(17, 0);
        assert!(edits.lots.is_empty());
        edits.mode(true, 17);
        edits.mark_room(9, 2);
        edits.mark_room(17, -1);
        assert!(edits.lots.is_empty());
        edits.mark_room(17, 0);
        edits.mark_room(17, 0x1_0005);
        edits.mark_room(17, 5);
        assert_eq!(
            edits.lots[&17]
                .dirty_areas
                .iter()
                .copied()
                .collect::<Vec<_>>(),
            (0u16..16).chain([21]).collect::<Vec<_>>()
        );
        edits.mode(false, 17);
        edits.mark_room(17, 6);
        assert_eq!(edits.lots[&17].dirty_areas.len(), 17);
    }

    #[test]
    fn destroying_a_handle_keeps_its_live_portal_and_variants() {
        let mut edits = PortalEdits::default();
        let portal = PortalCost {
            owner: 0x1234_1205,
            cost: 3.5,
            ..PortalCost::default()
        };
        let handle = edits.add(7, portal, 0x1_B828, -1, 0x1000_0001);
        assert_eq!(handle, HANDLE_TYPE | 1);
        assert_eq!(edits.handle_lot(1), None);
        assert_eq!(edits.handle_lot(HANDLE_TYPE), None);
        assert_eq!(edits.handle_lot(handle), Some(7));
        let points = std::array::from_fn(|n| PortalEndpoint {
            x: n as f32,
            z: 1.0,
            level: n as i32 - 2,
        });
        assert!(edits.add_variant(handle, points, 7));
        edits.destroy_handle(handle);
        assert_eq!(edits.handle_lot(handle), None);
        assert!(!edits.add_variant(handle, points, 8));
        assert_eq!(edits.lots[&7].changes, [Change::Add(0)]);
        let item = &edits.added[0];
        assert_eq!(item.tag, 0xB828);
        assert_eq!(item.flags, 3);
        assert_eq!(item.permissions, 0x1000_0001);
        assert_eq!(item.variants, [(points, 7)]);
        assert_eq!(item.portal, portal);
    }

    #[test]
    fn a_hidden_portal_keeps_its_handle_and_its_edits() {
        let mut edits = PortalEdits::default();
        let portal = PortalCost {
            owner: 87,
            ..Default::default()
        };
        let handle = edits.add(4, portal, 0, 0, 1);
        edits.hide(4, 87);
        assert_eq!(edits.handle_lot(handle), Some(4));
        let points = [PortalEndpoint::default(); 4];
        assert!(edits.add_variant(handle, points, 7));
        edits.set_permissions(4, 87, 5);
        edits.show(87);
        assert_eq!(edits.handle_lot(handle), Some(4));
        assert!(edits.lots[&4].hidden.is_empty());
        assert_eq!(edits.lots[&4].changes, [Change::Add(0)]);
        assert_eq!(edits.added[0].permissions, 5);
        assert_eq!(edits.added[0].variants, [(points, 7)]);
    }

    #[test]
    fn permission_edits_clear_high_bits_and_do_not_follow_reused_owners() {
        let mut edits = PortalEdits::default();
        let portal = PortalCost {
            owner: 87,
            ..Default::default()
        };
        let old = edits.add(4, portal, 0, 0, u64::MAX);
        edits.destroy_handle(old);
        edits.add(5, portal, 0, 0, 55);
        edits.set_permissions(4, 87, 0x8000_0001);
        edits.add(4, portal, 0, 0, 2);
        assert_eq!(edits.added[0].permissions, 0x8000_0001);
        assert_eq!(edits.added[1].permissions, 55);
        assert_eq!(edits.added[2].permissions, 2);
        edits.remove(4, 87);
        assert!(edits.lots[&4].permissions.is_empty());
        edits.add(4, portal, 0, 0, 33);
        edits.set_permissions(4, 87, 0);
        assert_eq!(edits.added[2].permissions, 2);
        assert_eq!(edits.added[3].permissions, 0);
    }

    #[test]
    fn cost_changes_apply_to_existing_portals_only() {
        let mut edits = PortalEdits::default();
        let portal = PortalCost {
            owner: 15,
            cost: 1.0,
            ..PortalCost::default()
        };
        edits.add(7, portal, 9, 4, 0);
        edits.add(8, portal, 9, 0, 0);
        edits.set_cost(7, 15, 2.0);
        edits.set_cost(7, 15, 3.0);
        assert_eq!(edits.lots[&7].costs.len(), 1);
        assert_eq!(edits.added[0].flags, 0);
        assert_eq!(edits.added[0].portal.cost, 3.0);
        assert_eq!(edits.added[1].portal.cost, 1.0);
        edits.remove(7, 15);
        edits.add(7, portal, 9, 0, 0);
        assert_eq!(
            edits.lots[&7].changes,
            [Change::Add(0), Change::Remove(15), Change::Add(2)]
        );
        assert!(edits.lots[&7].costs.is_empty());
        assert_eq!(edits.added[2].portal.cost, 1.0);
    }
}
