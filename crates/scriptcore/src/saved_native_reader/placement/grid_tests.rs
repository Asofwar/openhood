//! The hand puts objects on the grid of a lot.
use super::*;
use crate::{
    route_search::world_lot::LotPoint,
    saved_native_reader::{lot_queries, tool_edit},
};

const CHAIR: Tgi = Tgi {
    instance: 130,
    ..DEFINITION
};
const WHOLE_TILE: Tgi = Tgi {
    instance: 131,
    ..DEFINITION
};
const PICTURE: Tgi = Tgi {
    instance: 132,
    ..DEFINITION
};

/// Where on the lot each product goes from the same place of the pointer.
fn aims(frame: [f32; 4], free: bool) -> [Option<LotPoint>; 3] {
    let definition = |object, wall| catalog_definition(0x15, &[object, wall, 0, 1, 1]);
    let scene = Scene {
        replaced: vec![
            (CHAIR, definition(0, 0)),
            (WHOLE_TILE, definition(1 << 9, 0)),
            (PICTURE, definition(0, 0xc002)),
        ],
        ..Scene::default()
    };
    let mut found = [None; 3];
    with_lot_scene(frame, false, &scene, |package| {
        let objects = [CHAIR, WHOLE_TILE, PICTURE].map(|key| model_request(key).object);
        let readers = READERS.lock().unwrap();
        let reader = readers.active.as_ref().unwrap();
        let pointer = LotPoint {
            x: 1.3,
            y: 0.2,
            z: 1.8,
        };
        found = lot_queries::with_world(reader, Some(package), |world| {
            let lot = world.lot(LOT).unwrap();
            let pointer = lot.world_point(pointer);
            Ok(objects.map(|id| {
                tool_edit::on_floor(reader, package, LOT, id, pointer, free)
                    .map(|point| lot.local(point))
            }))
        })
        .unwrap();
    });
    found
}

fn near(found: Option<LotPoint>, [x, z]: [f32; 2]) -> bool {
    found.is_some_and(|at| (at.x - x).abs() < 1e-3 && at.y.abs() < 1e-3 && (at.z - z).abs() < 1e-3)
}

#[test]
fn the_grid_turns_with_the_lot_and_lies_on_its_floor() {
    for heading in [0., 0.6] {
        let [chair, whole, picture] = aims([3., 5., 3., heading], false);
        assert!(near(chair, [1.5, 2.]), "{heading}: {chair:?}");
        assert!(near(whole, [1., 2.]), "{heading}: {whole:?}");
        // The wall of a picture is another matter.
        assert_eq!(picture, None);
    }
}

#[test]
fn the_free_key_leaves_an_object_at_the_pointer() {
    assert_eq!(aims([0., 5., 0., 0.], true), [None; 3]);
}
