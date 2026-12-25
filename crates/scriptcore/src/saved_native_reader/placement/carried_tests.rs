//! Subjects that hold others in their slots.

use super::*;
use crate::saved_native_reader::{
    map_tag,
    placement::{idle_in_slot, subject, PlacementSubject, REFUSED},
    slot_links::attach_to_slot,
};
use std::f32::consts::{FRAC_PI_2, PI};

const SEAT: u32 = 46;
const SHELF: u32 = 47;
/// A slot flag that asks for a test of what the slot holds.
const TESTED: u32 = 0x200;

/// The slot table of the holders with these containment slots: the name, the
/// flags and the offset of each.
fn slots(rows: &[(u32, u32, [f32; 3])]) -> (Tgi, Vec<u8>) {
    let mut chunk = b"RSLT".to_vec();
    chunk.extend(words(&[4, 0, rows.len() as u32, 0, 0, 0]));
    chunk.extend(rows.iter().flat_map(|row| row.0.to_le_bytes()));
    chunk.extend(rows.iter().flat_map(|_| 23_u32.to_le_bytes()));
    chunk.extend(rows.iter().flat_map(|row| row.1.to_le_bytes()));
    for (.., at) in rows {
        let matrix = moved(*at);
        chunk.extend(matrix.iter().flatten().flat_map(|v| v.to_le_bytes()));
    }
    chunk.extend(words(&[0]));
    let kind = oh_formats::lot::RSLT_TYPE;
    let mut table = words(&[3, 1, 0, 0, 1, 1, 0, kind, 0, 44, chunk.len() as u32]);
    table.extend(chunk);
    (SLOTS, table)
}

/// A holder with a small area of its own.
fn holder() -> u64 {
    let holder = slot_holder(None);
    with_areas(holder, vec![area(7, 0.2, 3)]);
    set_model_box(holder, [[f32::MAX; 3], [f32::MIN; 3]]);
    human_sims();
    holder
}

fn held_jig(holder: u64, slot: u32) -> u64 {
    let child = jig(MOVABLE_MODEL);
    with_areas(child, vec![area(7, 0.2, 3)]);
    assert_eq!(attach_to_slot(child, holder, slot, 0, 0), 0);
    child
}

/// The object lands where its slot stands at the tested angle: a metre to
/// the side here, on the furniture or past the edge of the lot.
#[test]
fn a_held_object_is_tested_where_it_lands_with_the_subject() {
    const SPOT: [f32; 3] = [2.5, 5., 0.5];
    for flags in [0, TESTED] {
        let scene = Scene {
            replaced: vec![slots(&[(SEAT, flags, [1., 0., 0.])])],
            ..Scene::default()
        };
        with_lot_scene(FRAME, false, &scene, |_| {
            let holder = holder();
            neighbour(MOVABLE_MODEL, 1);
            let turns = [0., FRAC_PI_2, PI];
            let answers = turns.map(|angle| turned_answer(holder, 0, SPOT, angle));
            assert_eq!(answers, [YES, YES, YES], "{flags:#x}");
            held_jig(holder, SEAT);
            let answers = turns.map(|angle| turned_answer(holder, 0, SPOT, angle));
            let expected = if flags == 0 { [YES; 3] } else { [YES, NO, NO] };
            assert_eq!(answers, expected, "{flags:#x}");
        });
    }
}

/// What a held object holds is tested as well, and nothing the subject
/// carries stands in the way of the rest.
#[test]
fn the_test_reaches_what_a_held_object_holds() {
    const SPOT: [f32; 3] = [3.5, 5., 0.5];
    let scene = Scene {
        replaced: vec![slots(&[
            (SEAT, TESTED, [-1., 0., 0.]),
            (SHELF, TESTED, [0., 0., 0.]),
        ])],
        ..Scene::default()
    };
    with_lot_scene(FRAME, false, &scene, |_| {
        let (holder, tray) = (holder(), holder());
        assert_eq!(attach_to_slot(tray, holder, SEAT, 0, 0), 0);
        held_jig(holder, SHELF);
        assert_eq!(pose_answer(holder, 0, SPOT), YES);
        neighbour(MOVABLE_MODEL, 1);
        assert_eq!(pose_answer(holder, 0, SPOT), YES);
        held_jig(tray, SEAT);
        assert_eq!(pose_answer(holder, 0, SPOT), NO);
    });
}

/// No wall or fence may stand between the subject and what it holds. This
/// check has one code for both kinds of fence.
#[test]
fn a_wall_between_the_subject_and_a_held_object_fails() {
    // The wall runs from (2, 1) to (3, 2), clear of both areas.
    const SPOT: [f32; 3] = [1.8, 5., 2.2];
    for (key, kind, code) in [
        (WALL, 0, Some(0x46)),
        (WALL, 1, Some(0x47)),
        (WALL, 2, None),
        (FENCE, 0, Some(0x47)),
        (FENCE, 1, Some(0x47)),
    ] {
        let mut scene = walled(key);
        let product = if key == WALL {
            wall_product(kind)
        } else {
            fence_product(kind == 1)
        };
        scene.replaced.push((key, product));
        scene
            .replaced
            .push(slots(&[(SEAT, TESTED, [1.4, 0., -1.4])]));
        with_lot_scene(FRAME, false, &scene, |_| {
            let holder = holder();
            assert_eq!(coded_answer(holder, SPOT, 0.).0, 1);
            held_jig(holder, SEAT);
            let (answer, codes) = coded_answer(holder, SPOT, 0.);
            assert_eq!(answer, i8::from(code.is_none()), "{key:?} {kind}");
            assert_eq!(codes, code.map(|code| vec![code]), "{key:?} {kind}");
        });
    }
    let scene = Scene {
        replaced: vec![slots(&[(SEAT, TESTED, [1.4, 0., -1.4])])],
        ..Scene::default()
    };
    with_lot_scene(FRAME, false, &scene, |_| {
        let holder = holder();
        held_jig(holder, SEAT);
        let unread = (0, Some("area_held".to_owned()));
        assert_eq!(pose_answer(holder, 0, SPOT), unread);
    });
}

