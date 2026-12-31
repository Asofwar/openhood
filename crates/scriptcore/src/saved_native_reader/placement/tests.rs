use super::*;

/// One search asked the script about 1260 places and printed a line for each
/// question, before any answer.
#[cfg(native_stubs)]
#[test]
fn a_question_that_waits_for_the_script_is_not_a_refusal() {
    let place = [[0.; 4]; 4];
    allowance::scope(|| {
        assert!(refused_for_good());
        assert_eq!(allowance::answer(1, 2, place), None);
        assert!(!refused_for_good());
        assert!(allowance::ask());
        // Nobody can say more now, so a refusal is final again.
        let _ = allowance::answer(1, 2, place);
        assert!(refused_for_good());
    });
}

/// A lot search of `scout-q` printed 28,000 lines for one object.
#[cfg(native_stubs)]
#[test]
fn a_search_shows_its_first_rejections_and_counts_the_rest() {
    let mut search = Rejected::default();
    let mut lines = 0;
    // What the script and the ground reject has no line of its own.
    for _ in 0..20 {
        search.count("script");
        search.count("material");
    }
    // The search leaves the tally while a script answers, then goes on.
    for _ in 0..2 {
        search.during(|| {
            for _ in 0..50 {
                lines += u32::from(shown("area_surface"));
            }
            shown("area_wall");
        });
        search.count("script");
    }
    assert_eq!(lines, Rejected::SHOWN);
    assert_eq!(
        search.line("object=1"),
        "PLACEMENT_SEARCH object=1 area_surface=100 area_wall=2 material=20 script=22"
    );
    // A single placement test prints each rejection.
    assert!((0..50).all(|_| shown("area_surface")));
}

/// Occupied tiles come first in many searches. They must not hide the others.
#[cfg(native_stubs)]
#[test]
fn a_rule_that_rejects_late_still_has_a_line() {
    Rejected::default().during(|| {
        let first = (0..50).filter(|_| shown("tile_occupied")).count();
        assert_eq!(first, Rejected::SHOWN as usize);
        assert!(shown("subject_no_floor"));
        assert!(!shown("subject_no_floor"));
    });
}

#[cfg(native_stubs)]
#[test]
fn a_place_that_waits_for_the_script_is_not_counted_yet() {
    let mut search = Rejected::default();
    search.during(|| {
        allowance::scope(|| {
            trace_rejected("area_wall", String::new);
            assert_eq!(allowance::answer(1, 2, [[0.; 4]; 4]), None);
            trace_rejected("area_object", String::new);
        });
    });
    assert_eq!(search.line("x"), "PLACEMENT_SEARCH x area_wall=1");
}

#[cfg(native_stubs)]
#[test]
fn rules_past_the_room_of_the_tally_are_counted_together() {
    let names: Vec<&'static str> = (0..Rejected::RULES + 2)
        .map(|rule| &*Box::leak(format!("r{rule:03}").into_boxed_str()))
        .collect();
    let mut inner = Rejected::default();
    for name in &names {
        inner.count(name);
    }
    let mut outer = Rejected::default();
    outer.count("r000");
    outer.absorb(&inner);
    let line = outer.line("x");
    assert!(line.starts_with("PLACEMENT_SEARCH x r000=2 r001=1 "));
    assert!(line.ends_with(" r063=1 other=2"), "{line}");
}

#[cfg(native_stubs)]
#[test]
fn an_object_and_its_flags_get_one_line_a_minute() {
    use std::time::{Duration, Instant};
    let mut written = Written::default();
    let start = Instant::now();
    let at = |seconds| start + Duration::from_secs(seconds);
    assert!(written.due((1, 4), at(0)));
    assert!(!written.due((1, 4), at(59)));
    assert!(written.due((1, 5), at(59)));
    assert!(written.due((2, 4), at(59)));
    // The pause counts from the line, not from the last search.
    assert!(written.due((1, 4), at(60)));
    assert!(written.due((3, 4), at(200)));
    assert_eq!(written.0.len(), 1, "old entries go");
}

