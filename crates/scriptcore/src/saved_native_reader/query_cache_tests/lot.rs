//! Synthetic lot-manager snapshots exercise both lookup paths.

use super::*;

fn member(guid: u64, parent: Option<u64>) -> NativeObjectState {
    let mut object = placed(guid, [0.5, 0.0, 0.5], Default::default(), parent);
    object.group = LOTS[0];
    object
}

fn at(room: Option<i16>) -> SavedPlacedLocation {
    SavedPlacedLocation {
        lot: LOTS[0],
        level: 0,
        room,
    }
}

fn check(lot: u64, room: i32, expected: &[u64], uncertain: &[u64]) {
    for lookup in [lot_candidates_reference, lot_candidates_cached] {
        let result = QueryCandidates::from_reader(|reader, candidates| {
            lookup(reader, lot, room, candidates)
        })
        .unwrap();
        assert_eq!(result.confirmed, expected, "lot {lot}, room {room}");
        assert_eq!(result.uncertain, uncertain, "lot {lot}, room {room}");
    }
}

#[test]
fn a_moving_global_sim_keeps_a_known_zero_lot_even_with_a_saved_level() {
    let _fixture = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let sim = placed(
        1,
        [3., 2., 3.],
        NativeSpatialComponents {
            sim: true,
            ..Default::default()
        },
        None,
    );
    let world = NativeObjects::from_saved([sim]).unwrap();
    let mounted = mount(world, HashMap::new());
    READERS.lock().unwrap().active.as_mut().unwrap().routing =
        Some(crate::saved_world_routing::routing_fixture(0, false));
    check(LOTS[0], -1, &[], &[1]);
    set_object_position(1, [9., 2., 9.]);
    assert_eq!(object_position(1), [9., 2., 9.]);
    assert_eq!(object_manager_id(1), GLOBAL);
    check(LOTS[0], -1, &[], &[]);
    check(LOTS[1], -1, &[], &[]);
    assert_eq!(object_location(1), Some((0, 0, -1)));
    set_object_position(1, [10., 2., 9.]);
    assert_eq!(object_location(1), Some((0, 0, -1)));
    let location = with_object(1, |object| object.location.unwrap()).unwrap();
    assert_eq!([location.x, location.z], [1., 1.]);
    assert!(mounted.unsupported_calls().unwrap().is_empty());
}

#[test]
fn removing_a_global_owner_releases_its_lot_shapes_before_destroy() -> anyhow::Result<()> {
    let _fixture = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let owner = placed(17, [30., 0., 40.5], Default::default(), None);
    let world = NativeObjects::from_saved([owner])?;
    let lot = 5;
    let mounted = SavedNativeReader::mount(
        world,
        [],
        Vec::new(),
        GLOBAL,
        vec![SavedLotBinding {
            id: lot,
            editable: 1,
            reserved: 0,
        }],
        HashMap::from([(17, SavedPlacedLocation { lot, ..at(Some(0)) })]),
        None,
    )?;
    let handle = mounted.handle();
    assert!(begin_initialization(handle));
    assert!(begin_pending_adds(handle));
    assert!(set_publication_order(handle, &[17]));
    let mut routing = crate::saved_world_routing::SavedWorldRouting::shoreline_fixture()?;
    routing.restore_saved_shapes(17);
    assert!(routing.has_owner(17));
    let link = |world: &crate::saved_world_routing::SavedWorldRouting| {
        world.grid.link(42, 1, false, false, false)
    };
    assert_eq!(link(&routing), u32::MAX);
    let shore = routing.grid.cell([30., 40.5]);
    READERS.lock().unwrap().active.as_mut().unwrap().routing = Some(routing);

    assert_eq!(object_manager_id(17), GLOBAL);
    check(lot, -1, &[17], &[]);
    remove_object_from_manager(17);
    assert_eq!(object_manager_id(17), 0);
    check(lot, -1, &[], &[]);
    let released = {
        let readers = READERS.lock().unwrap();
        let routing = readers.active.as_ref().unwrap().routing.as_ref().unwrap();
        (
            routing.owner_removed(17),
            routing.has_owner(17),
            link(routing),
        )
    };
    assert_eq!(released, (true, false, shore));
    assert_eq!(destroy_saved(17)?, Some(true));
    assert_eq!(destroy_saved(17)?, None);
    report_unmanaged(READERS.lock().unwrap().active.as_mut().unwrap());
    assert!(mounted.unsupported_calls()?.is_empty());
    Ok(())
}

