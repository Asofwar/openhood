//! Which doors stay in sight in live mode when their wall goes down.

use std::{
    collections::{hash_map::DefaultHasher, BTreeSet},
    hash::{Hash, Hasher},
    sync::{Mutex, PoisonError},
};

use super::READERS;
use crate::room_markers::{FOG_OF_EXPLORATION, TOMB_ROOM};

/// What the rooms on both sides of a door decide about it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Sight {
    Stays,
    AskScript,
    Hides,
}

/// `force` comes from the lot's `World_LotSetForceDoorVisibilityCheckImpl`. The fog
/// of exploration counts only on a lot with a tomb.
fn sight(force: bool, tombs: &BTreeSet<i16>, fogged: &BTreeSet<i16>, sides: &[i16]) -> Sight {
    let on_side = |rooms: &BTreeSet<i16>| sides.iter().any(|room| rooms.contains(room));
    if !tombs.is_empty() && on_side(fogged) {
        Sight::Stays
    } else if force || on_side(tombs) {
        Sight::AskScript
    } else {
        Sight::Hides
    }
}

/// Identifies the current answers for the doors of a lot. Zero when every door hides
/// with its wall: in an editing mode, and on a lot without velvet ropes or a tomb.
pub(crate) fn rule(lot: u64) -> u64 {
    let Ok(readers) = READERS.lock() else {
        return 0;
    };
    let Some(reader) = readers.active.as_ref().filter(|r| !r.play_mode.editor()) else {
        return 0;
    };
    let forced = reader.build_changes.doors_forced(lot);
    let tombs = reader.room_markers.rooms(TOMB_ROOM, lot);
    if !forced && tombs.map_or(true, BTreeSet::is_empty) {
        return 0;
    }
    let fogged = reader.room_markers.rooms(FOG_OF_EXPLORATION, lot);
    let mut hasher = DefaultHasher::new();
    (forced, tombs, fogged).hash(&mut hasher);
    hasher.finish().max(1)
}

/// `sides` reads the rooms on both sides of the door, which only a tomb needs. A door
/// whose rooms cannot be read stays in sight.
fn decide(
    force: bool,
    tombs: &BTreeSet<i16>,
    fogged: &BTreeSet<i16>,
    sides: impl FnOnce() -> Option<Vec<i16>>,
) -> Sight {
    let sides = match tombs.is_empty() {
        true => Some(Vec::new()),
        false => sides(),
    };
    sides.map_or(Sight::Stays, |sides| sight(force, tombs, fogged, &sides))
}

/// The rooms on both sides of a door. A door without readable rooms is noted once.
fn sides_of(guid: u64) -> Option<Vec<i16>> {
    static NOTED: Mutex<BTreeSet<u64>> = Mutex::new(BTreeSet::new());
    let error = match super::super::door_sides(guid, 0) {
        Ok(Some(rooms)) => return Some(rooms.into_iter().map(|room| room as i16).collect()),
        Ok(None) => anyhow::anyhow!("the door is unknown"),
        Err(error) => error,
    };
    let mut noted = NOTED.lock().unwrap_or_else(PoisonError::into_inner);
    if noted.insert(guid) {
        eprintln!("DOOR_SIGHT_ROOMS_UNREAD door={guid:016X} error=\"{error:#}\"");
        super::super::record_unimplemented("ShouldDoorBeVisibleInLiveMode rooms");
    }
    None
}

/// `None` while no world is open or the lot of the door is unknown.
fn stays_by(guid: u64, ask: impl FnOnce(u64) -> bool) -> Option<bool> {
    let (force, tombs, fogged) = {
        let readers = READERS.lock().ok()?;
        let reader = readers.active.as_ref()?;
        let lot = super::super::manager_of_object(reader, guid)?;
        let marked = |kind| reader.room_markers.rooms(kind, lot).cloned();
        (
            reader.build_changes.doors_forced(lot),
            marked(TOMB_ROOM).unwrap_or_default(),
            marked(FOG_OF_EXPLORATION).unwrap_or_default(),
        )
    };
    // The room grids and the scripts are reached without the reader lock.
    Some(match decide(force, &tombs, &fogged, || sides_of(guid)) {
        Sight::Stays => true,
        Sight::AskScript => ask(guid),
        Sight::Hides => false,
    })
}

/// See [`crate::lot_focus::DoorRuleV1`].
#[allow(unsafe_code)]
#[no_mangle]
pub extern "system" fn openhood_door_rule_v1(lot: u64) -> u64 {
    rule(lot)
}