#[cfg(native_stubs)]
#[test]
fn unordered_world_points_have_no_floor_or_routable_candidate() {
    use crate::{
        save_resource_scope,
        saved_native_reader::{component_queries, terrain_height, OUTSIDE_WORLD_HEIGHT, READERS},
    };
    with_rider(false, |package| {
        let _scope = save_resource_scope::mount_saved_world(
            std::sync::Arc::new(
                oh_dbpf::Package::from_bytes(oh_dbpf::PackageWriter::new().finish().unwrap())
                    .unwrap(),
            ),
            None,
            None,
        )
        .unwrap();
        for [x, z] in [[f32::NAN, 5.], [3., f32::NEG_INFINITY], [f32::NAN; 2]] {
            let mut tile = [0x55_u8; 12];
            let position = [x, 1., z];
            assert_eq!(
                component_queries::lot_location_at_floor(position, tile.as_mut_ptr().cast(), 2),
                0
            );
            assert_eq!(
                tile,
                [255, 255, 255, 255, 255, 255, 255, 255, 0, 0x55, 0x55, 0x55]
            );
            let y = terrain_height(x, z, true);
            assert_eq!(y, OUTSIDE_WORLD_HEIGHT);
            let unsupported = READERS
                .lock()
                .unwrap()
                .active
                .as_ref()
                .unwrap()
                .unimplemented
                .clone();
            assert!(unsupported.is_empty(), "{unsupported:?}");
            let request = mounted::Request {
                object: 7,
                start: [x, y, z],
                direction: -1,
                initial: -1,
                flags: 0x16,
                lot: Default::default(),
                world_only: false,
                radius: 10_000_000.,
            };
            assert_eq!(
                mounted::find(request, Some(package), |_, _| unreachable!()),
                Ok(None)
            );
        }
    });
}

#[test]
fn slope_retries_are_relative_to_the_last_successful_facing() {
    let mut tried = Vec::new();
    let facing = slope_facing(2, |slot| {
        tried.push(slot);
        Ok(matches!(slot, 3 | 6))
    });
    assert_eq!(tried, [2, 3, 5, 6, 2, 3, 1, 2]);
    assert_eq!(facing, Ok(Some(3)));
}

#[test]
fn slope_keeps_a_good_first_facing_or_rejects_the_entire_point() {
    assert_eq!(
        slope_facing(4, |slot| {
            assert_eq!(slot, 4);
            Ok(true)
        }),
        Ok(Some(4))
    );
    let mut tried = Vec::new();
    assert_eq!(
        slope_facing(6, |slot| {
            tried.push(slot);
            Ok(false)
        }),
        Ok(None)
    );
    assert_eq!(tried, [6, 7, 0, 1, 2, 3, 4, 5]);
    assert_eq!(
        slope_facing(3, |slot| if slot == 6 {
            Err(Unsupported)
        } else {
            Ok(slot == 4)
        }),
        Err(Unsupported)
    );
}

#[test]
fn only_optional_routes_on_blocked_cells_consider_the_floating_catalog_bit() {
    for (routable, flags) in [(true, 0), (false, ROUTABLE), (false, BRIDGES | ROUTABLE)] {
        let mut point = Candidate {
            position: [1., 2., 3.],
            routable,
        };
        point
            .apply_pond_height(flags, || unreachable!(), || unreachable!())
            .unwrap();
        assert_eq!(point.position, [1., 2., 3.]);
    }
    let mut point = Candidate {
        position: [1., 2., 3.],
        routable: false,
    };
    point
        .apply_pond_height(0, || Ok(0x2_0000), || unreachable!())
        .unwrap();
    point
        .apply_pond_height(0, || Ok(0x8_0000), || Ok(None))
        .unwrap();
    assert_eq!(point.position, [1., 2., 3.]);
    point
        .apply_pond_height(0, || Ok(0x8_0000), || Ok(Some(4.)))
        .unwrap();
    assert_eq!(point.position, [1., 4., 3.]);
    assert_eq!(
        point.apply_pond_height(0, || Ok(0x8_0000), || Err(Unsupported)),
        Err(Unsupported)
    );
}

