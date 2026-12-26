//! The cut in a wall stays with the door that the hand tool places.
use super::*;
use crate::saved_native_reader::{
    add_object_to_managers, lot_state::hand, publish_object, rooms::changes, stage_object,
    tool_edit, writer::placements::written_location,
};
use oh_world::{lot_build::Opening, native_objects::appearance::Appearance};

pub(super) const DOOR: Tgi = Tgi {
    instance: 120,
    ..DEFINITION
};
const MASK: Tgi = Tgi {
    type_id: 0x00B2_D882,
    group: 0,
    instance: 121,
};

/// A door one tile wide on the back edge of its tile, cut from both sides.
pub(super) fn door_definition() -> Vec<u8> {
    door_of(1, 0)
}

/// A door with these object flags over its own tile and the next ones along X.
pub(super) fn door_of(tiles: u8, flags: u32) -> Vec<u8> {
    let plain = catalog_definition(0x15, &[flags, 2, 0, 1, 1]);
    // The cutout count, the script flag and nine words end the record.
    let count = plain.len() - 38;
    let mut body = plain[12..count].to_vec();
    body.push(2 * tiles);
    for tile in 0..tiles {
        for [from, to] in [[-0.5_f32, 0.5], [0.5, -0.5]] {
            let [from, to] = [from, to].map(|x| x + f32::from(tile));
            body.extend(words(&[from, -0.5, to, -0.5].map(f32::to_bits)));
            body.extend(words(&[0, 1]));
        }
    }
    body.extend(&plain[count + 1..]);
    let mut definition = words(&[0x15, 4 + body.len() as u32, 36]);
    definition.extend(body);
    definition.extend(words(&[2, 0, 0, 0, 0]));
    definition.extend(words(&[MASK.type_id, MASK.group, MASK.instance as u32, 0]));
    definition
}

/// The cuts that the viewer draws for `owner`.
fn cuts(owner: u64) -> Vec<[[f32; 2]; 2]> {
    changes::frame(LOT, 0)
        .map(|frame| frame.openings)
        .unwrap_or_default()
        .iter()
        .filter(|row| row.owner == owner && row.kind == Opening::WALL)
        .map(|row| [row.a, row.b])
        .collect()
}

fn pose([x, z]: [f32; 2]) -> NativeTransform {
    NativeTransform {
        position: [x, 5., z],
        rotation: [0., 0., 0., 1.],
        parent: None,
    }
}

/// Runs with a door that the hand has just placed on tile (2, 1).
fn with_door(run: impl FnOnce(u64)) {
    // An object that joins the lot takes its place from this room map too.
    let mut rooms = words(&[1, 6, 4, 1]);
    rooms.extend([0; 6 * 4 * 4 * 2]);
    let scene = Scene {
        replaced: vec![
            (DOOR, door_definition()),
            (lot::rooms::definition_key(LOT, 1), rooms),
        ],
        ..Scene::default()
    };
    with_lot_scene([0., 5., 0., 0.], false, &scene, |_| {
        READERS
            .lock()
            .unwrap()
            .active
            .as_mut()
            .unwrap()
            .lot_ids
            .insert(LOT);
        run(put([2.5, 1.5]));
    });
}

/// Places a new door as the hand does.
pub(super) fn put(at: [f32; 2]) -> u64 {
    // The lot has to be its first manager, so `model_request` will not do.
    let look = Appearance::from_catalog(true, true);
    let staged = stage_object(DOOR, None, None, None, true, look).unwrap();
    assert!(publish_object(staged));
    let door = staged.guid;
    let place = pose(at);
    assert_eq!(
        add_object_to_managers(door, LOT, place.position, [0., 0., 1.]),
        1
    );
    tool_edit::record_placed(LOT, door, place, place, true, None, 0.);
    door
}

pub(super) fn carry(door: u64, from: [f32; 2], to: [f32; 2]) {
    crate::saved_native_reader::set_object_position(door, pose(to).position);
    tool_edit::record_placed(LOT, door, pose(from), pose(to), false, None, 0.);
}

/// Whether a save of this moment says that the cut is open, read back as
/// the loader reads it.
fn saved_open(door: u64) -> bool {
    const LOCATION: u32 = 0x4619_22c8;
    let location = {
        let readers = READERS.lock().unwrap();
        written_location(readers.active.as_ref().unwrap(), door).unwrap()
    };
    let mut record = door.to_le_bytes().to_vec();
    record.extend(words(&[10, 1, LOCATION]));
    record.extend([0; 6]); // Three empty keys.
    record.extend(location);
    record.extend([0; 4]);
    let mut bytes = words(&[20, 1, types::OBJK, 0, 1, types::VPXY, 0]);
    bytes.extend(words(&[0; 4])); // The frame of the lot.
    bytes.extend(words(&[0, 0, 0, record.len() as u32, 1]));
    bytes.extend(record);
    bytes.extend(words(&[LOCATION, 4, 3 << 16]));
    let keys = lot::KeyTable {
        keys: Default::default(),
        tail: &[],
    };
    let mut flags = None;
    lot::parse_placements(&bytes)
        .unwrap()
        .read_records(&keys, |row| flags = row.location.map(|at| at.flags))
        .unwrap();
    flags.unwrap() & 2 != 0
}

