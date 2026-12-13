use super::*;

#[cfg(native_stubs)]
#[test]
fn mounted_rider_exits_the_occupied_capsule_before_validation() {
    assert_eq!(mounted_probes(false), [[6., 1., 4.], [4., 1., 4.]]);
}

#[cfg(native_stubs)]
#[test]
fn placement_sees_unscripted_models_and_the_centres_of_effect_cubes() {
    assert_eq!(mounted_probes(true), [[4., 1., 6.], [6., 1., 6.]]);
}

#[cfg(native_stubs)]
#[test]
fn rejected_world_points_do_not_require_the_objects_slope_or_collision_data() {
    with_rider(true, |package| {
        let find = |start| {
            let request = mounted::Request {
                object: 8,
                start,
                direction: -1,
                initial: -1,
                flags: 0x14,
                lot: Default::default(),
                world_only: false,
                radius: 10_000_000.,
            };
            mounted::find(request, Some(package), |_, _| unreachable!())
        };
        assert_eq!(find([-64., 0., -32.]), Ok(None));
        // The same object on dry ground does require a slope decision.
        assert_eq!(find([11., 1., 8.]), Err(Unsupported));
    });
}

#[cfg(native_stubs)]
fn with_rider<T>(obstacles: bool, run: impl FnOnce(&oh_dbpf::Package) -> T) -> T {
    use crate::{
        route_search::height::terrain::Terrain,
        saved_native_reader::{
            routes::direct_test::flat_ground, set_human_spatial, SavedNativeReader, TEST_WORLD,
        },
        saved_world_routing::routing_fixture,
    };
    use oh_world::native_objects::{
        NativeGroupFrame, NativeObjectState, NativeObjects, NativeSpatialComponents,
        NativeTransform,
    };

    let _exclusive = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let (package, heightmap) = flat_ground();
    let mut routing = routing_fixture(7, false);
    routing.terrain = Terrain::read(&package, &package, &heightmap).unwrap();
    routing.heightmap = heightmap;
    routing.extents = Some([0., 0., 16., 16.]);
    routing.sea_level = Some(0.);
    let rider = NativeObjectState {
        guid: 7,
        group: 2,
        group_origin: [0.; 3],
        group_heading: 0.,
        destination_frame: Some(NativeGroupFrame::default()),
        spatial: NativeSpatialComponents {
            sim: true,
            model: true,
            steering: true,
            physics_visible_for_los: Some(true),
            query_visible: true,
            ..Default::default()
        },
        lighting_dimmer: None,
        sacs: false,
        audio: false,
        catalog: None,
        preset: None,
        visual: None,
        slot_resource: None,
        managed_record: Some(1),
        transform: Some(NativeTransform {
            position: [5., 1., 5.],
            rotation: [0., 0., 0., 1.],
            parent: None,
        }),
        location: None,
    };
    let mut objects = vec![rider.clone()];
    if obstacles {
        let obstacle = |guid, position, effect: bool, visible| NativeObjectState {
            guid,
            spatial: NativeSpatialComponents {
                model: !effect,
                effect,
                physics_visible_for_los: Some(false),
                query_visible: visible,
                ..Default::default()
            },
            visual: (!effect).then_some(oh_dbpf::Tgi {
                type_id: 0x7368_84f1,
                group: 0,
                instance: 0,
            }),
            managed_record: effect.then_some(2),
            transform: Some(NativeTransform {
                position,
                ..rider.transform.unwrap()
            }),
            ..rider.clone()
        };
        objects.extend([
            obstacle(8, [6., 1., 4.], false, true),
            // Effect cube spans [0, 5] on all axes, putting its centre at (4, 1, 4).
            obstacle(9, [1.5, -1.5, 1.5], true, true),
            obstacle(10, [4., 1., 6.], false, false),
        ]);
    }
    let _mount = SavedNativeReader::mount(
        NativeObjects::from_saved(objects).unwrap(),
        [],
        vec![],
        2,
        vec![],
        Default::default(),
        Some(routing),
    )
    .unwrap();
    assert_eq!(set_human_spatial(7), 1);
    run(&package)
}

#[cfg(native_stubs)]
fn mounted_probes(obstacles: bool) -> Vec<[f32; 3]> {
    use crate::saved_native_reader::READERS;
    with_rider(obstacles, |package| {
        let request = mounted::Request {
            object: 7,
            start: [5., -2., 5.],
            direction: -1,
            initial: -1,
            flags: 0x594,
            lot: Default::default(),
            world_only: true,
            radius: 10_000_000.,
        };
        let mut calls = vec![];
        let (point, angle) = mounted::find(request, Some(package), |at, facing| {
            assert!(READERS.try_lock().is_ok(), "validator must be reentrant");
            calls.push((at, facing));
            Ok(calls.len() == 2)
        })
        .unwrap()
        .unwrap();
        assert_eq!(calls.last(), Some(&(point, angle)));
        assert!(calls.iter().all(|(_, facing)| *facing == angle));
        calls.into_iter().map(|(at, _)| at).collect()
    })
}

