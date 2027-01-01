//! Spatial counts use the same hit geometry as array queries, but need
//! only membership and must not see pending simulator additions.

use super::*;

#[test]
fn counts_do_not_depend_on_the_order_of_proven_hits() {
    let mut hits = QueryCandidates {
        kind: QueryKind::Count,
        ..Default::default()
    };
    hits.add_range_matches([
        (1, Some(true), true, None),
        (2, Some(true), true, Some(IndexNode(vec![0]))),
        (3, Some(true), false, None),
        (4, Some(false), true, None),
        (5, None, true, None),
        (1, Some(true), true, None),
    ]);
    assert_eq!(hits.confirmed, [1, 2, 1]);
    assert_eq!(hits.uncertain, [5]);
}

#[test]
fn a_cache_mismatch_names_the_first_object_that_differs() {
    let answer = |confirmed: &[u64], uncertain: &[u64]| QueryCandidates {
        confirmed: confirmed.to_vec(),
        uncertain: uncertain.to_vec(),
        ..Default::default()
    };
    let first = |cached, reference| {
        let line = cache_difference(&cached, &reference)?;
        Some(line.split_once(',').unwrap().0.to_owned())
    };
    assert_eq!(first(answer(&[1, 2], &[3]), answer(&[1, 2], &[3])), None);
    // The same objects in another order differ too.
    assert_eq!(
        first(answer(&[1, 2, 3], &[]), answer(&[1, 3, 2], &[])).as_deref(),
        Some("first=confirmed[1] cached=0000000000000002 reference=0000000000000003")
    );
    assert_eq!(
        first(answer(&[1], &[]), answer(&[1], &[0xA])).as_deref(),
        Some("first=uncertain[0] cached=none reference=000000000000000A")
    );
}

#[test]
fn range_queries_skip_hidden_unresolved_bodies_even_after_cache_warmup() {
    use oh_world::native_objects::appearance::Appearance;

    let _fixture = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let center = [14., 1., 6.];
    let model = NativeSpatialComponents {
        model: true,
        physics_visible_for_los: Some(true),
        query_visible: true,
        ..Default::default()
    };
    let mut world = NativeObjects::from_saved([placed(7, center, model, None)]).unwrap();
    let mut created = placed(9, center, model, None);
    created.managed_record = None;
    world.insert_dynamic(created).unwrap();
    for guid in [7, 9] {
        world.restore_appearance(guid, Appearance::from_catalog(true, true));
    }
    let reader = mount(world, HashMap::new());
    READERS
        .lock()
        .unwrap()
        .active
        .as_mut()
        .unwrap()
        .dynamic
        .insert(
            9,
            DynamicObject {
                manager: Some(GLOBAL),
                manager_order: 1,
                published: true,
                ..Default::default()
            },
        );
    crate::simulator_table::install(
        SimulatorTables::after_pending_adds(reader.handle(), &[7, 9]).unwrap(),
    );
    let check = |expected: &[u64]| {
        let (reference, _) = ranged(center, 3.5);
        assert!(reference.confirmed.is_empty());
        assert_eq!(reference.uncertain, expected);
        for kind in [QueryKind::Collect, QueryKind::Count] {
            let result = range_query_candidates(center, 3.5, kind).unwrap();
            assert!(result.confirmed.is_empty());
            assert_eq!(result.uncertain, expected);
        }
    };
    // Both models lack readable bounds. Only their own visibility gate
    // can rule them out here, independently of footprint registration.
    check(&[7, 9]);
    set_object_hidden(9, u32::MAX);
    check(&[7]);
    set_object_hidden(7, 4);
    check(&[]);
    set_object_hidden(9, 2);
    check(&[9]);
    set_object_hidden(7, 0);
    check(&[7, 9]);
}

#[test]
fn a_created_model_without_physics_never_has_a_range_record() {
    use oh_world::native_objects::appearance::Appearance;

    let _fixture = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let center = [14., 1., 6.];
    // No readable bounds: only the missing Physics component rules it out.
    let mut created = placed(
        9,
        center,
        NativeSpatialComponents {
            model: true,
            query_visible: true,
            ..Default::default()
        },
        None,
    );
    created.managed_record = None;
    let mut world = NativeObjects::from_saved([]).unwrap();
    world.insert_dynamic(created).unwrap();
    world.restore_appearance(9, Appearance::from_catalog(true, true));
    let reader = mount(world, HashMap::new());
    READERS
        .lock()
        .unwrap()
        .active
        .as_mut()
        .unwrap()
        .dynamic
        .insert(
            9,
            DynamicObject {
                manager: Some(GLOBAL),
                manager_order: 1,
                published: true,
                ..Default::default()
            },
        );
    crate::simulator_table::install(
        SimulatorTables::after_pending_adds(reader.handle(), &[9]).unwrap(),
    );
    let (reference, _) = ranged(center, 3.5);
    assert!(reference.confirmed.is_empty());
    assert!(reference.uncertain.is_empty());
}

#[test]
fn a_hidden_unknown_hit_cannot_change_the_order_of_a_known_hit() {
    let mut hits = QueryCandidates::default();
    hits.add_range_matches([(1, Some(true), true, None), (2, None, false, None)]);
    assert_eq!(hits.confirmed, [1]);
    assert!(hits.uncertain.is_empty());
}

#[test]
fn single_registration_prepares_a_created_sim_for_its_first_position() -> anyhow::Result<()> {
    use oh_world::native_objects::appearance::Appearance;

    let _fixture = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mounted = mount(NativeObjects::from_saved([])?, HashMap::new());
    let actor = stage_object(
        Tgi {
            type_id: oh_formats::types::OBJD,
            group: 0,
            instance: 17,
        },
        None,
        None,
        None,
        true,
        Appearance::from_catalog(true, true),
    )?;
    let guid = actor.guid;
    {
        let mut readers = READERS.lock().unwrap();
        let reader = readers.active.as_mut().unwrap();
        reader.routing = Some(crate::saved_world_routing::routing_fixture(0, false));
        assert!(reader.world.configure_dynamic_sim(
            actor.handle,
            NativeSpatialComponents {
                sim: true,
                model: true,
                physics_visible_for_los: Some(true),
                query_visible: true,
                ..Default::default()
            },
            true
        ));
        assert!(reader.world.set_dynamic_location_flags(actor.handle, 0x80));
    }
    scene_entry::configure(
        actor,
        scene_entry::Receivers {
            realtime: false,
            sim_pose: true,
            physics: true,
            audio: false,
            effect: false,
            tree: false,
            allow_hiding: true,
            model_flags: 0,
            lite: None,
            stays_afar: false,
        },
    )?;
    assert_eq!(set_human_spatial(guid), 1);
    assert!(publish_object(actor));
    set_object_rotation(guid, 0.75);
    let facing = object_forward(guid);
    let nearby = || ranged([0.; 3], 1.).0.confirmed;
    assert_eq!(object_manager_id(guid), 0);
    assert!(nearby().is_empty());
    add_object_to_manager(0);
    add_object_to_manager(guid);
    assert_eq!(object_manager_id(guid), GLOBAL);
    assert_eq!(object_position(guid), DETACHED_POSITION);
    assert_eq!(object_forward(guid), facing);
    assert_eq!(with_object(guid, |o| o.location.unwrap().flags), Some(0x90));
    assert!(nearby().is_empty());

    set_object_position(guid, [0.; 3]);
    assert_eq!(object_position(guid), [0.; 3]);
    assert_eq!(object_forward(guid), facing);
    assert_eq!(with_object(guid, |o| o.location.unwrap().flags), Some(0x10));
    assert_eq!(nearby(), [guid]);
    add_object_to_manager(guid);
    {
        let mut readers = READERS.lock().unwrap();
        let reader = readers.active.as_mut().unwrap();
        reader.world.advance_material_blends(0.);
        assert!(scene_entry::visible(reader, guid));
        assert!(reader.dynamic[&guid].audio_active);
        assert_eq!(reader.manager_adds, 1);
        assert_eq!(reader.spatial_guids, [guid]);
    }
    remove_object_from_manager(guid);
    assert!(nearby().is_empty());
    add_object_to_manager(guid);
    assert_eq!(object_manager_id(guid), GLOBAL);
    assert_eq!(object_position(guid), [0.; 3]);
    assert_eq!(nearby(), [guid]);
    assert!(mounted.unsupported_calls()?.is_empty());
    Ok(())
}