#[test]
fn slope_is_checked_between_routing_and_streets() {
    let probe = |routable| {
        let point = Candidate {
            position: [2., 4., 6.],
            routable,
        };
        point.available(
            ROUTABLE,
            || {
                assert!(routable);
                Ok(false)
            },
            || unreachable!(),
            || unreachable!(),
            || unreachable!(),
            |_| unreachable!(),
        )
    };
    assert_eq!(probe(false), Ok(false));
    assert_eq!(probe(true), Ok(false));
}

#[cfg(native_stubs)]
#[test]
fn mounted_rider_exits_the_occupied_capsule_before_validation() {
    assert_eq!(mounted_probes(false), [[6., 1., 4.], [4., 1., 4.]]);
}

#[cfg(native_stubs)]
#[test]
fn custom_depth_uses_the_water_plane_and_excludes_only_the_requested_bodies() {
    use crate::saved_native_reader::READERS;
    with_rider(true, |package| {
        READERS
            .lock()
            .unwrap()
            .active
            .as_mut()
            .unwrap()
            .routing
            .as_mut()
            .unwrap()
            .sea_level = Some(2.);
        let place = |range, ignored: &[u64]| {
            let request = mounted::Request {
                object: 7,
                start: [5., -80., 5.],
                direction: -1,
                initial: -1,
                flags: depth::CUSTOM | STREETS | SIDEWALKS,
                lot: mounted::LotOptions {
                    ignored: ignored.to_vec(),
                    depth: range,
                    ..Default::default()
                },
                world_only: true,
                radius: 0.,
            };
            mounted::find(request, Some(package), |point, _| {
                assert!(READERS.try_lock().is_ok());
                assert_eq!(point, [5., 2., 5.]);
                Ok(true)
            })
            .map(|hit| hit.map(|p| p.0))
        };
        // The rider's own capsule overlaps the proposed box. Owner 9 is
        // a separate effect, invisible to sight queries but still physical.
        assert_eq!(place([1., 1.25], &[8, (1u64 << 40) | 9]), Ok(None));
        assert_eq!(place([0., 1.], &[8, 9]), Ok(None));
        assert_eq!(place([1., 1.25], &[8, 9]), Ok(Some([5., 2., 5.])));
    });
}

#[cfg(native_stubs)]
#[test]
fn placement_sees_unscripted_models_and_the_centres_of_effect_cubes() {
    assert_eq!(mounted_probes(true), [[4., 1., 6.], [6., 1., 6.]]);
}

