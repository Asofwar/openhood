//! Edits to the saved portal list that affect subsequent route searches.
//! Destroying an external handle releases access to the object, but does
//! not remove the portal from the lot.

use std::collections::BTreeMap;

use oh_formats::lot_routing::{PortalCost, PortalEndpoint};

const HANDLE_TYPE: u32 = 0x2800_0000;
const INDEX_MASK: u32 = 0x00ff_ffff;

#[derive(Default)]
pub(crate) struct PortalEdits {
    pub(super) added: Vec<AddedPortal>,
    pub(super) lots: BTreeMap<u64, LotEdits>,
}

#[derive(Default)]
pub(super) struct LotEdits {
    /// Kept in order because removal swaps in the last portal.
    pub(super) changes: Vec<Change>,
    /// Only the last cost assigned to each saved owner matters.
    pub(super) costs: BTreeMap<u64, f32>,
    pub(super) permissions: BTreeMap<u64, u64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Change {
    Add(usize),
    Remove(u64),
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
    pub(crate) fn add(
        &mut self,
        lot: u64,
        portal: PortalCost,
        tag: u32,
        flags: i32,
        permissions: u64,
    ) -> u32 {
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

    pub(crate) fn remove(&mut self, lot: u64, owner: u64) {
        let data = self.lots.entry(lot).or_default();
        data.costs.remove(&owner);
        data.permissions.remove(&owner);
        data.changes.push(Change::Remove(owner));
    }

    pub(crate) fn set_permissions(&mut self, lot: u64, owner: u64, flags: u32) {
        let data = self.lots.entry(lot).or_default();
        let mask = u64::from(flags);
        data.permissions.insert(owner, mask);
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
        self.lots.entry(lot).or_default().costs.insert(owner, cost);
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
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