#[test]
fn created_models_join_the_range_index_in_manager_order() {
    use oh_world::native_objects::appearance::Appearance;

    let _fixture = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let center = [710., 1., 704.];
    let model = NativeSpatialComponents {
        model: true,
        physics_visible_for_los: Some(false),
        query_visible: true,
        ..Default::default()
    };
    let mut world = NativeObjects::from_saved([]).unwrap();
    for guid in [9, 12] {
        let mut created = placed(guid, center, model, None);
        created.managed_record = None;
        created.visual = Some(Tgi {
            type_id: oh_formats::types::VPXY,
            group: 0,
            instance: 0,
        });
        world.insert_dynamic(created).unwrap();
        world.restore_appearance(guid, Appearance::from_catalog(true, true));
    }
    let reader = mount(world, HashMap::new());
    {
        let mut readers = READERS.lock().unwrap();
        let loaded = readers.active.as_mut().unwrap();
        for guid in [9, 12] {
            loaded.dynamic.insert(
                guid,
                DynamicObject {
                    has_transform: true,
                    published: true,
                    ..Default::default()
                },
            );
        }
    }
    crate::simulator_table::install(
        SimulatorTables::after_pending_adds(reader.handle(), &[9, 12]).unwrap(),
    );
    let check = |expected: &[u64]| {
        let (raw, _) = ranged(center, 2.);
        assert_eq!(raw.confirmed, expected);
        assert!(raw.uncertain.is_empty());
        let collected = range_query_candidates(center, 2., QueryKind::Collect).unwrap();
        assert_eq!(collected.confirmed, expected);
        let count = range_query_candidates(center, 2., QueryKind::Count).unwrap();
        assert_eq!(count.confirmed.len(), expected.len());
        assert!(count.uncertain.is_empty());
    };
    check(&[]);
    assert_eq!(add_object_to_managers(9, GLOBAL, center, [0., 0., 1.]), 1);
    check(&[9]);
    assert_eq!(add_object_to_managers(12, GLOBAL, center, [0., 0., 1.]), 1);
    check(&[12, 9]);
    set_object_hidden(12, u32::MAX);
    check(&[9]);
    set_object_hidden(12, 0);
    check(&[12, 9]);
    set_object_rotation(9, 0.25);
    check(&[9, 12]);
    assert!(ranged([713., 1., 704.], 1.).0.confirmed.is_empty());
    remove_object_from_manager(9);
    check(&[12]);
    assert_eq!(destroy_dynamic(9), Some(true));
    assert_eq!(destroy_dynamic(12), Some(true));
    check(&[]);
    assert!(READERS
        .lock()
        .unwrap()
        .active
        .as_ref()
        .unwrap()
        .spatial_guids
        .is_empty());
}

/// Build mode splits every group of trees on the lot into new objects.
#[test]
fn created_trees_join_the_range_index() {
    let _fixture = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let center = [710., 1., 704.];
    let tree = NativeSpatialComponents {
        tree: true,
        physics_visible_for_los: Some(false),
        query_visible: true,
        ..Default::default()
    };
    let mut world = NativeObjects::from_saved([]).unwrap();
    let mut created = placed(9, center, tree, None);
    created.managed_record = None;
    world.insert_dynamic(created).unwrap();
    let reader = mount(world, HashMap::new());
    READERS
        .lock()
        .unwrap()
        .active
        .as_mut()
        .unwrap()
        .dynamic
        .insert(
            9,
            DynamicObject {
                has_transform: true,
                published: true,
                ..Default::default()
            },
        );
    crate::simulator_table::install(
        SimulatorTables::after_pending_adds(reader.handle(), &[9]).unwrap(),
    );
    assert_eq!(add_object_to_managers(9, GLOBAL, center, [0., 0., 1.]), 1);
    assert_eq!(confirmed_near(center), Some(vec![9]));
    assert_eq!(confirmed_near([713., 1., 704.]), Some(vec![]));
    remove_object_from_manager(9);
    assert_eq!(confirmed_near(center), Some(vec![]));
}

#[test]
fn range_counts_update_membership_after_the_spatial_cache_is_built() {
    let _fixture = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let shown = NativeSpatialComponents {
        physics_visible_for_los: Some(true),
        query_visible: true,
        tree: true,
        ..Default::default()
    };
    let hidden = NativeSpatialComponents {
        query_visible: false,
        ..shown
    };
    let centre = [22., 2., 21.];
    let world = NativeObjects::from_saved([
        placed(1, centre, shown, None),
        placed(2, [25.5, 2., 21.], shown, None),
        placed(3, [22., 2., 23.], shown, None),
        placed(4, [22., 2., 25.], shown, None),
        placed(5, centre, hidden, None),
    ])
    .unwrap();
    let reader = mount(world, HashMap::new());
    let handle = reader.handle();
    let mut value = 0u8;
    let token = std::ptr::from_mut(&mut value).cast();
    let published = |radius| {
        let candidates = range_query_candidates(centre, radius, QueryKind::Count).unwrap();
        assert!(candidates.uncertain.is_empty());
        candidates.confirmed
    };
    assert!(published(3.5).is_empty());
    let mut tables = SimulatorTables::after_pending_adds(handle, &[1, 2, 4, 5]).unwrap();
    tables.add_created(3).unwrap();
    crate::simulator_table::install(tables);
    assert_eq!(published(3.5), [1, 2]);
    assert_eq!(published(3.49), [1]);
    assert_eq!(published(0.), [1]);
    let collected = range_query_candidates(centre, 3.5, QueryKind::Collect).unwrap();
    assert!(collected.confirmed.contains(&3) || collected.uncertain.contains(&3));
    crate::simulator_table::with(handle, |tables| {
        tables.destroy(1);
        tables.destroy(2);
    })
    .unwrap();
    assert_eq!(count_in_range(token, centre, 3.5), 0);
    assert!(published(3.5).is_empty());
    crate::simulator_table::install(SimulatorTables::after_pending_adds(handle, &[3]).unwrap());
    assert_eq!(published(3.5), [3]);
    assert_eq!(count_in_range(token, centre, -1.), 0);
    assert_eq!(count_in_range(std::ptr::null_mut(), centre, 3.5), 0);
}

