//! Room-marker seeds of the kinds OpenHood models, keyed by kind, lot and source object.
//!
//! Fog, tomb, black-light, public and strobe markers each keep their own
//! sorted list of distinct non-zero rooms that the seeds lie in.

use std::collections::{BTreeSet, HashMap};

#[derive(Default)]
pub(crate) struct RoomMarkers {
    lots: HashMap<(u32, u64), LotMarkers>,
}

#[cfg(native_stubs)]
pub(crate) const FOG_OF_EXPLORATION: u32 = 0;
#[cfg(native_stubs)]
pub(crate) const TOMB_ROOM: u32 = 1;

/// Seed kinds with a modelled room list.
#[cfg(native_stubs)]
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
    #[cfg(test)]
    pub(crate) fn clear(&mut self, kind: u32, lot: u64, object: u64) -> Option<&BTreeSet<i16>> {
        let markers = self.lots.get_mut(&(kind, lot))?;
        markers.seeds.remove(&object)?;
        markers.refresh()
    }

    /// Sorted marked rooms of one kind on a lot.
    pub(crate) fn rooms(&self, kind: u32, lot: u64) -> Option<&BTreeSet<i16>> {
        self.lots.get(&(kind, lot)).map(|markers| &markers.rooms)
    }

    /// Strobe delays belong to the former room of a removed seed.
    pub(crate) fn remove_scene_seed(&mut self, kind: u32, object: u64) -> Option<(u64, i16)> {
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
    fn removing_an_owner_uses_the_previous_lot_and_keeps_other_kinds() {
        let mut markers = RoomMarkers::default();
        markers.set(2, 7, 1, 3);
        markers.set(3, 7, 1, 5);
        assert_eq!(markers.remove_scene_seed(2, 1), Some((7, 3)));
        assert_eq!(markers.remove_scene_seed(2, 1), None);
        assert_eq!(markers.rooms(2, 7), Some(&BTreeSet::new()));
        assert_eq!(markers.rooms(3, 7), Some(&BTreeSet::from([5])));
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
