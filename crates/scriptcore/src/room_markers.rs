//! Type 2 room-marker seeds, keyed by lot and source object.

use std::collections::{BTreeSet, HashMap, HashSet};

#[derive(Default)]
pub(crate) struct RoomMarkers {
    lots: HashMap<u64, LotMarkers>,
    unresolved: HashSet<u64>,
}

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
    /// Adds or moves a seed. The result is the changed, sorted list of marked rooms.
    pub(crate) fn set(&mut self, lot: u64, object: u64, room: i16) -> Option<&BTreeSet<i16>> {
        let markers = self.lots.entry(lot).or_default();
        if markers.seeds.insert(object, room) == Some(room) {
            return None;
        }
        markers.refresh()
    }

    /// Removes a seed. The result is the changed, sorted list of marked rooms.
    pub(crate) fn clear(&mut self, lot: u64, object: u64) -> Option<&BTreeSet<i16>> {
        let markers = self.lots.get_mut(&lot)?;
        markers.seeds.remove(&object)?;
        markers.refresh()
    }

    /// Records a seed whose lot or room could not be reconstructed.
    pub(crate) fn record_unresolved(&mut self, object: u64) {
        self.unresolved.insert(object);
    }

    /// Reports whether a clear could succeed on the original seed map without a resolved lot.
    pub(crate) fn clear_needs_location(&self, object: u64, lot_known: bool) -> bool {
        self.unresolved.contains(&object)
            || !lot_known
                && self
                    .lots
                    .values()
                    .any(|lot| lot.seeds.contains_key(&object))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn changes_only_when_the_set_of_marked_rooms_changes() {
        let mut markers = RoomMarkers::default();
        assert_eq!(markers.clear(7, 1), None);
        assert_eq!(markers.set(7, 1, 3), Some(&BTreeSet::from([3])));
        assert_eq!(markers.set(7, 1, 3), None);
        assert_eq!(markers.set(7, 2, 3), None);
        assert_eq!(markers.set(7, 3, 0), None);
        assert_eq!(markers.set(7, 4, 2), Some(&BTreeSet::from([2, 3])));
        assert_eq!(markers.clear(8, 1), None);
        assert_eq!(markers.clear(7, 1), None);
        assert_eq!(markers.set(7, 2, 4), Some(&BTreeSet::from([2, 4])));
        assert_eq!(markers.clear(7, 2), Some(&BTreeSet::from([2])));
        assert_eq!(markers.clear(7, 4), Some(&BTreeSet::new()));
        assert_eq!(markers.clear(7, 4), None);
    }

    #[test]
    fn requires_evidence_for_objects_with_a_previous_seed() {
        let mut markers = RoomMarkers::default();
        assert!(!markers.clear_needs_location(1, false));
        markers.set(7, 1, 3);
        assert!(markers.clear_needs_location(1, false));
        assert!(!markers.clear_needs_location(1, true));
        markers.record_unresolved(2);
        assert!(markers.clear_needs_location(2, false));
        assert!(markers.clear_needs_location(2, true));
    }
}
