use super::super::super::{
    load_object, release_object, with_route, SavedNativeReader, INVALID_NATIVE_OBJECT, TEST_WORLD,
};
use super::*;
use crate::route_search::goal_adjustment::GoalLocation;
use crate::saved_routes::tests::fixture;
use oh_world::native_objects::{
    NativeObjectState, NativeParent, NativeSpatialComponents, SlotAttachment,
};
use std::collections::HashMap;

fn mount(payloads: Vec<Option<SavedPayload>>) -> SavedNativeReader {
    SavedNativeReader::mount(
        NativeObjects::from_saved([]).unwrap(),
        [],
        payloads,
        59,
        vec![],
        HashMap::new(),
        None,
    )
    .unwrap()
}

fn goal(handle: u32) -> RouteGoal {
    with_route(handle, |route| route.script_goal().unwrap().clone()).unwrap()
}

fn lot(id: u64) -> DestinationShape {
    DestinationShape::Lot { lot_id: id }
}

#[test]
fn copying_owns_separate_goal_lists_even_if_the_original_slot_is_reused() {
    let _guard = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let _world = mount(vec![]);
    assert_eq!(copy(0x2500_0001, true), 0);
    let first = create(8, 9);
    assert!(add(first, 10, 1., Some(None), lot(20)));
    let second = copy(first, false);
    let third = copy(second, true);
    assert_eq!(goal(first), goal(second));
    assert_eq!(goal(first), goal(third));
    clear(second);
    assert!(goal(second).destinations.is_empty());
    release_object(first, 0x25);
    assert_eq!(copy(first, true), 0);
    let reused = create(11, 9);
    clear(reused);
    assert_eq!(goal(third).destinations[0].shape, lot(20));
    assert!(goal(reused).destinations.is_empty());
}

#[test]
fn substitution_retains_the_recipient_and_rebuilds_its_goal_list() {
    use crate::saved_native_reader::route_lists::{insert, substitute};
    let _guard = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let _world = mount(vec![]);
    let src = create(1, 0x101);
    let dst = create(2, 0x102);
    assert!(add(src, 10, 1., Some(None), lot(53)));
    assert!(add(dst, 20, 1., Some(None), lot(54)));
    assert!(substitute(dst, src));
    assert!(substitute(dst, dst));
    assert!(!substitute(dst, u32::MAX));
    insert(dst, 0, src);
    clear(src);
    assert_eq!(goal(dst).destinations[0].shape, lot(53));
    assert_eq!(
        with_route(dst, |r| (r.follower(), r.plan_state().path_type)),
        Some((2, 0x102))
    );
    with_route(dst, |r| r.group.route_members = true).unwrap();
    assert!(!substitute(dst, src));
    assert!(substitute(dst, dst));
}

#[test]
fn script_slots_are_reused_without_becoming_save_ordinals_or_reviving_handles() {
    let _fixture = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let world = mount(vec![]);
    assert_eq!(create(0, 1234), 0);
    let first = create(0x10003, 1234);
    assert_eq!(first >> 24, 0x25);
    assert_eq!(with_route(first, |route| route.follower()), Some(0x10003));
    assert_eq!(with_route(first, |route| route.goal_ordinal()), Some(None));
    clear(first);
    assert!(goal(first).destinations.is_empty());
    assert_eq!(load_object(world.handle(), 0), INVALID_NATIVE_OBJECT);
    release_object(first, 0x20);
    assert_eq!(
        with_route(first, |route| route.goal_ordinal()),
        Some(Some(0))
    );
    release_object(first, 0x25);
    assert!(!add(first, 17, 1.0, Some(None), lot(12)));
    let next = create(7, 5);
    assert_ne!(next, first);
    clear(first);
    assert_eq!(with_route(next, |route| route.goal_ordinal()), Some(None));
    clear(next);
    assert_eq!(
        with_route(next, |route| route.goal_ordinal()),
        Some(Some(0))
    );
    assert_eq!(goal(next).trailing_objects, [0, 7]);
    drop(world);
    assert_eq!(create(7, 0), 0);
}