#[test]
fn destroying_an_owner_with_footprint_shapes_removes_them() -> anyhow::Result<()> {
    let _fixture = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let owner = placed(17, [30., 0., 40.5], Default::default(), None);
    let world = NativeObjects::from_saved([owner])?;
    let mounted =
        SavedNativeReader::mount(world, [], Vec::new(), GLOBAL, vec![], HashMap::new(), None)?;
    let handle = mounted.handle();
    assert!(begin_initialization(handle));
    assert!(begin_pending_adds(handle));
    assert!(set_publication_order(handle, &[17]));
    let mut routing = crate::saved_world_routing::SavedWorldRouting::shoreline_fixture()?;
    routing.restore_saved_shapes(17);
    READERS.lock().unwrap().active.as_mut().unwrap().routing = Some(routing);

    assert_eq!(destroy_saved(17)?, Some(true));
    let removed = {
        let readers = READERS.lock().unwrap();
        let routing = readers.active.as_ref().unwrap().routing.as_ref().unwrap();
        (routing.owner_removed(17), routing.has_owner(17))
    };
    assert_eq!(removed, (true, false));
    assert!(mounted.unsupported_calls()?.is_empty());
    Ok(())
}

#[test]
fn moving_an_owner_carries_its_cached_lot_shape() -> anyhow::Result<()> {
    let _fixture = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let owner = placed(17, [30., 0., 40.5], Default::default(), None);
    let world = NativeObjects::from_saved([owner])?;
    let lot = 5;
    let mounted = SavedNativeReader::mount(
        world,
        [],
        Vec::new(),
        GLOBAL,
        vec![SavedLotBinding {
            id: lot,
            editable: 1,
            reserved: 0,
        }],
        HashMap::from([(17, SavedPlacedLocation { lot, ..at(Some(0)) })]),
        None,
    )?;
    let mut routing = crate::saved_world_routing::SavedWorldRouting::shoreline_fixture()?;
    routing.restore_saved_shapes(17);
    READERS.lock().unwrap().active.as_mut().unwrap().routing = Some(routing);
    // The saved shape covers lot X/Z 0.2..1.2 and 0.3..1.3; the lot origin
    // is at world (30, 40) without rotation.
    let saved = [[0.2, 0.3], [1.2, 0.3], [1.2, 1.3], [0.2, 1.3]];
    let outline = || {
        let readers = READERS.lock().unwrap();
        let routing = readers.active.as_ref().unwrap().routing.as_ref().unwrap();
        assert!(!routing.stale_shapes().contains(&17));
        routing.outlines()[&(lot, 1)].clone()
    };
    let close = |actual: &[Vec<[f32; 2]>], expected: &[[f32; 2]]| {
        assert_eq!(actual.len(), 1);
        assert_eq!(actual[0].len(), expected.len());
        for (a, e) in actual[0].iter().zip(expected) {
            assert!(
                (a[0] - e[0]).abs() < 1e-4 && (a[1] - e[1]).abs() < 1e-4,
                "{a:?} {e:?}"
            );
        }
    };

    // Objects_SetTransform rows: X axis, up, Z axis, position.
    let rows: [[f32; 4]; 4] = [
        [1., 0., 0., 0.],
        [0., 1., 0., 0.],
        [0., 0., 1., 0.],
        [30.5, 0., 40.5, 1.],
    ];
    let mut bytes = [0; 64];
    for (at, value) in rows.into_iter().flatten().enumerate() {
        bytes[at * 4..at * 4 + 4].copy_from_slice(&value.to_le_bytes());
    }
    crate::saved_native_reader::motion::set_object_transform(17, bytes);
    close(&outline(), &saved.map(|[x, z]| [x + 0.5, z]));

    // A quarter turn about the object's position.
    crate::saved_native_reader::motion::set_object_rotation(17, std::f32::consts::FRAC_PI_2);
    let pose = READERS
        .lock()
        .unwrap()
        .active
        .as_ref()
        .unwrap()
        .world
        .world_pose(17);
    let pose = pose.expect("rotated pose");
    let turned = saved.map(|[x, z]| {
        // Offsets from the object, which stands at lot (0.5, 0.5).
        let [x, _, z] = pose.transform_point([x, 0., z - 0.5]);
        [x - 30., z - 40.]
    });
    close(&outline(), &turned);

    // A hidden footprint moves too and returns at its new place.
    let routing = |show: bool| {
        let mut readers = READERS.lock().unwrap();
        let routing = readers.active.as_mut().unwrap().routing.as_mut().unwrap();
        routing.set_footprint_registration(17, show);
    };
    routing(false);
    crate::saved_native_reader::motion::set_object_rotation(17, 0.);
    routing(true);
    close(&outline(), &saved.map(|[x, z]| [x + 0.5, z]));
    assert!(mounted.unsupported_calls()?.is_empty());
    Ok(())
}