/// A failed replan leaves `Route.GetDestPoint` with the managed default
/// `Vector3.Invalid` (all `+inf`), which the obstructed destination
/// interrupt then pushes Sims around. Every record with a finite centre is
/// at an infinite squared distance, so the query finds nothing.
#[test]
fn an_infinite_centre_reaches_no_record_with_a_finite_centre() {
    let _fixture = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let shown = NativeSpatialComponents {
        physics_visible_for_los: Some(true),
        query_visible: true,
        tree: true,
        ..Default::default()
    };
    let world = NativeObjects::from_saved([
        placed(1, [22., 2., 21.], shown, None),
        placed(2, [25.5, 2., 21.], shown, None),
    ])
    .unwrap();
    let reader = mount(world, HashMap::new());
    let handle = reader.handle();
    crate::simulator_table::install(SimulatorTables::after_pending_adds(handle, &[1, 2]).unwrap());
    let found = |centre: [f32; 3], radius: f32, kind| {
        range_query_candidates(centre, radius, kind)
            .map(|candidates| (candidates.confirmed, candidates.uncertain))
    };
    let none = Some((vec![], vec![]));
    let inf = f32::INFINITY;
    for kind in [QueryKind::Collect, QueryKind::Count] {
        assert_eq!(found([22., 2., 21.], 0.6, kind), Some((vec![1], vec![])));
        for centre in [[inf; 3], [-inf, 2., 21.], [22., inf, 21.], [inf, -inf, inf]] {
            assert_eq!(found(centre, 0.6, kind), none, "{centre:?}");
            assert_eq!(found(centre, 0., kind), none, "{centre:?}");
        }
        // A NaN centre, an infinite radius or one whose square overflows
        // were not studied and stay refused.
        assert_eq!(found([f32::NAN, 2., 21.], 0.6, kind), None);
        assert_eq!(found([inf; 3], inf, kind), None);
        assert_eq!(found([inf; 3], 1e20, kind), None);
        assert_eq!(found([inf; 3], -1., kind), None);
    }
}

#[test]
fn slot_children_take_the_pose_their_manager_load_leaves() {
    use oh_world::native_objects::appearance::Appearance;

    let _fixture = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let model = NativeSpatialComponents {
        model: true,
        physics_visible_for_los: Some(true),
        query_visible: true,
        ..Default::default()
    };
    let bare = NativeSpatialComponents::default();
    let in_group = |mut object: NativeObjectState, group| {
        object.group = group;
        object.visual = object.spatial.model.then_some(Tgi {
            type_id: oh_formats::types::VPXY,
            group: 0,
            instance: 0,
        });
        object
    };
    // Placements keep the manager load order: lot 99, lot 98, then the
    // global group. The slot lifts its child by one metre.
    let frame = [[1., 0., 0., 0.], [0., 1., 0., 1.], [0., 0., 1., 0.]];
    let mut world = NativeObjects::from_saved_with_slots(
        [
            in_group(placed(0x30, [710., 1., 710.], bare, None), LOTS[0]),
            in_group(placed(0x32, [0., 0., -2.], model, Some(0x30)), LOTS[0]),
            in_group(placed(0x41, [720., 1., 720.], model, Some(0x40)), LOTS[1]),
            in_group(placed(0x31, [0., 0., 2.], model, Some(0x30)), GLOBAL),
            in_group(placed(0x40, [10., 0., 10.], bare, None), GLOBAL),
        ],
        [((0x30, 1), frame), ((0x40, 1), frame)],
    )
    .unwrap();
    for guid in [0x31, 0x32, 0x41] {
        world.restore_appearance(guid, Appearance::from_catalog(true, true));
    }
    let reader = mount(world, HashMap::new());
    crate::simulator_table::install(
        SimulatorTables::after_pending_adds(reader.handle(), &[0x30, 0x31, 0x32, 0x40, 0x41])
            .unwrap(),
    );
    let found = |centre: [f32; 3]| {
        let (reference, _) = ranged(centre, 0.1);
        assert!(reference.uncertain.is_empty(), "{centre:?}");
        let collected = range_query_candidates(centre, 0.1, QueryKind::Collect).unwrap();
        let counted = range_query_candidates(centre, 0.1, QueryKind::Count).unwrap();
        assert_eq!(collected.confirmed, reference.confirmed, "{centre:?}");
        assert_eq!(counted.confirmed, reference.confirmed, "{centre:?}");
        assert!(collected.uncertain.is_empty() && counted.uncertain.is_empty());
        reference.confirmed
    };
    // Same group: parent world, slot frame, then the local pose.
    assert_eq!(found([710., 2.5, 708.]), [0x32]);
    // The parent's lot loads before the global group, so the link holds.
    assert_eq!(found([710., 2.5, 712.]), [0x31]);
    // The parent loads with a later manager: the link is skipped and the
    // box stands at the saved local pose.
    assert_eq!(found([720., 1.5, 720.]), [0x41]);
    assert!(found([730., 2.5, 730.]).is_empty());
}

#[test]
fn a_runtime_link_across_groups_follows_the_attached_pose() {
    use oh_world::native_objects::{appearance::Appearance, NativeParent, SlotAttachment};

    let _fixture = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let model = NativeSpatialComponents {
        model: true,
        physics_visible_for_los: Some(true),
        query_visible: true,
        ..Default::default()
    };
    let holder = NativeSpatialComponents {
        slots: true,
        ..Default::default()
    };
    let mut child = placed(0x51, [740., 1., 740.], model, None);
    child.group = LOTS[0];
    child.visual = Some(Tgi {
        type_id: oh_formats::types::VPXY,
        group: 0,
        instance: 0,
    });
    // The holder's global group loads after the child's lot.
    let mut world =
        NativeObjects::from_saved([child, placed(0x50, [760., 0., 760.], holder, None)]).unwrap();
    world.restore_appearance(0x51, Appearance::from_catalog(true, true));
    let parent = NativeParent {
        guid: 0x50,
        slot_hash: 1,
        flags: [0, 0],
    };
    let local = |z| NativeTransform {
        position: [0., 0., z],
        rotation: [0., 0., 0., 1.],
        parent: Some(parent),
    };
    // The slot lifts its child by one metre.
    let frame = [[1., 0., 0., 0.], [0., 1., 0., 1.], [0., 0., 1., 0.]];
    assert_eq!(
        world.attach_with_offset(0x51, local(2.), frame, false),
        Some(SlotAttachment::Attached)
    );
    let reader = mount(world, HashMap::new());
    crate::simulator_table::install(
        SimulatorTables::after_pending_adds(reader.handle(), &[0x50, 0x51]).unwrap(),
    );
    let found = |centre: [f32; 3]| {
        let (reference, _) = ranged(centre, 0.1);
        assert!(reference.uncertain.is_empty(), "{centre:?}");
        let collected = range_query_candidates(centre, 0.1, QueryKind::Collect).unwrap();
        let counted = range_query_candidates(centre, 0.1, QueryKind::Count).unwrap();
        assert_eq!(collected.confirmed, reference.confirmed, "{centre:?}");
        assert_eq!(counted.confirmed, reference.confirmed, "{centre:?}");
        assert!(collected.uncertain.is_empty() && counted.uncertain.is_empty());
        reference.confirmed
    };
    let with_world = |change: &dyn Fn(&mut NativeObjects)| {
        change(&mut READERS.lock().unwrap().active.as_mut().unwrap().world);
    };
    // The attachment moves the record to the composed pose, whatever the
    // groups of the child and its holder.
    assert_eq!(found([760., 1.5, 762.]), [0x51]);
    assert!(found([740., 1.5, 740.]).is_empty());
    // A new offset in the same slot moves the record again.
    with_world(&|world| {
        assert_eq!(
            world.attach_with_offset(0x51, local(4.), frame, false),
            Some(SlotAttachment::Unchanged)
        );
    });
    assert_eq!(found([760., 1.5, 764.]), [0x51]);
    assert!(found([760., 1.5, 762.]).is_empty());
    // Moving the holder moves its child's record with it.
    with_world(&|world| {
        assert_eq!(world.set_saved_position(0x50, [770., 0., 770.]), Some(true));
    });
    assert_eq!(found([770., 1.5, 774.]), [0x51]);
    assert!(found([760., 1.5, 764.]).is_empty());
}