#[test]
fn appending_preserves_order_duplicates_and_the_seven_score_channels() {
    let _fixture = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let _world = mount(vec![]);
    let handle = create(17, 0);
    let point = DestinationShape::Point {
        position: [10.0, 9.0, -5.0],
        direction: [2.0, 0.5, 3.0],
    };
    assert!(!add(handle, 1, 0.0, None, lot(5)));
    assert!(add(handle, 3, -1.5, Some(None), lot(0)));
    assert!(add(handle, 3, -1.5, Some(Some(vec![4.0, -2.0])), lot(0)));
    assert!(add(
        handle,
        8,
        2.0,
        Some(Some(vec![1., 2., 3., 4., 5., 6., 7., 8.])),
        point.clone()
    ));
    let radial = radial(124);
    assert!(add(handle, 13, 0.25, Some(Some(vec![])), radial.clone()));
    let list = goal(handle).destinations;
    assert_eq!(list.len(), 4);
    assert_eq!(list[0].shape, lot(0));
    assert_eq!(list[0].score_function_weights, [0.0; 7]);
    assert_eq!(list[1].shape, lot(0));
    assert_eq!(list[1].tag, 3);
    assert_eq!(list[1].weight, -1.5);
    assert_eq!(
        list[1].score_function_weights,
        [4., -2., 0., 0., 0., 0., 0.]
    );
    assert_eq!(list[2].shape, point);
    assert_eq!(list[2].score_function_weights, [1., 2., 3., 4., 5., 6., 7.]);
    assert_eq!(list[3].shape, radial);
    assert_eq!(list[3].score_function_weights, [0.0; 7]);
}

#[test]
fn setting_rooms_replaces_the_shared_restrictions_and_clearing_only_removes_targets() {
    let _fixture = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let original = Arc::new(RouteGoal {
        destination_version: 4,
        destinations: vec![],
        trailing_word: 2,
        trailing_objects: [11, 123],
        trailing_values: vec![f32::from_bits(9)],
    });
    let make_route = || {
        Some(SavedPayload::Route(
            Box::new(fixture(Some(Arc::clone(&original)))).into(),
        ))
    };
    let world = mount(vec![make_route(), make_route()]);
    let a = load_object(world.handle(), 0);
    let b = load_object(world.handle(), 1);
    let cache = |value: Option<GoalLocation>| {
        let mut readers = READERS.lock().unwrap();
        let cache = readers
            .active
            .as_mut()
            .unwrap()
            .routes
            .goal_locations
            .get_mut();
        match value {
            Some(value) => cache.insert(17, value),
            None => cache.get(&17).cloned(),
        }
    };
    cache(Some(GoalLocation::from_goal(&original)));
    set_rooms(a, 72, Some(Some(vec![-1, 31, 31])), 6);
    assert_eq!(cache(None), None);
    assert!(add(b, 17, 1.0, Some(None), lot(12)));
    assert_eq!(goal(a).destinations.len(), 1);
    let changed = GoalLocation::from_goal(&goal(b));
    cache(Some(changed.clone()));
    clear(a);
    assert_eq!(cache(None), Some(changed));
    let list = goal(b);
    assert!(list.destinations.is_empty());
    assert_eq!(list.trailing_objects, [72, 123]);
    assert_eq!(list.trailing_word, 6);
    assert_eq!(
        list.trailing_values
            .iter()
            .map(|room| room.to_bits() as i32)
            .collect::<Vec<_>>(),
        [-1, 31, 31]
    );
    set_rooms(b, 33, Some(Some(vec![])), 0);
    assert_eq!(goal(a).trailing_word, 6);
    assert_eq!(goal(a).trailing_objects, [33, 123]);
    assert!(goal(a).trailing_values.is_empty());
    set_rooms(a, 44, Some(Some(vec![8])), 1);
    set_rooms(a, 0, Some(None), 2);
    release_object(a, 0x25);
    let reloaded = goal(load_object(world.handle(), 0));
    assert_eq!(reloaded.trailing_word, 1);
    assert!(reloaded.trailing_values.is_empty());
    assert_eq!(reloaded.trailing_objects, [0, 123]);
}