const FIRST: [[f32; 2]; 2] = [[2., 1.], [3., 1.]];
const SECOND: [[f32; 2]; 2] = [[4., 2.], [5., 2.]];

#[test]
fn a_placed_door_cuts_its_wall_until_an_undo() {
    with_door(|door| {
        assert_eq!(cuts(door), [FIRST]);
        tool_edit::change_history(false);
        assert!(cuts(door).is_empty());
        tool_edit::change_history(true);
        assert_eq!(cuts(door), [FIRST]);
    });
}

/// The game asks for the rooms of a new door when it goes back to live mode.
#[test]
fn a_door_placed_by_hand_answers_its_rooms() {
    with_door(|door| {
        let rooms = |door| crate::saved_native_reader::door_sides(door, 1).unwrap();
        assert_eq!(rooms(door), Some(vec![0, 0]));
        carry(door, [2.5, 1.5], [4.5, 2.5]);
        assert_eq!(rooms(door), Some(vec![0, 0]));
    });
}

#[test]
fn a_moved_door_takes_its_cut_along() {
    with_door(|door| {
        carry(door, [2.5, 1.5], [4.5, 2.5]);
        assert_eq!(cuts(door), [SECOND]);
        tool_edit::change_history(false);
        assert_eq!(cuts(door), [FIRST]);
        tool_edit::change_history(true);
        assert_eq!(cuts(door), [SECOND]);
    });
}

#[test]
fn a_sold_door_closes_its_wall_until_an_undo() {
    with_door(|door| {
        assert!(tool_edit::record_delete(
            LOT,
            vec![door],
            false,
            true,
            || 0.,
            false
        ));
        assert!(cuts(door).is_empty());
        tool_edit::change_history(false);
        assert_eq!(cuts(door), [FIRST]);
    });
}

#[test]
fn a_door_in_the_hand_leaves_no_cut_behind() {
    with_door(|door| {
        let hold = |guid| {
            let mut readers = READERS.lock().unwrap();
            hand::hold(readers.active.as_mut().unwrap(), guid);
        };
        hold(door);
        assert!(cuts(door).is_empty());
        assert!(!saved_open(door));
        // Tool shutdown puts an object back where it was.
        assert_eq!(hand::release(), door);
        assert_eq!(cuts(door), [FIRST]);
        assert!(saved_open(door));
    });
}

#[test]
fn a_save_says_that_a_moved_door_is_open() {
    with_door(|door| {
        assert!(saved_open(door));
        // The move itself forgets it, and the hand opens the cut again.
        carry(door, [2.5, 1.5], [4.5, 2.5]);
        assert!(saved_open(door));
        tool_edit::change_history(false);
        assert!(saved_open(door));
        assert!(tool_edit::record_delete(
            LOT,
            vec![door],
            false,
            true,
            || 0.,
            false
        ));
        tool_edit::change_history(false);
        assert!(saved_open(door));
        // A script closes the cut and leaves the flag alone.
        changes::wall(door, false);
        assert!(cuts(door).is_empty());
        assert!(saved_open(door));
        // The next move opens the cut all the same.
        carry(door, [2.5, 1.5], [4.5, 2.5]);
        assert_eq!(cuts(door), [SECOND]);
    });
}

#[test]
fn undo_goes_back_through_moves_and_a_sale() {
    with_door(|door| {
        let third = [[1., 3.], [2., 3.]];
        carry(door, [2.5, 1.5], [4.5, 2.5]);
        carry(door, [4.5, 2.5], [1.5, 3.5]);
        assert_eq!(cuts(door), [third]);
        assert!(tool_edit::record_delete(
            LOT,
            vec![door],
            false,
            true,
            || 0.,
            false
        ));
        assert!(cuts(door).is_empty());
        for row in [third, SECOND, FIRST] {
            tool_edit::change_history(false);
            assert_eq!(cuts(door), [row]);
        }
        for row in [SECOND, third] {
            tool_edit::change_history(true);
            assert_eq!(cuts(door), [row]);
        }
        tool_edit::change_history(true);
        assert!(cuts(door).is_empty());
    });
}

#[test]
fn two_doors_in_one_wall_keep_their_own_cuts() {
    with_door(|first| {
        let second = put([3.5, 1.5]);
        let beside = [[3., 1.], [4., 1.]];
        assert_eq!((cuts(first), cuts(second)), (vec![FIRST], vec![beside]));
        assert!(tool_edit::record_delete(
            LOT,
            vec![first],
            false,
            true,
            || 0.,
            false
        ));
        assert!(cuts(first).is_empty());
        assert_eq!(cuts(second), [beside]);
        tool_edit::change_history(false);
        assert_eq!((cuts(first), cuts(second)), (vec![FIRST], vec![beside]));
    });
}