/// The saved world of [`slot_children_take_the_pose_their_manager_load_leaves`]:
/// 0x31 holds a link across groups, 0x41 a link the load skips.
fn cross_group_slot_children() -> SavedNativeReader {
    use oh_world::native_objects::appearance::Appearance;

    let model = NativeSpatialComponents {
        model: true,
        physics_visible_for_los: Some(true),
        query_visible: true,
        ..Default::default()
    };
    let holder = NativeSpatialComponents {
        slots: true,
        ..Default::default()
    };
    let in_group = |mut object: NativeObjectState, group| {
        object.group = group;
        object.visual = object.spatial.model.then_some(Tgi {
            type_id: oh_formats::types::VPXY,
            group: 0,
            instance: 0,
        });
        object
    };
    let frame = [[1., 0., 0., 0.], [0., 1., 0., 1.], [0., 0., 1., 0.]];
    let mut world = NativeObjects::from_saved_with_slots(
        [
            in_group(placed(0x30, [710., 1., 710.], holder, None), LOTS[0]),
            in_group(placed(0x41, [720., 1., 720.], model, Some(0x40)), LOTS[1]),
            in_group(placed(0x31, [0., 0., 2.], model, Some(0x30)), GLOBAL),
            in_group(placed(0x40, [10., 0., 10.], holder, None), GLOBAL),
        ],
        [((0x30, 1), frame), ((0x40, 1), frame)],
    )
    .unwrap();
    for guid in [0x31, 0x41] {
        world.restore_appearance(guid, Appearance::from_catalog(true, true));
    }
    let reader = mount(world, HashMap::new());
    crate::simulator_table::install(
        SimulatorTables::after_pending_adds(reader.handle(), &[0x30, 0x31, 0x40, 0x41]).unwrap(),
    );
    reader
}

/// Confirmed range hits at `centre`, with cache, reference, Collect and
/// Count in agreement; `None` when the answer stays open.
fn confirmed_near(centre: [f32; 3]) -> Option<Vec<u64>> {
    let (reference, _) = ranged(centre, 0.1);
    let collected = range_query_candidates(centre, 0.1, QueryKind::Collect).unwrap();
    let counted = range_query_candidates(centre, 0.1, QueryKind::Count).unwrap();
    assert_eq!(collected.confirmed, reference.confirmed, "{centre:?}");
    assert_eq!(counted.confirmed, reference.confirmed, "{centre:?}");
    assert_eq!(collected.uncertain, reference.uncertain, "{centre:?}");
    reference
        .uncertain
        .is_empty()
        .then_some(reference.confirmed)
}

fn chain_gap_of(guid: u64) -> Option<String> {
    let readers = READERS.lock().unwrap();
    let reader = readers.active.as_ref().unwrap();
    sight::chain_gap(reader, guid).map(|gap| gap.to_string())
}

#[test]
fn a_group_change_keeps_the_saved_link_and_its_load_rule() {
    let _fixture = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let _reader = cross_group_slot_children();
    let location = NativeLocation {
        flags: 0,
        x: 1.,
        z: 1.,
        level: 0,
    };
    {
        let mut readers = READERS.lock().unwrap();
        let world = &mut readers.active.as_mut().unwrap().world;
        world.set_placement(0x31, LOTS[1], location).unwrap();
        world.set_placement(0x41, GLOBAL, location).unwrap();
    }
    // The restored link still composes the parent, slot and local pose.
    assert_eq!(confirmed_near([710., 2.5, 712.]), Some(vec![0x31]));
    // The skipped link still leaves the box at the saved local pose.
    assert_eq!(confirmed_near([720., 1.5, 720.]), Some(vec![0x41]));
    assert_eq!(chain_gap_of(0x41), None);
}

#[test]
fn a_moved_child_of_a_skipped_link_stays_open() {
    let _fixture = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let _reader = cross_group_slot_children();
    {
        let mut readers = READERS.lock().unwrap();
        let world = &mut readers.active.as_mut().unwrap().world;
        let (mut local, _) = world.edit_frame(0x41).unwrap();
        local.position[0] += 3.;
        world.write_edit_pose(0x41, local).unwrap();
    }
    // The original keeps the child a root, so a setter and a new
    // attachment would place it differently.
    assert_eq!(confirmed_near([723., 1.5, 720.]), None);
    assert_eq!(
        chain_gap_of(0x41).as_deref(),
        Some("skipped:0000000000000041->0000000000000040")
    );
}

/// The load skipped the saved link, and a clip then attached the child to the
/// same slot once more. That once ended a session in Sunset Valley.
#[test]
fn a_child_attached_again_to_its_skipped_parent_counts_below_it() {
    use oh_world::native_objects::SlotAttachment;

    let _fixture = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let _reader = cross_group_slot_children();
    {
        let mut readers = READERS.lock().unwrap();
        let world = &mut readers.active.as_mut().unwrap().world;
        let handle = world.handle_for_guid(0x41).unwrap();
        let mut local = world.get(handle).unwrap().transform.unwrap();
        local.position = [0., 0., 2.];
        let frame = [[1., 0., 0., 0.], [0., 1., 0., 1.], [0., 0., 1., 0.]];
        assert_eq!(
            world.attach_with_record(0x41, local, frame, frame, false, true),
            Some(SlotAttachment::Unchanged)
        );
    }
    assert_eq!(chain_gap_of(0x41), None);
    assert_eq!(confirmed_near([10., 1.5, 12.]), Some(vec![0x41]));
}

#[test]
fn a_bone_link_records_the_resting_bone_in_any_group() {
    use oh_world::native_objects::{appearance::Appearance, NativeParent, SlotAttachment};

    let _fixture = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let model = NativeSpatialComponents {
        model: true,
        physics_visible_for_los: Some(true),
        query_visible: true,
        ..Default::default()
    };
    let holder = NativeSpatialComponents {
        slots: true,
        ..Default::default()
    };
    // The holder stands in the global group: one child shares it.
    let mut root = placed(0x50, [760., 0., 760.], holder, None);
    root.location = None;
    let group = root.group;
    let child = |guid, group| {
        let mut child = placed(guid, [740., 1., 740.], model, None);
        child.group = group;
        child.visual = Some(Tgi {
            type_id: oh_formats::types::VPXY,
            group: 0,
            instance: 0,
        });
        child
    };
    let mut world =
        NativeObjects::from_saved([child(0x51, LOTS[0]), child(0x52, group), root]).unwrap();
    let bone = NativeParent {
        guid: 0x50,
        slot_hash: 1,
        flags: [0, 1],
    };
    let lift = |up| [[1., 0., 0., 0.], [0., 1., 0., up], [0., 0., 1., 0.]];
    for (guid, forward) in [(0x51, 2.), (0x52, 5.)] {
        world.restore_appearance(guid, Appearance::from_catalog(true, true));
        let local = NativeTransform {
            position: [0., 0., forward],
            rotation: [0., 0., 0., 1.],
            parent: Some(bone),
        };
        // The animation shows the bone one metre up; it rests at two.
        assert_eq!(
            world.attach_with_record(guid, local, lift(1.), lift(2.), false, true),
            Some(SlotAttachment::Attached)
        );
    }
    let reader = mount(world, HashMap::new());
    crate::simulator_table::install(
        SimulatorTables::after_pending_adds(reader.handle(), &[0x50, 0x51, 0x52]).unwrap(),
    );
    assert_eq!(confirmed_near([760., 2.5, 762.]), Some(vec![0x51]));
    assert_eq!(confirmed_near([760., 2.5, 765.]), Some(vec![0x52]));
    assert_eq!(confirmed_near([760., 1.5, 762.]), Some(vec![]));
    assert_eq!(chain_gap_of(0x51), None);
    // A new animation sample moves no body, a setter of the holder does.
    {
        let mut readers = READERS.lock().unwrap();
        let world = &mut readers.active.as_mut().unwrap().world;
        assert_eq!(world.update_slot_frame(0x51, bone, lift(3.)), Some(true));
    }
    assert_eq!(confirmed_near([760., 2.5, 762.]), Some(vec![0x51]));
    set_object_position(0x50, [770., 0., 760.]);
    assert_eq!(confirmed_near([770., 2.5, 762.]), Some(vec![0x51]));
    assert_eq!(confirmed_near([760., 2.5, 762.]), Some(vec![]));
}