#[test]
fn rider_allows_road_and_pavement_but_needs_an_empty_point() {
    let point = Candidate {
        position: [3., 4., 5.],
        routable: true,
    };
    let test = |flags, full| {
        point.available(
            flags,
            true,
            || unreachable!(),
            || true,
            || true,
            |at| {
                assert_eq!(at, [3., 4., 5.]);
                Ok(full)
            },
        )
    };
    assert_eq!(test(0x594, false), Ok(true));
    assert_eq!(test(0x594, true), Ok(false));
    assert_eq!(test(0x494, false), Ok(false));
    assert_eq!(test(0x514, false), Ok(false));
}

#[test]
fn bridge_exception_applies_only_after_a_routing_rejection() {
    let point = Candidate {
        position: [0.; 3],
        routable: false,
    };
    let test = |flags, deck| {
        point.available(
            flags,
            true,
            || Ok(deck),
            || false,
            || false,
            |_| unreachable!(),
        )
    };
    assert_eq!(test(0x594, true), Ok(true));
    assert_eq!(test(0x594, false), Ok(false));
    assert_eq!(test(0x194, true), Ok(false));
    assert_eq!(
        point.available(
            0x184,
            true,
            || unreachable!(),
            || false,
            || false,
            |_| Ok(false)
        ),
        Ok(true)
    );
}

fn search(direction: i32, initial: i32, radius: f32, size: u32) -> Search {
    Search::new([8., -23., 11.], direction, initial, radius, size).unwrap()
}

#[test]
fn ring_order_starts_at_the_requested_corner_or_side() {
    assert_eq!(
        search(-1, -1, 10_000_000., 4).take(10).collect::<Vec<_>>(),
        [
            [8., 11.],
            [9., 11.],
            [9., 10.],
            [8., 10.],
            [7., 10.],
            [7., 11.],
            [7., 12.],
            [8., 12.],
            [9., 12.],
            [10., 12.]
        ]
    );
    for initial in 0..8 {
        let mut walk = search(-1, initial, 20., 4);
        let [i, j] = DIRECTIONS[initial as usize];
        assert_eq!(walk.next(), Some([8., 11.]));
        assert_eq!(walk.next(), Some([8. + i as f32, 11. + j as f32]));
        let ring: Vec<_> = walk.take(23).collect();
        let distinct: std::collections::BTreeSet<_> =
            ring.iter().map(|p| p.map(f32::to_bits)).collect();
        assert_eq!(distinct.len(), 23);
        assert_eq!(
            ring[7],
            [
                [10., 12.],
                [10., 9.],
                [9., 9.],
                [6., 9.],
                [6., 10.],
                [6., 13.],
                [7., 13.],
                [10., 13.]
            ][initial as usize]
        );
    }
}

#[test]
fn radius_rejects_corners_but_keeps_the_whole_boundary() {
    assert_eq!(
        search(-1, 1, 1., 100).collect::<Vec<_>>(),
        [[8., 11.], [8., 10.], [7., 11.], [8., 12.], [9., 11.]]
    );
    assert_eq!(search(-1, 2, 0., 8).collect::<Vec<_>>(), [[8., 11.]]);
    assert_eq!(search(-1, 0, 1., 0).count(), 0);
}

#[test]
fn selected_direction_alternates_sides_and_obeys_the_world_limit() {
    assert_eq!(
        search(6, 1, 10_000_000., 1).collect::<Vec<_>>(),
        [
            [8., 11.],
            [8., 12.],
            [8., 10.],
            [8., 13.],
            [8., 9.],
            [8., 14.],
            [8., 8.],
            [8., 15.]
        ]
    );
    assert_eq!(
        search(3, -1, 2., 32).collect::<Vec<_>>(),
        [[8., 11.], [7., 10.], [9., 12.]]
    );
    assert!(Search::new([0.; 3], 8, -1, 4., 10).is_err());
}

#[test]
fn callback_rejection_advances_without_retesting_prior_cells() {
    let mut probes = search(-1, -1, 1., 32);
    let mut visited = Vec::new();
    let found = probes
        .find_placement(
            |points| Ok(points.next().map(|[x, z]| [x, 2., z])),
            |point| {
                visited.push(point);
                Ok(point[2] < 11.)
            },
        )
        .unwrap();
    assert_eq!(found, Some([8., 2., 10.]));
    assert_eq!(visited, [[8., 2., 11.], [9., 2., 11.], [8., 2., 10.]]);
}

#[test]
fn missing_input_is_distinct_from_a_search_without_a_free_point() {
    let mut probes = search(0, -1, 0., 10);
    assert_eq!(
        probes.find_placement(|_| Err(Unsupported), |_| unreachable!()),
        Err(Unsupported)
    );
    assert_eq!(
        probes.find_placement(|_| Ok(None), |_| unreachable!()),
        Ok(None)
    );
    assert_eq!(
        probes.find_placement(|_| Ok(Some([0.; 3])), |_| Err(Unsupported)),
        Err(Unsupported)
    );
}
