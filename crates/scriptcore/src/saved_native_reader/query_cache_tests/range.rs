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