#[test]
fn a_parent_setter_moves_its_attached_records_to_the_front_in_order() {
    use oh_world::native_objects::appearance::Appearance;

    let _fixture = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let model = NativeSpatialComponents {
        model: true,
        physics_visible_for_los: Some(true),
        query_visible: true,
        ..Default::default()
    };
    let holder = NativeSpatialComponents {
        slots: true,
        ..model
    };
    let frame = [[1., 0., 0., 0.], [0., 1., 0., 1.], [0., 0., 1., 0.]];
    // Without a Location the setter needs no lot or manager lookup.
    let mut root = placed(0x60, [800., 0., 800.], holder, None);
    root.location = None;
    let mut world = NativeObjects::from_saved_with_slots(
        [
            root,
            placed(0x61, [0., 0., 2.], holder, Some(0x60)),
            placed(0x63, [810., 0., 810.], model, None),
            placed(0x62, [0., 0., 1.], model, Some(0x61)),
        ],
        [((0x60, 1), frame), ((0x61, 1), frame)],
    )
    .unwrap();
    for guid in [0x60, 0x61, 0x62, 0x63] {
        world.restore_appearance(guid, Appearance::from_catalog(true, true));
    }
    let _reader = mount(world, HashMap::new());
    let order = || {
        READERS
            .lock()
            .unwrap()
            .active
            .as_ref()
            .unwrap()
            .spatial_guids
            .clone()
    };
    assert_eq!(order(), [0x60, 0x61, 0x63, 0x62]);
    set_object_position(0x60, [805., 0., 800.]);
    // The holder's body first, then its child and grandchild.
    assert_eq!(order(), [0x63, 0x60, 0x61, 0x62]);
}

#[test]
fn a_joint_slot_child_records_the_static_slot_frame() {
    use oh_world::native_objects::{appearance::Appearance, NativeParent, SlotAttachment};

    let _fixture = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let model = NativeSpatialComponents {
        model: true,
        physics_visible_for_los: Some(true),
        query_visible: true,
        ..Default::default()
    };
    let holder = NativeSpatialComponents {
        slots: true,
        ..Default::default()
    };
    let mut child = placed(0x71, [780., 1., 780.], model, None);
    child.group = LOTS[0];
    child.visual = Some(Tgi {
        type_id: oh_formats::types::VPXY,
        group: 0,
        instance: 0,
    });
    // The holder stands in the global group, as a Sim does.
    let mut root = placed(0x70, [790., 0., 790.], holder, None);
    root.location = None;
    let mut world = NativeObjects::from_saved([child, root]).unwrap();
    world.restore_appearance(0x71, Appearance::from_catalog(true, true));
    let parent = NativeParent {
        guid: 0x70,
        slot_hash: 1,
        flags: [0, 0],
    };
    let local = NativeTransform {
        position: [0.; 3],
        rotation: [0., 0., 0., 1.],
        parent: Some(parent),
    };
    // The animated joint lifts the child by one metre; the slot's static
    // frame lifts it by two and moves it three metres forward.
    let animated = [[1., 0., 0., 0.], [0., 1., 0., 1.], [0., 0., 1., 0.]];
    let record = [[1., 0., 0., 0.], [0., 1., 0., 2.], [0., 0., 1., 3.]];
    assert_eq!(
        world.attach_with_record(0x71, local, animated, record, false, false),
        Some(SlotAttachment::Attached)
    );
    let reader = mount(world, HashMap::new());
    crate::simulator_table::install(
        SimulatorTables::after_pending_adds(reader.handle(), &[0x70, 0x71]).unwrap(),
    );
    // The body stands at the holder's pose, the static frame and the local
    // pose, whatever the joint's animated pose.
    assert_eq!(confirmed_near([790., 2.5, 793.]), Some(vec![0x71]));
    assert_eq!(confirmed_near([790., 1.5, 790.]), Some(vec![]));
    assert_eq!(chain_gap_of(0x71), None);
    // A new animation sample moves no body.
    {
        let mut readers = READERS.lock().unwrap();
        let world = &mut readers.active.as_mut().unwrap().world;
        let sampled = [[1., 0., 0., 1.], [0., 1., 0., 1.], [0., 0., 1., 0.]];
        assert_eq!(world.update_slot_frame(0x71, parent, sampled), Some(true));
    }
    assert_eq!(confirmed_near([790., 2.5, 793.]), Some(vec![0x71]));
    // A Transform update of the holder moves the body with the static frame.
    set_object_position(0x70, [800., 0., 790.]);
    assert_eq!(confirmed_near([800., 2.5, 793.]), Some(vec![0x71]));
    assert_eq!(confirmed_near([790., 2.5, 793.]), Some(vec![]));
}

#[test]
fn a_joint_slot_child_in_its_holders_group_is_cast_at_the_static_frame() {
    use oh_world::native_objects::{appearance::Appearance, NativeParent, SlotAttachment};

    let _fixture = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let model = NativeSpatialComponents {
        model: true,
        physics_visible_for_los: Some(true),
        query_visible: true,
        ..Default::default()
    };
    let holder = NativeSpatialComponents {
        slots: true,
        ..Default::default()
    };
    let mut child = placed(0x73, [780., 1., 780.], model, None);
    child.group = LOTS[0];
    let mut root = placed(0x72, [790., 0., 790.], holder, None);
    root.group = LOTS[0];
    let mut world = NativeObjects::from_saved([child, root]).unwrap();
    world.restore_appearance(0x73, Appearance::from_catalog(true, true));
    let local = NativeTransform {
        position: [0.; 3],
        rotation: [0., 0., 0., 1.],
        parent: Some(NativeParent {
            guid: 0x72,
            slot_hash: 1,
            flags: [0, 0],
        }),
    };
    let animated = [[1., 0., 0., 0.], [0., 1., 0., 1.], [0., 0., 1., 0.]];
    let record = [[1., 0., 0., 0.], [0., 1., 0., 2.], [0., 0., 1., 3.]];
    assert_eq!(
        world.attach_with_record(0x73, local, animated, record, false, false),
        Some(SlotAttachment::Attached)
    );
    let _reader = mount(world, HashMap::new());
    let readers = READERS.lock().unwrap();
    let reader = readers.active.as_ref().unwrap();
    // Rays and sight test the body, not the shown pose.
    let state = sight::bridge::ray_state(reader, 0x73).unwrap();
    assert_eq!(state.position, [790., 2., 793.]);
}

/// Hangs `child` in a plain slot of `parent`, `up` metres above it.
pub(super) fn hang(world: &mut NativeObjects, child: u64, parent: u64, up: f32) {
    use oh_world::native_objects::{NativeParent, SlotAttachment};

    let slot = NativeParent {
        guid: parent,
        slot_hash: 1,
        flags: [0, 0],
    };
    let frame = [[1., 0., 0., 0.], [0., 1., 0., up], [0., 0., 1., 0.]];
    let attached = world.attach_to_slot(child, slot, frame, false);
    assert_eq!(attached, Some(SlotAttachment::Attached));
}