/// See [`crate::lot_focus::DoorStaysV1`].
#[allow(unsafe_code)]
#[no_mangle]
pub extern "system" fn openhood_door_stays_v1(guid: u64) -> i32 {
    stays_by(guid, crate::script_events::door_stays_in_sight).map_or(-1, i32::from)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rooms_and_the_lot_flag_decide_whether_the_script_is_asked() {
        let none = BTreeSet::new();
        let [tomb, fog] = [5, 7].map(|room| BTreeSet::from([room]));
        // An ordinary house: no question at all.
        assert_eq!(sight(false, &none, &none, &[0, 3]), Sight::Hides);
        // Velvet ropes on the lot: every door is asked about.
        assert_eq!(sight(true, &none, &none, &[0, 3]), Sight::AskScript);
        // A tomb: its own doors are asked about, the others hide.
        assert_eq!(sight(false, &tomb, &none, &[5, 3]), Sight::AskScript);
        assert_eq!(sight(false, &tomb, &none, &[3, 5]), Sight::AskScript);
        assert_eq!(sight(false, &tomb, &none, &[0, 3]), Sight::Hides);
        // A door to an unexplored room stays without a question, also with ropes.
        assert_eq!(sight(false, &tomb, &fog, &[7, 3]), Sight::Stays);
        assert_eq!(sight(true, &tomb, &fog, &[5, 7]), Sight::Stays);
        // Without a tomb the fog does not count.
        assert_eq!(sight(false, &none, &fog, &[7, 3]), Sight::Hides);
        assert_eq!(sight(true, &none, &fog, &[7, 3]), Sight::AskScript);
    }

    #[test]
    fn only_a_tomb_needs_the_rooms_and_a_door_without_them_stays() {
        let none = BTreeSet::new();
        let tomb = BTreeSet::from([5]);
        let unasked = || panic!("read the rooms of an ordinary door");
        assert_eq!(decide(false, &none, &none, unasked), Sight::Hides);
        assert_eq!(decide(true, &none, &tomb, unasked), Sight::AskScript);
        assert_eq!(decide(false, &tomb, &none, || None), Sight::Stays);
        assert_eq!(decide(true, &tomb, &none, || None), Sight::Stays);
        assert_eq!(
            decide(false, &tomb, &none, || Some(vec![0, 3])),
            Sight::Hides
        );
        assert_eq!(
            decide(false, &tomb, &none, || Some(vec![5, 3])),
            Sight::AskScript
        );
    }

    #[test]
    fn the_rule_changes_with_the_flag_and_the_markers_in_live_mode_only() -> anyhow::Result<()> {
        use super::super::super::{SavedLotBinding, SavedNativeReader, TEST_WORLD};
        use crate::user_tools::PlayMode;
        let _serial = TEST_WORLD.lock().unwrap_or_else(|e| e.into_inner());
        let lot = 7;
        let _mount = SavedNativeReader::mount(
            oh_world::native_objects::NativeObjects::from_saved([])?,
            [],
            vec![],
            42,
            vec![SavedLotBinding {
                id: lot,
                editable: 1,
                reserved: 0,
            }],
            Default::default(),
            None,
        )?;
        let update = |change: &dyn Fn(&mut super::super::Reader)| {
            change(READERS.lock().unwrap().active.as_mut().unwrap());
        };
        assert_eq!(rule(lot), 0);
        assert_eq!(stays_by(1, |_| true), None, "an unknown door");
        update(&|reader| reader.build_changes.force_doors(lot, true));
        // The flag is no change of the building.
        let first = super::super::changes::frame(lot, 0).map(|frame| frame.revision);
        assert_eq!(first.unwrap_or_default(), 0);
        let forced = rule(lot);
        assert_ne!(forced, 0);
        assert_eq!(rule(lot), forced);
        update(&|reader| {
            reader.room_markers.set(FOG_OF_EXPLORATION, lot, 1, 3);
        });
        let fogged = rule(lot);
        assert_ne!(fogged, forced);
        for mode in [PlayMode::Build, PlayMode::Buy, PlayMode::Blueprint] {
            update(&|reader| reader.play_mode = mode);
            assert_eq!(rule(lot), 0);
        }
        update(&|reader| reader.play_mode = PlayMode::Live);
        assert_eq!(rule(lot), fogged);
        update(&|reader| reader.build_changes.force_doors(lot, false));
        assert_eq!(rule(lot), 0);
        update(&|reader| {
            reader.room_markers.set(TOMB_ROOM, lot, 2, 4);
        });
        assert_ne!(rule(lot), 0);
        Ok(())
    }
}
