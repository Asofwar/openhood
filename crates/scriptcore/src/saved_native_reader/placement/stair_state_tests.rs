//! Hiding a modular flight and bringing it back, with the floor over it.

use super::*;
use crate::{save_resource_scope::active_package, saved_native_reader::change_stair_state};
use oh_formats::lot::floors;

const OWNER: u64 = 8;
const FLIGHT: u32 = 40;
const CALL: &str = "World_ChangeStairStateImpl";
/// One finish of the palette, whose product the lot's key table names.
const FINISH: u16 = 6;

fn table(version: u32, hidden: bool, run: f32) -> Vec<u8> {
    let mut bytes = words(&[version, 1, FLIGHT]);
    bytes.extend([0; 8]);
    bytes.extend(OWNER.to_le_bytes());
    let [zero, one] = [0_f32, 1.].map(f32::to_bits);
    // Down along X from the ground to the basement on the row z 3.
    let low = [(1. + run).to_bits(), 3_f32.to_bits(), u32::MAX];
    bytes.extend(words(&[zero, one, 4_f32.to_bits(), 0]));
    bytes.extend(words(&low));
    bytes.extend(words(&[0, u32::from(hidden)]));
    if hidden {
        bytes.extend(FLIGHT.to_le_bytes());
        bytes.push(1);
    }
    bytes
}

fn key(type_id: u32, group: u32) -> Tgi {
    Tgi {
        type_id,
        group,
        instance: LOT,
    }
}

const STAIRS: Tgi = Tgi {
    type_id: lot::MODULAR_STAIRS_TYPE,
    group: 0,
    instance: LOT,
};

fn finishes(finish: u16) -> Vec<(Tgi, Vec<u8>)> {
    let mut keys = vec![3, 0, 0];
    keys.extend(words(&[1, oh_formats::catalog_wall::TYPE, 0]));
    keys.extend(77_u64.to_le_bytes());
    keys.extend(2_u16.to_le_bytes());
    let mut palette = words(&[4, 0, 0, 0, 0, 1]);
    palette.extend([2_u16, 0, 0, 0].map(u16::to_le_bytes).concat());
    palette.extend(words(&[u32::from(FINISH), 1]));
    let mut patterns = words(&[1, 7, 5, 2]);
    patterns.extend([0; 35 * 8]);
    patterns.extend(finish.to_le_bytes().repeat(35 * 4));
    vec![
        (key(types::LOT_KEYS, 0), keys),
        (key(0x0553_ead4, 0x0093_d9d1), palette),
        (floors::floor_pattern_key(LOT), patterns),
    ]
}

fn on_lot(stairs: Vec<u8>, finish: u16, run: impl FnOnce()) {
    let mut replaced = finishes(finish);
    replaced.push((STAIRS, stairs));
    let scene = Scene {
        basement: true,
        replaced,
        ..Scene::default()
    };
    with_lot_scene([0., 5., 0., 0.], false, &scene, |_| {
        let mut readers = READERS.lock().unwrap();
        readers.active.as_mut().unwrap().lot_ids.insert(LOT);
        drop(readers);
        run();
    });
}

fn stream(key: Tgi) -> Vec<u8> {
    let package = active_package().unwrap().unwrap();
    let entry = package.entries().iter().find(|e| e.tgi == key).unwrap();
    package.read(entry).unwrap().into_owned()
}

/// Tiles of the ground without a floor.
fn open_tiles() -> Vec<[u32; 2]> {
    let mask = stream(floors::floor_mask_key(LOT));
    let mask = lot::parse_floor_flags(&mask).unwrap();
    let tiles = (0..6).flat_map(|x| (0..4).map(move |z| [x, z]));
    tiles
        .filter(|&[x, z]| mask.sample(1, x, z) == Some(0))
        .collect()
}

fn refused() -> u64 {
    let readers = READERS.lock().unwrap();
    let calls = &readers.active.as_ref().unwrap().unimplemented;
    calls.get(CALL).map_or(0, |&count| count as u64)
}

/// The tiles of the fixture's pool, which has no floor above it.
const POOL: [[u32; 2]; 2] = [[4, 1], [4, 2]];

/// The scripts of a tomb show each flight when it starts and hide it again
/// from the data of the world. Without the edit both calls are refused.
#[test]
fn a_hidden_flight_opens_the_floor_and_closes_it_again() {
    let hidden = table(6, true, 4.);
    on_lot(hidden.clone(), FINISH, || {
        let mask = stream(floors::floor_mask_key(LOT));
        assert_eq!(open_tiles(), POOL);
        change_stair_state(LOT, OWNER, 0);
        assert_eq!(refused(), 0);
        assert_eq!(stream(STAIRS), table(6, false, 4.));
        let row = (1..5).map(|x| [x, 3]);
        let mut open: Vec<_> = row.chain(POOL).collect();
        open.sort_unstable();
        assert_eq!(open_tiles(), open);

        change_stair_state(LOT, OWNER, 1);
        assert_eq!(refused(), 0);
        assert_eq!(stream(STAIRS), hidden);
        assert_eq!(stream(floors::floor_mask_key(LOT)), mask);
    });
}

/// The opening in the ground is four tiles long at the foot of any flight.
/// A rule by the run alone would leave this floor closed.
#[test]
fn a_shorter_basement_flight_opens_four_tiles_before_its_foot() {
    on_lot(table(6, true, 2.75), FINISH, || {
        change_stair_state(LOT, OWNER, 0);
        assert_eq!(refused(), 0);
        let mut open: Vec<_> = (0..4).map(|x| [x, 3]).chain(POOL).collect();
        open.sort_unstable();
        assert_eq!(open_tiles(), open);
    });
}

/// The original picks a finish for a bare opening from its neighbours, which
/// is not modelled. The refusal must not leave half of the edit behind.
#[test]
fn a_bare_floor_is_not_closed_with_a_guessed_finish() {
    let shown = table(6, false, 4.);
    on_lot(shown.clone(), 0, || {
        let mask = stream(floors::floor_mask_key(LOT));
        change_stair_state(LOT, OWNER, 1);
        assert_eq!(refused(), 1);
        assert_eq!(stream(STAIRS), shown);
        assert_eq!(stream(floors::floor_mask_key(LOT)), mask);
    });
}

/// Hidden Springs has stair objects without a flight. The original finds no
/// record and returns, while a table nobody can read answers nothing.
#[test]
fn an_object_without_a_flight_has_no_state_to_change() {
    on_lot(table(6, false, 4.), FINISH, || {
        for hide in [0, 1] {
            change_stair_state(LOT, OWNER + 1, hide);
        }
        assert_eq!(refused(), 0);
    });
    on_lot(vec![6, 0, 0], FINISH, || {
        change_stair_state(LOT, OWNER + 1, 1);
        assert_eq!(refused(), 1);
    });
}