/// A plate 0x81 in an animated joint slot of the holder 0x80, with a food
/// prop 0x82 in the plate's own plain slot. The three stand in different
/// groups. The joint shows the plate one metre up; the slot's static frame
/// is two metres up and three forward. The food's slot is half a metre up.
fn food_on_a_held_plate() -> SavedNativeReader {
    held_plate(0)
}

/// The same with the instance of the model that the plate and the food name.
fn held_plate(model_instance: u64) -> SavedNativeReader {
    use oh_world::native_objects::{appearance::Appearance, NativeParent, SlotAttachment};

    let model = NativeSpatialComponents {
        model: true,
        physics_visible_for_los: Some(true),
        query_visible: true,
        ..Default::default()
    };
    let holder = NativeSpatialComponents {
        slots: true,
        steering: true,
        ..Default::default()
    };
    let plate_parts = NativeSpatialComponents {
        slots: true,
        ..model
    };
    let modelled = |mut object: NativeObjectState, group| {
        object.group = group;
        object.visual = Some(Tgi {
            type_id: oh_formats::types::VPXY,
            group: 0,
            instance: model_instance,
        });
        object
    };
    let mut root = placed(0x80, [840., 0., 840.], holder, None);
    root.location = None;
    let mut world = NativeObjects::from_saved([
        modelled(placed(0x81, [830., 0., 830.], plate_parts, None), LOTS[0]),
        root,
    ])
    .unwrap();
    // Scripts create the food during play.
    let mut food = modelled(placed(0x82, [831., 0., 830.], model, None), LOTS[1]);
    food.managed_record = None;
    // A catalog key makes it a candidate of the window search.
    food.catalog = Some(Tgi {
        type_id: oh_formats::types::OBJD,
        group: 0,
        instance: 0x82,
    });
    world.insert_dynamic(food).unwrap();
    for guid in [0x81, 0x82] {
        world.restore_appearance(guid, Appearance::from_catalog(true, true));
    }
    let link = |guid| NativeParent {
        guid,
        slot_hash: 1,
        flags: [0, 0],
    };
    let local = NativeTransform {
        position: [0.; 3],
        rotation: [0., 0., 0., 1.],
        parent: Some(link(0x80)),
    };
    let lift = |up, forward| [[1., 0., 0., 0.], [0., 1., 0., up], [0., 0., 1., forward]];
    // The script fills the plate first and then puts it in the holder.
    assert_eq!(
        world.attach_to_slot(0x82, link(0x81), lift(0.5, 0.), false),
        Some(SlotAttachment::Attached)
    );
    assert_eq!(
        world.attach_with_record(0x81, local, lift(1., 0.), lift(2., 3.), false, false),
        Some(SlotAttachment::Attached)
    );
    let reader = mount(world, HashMap::new());
    crate::simulator_table::install(
        SimulatorTables::after_pending_adds(reader.handle(), &[0x80, 0x81, 0x82]).unwrap(),
    );
    {
        let mut readers = READERS.lock().unwrap();
        let reader = readers.active.as_mut().unwrap();
        let handle = reader.world.handle_for_guid(0x82).unwrap();
        index_managed_body(reader, handle, 0x82);
        // The live attachment also registers the joint the plate follows.
        let rig = Tgi {
            type_id: oh_formats::types::RIG,
            group: 0,
            instance: 0x8080,
        };
        reader.animation_rigs.insert(0x80, (rig, false));
        let joint = slot_links::Joint::new(reader, link(0x80), 9).unwrap();
        reader.slot_joints.insert(0x81, joint);
    }
    reader
}

#[test]
fn a_child_of_a_joint_slot_child_stands_on_its_static_frame() {
    let _fixture = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let _reader = food_on_a_held_plate();
    // Both bodies compose the static frames; a box centre is half a metre
    // above its object. Nothing stands where the joint shows them.
    assert_eq!(chain_gap_of(0x82), None);
    assert_eq!(confirmed_near([840., 2.5, 843.]), Some(vec![0x81]));
    assert_eq!(confirmed_near([840., 3., 843.]), Some(vec![0x82]));
    assert_eq!(confirmed_near([840., 2., 840.]), Some(vec![]));
}

#[test]
fn a_joint_sample_leaves_the_bodies_above_it_and_a_holder_setter_moves_them() {
    use oh_world::native_objects::NativeParent;

    let _fixture = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let _reader = food_on_a_held_plate();
    {
        let mut readers = READERS.lock().unwrap();
        let world = &mut readers.active.as_mut().unwrap().world;
        let parent = NativeParent {
            guid: 0x80,
            slot_hash: 1,
            flags: [0, 0],
        };
        let sampled = [[1., 0., 0., 1.], [0., 1., 0., 1.], [0., 0., 1., 0.]];
        assert_eq!(world.update_slot_frame(0x81, parent, sampled), Some(true));
    }
    assert_eq!(confirmed_near([840., 3., 843.]), Some(vec![0x82]));
    set_object_position(0x80, [850., 0., 840.]);
    assert_eq!(confirmed_near([850., 3., 843.]), Some(vec![0x82]));
    assert_eq!(confirmed_near([840., 3., 843.]), Some(vec![]));
}

/// Moves the joint that shows the plate of [`held_plate`].
fn sample_the_joint(reader: &mut Reader, side: f32) {
    let parent = oh_world::native_objects::NativeParent {
        guid: 0x80,
        slot_hash: 1,
        flags: [0, 0],
    };
    let frame = [[1., 0., 0., side], [0., 1., 0., 1.], [0., 0., 1., 0.]];
    slot_links::show_frame(reader, 0x81, parent, frame).unwrap();
}

#[test]
fn a_joint_sample_keeps_what_the_queries_remember() {
    let _fixture = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let _reader = food_on_a_held_plate();
    assert_eq!(confirmed_near([840., 3., 843.]), Some(vec![0x82]));
    {
        let mut readers = READERS.lock().unwrap();
        let reader = readers.active.as_mut().unwrap();
        let key = |reader: &Reader| (reader.world.revision(), reader.query_revision);
        let before = key(reader);
        for side in [1., 2.] {
            sample_the_joint(reader, side);
            let shown = reader.world.world_pose(0x82).unwrap().position;
            assert_eq!(shown, [840. + side, 1.5, 840.]);
            assert_eq!(key(reader), before);
        }
    }
    // A later change of another object leaves no stale record behind.
    set_object_position(0x80, [850., 0., 840.]);
    assert_eq!(confirmed_near([850., 3., 843.]), Some(vec![0x82]));
}

#[test]
fn routes_groups_placement_and_sight_read_the_static_pose_below_a_joint() {
    const PLATE: [f32; 3] = [840., 2., 843.];
    const FOOD: [f32; 3] = [840., 2.5, 843.];
    let _fixture = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    // No proxy has this model, so sight cannot shape the two bodies.
    let _reader = held_plate(0x39_7a11);
    let mut readers = READERS.lock().unwrap();
    let reader = readers.active.as_mut().unwrap();
    sample_the_joint(reader, 1.);
    assert_ne!(reader.world.world_pose(0x81).unwrap().position, PLATE);

    let follower = follower_pose(&reader.world, &reader.dynamic, 0x81);
    assert_eq!(follower.unwrap().unwrap().position, PLATE);
    let members = footprints::group::gather(reader, &[0x81, 0x82]);
    let places: Vec<_> = members.iter().map(|member| member.position).collect();
    assert_eq!(places, [PLATE, FOOD]);
    let scene = reader.route_scene();
    assert_eq!(scene.unknown_at(0x81), Some(PLATE));
    assert_eq!(scene.unknown_at(0x82), Some(FOOD));
}

