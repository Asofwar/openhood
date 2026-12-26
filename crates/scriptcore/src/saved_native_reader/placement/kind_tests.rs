//! Products by their kind: what hangs on a wall or under a ceiling, opens a
//! wall, lies on a floor or belongs in a slot.

use super::options::{
    area, coded_answer, free_side_scene, jig, upper_storey, with_areas, FRAME, NO, WALL, YES,
};
use super::*;
use std::f32::consts::{FRAC_PI_2, PI};

/// The words of a catalog record of [`JIG_MODEL`] after its six placement
/// words.
#[derive(Clone, Copy, Default)]
struct Rest {
    subcategories: u32,
    masks: u32,
    categories: u32,
    slots: u32,
}

fn product(words: [u32; 6], rest: Rest) -> (Tgi, Vec<u8>) {
    let mut data = catalog_definition(0x1a, &words);
    let end = data.len();
    let mut put = |back: usize, word: u32| {
        data[end - back..end - back + 4].copy_from_slice(&word.to_le_bytes());
    };
    put(40, rest.slots);
    put(68, rest.categories);
    put(76, rest.masks);
    put(84, rest.subcategories);
    let read = oh_formats::objd::parse(&data).unwrap();
    assert_eq!(read.build_categories, rest.categories);
    assert_eq!(read.placement_masks, u64::from(rest.masks));
    assert_eq!(read.first_subcategories, u64::from(rest.subcategories));
    let slots = oh_formats::objd::slot_placement_flags(&data).unwrap();
    assert_eq!(slots, rest.slots);
    (JIG_MODEL, data)
}

fn with_product(
    words: [u32; 6],
    rest: Rest,
    mut replaced: Vec<(Tgi, Vec<u8>)>,
    test: impl FnOnce(u64),
) {
    replaced.push(product(words, rest));
    let scene = Scene {
        replaced,
        ..Scene::default()
    };
    with_lot_scene(FRAME, false, &scene, |_| test(jig(JIG_MODEL)));
}

/// The wall stands along z = 2 from x = 1 to 2.
const IN_FRONT: [f32; 3] = [1.5, 5., 2.5];
const BEHIND: [f32; 3] = [1.5, 5., 1.5];
/// Objects may use the wall and it takes its edge.
const HOLDS: u32 = 0x102;

/// The lot with a wall that has these flags, and this product.
fn walled(flags: u32, (key, data): (Tgi, Vec<u8>)) -> Scene<'static> {
    let mut scene = free_side_scene(Some((WALL, flags)), 0, true);
    scene.replaced.retain(|(other, _)| *other != key);
    let wall = scene.replaced.iter_mut().find(|(key, _)| *key == WALL);
    let (_, wall) = wall.unwrap();
    // The word that makes a fence of it.
    let at = wall.len() - 28;
    assert_eq!(wall[at..at + 4], 1_u32.to_le_bytes());
    wall[at] = 0;
    scene.replaced.push((key, data));
    scene
}

#[test]
fn a_picture_has_a_wall_behind_it() {
    const PICTURE: u32 = 0x2;
    let fits = |flags, half, spot, angle| {
        let mut answer = 0;
        let picture = product([0, 0, PICTURE, 0x1c, 0, 0], Rest::default());
        let scene = walled(flags, picture);
        with_lot_scene(FRAME, false, &scene, |_| {
            let picture = jig(JIG_MODEL);
            with_areas(picture, vec![area(7, half, 3)]);
            answer = coded_answer(picture, spot, angle).0;
        });
        answer == 1
    };
    assert!(fits(HOLDS, 0.4, IN_FRONT, 0.));
    assert!(fits(HOLDS, 0.4, BEHIND, PI));
    // The wall is at a side of it, or before it.
    assert!(!fits(HOLDS, 0.4, IN_FRONT, FRAC_PI_2));
    assert!(!fits(HOLDS, 0.4, BEHIND, 0.));
    // The wall of a foundation holds nothing.
    assert!(!fits(0x100, 0.4, IN_FRONT, 0.));
    // A small one in the middle of the tile does not reach the wall, and
    // between the half tiles there is no place at all.
    assert!(!fits(HOLDS, 0.25, IN_FRONT, 0.));
    assert!(!fits(HOLDS, 0.4, [1.6, 5., 2.5], 0.));
}

#[test]
fn a_wall_of_an_unknown_product_leaves_a_picture_unanswered() {
    let scene = free_side_scene(None, 2, true);
    with_lot_scene(FRAME, false, &scene, |_| {
        let picture = jig(JIG_MODEL);
        let unread = (0, Some("whole_wall".to_owned()));
        assert_eq!(pose_answer(picture, 0, IN_FRONT), unread);
        // No wall at all is an answer.
        assert_eq!(pose_answer(picture, 0, FREE_SPOT), NO);
    });
}

#[test]
fn what_stands_or_hangs_is_placed_on_the_floor() {
    for (flags, answer) in [(0, NO), (0x100_0000, YES)] {
        with_product([flags, 0, 0x4000, 0, 0, 0], Rest::default(), vec![], |id| {
            assert_eq!(pose_answer(id, 0, FREE_SPOT), answer, "{flags:#x}");
        });
    }
}

#[test]
fn a_ceiling_lamp_needs_a_floor_above() {
    for (above, answer) in [(vec![], NO), (upper_storey(), YES)] {
        with_product([0x400, 0, 0, 0, 0, 0], Rest::default(), above, |lamp| {
            assert_eq!(pose_answer(lamp, 0, FREE_SPOT), answer);
        });
    }
}