#[test]
fn single_registration_only_appends_an_unmanaged_object_to_the_global_list() {
    let _fixture = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut local = member(1, None);
    local.spatial.physics_visible_for_los = Some(true);
    let global = placed(2, [1.; 3], Default::default(), None);
    let objects = NativeObjects::from_saved([local, global]).unwrap();
    let reader = mount(objects, HashMap::from([(1, at(Some(0))), (2, at(Some(0)))]));
    add_object_to_manager(1);
    assert_eq!(object_manager_id(1), LOTS[0]);
    check(LOTS[0], -1, &[1, 2], &[]);
    remove_object_from_manager(1);
    check(LOTS[0], -1, &[2], &[]);
    add_object_to_manager(1);
    assert_eq!(object_manager_id(1), GLOBAL);
    check(LOTS[0], -1, &[2, 1], &[]);
    let mut readers = READERS.lock().unwrap();
    let active = readers.active.as_mut().unwrap();
    report_unmanaged(active);
    assert_eq!(active.spatial_guids, [1]);
    drop(readers);
    assert!(reader.unsupported_calls().unwrap().is_empty());
}

#[test]
fn local_members_use_exact_room_and_share_the_root_placement() {
    let _fixture = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let objects = NativeObjects::from_saved([
        member(1, None),
        member(2, None),
        member(3, Some(1)),
        member(4, Some(3)),
        member(5, None),
        member(6, None),
    ])
    .unwrap();
    let _reader = mount(
        objects,
        HashMap::from([
            (1, at(Some(15))),
            (2, at(Some(16))),
            (3, at(Some(3))),
            (5, at(Some(0))),
            (6, at(None)),
        ]),
    );
    check(LOTS[0], 15, &[1, 3, 4], &[6]);
    check(LOTS[0], 16, &[2], &[6]);
    check(LOTS[0], 0, &[5], &[6]);
    check(LOTS[0], 65_551, &[], &[6]);
    check(LOTS[0], -1, &[1, 2, 3, 4, 5, 6], &[]);
    check(GLOBAL, -1, &[], &[]);
    check(0, -1, &[], &[]);
    check(u64::MAX, -1, &[], &[]);
}

#[test]
fn a_local_slot_member_uses_its_manager_even_when_the_root_is_on_another_lot() {
    let _fixture = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let root = placed(1, [0.5, 0.0, 0.5], Default::default(), None);
    let world = NativeObjects::from_saved([root, member(2, Some(1))]).unwrap();
    let location = SavedPlacedLocation {
        lot: LOTS[1],
        level: 2,
        room: Some(15),
    };
    let _reader = mount(world, HashMap::from([(1, location)]));
    check(LOTS[0], 15, &[2], &[]);
    check(LOTS[1], 15, &[], &[]);
    check(LOTS[1], -1, &[1], &[]);
}

#[test]
fn local_and_global_room_predicates_differ_and_lot_members_come_first() {
    let _fixture = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let global = |guid| placed(guid, [0.5, 0.0, 0.5], Default::default(), None);
    let objects = NativeObjects::from_saved([
        global(1),
        member(2, None),
        global(3),
        member(4, None),
        global(5),
        member(6, None),
    ])
    .unwrap();
    let _reader = mount(
        objects,
        HashMap::from([
            (1, at(Some(0))),
            (2, at(Some(0))),
            (3, at(Some(1))),
            (4, at(Some(1))),
            (5, at(Some(15))),
            (6, at(Some(15))),
        ]),
    );
    check(LOTS[0], -1, &[2, 4, 6, 1, 3, 5], &[]);
    check(LOTS[0], 0, &[2, 3, 5], &[]);
    check(LOTS[0], 1, &[4, 3], &[]);
    check(LOTS[0], 15, &[6], &[]);
}