#[test]
fn the_unplaced_trace_names_the_link_and_the_static_place() {
    let _fixture = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let _reader = food_on_a_held_plate();
    let readers = READERS.lock().unwrap();
    let reader = readers.active.as_ref().unwrap();
    assert_eq!(
        slot_links::unplaced_line(reader, 0x81, "clip").unwrap(),
        "SLOTS_UNPLACED via=clip object=0000000000000081 parent=0000000000000080 \
         slot=00000001 local=[0.0, 0.0, 0.0] static=Some([840.0, 2.0, 843.0])"
    );
    assert_eq!(slot_links::unplaced_line(reader, 0x80, "clip"), None);
}

#[test]
fn a_vertical_placement_test_takes_the_static_box_below_a_joint() {
    let _fixture = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let _reader = food_on_a_held_plate();
    let readers = READERS.lock().unwrap();
    let reader = readers.active.as_ref().unwrap();
    let food = reader.world.handle_for_guid(0x82).unwrap();
    let food = reader.world.get(food).unwrap();
    // The initial model box is one metre wide and stands on its object.
    assert_eq!(
        placement::areas::placed_box(reader, food),
        Some([[839.5, 2.5, 842.5], [840.5, 3.5, 843.5]])
    );
}

#[test]
fn a_moved_holder_gives_new_records_to_every_object_down_the_chain() {
    let _fixture = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let _reader = food_on_a_held_plate();
    assert_eq!(confirmed_near([840., 3., 843.]), Some(vec![0x82]));
    query_speed::assert_range_follows("untouched", true, &[]);
    set_object_position(0x80, [850., 0., 840.]);
    query_speed::assert_range_follows("moved holder", true, &[0x81, 0x82]);
}

#[test]
fn a_moved_holder_gives_new_sight_bodies_to_every_object_down_the_chain() {
    let _fixture = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let _reader = food_on_a_held_plate();
    route_candidates::open_sight();
    route_candidates::assert_sight_follows("untouched", true, &[]);
    set_object_position(0x80, [850., 0., 840.]);
    route_candidates::assert_sight_follows("moved holder", true, &[0x81, 0x82]);
}

/// Probes of a point or of the sky pass Sims and cast at bodies that sight
/// between objects ignores.
#[test]
fn the_scene_of_point_probes_follows_each_change_too() {
    let _fixture = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let _reader = food_on_a_held_plate();
    let follows = |what: &str, changed: &[u64]| {
        route_candidates::assert_scene_follows(true, what, true, changed);
    };
    route_candidates::open_scene(true);
    follows("untouched", &[]);
    set_object_position(0x80, [850., 0., 840.]);
    follows("moved holder", &[0x81, 0x82]);
    visible_for_los(0x82, Some(false));
    // The body stays here, with another flag. Hiding takes it away.
    follows("out of sight tests", &[0x82]);
    set_object_hidden(0x82, 1);
    follows("hidden", &[0x82]);
}

/// A few new records are inserted one by one, more are sorted in together.
#[test]
fn a_holder_of_many_bodies_takes_them_all_along() {
    let _fixture = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let model = NativeSpatialComponents {
        model: true,
        physics_visible_for_los: Some(true),
        query_visible: true,
        ..Default::default()
    };
    let bodies: Vec<u64> = (0x100..0x100 + 20).collect();
    let others = 0x200..0x210;
    let shaped = |mut object: NativeObjectState| {
        object.visual = Some(Tgi {
            type_id: oh_formats::types::VPXY,
            group: 0,
            instance: 0,
        });
        object
    };
    let held = bodies
        .iter()
        .map(|&guid| shaped(placed(guid, [830., 0., 830.], model, None)));
    let apart = others.map(|guid| {
        let along = 800. + (guid - 0x200) as f32 * 5.;
        shaped(placed(guid, [along, 0., 840.], model, None))
    });
    let slots = NativeSpatialComponents {
        slots: true,
        ..Default::default()
    };
    let mut holder = placed(0x80, [840., 0., 840.], slots, None);
    // No lots are mounted that could give it another Location.
    holder.location = None;
    let objects = std::iter::once(holder).chain(held).chain(apart);
    let mut world = NativeObjects::from_saved(objects).unwrap();
    for (at, &guid) in bodies.iter().enumerate() {
        hang(&mut world, guid, 0x80, at as f32);
    }
    let _reader = mount(world, HashMap::new());
    route_candidates::open_sight();
    set_object_position(0x80, [850., 0., 840.]);
    route_candidates::assert_sight_follows("moved holder", true, &bodies);
}

/// An animation shows what hangs from its bone elsewhere, and the sight scene
/// is not told. Whatever it keeps stands on the static frame, until the holder
/// itself walks or turns.
#[test]
fn an_advancing_bone_keeps_the_sight_bodies_and_a_walking_holder_moves_them() {
    use oh_world::native_objects::{NativeLocation, NativeParent};

    let _fixture = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let _reader = food_on_a_held_plate();
    // Answers leave the lock before a comparison can fail and poison it.
    fn world<R>(change: impl FnOnce(&mut NativeObjects) -> R) -> R {
        change(&mut READERS.lock().unwrap().active.as_mut().unwrap().world)
    }
    let bone = NativeParent {
        guid: 0x80,
        slot_hash: 1,
        flags: [0, 0],
    };
    let advance = |height: f32| {
        let (before, moved, after) = world(|world| {
            let shown = |world: &NativeObjects| world.world_pose(0x82).map(|pose| pose.position);
            let frame = [[1., 0., 0., 0.], [0., 1., 0., height], [0., 0., 1., 0.]];
            let before = shown(world);
            let moved = world.update_slot_frame(0x81, bone, frame);
            (before, moved, shown(world))
        });
        assert_eq!(moved, Some(true));
        assert_ne!(before, after);
    };
    let nowhere = NativeLocation {
        flags: 0,
        x: 0.,
        z: 0.,
        level: 0,
    };
    let walk = |x: f32, rotation: [f32; 4]| {
        let walked = world(|world| {
            world.set_route_pose(0x80, [x, 0., 840.], rotation, |object, _| {
                Some((object.group, object.location.unwrap_or(nowhere)))
            })
        });
        assert_eq!(walked, Some(true));
    };
    let (ahead, back) = ([0., 0., 0., 1.], [0., 1., 0., 0.]);
    let follows = route_candidates::assert_sight_follows;
    let places = || route_candidates::kept_places(0x82);

    route_candidates::open_sight();
    // The food two links below the holder is a window candidate.
    advance(4.);
    follows("known shape, bone", true, &[]);
    assert_eq!(places(), [None, Some([840., 2.5, 843.])]);
    walk(845., ahead);
    follows("known shape, holder", true, &[0x81, 0x82]);
    assert_eq!(places(), [None, Some([845., 2.5, 843.])]);

    // The food two links below the holder takes a model without a proxy.
    let missing = Tgi {
        type_id: oh_formats::types::VPXY,
        group: 0,
        instance: 0x7117_DEAD,
    };
    world(|world| world.set_model_source(0x82, missing, Some(missing)));
    follows("unknown shape", true, &[0x82]);
    assert_eq!(places(), [Some([845., 2.5, 843.]); 2]);
    advance(5.);
    follows("unknown shape, bone", true, &[]);
    assert_eq!(places(), [Some([845., 2.5, 843.]); 2]);
    walk(850., back);
    follows("unknown shape, holder", true, &[0x81, 0x82]);
    assert_eq!(places(), [Some([850., 2.5, 837.]); 2]);
}