#[cfg(native_stubs)]
#[test]
fn rejected_world_points_do_not_require_the_objects_slope_or_collision_data() {
    use crate::saved_native_reader::{footprints::ObjectFootprint, READERS};
    with_rider(true, |package| {
        // A dry probe would need this data even with a working resource provider.
        READERS
            .lock()
            .unwrap()
            .active
            .as_mut()
            .unwrap()
            .footprints
            .insert(8, ObjectFootprint::Unavailable);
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
#[test]
fn a_created_model_is_probed_before_its_first_world_position() {
    probe_created_model(0x14);
}

#[cfg(native_stubs)]
#[test]
fn a_world_collectible_checks_slope_and_retries_a_validator_without_a_route_requirement() {
    probe_created_model(0);
}

#[cfg(native_stubs)]
fn probe_created_model(flags: u32) {
    use crate::{
        clouds, save_resource_scope,
        saved_native_reader::{
            add_object_to_managers, publish_object, stage_object, DETACHED_POSITION, READERS,
        },
    };
    use oh_dbpf::{Package, PackageWriter, Tgi};
    use oh_world::native_objects::appearance::Appearance;

    with_rider(false, |package| {
        let mut writer = PackageWriter::new();
        writer
            .add(
                Tgi {
                    type_id: clouds::SKY_INI_TYPE,
                    group: 0,
                    instance: clouds::ini_instance("LotSettings"),
                },
                b"[WorldObjectPlacement]\nWorldFlatnessTolerance = .125\n",
                false,
            )
            .unwrap();
        let settings = Package::from_bytes(writer.finish().unwrap()).unwrap();
        let _scope = save_resource_scope::mount_saved_world(settings.into(), None, None).unwrap();
        let object = stage_object(
            Tgi {
                type_id: 0,
                group: 0,
                instance: 0,
            },
            None,
            None,
            Some([None; 2]),
            true,
            Appearance {
                model_source: None,
                saved_model_bounds: None,
                bounds_source: None,
                material: Some(0),
                visual: None,
            },
        )
        .unwrap();
        assert!(publish_object(object));
        assert_eq!(
            add_object_to_managers(object.guid, 0, DETACHED_POSITION, [0., 0., 1.]),
            1
        );
        let request = mounted::Request {
            object: object.guid,
            start: [11., -2., 8.],
            direction: -1,
            initial: -1,
            flags,
            lot: mounted::LotOptions {
                room: 0,
                ..Default::default()
            },
            world_only: false,
            radius: 10_000_000.,
        };
        let mut seen = Vec::new();
        let result = mounted::find(request, Some(package), |point, angle| {
            let readers = READERS.try_lock().unwrap();
            let model = readers
                .active
                .as_ref()
                .unwrap()
                .world
                .get(object.handle)
                .unwrap();
            assert_eq!(model.transform.unwrap().position, DETACHED_POSITION);
            seen.push((point, angle));
            Ok(seen.len() == 2)
        })
        .unwrap();
        assert_eq!(result, Some(seen[1]));
        assert_eq!(seen[0].0, [11., 1., 8.]);
        assert_eq!(seen[1].0, [12., 1., 8.]);
        assert_eq!(seen[0].1, seen[1].1);
    });
}

#[cfg(native_stubs)]
pub(super) fn with_rider<T>(obstacles: bool, run: impl FnOnce(&oh_dbpf::Package) -> T) -> T {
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
            || Ok(true),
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
            || Ok(true),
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
            || Ok(true),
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
            |points| Ok(points.next().map(|[x, z]| ([x, 2., z], x - z))),
            |(point, angle)| {
                assert_eq!(angle, point[0] - point[2]);
                visited.push(point);
                Ok((point[2] < 11.).then_some((point, angle)))
            },
        )
        .unwrap();
    assert_eq!(found, Some(([8., 2., 10.], -2.)));
    assert_eq!(visited, [[8., 2., 11.], [9., 2., 11.], [8., 2., 10.]]);
}

#[test]
fn missing_input_is_distinct_from_a_search_without_a_free_point() {
    let mut probes = search(0, -1, 0., 10);
    assert_eq!(
        probes.find_placement::<Pose>(|_| Err(Unsupported), |_| unreachable!()),
        Err(Unsupported)
    );
    assert_eq!(
        probes.find_placement::<Pose>(|_| Ok(None), |_| unreachable!()),
        Ok(None)
    );
    assert_eq!(
        probes.find_placement(|_| Ok(Some(([0.; 3], 0.))), |_| Err(Unsupported)),
        Err(Unsupported)
    );
}

/// Whether a missing shape refuses every route past a point of the world.
#[cfg(native_stubs)]
pub(crate) fn refuses_routes(at: [f32; 2]) -> bool {
    use crate::saved_native_reader::READERS;
    let readers = READERS.lock().unwrap();
    let routing = readers.active.as_ref().unwrap().routing.as_ref().unwrap();
    let found = routing
        .blockers
        .point_overlaps(at, 0.01, true, 0, 0, |_| Ok(true));
    found.is_err()
}

/// The objects of the mounted world that refuse every search near them, because
/// nothing tells where their routing areas are.
#[cfg(native_stubs)]
pub(crate) fn unanswered_areas() -> Vec<u64> {
    use crate::{route_search::world::SavedSearchWorld, saved_native_reader::READERS};
    let package = crate::save_resource_scope::active_package();
    let package = package.unwrap().unwrap();
    let readers = READERS.lock().unwrap();
    let reader = readers.active.as_ref().unwrap();
    let cache = &reader.routes.cache;
    let world = SavedSearchWorld::for_lot_queries(reader, &package, cache, &|_, _| None).unwrap();
    let refused = reader.world.iter().filter(|object| {
        let place = object.location.filter(|place| place.level != i32::MAX);
        place.is_some_and(|place| {
            let areas = world.placement_outlines(object.guid, place.level, 6);
            areas.is_err()
        })
    });
    refused.map(|object| object.guid).collect()
}