#[test]
fn a_counter_sink_belongs_in_its_slot() {
    for (masks, slots, answer) in [
        (0x200_0000, 0x400, NO),
        (4, 0x2000, NO),
        // The mask of one with the slot of the other.
        (4, 0x400, YES),
        (0x200_0000, 0, YES),
    ] {
        let rest = Rest {
            masks,
            slots,
            ..Rest::default()
        };
        with_product([0; 6], rest, vec![], |sink| {
            let got = pose_answer(sink, 0, FREE_SPOT);
            assert_eq!(got, answer, "{masks:#x} {slots:#x}");
        });
    }
}

#[test]
fn some_objects_do_not_stand_on_a_diagonal() {
    let gate = Rest {
        categories: 8,
        ..Rest::default()
    };
    for (secondary, rest, code) in [
        (0, Rest::default(), None),
        (0x20, Rest::default(), Some(0x1b)),
        (0, gate, Some(0x66)),
    ] {
        with_product([0, secondary, 0, 0, 0, 0], rest, vec![], |id| {
            let eighth = FRAC_PI_2 / 2.;
            assert_eq!(coded_answer(id, IN_FRONT, 0.).0, 1);
            let (answer, codes) = coded_answer(id, IN_FRONT, eighth);
            assert_eq!(answer == 1, code.is_none(), "{code:?}");
            if let Some(code) = code {
                assert_eq!(codes, Some(vec![code]));
            }
        });
    }
}

fn exterior_rooms(rooms: &[u16]) -> Vec<u8> {
    let mut data = 13_u16.to_le_bytes().to_vec();
    data.extend(words(&[rooms.len() as u32]));
    data.extend(rooms.iter().flat_map(|room| room.to_le_bytes()));
    data.extend(words(&[0]));
    data
}

/// A potted plant for the open also stands in a room that counts as outside.
#[test]
fn a_plant_stands_in_an_exterior_room() {
    use oh_formats::lot::rooms;
    // Every sector of the lot belongs to room 1.
    let mut enclosure = words(&[1, 6, 4, 1]);
    enclosure.extend(1_u16.to_le_bytes().repeat(6 * 4 * 4));
    let exterior = exterior_rooms(&[1]);
    for (subcategories, listed, answer) in [
        (0x8000_0000, true, YES),
        (0x8000_0000, false, NO),
        (0, true, NO),
    ] {
        let rest = Rest {
            subcategories,
            ..Rest::default()
        };
        let rooms = if listed {
            exterior.clone()
        } else {
            exterior_rooms(&[2])
        };
        let replaced = vec![
            (rooms::definition_key(LOT, 0), enclosure.clone()),
            (rooms::classification_key(LOT), rooms),
        ];
        with_product([0; 6], rest, replaced, |plant| {
            let mut open = area(7, 0.4, 3);
            open.surface_attributes = 2;
            with_areas(plant, vec![open]);
            let got = pose_answer(plant, 0, FREE_SPOT);
            assert_eq!(got, answer, "{subcategories:#x} {listed}");
        });
    }
}

/// A rug covers whole floors only, whatever its areas say.
#[test]
fn a_rug_lies_on_a_whole_floor() {
    // The floor of tile (2, 0) is a hole.
    const HOLE: [f32; 3] = [2.5, 5., 0.5];
    let rug = Rest {
        categories: 0x1000,
        ..Rest::default()
    };
    for (rest, answer) in [(Rest::default(), YES), (rug, NO)] {
        with_product([0; 6], rest, vec![], |id| {
            with_areas(id, vec![area(7, 0.4, 0x20)]);
            assert_eq!(pose_answer(id, 0, FREE_SPOT), YES);
            assert_eq!(pose_answer(id, 0, HOLE), answer);
        });
    }
}

#[test]
fn a_door_opens_the_wall_behind_its_tile() {
    for (flags, spot, answer) in [
        (HOLDS, IN_FRONT, 1),
        (HOLDS, FREE_SPOT, 0),
        (0x100, IN_FRONT, 0),
    ] {
        let scene = walled(flags, (JIG_MODEL, super::cuts::door_definition()));
        with_lot_scene(FRAME, false, &scene, |_| {
            let door = jig(JIG_MODEL);
            assert_eq!(
                coded_answer(door, spot, 0.).0,
                answer,
                "{flags:#x} {spot:?}"
            );
        });
    }
}

#[test]
fn a_fence_lamp_stands_on_a_post() {
    use oh_formats::lot::fence_posts::{self, Post};
    let post = Post {
        floor: 0,
        position: [1., 1.],
        preset: 5,
        finish: 0,
    };
    let key = Tgi {
        type_id: fence_posts::TYPE,
        group: 0,
        instance: LOT,
    };
    let mut scene = super::options::walled(super::options::FENCE);
    scene.replaced.push((key, fence_posts::encode(&[post])));
    scene.replaced.push(product([0; 6], Rest::default()));
    with_lot_scene(FRAME, false, &scene, |_| {
        let lamp = jig(JIG_MODEL);
        with_areas(lamp, vec![area(7, 0.1, 0x10)]);
        assert_eq!(pose_answer(lamp, 0, [1., 5., 1.]), YES);
        // Another corner has no post, and beside the post there is only floor.
        assert_eq!(pose_answer(lamp, 0, [2., 5., 1.]), NO);
        assert_eq!(pose_answer(lamp, 0, [1.5, 5., 1.]), NO);
    });
}