#[test]
fn sight_and_rays_take_the_static_pose_of_a_joint_slot_grandchild() {
    let _fixture = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let _reader = food_on_a_held_plate();
    let readers = READERS.lock().unwrap();
    let reader = readers.active.as_ref().unwrap();
    let state = sight::bridge::ray_state(reader, 0x82).unwrap();
    assert_eq!(state.position, [840., 2.5, 843.]);
}

/// Stages an installed catalog object and adds it to `group`.
fn installed_object(definition: Tgi, group: u64, position: [f32; 3]) -> anyhow::Result<u64> {
    use crate::object_factory::{catalog_parts, saved_or_catalog};
    use anyhow::Context;

    let bytes = saved_or_catalog(definition)?.context("missing definition")?;
    let link = oh_formats::objd::parse(&bytes)?
        .model_link
        .context("missing object key")?;
    let bytes = saved_or_catalog(link)?.context("missing catalog key")?;
    let (model, receivers, animation) = catalog_parts(&bytes, false, false, None)?;
    let object = stage_catalog_object(definition, model, animation)?;
    let guid = object.guid;
    scene_entry::configure(object, receivers)?;
    anyhow::ensure!(
        add_object_to_managers(guid, group, position, [0., 0., 1.]) == 1,
        "rejected by the manager"
    );
    Ok(guid)
}

#[test]
#[ignore = "requires the installed fridge, plate and food prop"]
fn installed_plate_and_food_on_a_fridge_shelf_have_known_records() -> anyhow::Result<()> {
    use crate::slots::attach_to_slot;
    use anyhow::Context;

    const LOT: u64 = 42;
    const SHELF: u32 = 0xa820_f8a6;
    let _fixture = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mounted = SavedNativeReader::mount(
        NativeObjects::from_saved([])?,
        [],
        vec![],
        GLOBAL,
        vec![SavedLotBinding {
            id: LOT,
            editable: 1,
            reserved: 0,
        }],
        Default::default(),
        None,
    )?;
    let definition = |group, instance| Tgi {
        type_id: oh_formats::types::OBJD,
        group,
        instance,
    };
    let names = crate::name_guid_lookup::NameGuidLookup::read(crate::resources::player_vfs()?)?;
    let named = |name| definition(0, names.by_name(Some(name)));
    let fridge = installed_object(definition(0x3800_0000, 10_004_277), LOT, [20., 3., 40.])?;
    let plate = installed_object(named("Plate"), GLOBAL, [30., 3., 40.])?;
    let food = installed_object(named("FoodProp"), GLOBAL, [31., 3., 40.])?;
    assert_eq!(attach_to_slot(food, plate, SHELF, 1, 0), 0);
    assert_eq!(attach_to_slot(plate, fridge, SHELF, 1, 0), 0);
    crate::simulator_table::install(
        SimulatorTables::after_pending_adds(mounted.handle(), &[fridge, plate, food])
            .context("invalid simulator table")?,
    );
    let bodies = {
        let readers = READERS.lock().unwrap();
        let reader = readers.active.as_ref().unwrap();
        // The shelf follows an animated joint, so the plate has a body
        // frame of its own; the food's slot is plain.
        assert!(reader.world.has_record_frame(plate));
        assert_eq!(sight::chain_gap(reader, food), None);
        [plate, food]
            .map(|guid| sight::model_box_record(reader, guid))
            .into_iter()
            .collect::<Option<Vec<_>>>()
            .context("missing record")?
    };
    for (guid, (centre, _, exact)) in [plate, food].into_iter().zip(bodies) {
        assert!(exact);
        // Both bodies are in range, so a count may list them in any order.
        for kind in [QueryKind::Collect, QueryKind::Count] {
            let found = range_query_candidates(centre, 0.1, kind).context("no reader")?;
            assert!(found.uncertain.is_empty());
            assert!(found.confirmed.contains(&guid));
        }
    }
    // The synthetic lot has no levels to place the fridge on. Nothing else,
    // neither an attachment nor a query, may be refused.
    let refused = mounted.unsupported_calls()?;
    assert!(
        refused.keys().copied().eq(["OnObjectLotUpdate"]),
        "{refused:?}"
    );
    Ok(())
}

#[test]
#[ignore = "requires the installed stroller and plate"]
fn installed_stroller_bone_holds_a_known_record() -> anyhow::Result<()> {
    use anyhow::Context;
    use oh_world::native_objects::{attachment::resting_bone_frame, NativeParent};

    const LOT: u64 = 42;
    // `strollerCheap` of the fourth expansion.
    const STROLLER: Tgi = Tgi {
        type_id: oh_formats::types::OBJD,
        group: 0x3800_0000,
        instance: 0x0098_a509,
    };
    let _fixture = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mounted = SavedNativeReader::mount(
        NativeObjects::from_saved([])?,
        [],
        vec![],
        GLOBAL,
        vec![SavedLotBinding {
            id: LOT,
            editable: 1,
            reserved: 0,
        }],
        Default::default(),
        None,
    )?;
    let names = crate::name_guid_lookup::NameGuidLookup::read(crate::resources::player_vfs()?)?;
    let plate = Tgi {
        type_id: oh_formats::types::OBJD,
        group: 0,
        instance: names.by_name(Some("Plate")),
    };
    let stroller = installed_object(STROLLER, LOT, [20., 3., 40.])?;
    // The plate stands in for the toddler, the only thing scripts put here.
    let rider = installed_object(plate, GLOBAL, [30., 3., 40.])?;
    let bone = "_ctnm_baby".bytes().fold(0x811c_9dc5_u32, |hash, byte| {
        hash.wrapping_mul(0x0100_0193) ^ u32::from(byte)
    });
    let local = NativeTransform {
        position: [0.; 3],
        rotation: [0., 0., 0., 1.],
        parent: Some(NativeParent {
            guid: stroller,
            slot_hash: bone,
            flags: [0, 1],
        }),
    };
    assert_eq!(slot_links::attach_bone(rider, local, true), 0);
    crate::simulator_table::install(
        SimulatorTables::after_pending_adds(mounted.handle(), &[stroller, rider])
            .context("invalid simulator table")?,
    );
    let (centre, exact) = {
        let readers = READERS.lock().unwrap();
        let reader = readers.active.as_ref().unwrap();
        let record = reader.world.record_frame(rider).context("no body frame")?;
        let owner = reader.world.handle_for_guid(stroller).unwrap();
        let key = reader.world.get(owner).unwrap().slot_resource;
        let row = key
            .map(|key| {
                crate::slots::find_slot_resource(key, |bytes| {
                    let table = oh_formats::lot::parse_slot_table(bytes)?;
                    Ok(table.bone_slot(bone).map(|row| row.matrix))
                })
            })
            .transpose()?
            .flatten()
            .flatten();
        let (rig, _) = reader.animation_rigs[&stroller];
        let bytes = crate::object_factory::saved_or_catalog(rig)?.context("missing rig")?;
        let rest = resting_bone_frame(&oh_formats::rig::parse(&bytes)?, bone);
        eprintln!("STROLLER row={row:?} rest={rest:?}");
        assert_eq!(Some(record), row.or(rest));
        assert_eq!(sight::chain_gap(reader, rider), None);
        let (centre, _, exact) =
            sight::model_box_record(reader, rider).context("missing record")?;
        (centre, exact)
    };
    assert!(exact);
    assert_eq!(confirmed_near(centre), Some(vec![rider]));
    let refused = mounted.unsupported_calls()?;
    assert!(
        refused.keys().copied().eq(["OnObjectLotUpdate"]),
        "{refused:?}"
    );
    Ok(())
}
