//! Room-marker seeds of the kinds OpenHood models, keyed by kind, lot and source object.
//!
//! Fog, tomb, black-light, public and strobe markers each keep their own
//! sorted list of distinct non-zero rooms that the seeds lie in.

use std::collections::{BTreeSet, HashMap, HashSet};

#[derive(Default)]
pub(crate) struct RoomMarkers {
    lots: HashMap<(u32, u64), LotMarkers>,
    unresolved: HashSet<(u32, u64)>,
}

/// Seed kinds with a modelled room list.
pub(crate) const MODELLED_KINDS: [u32; 5] = [0, 1, 2, 3, 4];

#[derive(Default)]
struct LotMarkers {
    seeds: HashMap<u64, i16>,
    rooms: BTreeSet<i16>,
}

impl LotMarkers {
    fn refresh(&mut self) -> Option<&BTreeSet<i16>> {
        let rooms = self
            .seeds
            .values()
            .copied()
            .filter(|&room| room != 0)
            .collect();
        if self.rooms == rooms {
            return None;
        }
        self.rooms = rooms;
        Some(&self.rooms)
    }
}

impl RoomMarkers {
    #[cfg(native_stubs)]
    pub(crate) fn clear_building(&mut self, id: u64, owners: &BTreeSet<u64>) {
        self.unresolved
            .retain(|&(_, owner)| !owners.contains(&owner));
        self.lots.retain(|&(_, lot), markers| {
            if lot == id {
                return false;
            }
            markers.seeds.retain(|owner, _| !owners.contains(owner));
            markers.refresh();
            !markers.seeds.is_empty()
        });
    }

    /// Adds or moves a seed. The result is the changed, sorted list of marked rooms.
    pub(crate) fn set(
        &mut self,
        kind: u32,
        lot: u64,
        object: u64,
        room: i16,
    ) -> Option<&BTreeSet<i16>> {
        let markers = self.lots.entry((kind, lot)).or_default();
        if markers.seeds.insert(object, room) == Some(room) {
            return None;
        }
        markers.refresh()
    }

    /// Removes a seed. The result is the changed, sorted list of marked rooms.
    pub(crate) fn clear(&mut self, kind: u32, lot: u64, object: u64) -> Option<&BTreeSet<i16>> {
        let markers = self.lots.get_mut(&(kind, lot))?;
        markers.seeds.remove(&object)?;
        markers.refresh()
    }

    /// Records a seed whose lot or room could not be reconstructed.
    pub(crate) fn record_unresolved(&mut self, kind: u32, object: u64) {
        self.unresolved.insert((kind, object));
    }

    /// Sorted marked rooms of one kind on a lot.
    pub(crate) fn rooms(&self, kind: u32, lot: u64) -> Option<&BTreeSet<i16>> {
        self.lots.get(&(kind, lot)).map(|markers| &markers.rooms)
    }

    /// Strobe delays belong to the former room of a removed seed.
    #[cfg(native_stubs)]
    pub(crate) fn remove_scene_seed(&mut self, kind: u32, object: u64) -> Option<(u64, i16)> {
        self.unresolved.remove(&(kind, object));
        for (&(k, lot), markers) in &mut self.lots {
            if k == kind {
                if let Some(room) = markers.seeds.remove(&object) {
                    markers.refresh();
                    return Some((lot, room));
                }
            }
        }
        None
    }

    #[cfg(native_stubs)]
    pub(crate) fn remove_lot(&mut self, lot: u64) {
        self.lots.retain(|(_, owner), _| *owner != lot);
    }

    /// Reports whether a clear could succeed on the original seed map without a resolved lot.
    pub(crate) fn clear_needs_location(&self, kind: u32, object: u64, lot_known: bool) -> bool {
        self.unresolved.contains(&(kind, object))
            || !lot_known
                && self.lots.iter().any(|(&(seeds_kind, _), lot)| {
                    seeds_kind == kind && lot.seeds.contains_key(&object)
                })
    }

    /// Fog and strobe markers have explicit destruction handlers. The older
    /// marker kinds still require teardown from their scene receivers.
    pub(crate) fn needs_teardown(&self, object: u64) -> bool {
        [2, 3]
            .iter()
            .any(|&kind| self.clear_needs_location(kind, object, false))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn changes_only_when_the_set_of_marked_rooms_changes() {
        let mut markers = RoomMarkers::default();
        assert_eq!(markers.clear(2, 7, 1), None);
        assert_eq!(markers.set(2, 7, 1, 3), Some(&BTreeSet::from([3])));
        assert_eq!(markers.set(2, 7, 1, 3), None);
        assert_eq!(markers.set(2, 7, 2, 3), None);
        assert_eq!(markers.set(2, 7, 3, 0), None);
        assert_eq!(markers.set(2, 7, 4, 2), Some(&BTreeSet::from([2, 3])));
        assert_eq!(markers.clear(2, 8, 1), None);
        assert_eq!(markers.clear(2, 7, 1), None);
        assert_eq!(markers.set(2, 7, 2, 4), Some(&BTreeSet::from([2, 4])));
        assert_eq!(markers.clear(2, 7, 2), Some(&BTreeSet::from([2])));
        assert_eq!(markers.clear(2, 7, 4), Some(&BTreeSet::new()));
        assert_eq!(markers.clear(2, 7, 4), None);
    }

    #[test]
    fn requires_evidence_for_objects_with_a_previous_seed() {
        let mut markers = RoomMarkers::default();
        assert!(!markers.clear_needs_location(2, 1, false));
        markers.set(2, 7, 1, 3);
        assert!(markers.clear_needs_location(2, 1, false));
        assert!(!markers.clear_needs_location(2, 1, true));
        markers.record_unresolved(2, 2);
        assert!(markers.clear_needs_location(2, 2, false));
        assert!(markers.clear_needs_location(2, 2, true));
        assert!(!markers.clear_needs_location(3, 1, false));
        assert!(markers.needs_teardown(1));
    }

    #[test]
    fn keeps_each_kind_separately() {
        let mut markers = RoomMarkers::default();
        assert_eq!(markers.set(2, 7, 1, 3), Some(&BTreeSet::from([3])));
        assert_eq!(markers.set(3, 7, 1, 5), Some(&BTreeSet::from([5])));
        assert_eq!(markers.rooms(2, 7), Some(&BTreeSet::from([3])));
        assert_eq!(markers.clear(3, 7, 1), Some(&BTreeSet::new()));
        assert_eq!(markers.rooms(2, 7), Some(&BTreeSet::from([3])));
        assert_eq!(markers.rooms(3, 8), None);
    }
}