/// The roof over a subject limits the box of its model together with the
/// boxes of all it holds, whether they have a test of their own or not.
#[test]
fn the_box_of_the_subject_takes_in_what_it_holds() {
    for (slot, height, answer) in [(SEAT, 1., YES), (SEAT, 2.5, NO), (45, 2.5, YES)] {
        let mut replaced = upper_storey();
        if slot == SEAT {
            replaced.push(slots(&[(SEAT, 0, [0., height, 0.])]));
        }
        let scene = Scene {
            replaced,
            ..Scene::default()
        };
        with_lot_scene(FRAME, false, &scene, |_| {
            let holder = holder();
            set_model_box(holder, [[-0.2, 0., -0.2], [0.2, 1., 0.2]]);
            let child = held_jig(holder, slot);
            set_model_box(child, [[-0.2, 0., -0.2], [0.2, 1., 0.2]]);
            assert_eq!(pose_answer(holder, 0, FREE_SPOT), answer, "{slot} {height}");
        });
    }
}

/// The original reads the angle from the scalar part of the rotation, which
/// loses its sign.
#[test]
fn the_angle_of_a_held_object_has_no_sign() {
    let turn = |angle: f32| subject::held_angle([0., (angle * 0.5).sin(), 0., (angle * 0.5).cos()]);
    for (angle, tested) in [(0., 0.), (1., 1.), (PI, PI), (-1., 1.), (4., 4.)] {
        assert!((turn(angle) - tested).abs() < 1e-3, "{angle}");
    }
    assert!(subject::held_angle([0., 0., 0., 1.000_001]).is_nan());
}

/// The answers of the holders in both saves at the place where they stand.
/// Before the test of held objects 312 and 242 objects and two and five
/// vehicles with Sims were refused. Four cars of the second save have an
/// area with an intersection bit that may still be refused by its name.
#[test]
#[ignore = "requires OPENHOOD_BOOT_SAVE, OPENHOOD_SECOND_SAVE and OPENHOOD_GAME_DIR"]
fn saved_holders_and_vehicles_with_sims_are_subjects() {
    for (var, vehicles, answered) in [("OPENHOOD_BOOT_SAVE", 2, 2), ("OPENHOOD_SECOND_SAVE", 5, 1)]
    {
        let path = std::env::var_os(var).unwrap_or_else(|| panic!("missing {var}"));
        with_save(std::path::Path::new(&path), |_| {
            crate::script_events::oh_world_intersection_enable_v1(Some(overlap_answer));
            *OVERLAP_ANSWER.lock().unwrap() = (1, Vec::new());
            let (mut ridden, mut known) = (0, 0);
            let mut holders = Vec::new();
            {
                let readers = READERS.lock().unwrap();
                let reader = readers.active.as_ref().unwrap();
                for object in reader.world.iter() {
                    let mut children = reader.world.children(object.guid).peekable();
                    if children.peek().is_none() {
                        continue;
                    }
                    let (mut sim, mut counts) = (false, false);
                    for child in children {
                        sim |= child.spatial.sim;
                        counts |= idle_in_slot(reader, child.guid) == Some(false);
                    }
                    let vehicle = sim && object.spatial.steering && !object.spatial.sim;
                    if !vehicle && !counts {
                        continue;
                    }
                    let level = object.location.map_or(0, |at| at.level);
                    let level = if level == i32::MAX { 0 } else { level };
                    REFUSED.with(|refused| refused.borrow_mut().take());
                    let subject = PlacementSubject::new(reader, object.guid, level);
                    let refused = REFUSED.with(|refused| refused.borrow_mut().take());
                    assert_ne!(refused.as_deref(), Some("subject_children"));
                    if vehicle {
                        ridden += 1;
                        known += usize::from(subject.is_ok());
                        // The box takes in the Sim, or nothing is unread.
                        let own = map_tag::local_bounds(reader, object).unwrap();
                        let [low, high] = subject::joined_box(reader, object).unwrap().unwrap();
                        assert!((0..3).all(|i| low[i] <= own[0][i] && high[i] >= own[1][i]));
                    }
                    let pose = reader.world.transform_pose(object.guid);
                    if let (Ok(_), Some(pose)) = (subject, pose) {
                        let [x, _, z] = pose.z_axis();
                        holders.push((object.guid, pose.position, x.atan2(z)));
                    }
                }
            }
            assert_eq!(ridden, vehicles, "{var}");
            assert!(known >= answered, "{var} {known}");
            let mut answers = std::collections::BTreeMap::<_, usize>::new();
            for &(object, at, angle) in &holders {
                let answer = turned_answer(object, 0, at, angle);
                *answers.entry(answer).or_default() += 1;
            }
            eprintln!("{var} holders={} answers={answers:?}", holders.len());
            let count = |known: fn(&(i8, Option<String>)) -> bool| -> usize {
                answers
                    .iter()
                    .filter(|(key, _)| known(key))
                    .map(|(_, n)| n)
                    .sum()
            };
            // Rounding leaves one held object of each save without an angle.
            assert_eq!(count(|(yes, stage)| *yes == 0 && stage.is_some()), 1);
            assert!(count(|&(yes, _)| yes == 1) * 10 > holders.len() * 9);
        });
    }
}