#[test]
fn a_slot_goal_captures_the_current_follower_and_preserves_hash_weight_pairs() {
    let _fixture = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let _world = mount(vec![]);
    let handle = create(42, 0);
    // The list captures the original follower, the new slot goal its replacement.
    clear(handle);
    with_route(handle, |route| route.set_follower(0x1234_5678_9876_5432)).unwrap();
    let input = |weights| SlotArray {
        target: 0x8899_AABB_CCDD_EEFF,
        slot_type: 0x2120,
        snap: true,
        hashes: Some(vec![0xFFFF_0000, 0, 0xFFFF_0000]),
        weights: Some(weights),
    };
    assert!(add_slots(
        handle,
        27,
        -0.5,
        Some(Some(vec![5., 7.])),
        input(Some(vec![3., 0., -4.]))
    ));
    for weights in [None, Some(vec![]), Some(vec![3., 4.]), Some(vec![2.; 4])] {
        assert!(add_slots(handle, 28, 0., Some(None), input(weights)));
    }
    let list = goal(handle);
    assert_eq!(list.trailing_objects[1], 42);
    assert_eq!(list.destinations.len(), 5);
    let first = &list.destinations[0];
    assert_eq!((first.tag, first.weight), (27, -0.5));
    assert_eq!(first.score_function_weights, [5., 7., 0., 0., 0., 0., 0.]);
    for (index, destination) in list.destinations.iter().enumerate() {
        let [a, b, c] = if index == 0 { [3., 0., -4.] } else { [1.; 3] };
        assert_eq!(
            destination.shape,
            DestinationShape::SlotArray {
                object_fields: [0x1234_5678_9876_5432, 0x8899_AABB_CCDD_EEFF],
                slot_type: 0x2120,
                flag: true,
                slots: vec![(0xFFFF_0000, a), (0, b), (0xFFFF_0000, c)]
            }
        );
    }
}

#[test]
fn missing_or_empty_slot_hashes_do_not_create_a_goal() {
    let _fixture = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let _world = mount(vec![]);
    let handle = create(27, 0);
    let input = |hashes| SlotArray {
        target: 0,
        slot_type: 0,
        snap: false,
        hashes,
        weights: Some(None),
    };
    for hashes in [None, Some(vec![])] {
        assert!(!add_slots(handle, 0, 1., Some(None), input(hashes)));
        assert_eq!(with_route(handle, |route| route.goal_ordinal()), Some(None));
    }
    assert!(!add_slots(
        u32::MAX,
        0,
        1.,
        Some(None),
        input(Some(vec![9]))
    ));
    assert!(add_slots(handle, 0, 1., Some(None), input(Some(vec![9]))));
    assert_eq!(
        goal(handle).destinations[0].shape,
        DestinationShape::SlotArray {
            object_fields: [27, 0],
            slot_type: 0,
            flag: false,
            slots: vec![(9, 1.)]
        }
    );
}

fn placed(guid: u64, transform: NativeTransform) -> NativeObjectState {
    NativeObjectState {
        guid,
        group: 59,
        group_origin: [0.0; 3],
        group_heading: 0.0,
        destination_frame: Some(Default::default()),
        spatial: NativeSpatialComponents {
            slots: true,
            ..Default::default()
        },
        sacs: false,
        audio: false,
        lighting_dimmer: None,
        catalog: None,
        preset: None,
        visual: None,
        slot_resource: None,
        managed_record: None,
        location: None,
        transform: Some(transform),
    }
}

fn radial(target_id: u64) -> DestinationShape {
    DestinationShape::Radial {
        target_id,
        center_point: [12.0, 5.0, -10.0],
        cone_vector: [2.0, 0.0, 0.0],
        facing_preference: 7,
        cone_angle_radians: 1.3,
        preferred_spacing: 2.1,
        min_radius: 4.0,
        max_radius: 12.0,
        preferred_radius: 6.0,
        vertical_raycast_offset: 1.0,
    }
}

#[test]
fn radial_center_is_a_point_but_cone_is_an_unscaled_direction_in_the_target_frame() {
    let _fixture = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let half = std::f32::consts::FRAC_1_SQRT_2;
    let target = NativeTransform {
        position: [10.0, 4.0, -6.0],
        rotation: [0.0, half, 0.0, half],
        parent: None,
    };
    let objects = NativeObjects::from_saved([placed(123, target)]).unwrap();
    let _world =
        SavedNativeReader::mount(objects, [], vec![], 59, vec![], HashMap::new(), None).unwrap();
    let handle = create(19, 0);
    assert!(add(handle, 5, 1.0, Some(None), radial(123)));
    let DestinationShape::Radial {
        target_id,
        center_point: center,
        cone_vector: cone,
        ..
    } = goal(handle).destinations[0].shape
    else {
        panic!("expected a radial destination");
    };
    assert_eq!(target_id, 123);
    for (got, expected) in center.into_iter().chain(cone).zip([4., 1., 2., 0., 0., 2.]) {
        assert!((got - expected).abs() < 0.00001, "{got} vs {expected}");
    }
}

