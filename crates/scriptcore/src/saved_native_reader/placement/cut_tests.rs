//! The cut in a wall stays with the door that the hand tool places.
use super::*;
use crate::saved_native_reader::{
    add_object_to_managers, lot_state::hand, rooms::changes, tool_edit,
};
use oh_world::lot_build::Opening;

const DOOR: Tgi = Tgi {
    instance: 120,
    ..DEFINITION
};
const MASK: Tgi = Tgi {
    type_id: 0x00B2_D882,
    group: 0,
    instance: 121,
};

/// A door one tile wide on the back edge of its tile, cut from both sides.
fn door_definition() -> Vec<u8> {
    let plain = catalog_definition(0x15, &[0, 2, 0, 1, 1]);
    // The cutout count, the script flag and nine words end the record.
    let count = plain.len() - 38;
    let mut body = plain[12..count].to_vec();
    body.push(2);
    for [from, to] in [[-0.5_f32, 0.5], [0.5, -0.5]] {
        body.extend(words(&[from, -0.5, to, -0.5].map(f32::to_bits)));
        body.extend(words(&[0, 1]));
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
    let scene = Scene {
        replaced: vec![(DOOR, door_definition())],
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
        let door = model_request(DOOR).object;
        let place = pose([2.5, 1.5]);
        assert_eq!(
            add_object_to_managers(door, LOT, place.position, [0., 0., 1.]),
            1
        );
        tool_edit::record_placed(LOT, door, place, place, true);
        run(door);
    });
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

#[test]
fn a_moved_door_takes_its_cut_along() {
    with_door(|door| {
        let to = [4.5, 2.5];
        crate::saved_native_reader::set_object_position(door, pose(to).position);
        tool_edit::record_placed(LOT, door, pose([2.5, 1.5]), pose(to), false);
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
        assert!(tool_edit::record_delete(LOT, vec![door], false, true));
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
        // Tool shutdown puts an object back where it was.
        assert_eq!(hand::release(), door);
        assert_eq!(cuts(door), [FIRST]);
    });
}
