//! The search for a lot's mailbox and trash can with an object that carries
//! its own placement areas.

use super::*;
use crate::{
    route_search::height::foundation::TEST_KINDS,
    saved_native_reader::{placement::REFUSED, special_lot::find_location},
};

const ENTRY: &str = "World_FindGoodLocationForSpecialLotObject";

/// The place, the stage of the refusal the search left, if any, and how
/// often it was unsupported.
fn search(object: u64) -> (Option<[f32; 3]>, Option<String>, usize) {
    REFUSED.with(|refused| refused.borrow_mut().take());
    let place = find_location(object, 0, LOT).map(|(position, _)| position);
    let readers = READERS.lock().unwrap();
    let unimplemented = &readers.active.as_ref().unwrap().unimplemented;
    (
        place,
        REFUSED.with(|refused| refused.borrow_mut().take()),
        unimplemented.get(ENTRY).copied().unwrap_or(0),
    )
}

/// A box of 0.8 m created out of the world, on a lot without stairs.
fn created_box() -> u64 {
    // The lot's one foundation needs a kind when no game is installed.
    TEST_KINDS.with(|kinds| kinds.borrow_mut().insert(41, 5));
    let object = jig_request();
    flat_jig(object);
    human_sims();
    let mut readers = READERS.lock().unwrap();
    readers.active.as_mut().unwrap().lot_ids.insert(LOT);
    object
}

fn script(object: u64) {
    let mut readers = READERS.lock().unwrap();
    let reader = readers.active.as_mut().unwrap();
    reader.components.entry(object).or_default().script_class = Some("Script".into());
}

/// The floor heights of level 0 as `height` gives them at a tile corner.
pub(super) fn heights(height: impl Fn(i32, i32) -> f32) -> (Tgi, Vec<u8>) {
    let mut grid = words(&[1, 7, 5, 1]);
    for x in 0..7 {
        for z in 0..5 {
            grid.extend(height(x, z).to_le_bytes());
        }
    }
    (lot::floors::height_grid_key(LOT), grid)
}

#[test]
fn an_object_with_an_outline_gets_the_first_place_that_holds_it() {
    with_lot(|_| {
        let object = created_box();
        // The edge pass starts at the middle of the lot's street edge.
        assert_eq!(search(object), (Some([3., 5., 0.5]), None, 0));
        // An object there moves it to the next place that is free of it.
        scripted_neighbour(MOVABLE_MODEL, [2.5, 0.], 0.3);
        assert_eq!(search(object), (Some([4., 5., 0.5]), None, 0));
    });
}

#[test]
fn an_uneven_lot_takes_the_object_in_the_relaxed_stages() {
    let slope = Scene {
        replaced: vec![heights(|x, z| (x + z) as f32 * 0.5)],
        ..Scene::default()
    };
    with_lot_scene([0., 5., 0., 0.], false, &slope, |_| {
        let (place, refused, unsupported) = search(created_box());
        // The relaxed edge passes start again at the street edge.
        let [x, _, z] = place.expect("no place on a slope");
        assert_eq!(([x, z], refused, unsupported), ([3., 0.5], None, 0));
    });
}

#[test]
fn a_lot_without_a_free_place_reaches_the_random_stage() {
    with_lot(|_| {
        let object = created_box();
        scripted_neighbour(MOVABLE_MODEL, [2.5, 1.5], 9.);
        let random = Some("special_lot_random".to_owned());
        assert_eq!(search(object), (None, random, 1));
    });
}

#[test]
fn a_scripted_overlap_is_asked_about_and_the_search_goes_on() {
    crate::script_events::oh_world_intersection_enable_v1(Some(overlap_answer));
    for (answer, place) in [(1, [3., 5., 0.5]), (0, [4., 5., 0.5])] {
        with_lot(|_| {
            let object = created_box();
            script(object);
            let other = scripted_neighbour(MOVABLE_MODEL, [2.5, 0.], 0.3);
            *OVERLAP_ANSWER.lock().unwrap() = (answer, Vec::new());
            // The run before the answer leaves its refusal behind.
            let (found, _, unsupported) = search(object);
            assert_eq!((found, unsupported), (Some(place), 0));
            let asked = std::mem::take(&mut OVERLAP_ANSWER.lock().unwrap().1);
            // One question for the one place that meets the other object.
            let pairs: Vec<_> = asked.iter().map(|&(a, b, _)| (a, b)).collect();
            assert_eq!(pairs, [(object, other)]);
        });
    }
}