#[test]
fn manager_join_and_removal_invalidate_cached_membership_even_for_inventory() {
    let _fixture = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut item = inventory(9);
    item.location.as_mut().unwrap().flags = 2;
    let world = NativeObjects::from_saved([item, member(1, None)]).unwrap();
    let _reader = mount(world, HashMap::from([(1, at(Some(15)))]));
    check(LOTS[0], 15, &[1], &[]);
    move_object_to_manager(9, LOTS[0]);
    check(LOTS[0], -1, &[1, 9], &[]);
    check(LOTS[0], 15, &[1], &[]);
    remove_object_from_manager(1);
    check(LOTS[0], -1, &[9], &[]);
}

fn inventory(guid: u64) -> NativeObjectState {
    let mut object = placed(guid, DETACHED_POSITION, Default::default(), None);
    object.location = Some(NativeLocation {
        x: 0.0,
        z: 0.0,
        level: i32::MAX,
        flags: 0,
    });
    object
}

#[test]
fn returning_inventory_leaves_the_lot_roster_and_clears_the_location_lot() {
    let _fixture = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let world =
        NativeObjects::from_saved([inventory(7), inventory(8), inventory(9), member(1, None)])
            .unwrap();
    let _reader = mount(world, HashMap::from([(1, at(Some(15)))]));
    let globals = || {
        let readers = READERS.lock().unwrap();
        lot_roster::global_members(readers.active.as_ref().unwrap())
    };
    assert_eq!(globals(), [7, 8, 9]);
    move_object_to_manager(9, LOTS[0]);
    move_object_to_manager(7, LOTS[0]);
    assert_eq!(globals(), [8]);
    check(LOTS[0], -1, &[1, 9, 7], &[]);
    check(LOTS[0], 15, &[1], &[]);
    move_object_to_manager(9, GLOBAL);
    assert_eq!(object_manager_id(9), GLOBAL);
    assert_eq!(object_location(9), Some((0, i32::MAX, -1)));
    check(LOTS[0], -1, &[1, 7], &[]);
    check(LOTS[0], 15, &[1], &[]);
    move_object_to_manager(7, GLOBAL);
    move_object_to_manager(9, GLOBAL);
    assert_eq!(globals(), [8, 9, 7]);
    check(LOTS[0], -1, &[1], &[]);
    move_object_to_manager(9, LOTS[1]);
    assert_eq!(object_manager_id(9), LOTS[1]);
    assert_eq!(globals(), [8, 7]);
    check(LOTS[1], -1, &[9], &[]);
    check(LOTS[1], 15, &[], &[]);
    remove_object_from_manager(9);
    {
        let mut readers = READERS.lock().unwrap();
        let reader = readers.active.as_mut().unwrap();
        assert!(!lot_roster::return_to_global(reader, 9));
        assert!(!lot_roster::return_to_global(reader, 1));
    }
    assert_eq!(globals(), [8, 7]);
    check(LOTS[1], -1, &[], &[]);
}

#[test]
fn inventory_queries_apply_the_room_and_live_table_to_each_manager_in_order() {
    let _fixture = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let world = NativeObjects::from_saved([
        inventory(10),
        inventory(11),
        inventory(12),
        inventory(13),
        inventory(14),
        placed(20, [0.5, 0.0, 0.5], Default::default(), None),
        member(1, None),
        member(2, None),
        member(3, None),
    ])
    .unwrap();
    let reader = mount(
        world,
        HashMap::from([
            (1, at(Some(15))),
            (2, at(Some(16))),
            (3, at(Some(15))),
            (20, at(Some(15))),
        ]),
    );
    for id in [13, 11, 12, 10, 14] {
        move_object_to_manager(id, LOTS[0]);
    }
    let mut tables =
        SimulatorTables::after_pending_adds(reader.handle(), &[1, 2, 10, 11, 13, 20]).unwrap();
    tables.destroy(11);
    tables.add_created(3).unwrap();
    tables.add_created(12).unwrap();
    crate::simulator_table::install(tables);
    let answers = |room, kind| {
        let candidates = lot_query_candidates(LOTS[0], room, kind).unwrap();
        assert!(candidates.uncertain.is_empty());
        candidates.confirmed
    };
    assert_eq!(answers(-1, QueryKind::Count), [1, 2, 13, 10, 20]);
    assert_eq!(answers(-1, QueryKind::Collect), [1, 2, 3, 13, 12, 10, 20]);
    assert_eq!(answers(15, QueryKind::Count), [1]);
    assert_eq!(answers(15, QueryKind::Collect), [1, 3]);
    // No callback is needed when a room has no published candidates.
    let mut token = 0_u8;
    assert_eq!(
        count_on_lot(std::ptr::from_mut(&mut token).cast(), LOTS[0], 17),
        0
    );
}