/// Food on a plate, on a table: both were created during play.
#[test]
fn a_radial_goal_is_stored_in_the_frame_of_a_target_that_stands_in_a_slot() {
    let _fixture = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let at = |position| NativeTransform {
        position,
        rotation: [0.0, 0.0, 0.0, 1.0],
        parent: None,
    };
    let mut objects = NativeObjects::from_saved([placed(1, at([10.0, 4.0, -6.0]))]).unwrap();
    let frame = [
        [1.0, 0.0, 0.0, 0.5],
        [0.0, 1.0, 0.0, 0.25],
        [0.0, 0.0, 1.0, 0.0],
    ];
    for (guid, holder) in [(2, 1), (3, 2)] {
        objects.insert_dynamic(placed(guid, at([0.0; 3]))).unwrap();
        let parent = NativeParent {
            guid: holder,
            slot_hash: 7,
            flags: [1, 0],
        };
        assert_eq!(
            objects.attach_to_slot(guid, parent, frame, true),
            Some(SlotAttachment::Attached)
        );
    }
    let _world =
        SavedNativeReader::mount(objects, [], vec![], 59, vec![], HashMap::new(), None).unwrap();
    let handle = create(19, 0);
    assert!(add(handle, 5, 1.0, Some(None), radial(3)));
    let DestinationShape::Radial { center_point, .. } = goal(handle).destinations[0].shape else {
        panic!("expected a radial destination");
    };
    assert_eq!(center_point, [1.0, 0.5, -4.0]);
}

/// The slot of the holder has no known frame, so the goal has no frame either.
#[test]
fn a_radial_goal_around_a_target_without_a_readable_pose_is_refused() {
    let _fixture = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let at = |parent| NativeTransform {
        position: [1.0, 2.0, 3.0],
        rotation: [0.0, 0.0, 0.0, 1.0],
        parent,
    };
    let holder = NativeParent {
        guid: 1,
        slot_hash: 7,
        flags: [1, 0],
    };
    let objects =
        NativeObjects::from_saved([placed(1, at(None)), placed(2, at(Some(holder)))]).unwrap();
    let world =
        SavedNativeReader::mount(objects, [], vec![], 59, vec![], HashMap::new(), None).unwrap();
    let handle = create(19, 0);
    assert!(
        add(handle, 5, 1.0, Some(None), radial(99)),
        "no such object"
    );
    assert!(!add(handle, 5, 1.0, Some(None), radial(2)));
    assert_eq!(goal(handle).destinations.len(), 1);
    let refused = world.unsupported_calls().unwrap();
    assert_eq!(refused.get(ADD_RADIAL), Some(&1));
}

#[test]
fn inverse_rotation_keeps_the_last_bit_of_the_reciprocal_estimate() {
    let pose = NativeTransform {
        position: [0.0; 3],
        rotation: [0.0, 0.008, 0.0, 0.999968],
        parent: None,
    };
    let vector = [51.625, 0.0, 19.125];
    let (center, axis) = local_radial(pose, vector, vector);
    assert_eq!(center, axis);
    // The reciprocal seed varies by processor. For the SSE seed just
    // below one, division would round the final component one ULP higher.
    match reciprocal::estimate(1.0).to_bits() {
        0x3f7f_f000 => assert_eq!(axis[2].to_bits(), 0x419f_9694),
        0x3f80_0000 => assert_eq!(axis[2].to_bits(), 0x419f_9695),
        _ => assert!((axis[2] - 19.948525).abs() < 0.00001),
    }
}

#[test]
fn exhausted_handle_ids_are_reported_instead_of_returning_a_silent_zero() {
    use super::super::super::READER_SLOT_MASK;
    let _fixture = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let _world = mount(vec![]);
    let saved = std::mem::replace(
        &mut READERS.lock().unwrap().last_object_slot,
        READER_SLOT_MASK,
    );
    assert_eq!(create(5, 1), 0);
    let reported = {
        let mut readers = READERS.lock().unwrap();
        readers.last_object_slot = saved;
        readers
            .active
            .as_ref()
            .unwrap()
            .unimplemented
            .get("Route_CreateRoute")
            .copied()
    };
    assert_eq!(reported, Some(1));
}
