//! Platforms and pools that a world of the original keeps without a shape.

use super::*;
use crate::{
    footprints::SavedFootprint,
    route_search::{
        height::foundation::TEST_KINDS, world::SavedSearchWorld, world_candidate::OtherAreas,
    },
    saved_native_reader::{
        footprints::ObjectFootprint,
        routes::{deck_owners, edited_lots},
        SavedPlacedLocation,
    },
};
use oh_formats::{catalog_foundation, lot::managers};

/// The product of the deck of the fixture, on tile (3, 2).
const PRODUCT: i32 = 41;
const OWNER: u64 = 8;

/// The platform on the tile and its row in the list of the lot.
fn platform() -> Vec<(Tgi, Vec<u8>)> {
    let mut rooms = words(&[1, 6, 4, 1]);
    for cell in 0..24 {
        rooms.extend(i16::from(cell == 3 * 4 + 2).to_le_bytes().repeat(4));
    }
    let mut list = words(&[1, 1]);
    list.extend(1_i16.to_le_bytes());
    list.extend([3, 2, 15, 0]);
    list.extend(OWNER.to_le_bytes());
    let platforms = Tgi {
        type_id: managers::PLATFORMS_TYPE,
        group: 0,
        instance: LOT,
    };
    vec![
        (lot::rooms::definition_key(LOT, 3), rooms),
        (platforms, list),
    ]
}

/// Without the areas every search on the lot is refused, as on ten lots of Hidden
/// Springs, because one object of the lot has an unknown place.
#[test]
fn a_deck_without_a_saved_shape_gets_the_areas_that_the_original_builds() {
    TEST_KINDS.with(|kinds| {
        kinds
            .borrow_mut()
            .insert(PRODUCT, catalog_foundation::FOUNTAIN)
    });
    let scene = Scene {
        replaced: platform(),
        ..Scene::default()
    };
    with_lot_scene([0., 5., 0., 0.], false, &scene, |package| {
        let saved = |words: Vec<u32>| {
            let mut readers = READERS.lock().unwrap();
            let reader = readers.active.as_mut().unwrap();
            let saved = SavedFootprint {
                registered: true,
                angle: Some(0.),
                resources: [Some(FOOTPRINT), None],
                states: [words, vec![]],
            };
            let saved = ObjectFootprint::Saved(saved);
            reader.footprints.insert(OWNER, saved);
            let place = SavedPlacedLocation {
                lot: LOT,
                level: 0,
                room: None,
            };
            reader.locations.insert(OWNER, place);
            edited_lots::shape_decks(reader)
        };
        let on = |[x, z]: [f32; 2]| {
            let readers = READERS.lock().unwrap();
            let reader = readers.active.as_ref().unwrap();
            let cache = &reader.routes.cache;
            let world =
                SavedSearchWorld::for_lot_queries(reader, package, cache, &|_, _| None).unwrap();
            let square = [[x, z], [x + 0.2, z], [x + 0.2, z + 0.2], [x, z + 0.2]];
            let kind = OtherAreas::Routing;
            world.area_placement_hits(LOT, &square, 0, kind, Default::default(), |_| false)
        };
        // Lanes that are closed tell nothing about obstacles.
        assert_eq!(saved(vec![1, 1]), Default::default());

        let built = saved(vec![6; 4]);
        assert_eq!((built.rebuilt, built.refused), (vec![LOT], vec![]));
        // One obstacle on each side, none on the deck itself.
        for side in [[2.9, 2.4], [3.9, 2.4], [3.4, 1.9], [3.4, 2.9]] {
            assert_eq!(on(side), Ok(vec![OWNER]), "{side:?}");
        }
        assert_eq!(on([3.4, 2.4]), Ok(vec![]));
        let readers = READERS.lock().unwrap();
        let reader = readers.active.as_ref().unwrap();
        let state = reader.footprints.get(&OWNER);
        assert!(matches!(state, Some(ObjectFootprint::Loaded(_))));
    });
}

/// No generator of the original comes to such a helper, so its words follow the
/// areas of its resource. One in Moonlight Falls refused every search on its lot.
#[test]
fn a_helper_that_no_list_names_keeps_the_areas_of_its_resource() {
    with_lot_scene([0., 5., 0., 0.], false, &Scene::default(), |_| {
        let mut readers = READERS.lock().unwrap();
        let reader = readers.active.as_mut().unwrap();
        let mut shape = |words: Vec<u32>| {
            let saved = SavedFootprint {
                registered: true,
                angle: Some(0.),
                resources: [Some(FOOTPRINT), None],
                states: [words, vec![]],
            };
            let saved = ObjectFootprint::Saved(saved);
            reader.footprints.insert(OWNER, saved);
            let shaped = deck_owners::shape_unnamed(reader, OWNER).unwrap();
            let state = match reader.footprints.get(&OWNER) {
                Some(ObjectFootprint::Loaded(state)) => Some(state.area_states()),
                _ => None,
            };
            (shaped, state)
        };
        assert_eq!(shape(vec![1, 1]), (false, None));
        assert_eq!(shape(vec![1, 6, 6]), (true, Some([vec![7], vec![]])));
    });
}