#[test]
fn counts_check_live_publication_after_the_roster_is_cached() {
    let _fixture = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let world = NativeObjects::from_saved([
        member(1, None),
        member(2, None),
        member(3, None),
        member(4, None),
    ])
    .unwrap();
    let reader = mount(
        world,
        HashMap::from([
            (1, at(Some(15))),
            (2, at(Some(15))),
            (3, at(None)),
            (4, at(None)),
        ]),
    );
    let handle = reader.handle();
    let before = lot_query_candidates(LOTS[0], 15, QueryKind::Count).unwrap();
    assert!(before.confirmed.is_empty() && before.uncertain.is_empty());
    let mut tables = SimulatorTables::after_pending_adds(handle, &[1, 3]).unwrap();
    tables.add_created(2).unwrap();
    crate::simulator_table::install(tables);
    let result = |kind| {
        let items = lot_query_candidates(LOTS[0], 15, kind).unwrap();
        (items.confirmed, items.uncertain)
    };
    assert_eq!(result(QueryKind::Count), (vec![1], vec![3]));
    assert_eq!(result(QueryKind::Collect), (vec![1, 2], vec![3]));
    crate::simulator_table::with(handle, |tables| {
        tables.destroy(1);
        tables.destroy(3);
    })
    .unwrap();
    assert_eq!(result(QueryKind::Count), (vec![], vec![]));
    assert_eq!(result(QueryKind::Collect), (vec![2], vec![]));
    crate::simulator_table::install(SimulatorTables::after_pending_adds(handle, &[2]).unwrap());
    assert_eq!(result(QueryKind::Count), (vec![2], vec![]));
}

#[test]
fn created_objects_follow_manager_join_order_and_current_room() {
    let _fixture = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut first = member(1, None);
    first.managed_record = None;
    let mut second = member(2, None);
    second.managed_record = None;
    let world = NativeObjects::from_saved([first, second, member(3, None)]).unwrap();
    let _reader = mount(
        world,
        HashMap::from([(1, at(Some(15))), (2, at(Some(15))), (3, at(Some(16)))]),
    );
    {
        let mut registry = READERS.lock().unwrap();
        let reader = registry.active.as_mut().unwrap();
        for (id, order) in [(1, 2), (2, 1)] {
            reader.dynamic.insert(
                id,
                DynamicObject {
                    manager: Some(LOTS[0]),
                    manager_order: order,
                    published: true,
                    ..Default::default()
                },
            );
        }
    }
    check(LOTS[0], -1, &[3, 2, 1], &[]);
    check(LOTS[0], 15, &[2, 1], &[]);
    {
        let mut registry = READERS.lock().unwrap();
        let reader = registry.active.as_mut().unwrap();
        reader.locations.insert(2, at(Some(16)));
        reader.query_revision += 1;
    }
    check(LOTS[0], 15, &[1], &[]);
    check(LOTS[0], 16, &[3, 2], &[]);
}

#[test]
fn a_detached_root_gives_its_slot_children_a_known_out_of_world_location() {
    let _fixture = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut root = placed(7, DETACHED_POSITION, Default::default(), None);
    root.location = Some(NativeLocation {
        flags: 0,
        x: 0.0,
        z: 0.0,
        level: i32::MAX,
    });
    let objects = NativeObjects::from_saved([
        root,
        member(8, Some(7)),
        placed(9, [1.0, 2.0, 3.0], Default::default(), Some(7)),
    ])
    .unwrap();
    let _reader = mount(objects, HashMap::new());
    check(LOTS[0], -1, &[8], &[]);
    check(LOTS[0], 0, &[], &[]);
    check(LOTS[0], 15, &[], &[]);
}
