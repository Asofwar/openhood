use super::*;
use crate::route_search::{
    geometry::tests::Fixture,
    goal_slot::{generate, SlotDestination},
    world::tests::object,
    world_lot::tests::lot_package,
    SearchWorld,
};
use oh_formats::{lot::StaticSlot, objd};
use oh_world::native_objects::{NativeObjects, NativeParent};

const TABLE: Tgi = Tgi {
    type_id: oh_formats::lot::RSLT_TYPE,
    group: 0,
    instance: 9,
};
const CATALOG: Tgi = Tgi {
    type_id: oh_formats::types::OBJD,
    ..TABLE
};
const CROSSING: [[f32; 2]; 4] = [[0.8, 0.3], [1.1, 0.3], [1.1, 0.7], [0.8, 0.7]];

fn check(bits: u64) -> SlotGoalCheck {
    SlotGoalCheck {
        point: RoutePoint::at([0.25, 5.0, 0.5], 0),
        object: 41,
        lot: Some(0x77),
        path_type: 0,
        options: RouteOptions {
            primary: bits,
            secondary: 0,
        },
        blocking: bits & 0x1004 != 0,
        reference: 0,
    }
}

fn slot(name_hash: u32, x: f32) -> StaticSlot {
    StaticSlot {
        name_hash,
        bone_hash: 0,
        flags: None,
        matrix: [
            [1.0, 0.0, 0.0, x],
            [0.0, 1.0, 0.0, 0.0],
            [0.0, 0.0, 1.0, 0.0],
        ],
        offset: None,
    }
}

fn with_shapes(categories: &[i8], run: impl FnOnce(&mut SavedSearchWorld<'_>)) {
    with_lot(&lot_package(0., [0, 0]), categories, run);
}

fn with_lot(
    package: &oh_dbpf::Package,
    categories: &[i8],
    run: impl FnOnce(&mut SavedSearchWorld<'_>),
) {
    let mut fixture = Fixture::on_floor(0);
    let entries: Vec<_> = categories
        .iter()
        .map(|&kind| (fixture.outlined_shape(kind, &CROSSING), u64::MAX))
        .collect();
    fixture.leaf(0, &entries);
    let mut target = object(41, [1.75, 5.0, 0.5], Some(0));
    target.group = 0x77;
    target.slot_resource = Some(TABLE);
    target.catalog = Some(CATALOG);
    let mut objects = NativeObjects::from_saved([
        target,
        object(101, [1.0, 5.0, 0.5], Some(0)),
        object(102, [1.0, 5.0, 0.5], Some(0)),
    ])
    .unwrap();
    objects.set_slot_enabled(41, APPROACH_SLOT, false);
    let mut world =
        SavedSearchWorld::new(&objects, package, [0x77], None, &|_, _| Some(0.0)).unwrap();
    world.portals = vec![(0x77, fixture.lot())].into();
    world.slots.catalogs.borrow_mut().insert(CATALOG, None);
    world
        .slots
        .tables
        .borrow_mut()
        .insert(TABLE, vec![slot(1, -1.5)]);
    run(&mut world);
}

fn slot_package(sectors: u8, pool_owner: Option<u64>) -> oh_dbpf::Package {
    let base = lot_package(0., [0, 0]);
    let mut writer = oh_dbpf::PackageWriter::new();
    for entry in base.entries() {
        let mut data = base.read(entry).unwrap();
        if entry.tgi == oh_formats::lot::floors::floor_mask_key(0x77) {
            data.to_mut()[16..20].fill(sectors);
        }
        writer.add(entry.tgi, &data, false).unwrap();
    }
    if let Some(owner) = pool_owner {
        let mut deck = [1i32, 2, 2, 2].map(i32::to_le_bytes).concat();
        deck.extend([9i32; 4].map(i32::to_le_bytes).concat());
        deck.extend([-1i32; 28].map(i32::to_le_bytes).concat());
        writer
            .add(
                oh_formats::lot::floors::deck_foundation_key(0x77),
                &deck,
                false,
            )
            .unwrap();
        let key = Tgi {
            type_id: managers::POOLS_TYPE,
            group: 0,
            instance: 0x77,
        };
        let mut bytes = [7u32, 1].map(u32::to_le_bytes).concat();
        bytes.extend([0; 6]);
        bytes.extend(owner.to_le_bytes());
        writer.add(key, &bytes, false).unwrap();
    }
    oh_dbpf::Package::from_bytes(writer.finish().unwrap()).unwrap()
}

/// A lot of the library has lists of a version and no rows.
#[test]
fn a_direct_slot_is_answered_on_a_lot_without_a_list_of_owners() {
    let list = |type_id, version: u32| {
        let key = Tgi {
            type_id,
            group: 0,
            instance: 0x77,
        };
        (key, Some(version.to_le_bytes().to_vec()))
    };
    let lists = [
        list(managers::PLATFORMS_TYPE, 1),
        list(managers::POOLS_TYPE, 7),
    ];
    let package = slot_package(15, None).with_overlay(lists).unwrap();
    with_lot(&package, &[], |world| {
        assert_eq!(world.direct_slot(41, 1, false, 101, 0x2108, false), Ok(0));
    });
}

#[test]
fn direct_slot_requires_an_enabled_matching_row_even_for_zero() {
    with_lot(&slot_package(15, None), &[], |world| {
        let query =
            |object, name, path, exit| world.direct_slot(object, name, true, 101, path, exit);
        assert_eq!(query(99, 1, 0, false), Ok(8));
        assert_eq!(query(101, 1, 0, false), Ok(8));
        for (path, exit) in [(0, false), (0x2108, false), (0x2108, true)] {
            assert_eq!(query(41, 0, path, exit), Ok(8));
        }
        world.slots.tables.borrow_mut().insert(
            TABLE,
            vec![slot(APPROACH_SLOT, -1.5), slot(0, -1.5), slot(0, 0.25)],
        );
        assert_eq!(query(41, APPROACH_SLOT, 0, false), Ok(8));
        assert_eq!(query(41, 0, 0, false), Ok(0));
    });
}

#[test]
fn arbitrary_point_preserves_blocking_reason_without_slot_lookup() {
    with_lot(&slot_package(15, None), &[1], |world| {
        let point = [0.25, 5., 0.5];
        world.slots.tables.borrow_mut().insert(TABLE, Vec::new());
        assert_eq!(world.direct_point(41, point, 102, 0), Ok(3));
        assert_eq!(world.direct_point(41, point, 101, 0), Ok(0));
        assert_eq!(world.direct_point(900, point, 0, 0), Ok(0));
        world.filter.options = [OVERRIDE, 0];
        assert_eq!(world.direct_point(41, point, 0, 0), Ok(0));
    });
}

#[test]
fn direct_slot_preserves_numeric_reasons_filter_and_reference() {
    let package = slot_package(15, None);
    for (category, code) in [(1, 3), (12, 4), (9, 6), (10, 7)] {
        with_lot(&package, &[category], |world| {
            assert_eq!(world.direct_slot(41, 1, false, 0, 0, false), Ok(code));
            world.filter.options = [OVERRIDE, u64::MAX];
            assert_eq!(world.direct_slot(41, 1, false, 0, 0, false), Ok(0));
        });
    }
    with_lot(&package, &[1], |world| {
        assert_eq!(world.direct_slot(41, 1, true, 101, 0, false), Ok(0));
        assert_eq!(world.direct_slot(41, 1, true, 102, 0, false), Ok(3));
        world.filter.options[0] = PASS_THROUGH_OBJECTS;
        assert_eq!(world.direct_slot(41, 1, false, 0, 0, false), Ok(0));
    });
}

#[cfg(native_stubs)]
#[test]
fn mounted_direct_slot_uses_real_rows_and_the_independent_people_switch() -> anyhow::Result<()> {
    use crate::saved_native_reader::{
        set_human_spatial, slot_obstruction, SavedNativeReader, TEST_WORLD,
    };

    let _serial = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut chunk = b"RSLT".to_vec();
    chunk.extend([4u32, 1, 0, 0, 0, 0, 17, 0].map(u32::to_le_bytes).concat());
    chunk.extend(
        slot(17, 1.)
            .matrix
            .into_iter()
            .flatten()
            .flat_map(f32::to_le_bytes),
    );
    chunk.extend(0u32.to_le_bytes());
    let mut bytes = [
        3,
        1,
        0,
        0,
        1,
        1,
        0,
        TABLE.type_id,
        0,
        44,
        chunk.len() as u32,
    ]
    .map(u32::to_le_bytes)
    .concat();
    bytes.extend(chunk);
    let mut writer = oh_dbpf::PackageWriter::new();
    writer.add(TABLE, &bytes, true)?;
    let invalid = Tgi {
        instance: 10,
        ..TABLE
    };
    writer.add(invalid, b"broken", false)?;
    let _mount = crate::save_resource_scope::mount_saved_world(
        oh_dbpf::Package::from_bytes(writer.finish()?)?.into(),
        None,
        None,
    )?;
    let mut target = object(41, [3., 1., 1.], None);
    target.slot_resource = Some(TABLE);
    let mut broken = object(42, [3., 1., 1.], None);
    broken.slot_resource = Some(invalid);
    let mut occupant = object(43, [4., 1., 1.], None);
    occupant.spatial.steering = true;
    occupant.spatial.steering_kind = 1;
    occupant.spatial.sim = true;
    occupant.spatial.query_visible = true;
    occupant.spatial.physics_visible_for_los = Some(true);
    occupant.managed_record = Some(0);
    let reader = SavedNativeReader::mount(
        NativeObjects::from_saved([target, broken, occupant])?,
        [],
        vec![],
        1,
        vec![],
        Default::default(),
        Some(crate::saved_world_routing::routing_fixture(0, false)),
    )?;
    assert_eq!(set_human_spatial(43), 1);
    for (path, exit) in [(0, false), (0x2108, false), (0x2108, true)] {
        assert_eq!(slot_obstruction(41, 0, true, [0; 2], 43, path, exit), 8);
    }
    let ask = |people, flags, ignored| {
        slot_obstruction(
            41,
            17,
            people,
            [OVERRIDE | 0x20000 | flags, 0],
            ignored,
            0,
            false,
        )
    };
    assert_eq!(ask(false, 0, 0), 0);
    assert_eq!(ask(true, 0, 0), 1);
    assert_eq!(ask(false, primary::BLOCKED_BY_PEOPLE, 0), 1);
    assert_eq!(ask(true, 0, 43), 0);
    assert!(reader.unsupported_calls()?.is_empty());
    assert_eq!(slot_obstruction(42, 17, false, [0; 2], 0, 0, false), 8);
    assert_eq!(
        reader.unsupported_calls()?["RouteManager_IsSlotUnobstructed"],
        1
    );
    Ok(())
}

#[test]
fn direct_slot_needs_a_floor_sector_before_the_pool_owner_exemption() {
    for (mask, owner, expected) in [(7, 41, 8), (8, 41, 0), (8, 42, 3)] {
        with_lot(&slot_package(mask, Some(owner)), &[1], |world| {
            world.lots[0].deck.cache_kind(9, Some(3));
            assert_eq!(world.direct_slot(41, 1, false, 0, 0, false), Ok(expected));
            world.filter.options[0] = primary::DISABLE_PLANNING_AS_PEDESTRIAN;
            let in_pool = if expected == 0 { 0 } else { 8 };
            assert_eq!(world.direct_slot(41, 1, false, 0, 0, false), Ok(in_pool));
        });
    }
    with_lot(&slot_package(15, None), &[], |world| {
        world.filter.options[0] = OVERRIDE;
        for (offset, expected) in [(0.25, 8), (0.5, 0), (-1.75, 0)] {
            world
                .slots
                .tables
                .borrow_mut()
                .insert(TABLE, vec![slot(1, offset)]);
            assert_eq!(world.direct_slot(41, 1, false, 0, 0, false), Ok(expected));
        }
    });
}

#[test]
fn direct_slot_checks_the_chosen_end_after_portal_alignment() {
    use crate::route_search::planner::{
        portal_cost::{PortalObject, PortalVariant},
        portal_search::NodePoint,
    };
    with_lot(&slot_package(8, None), &[], |world| {
        let end = |x| NodePoint {
            x,
            z: 0.5,
            level: 0,
        };
        let portal = PortalObject {
            owner: 41,
            ends: [end(0.25), end(1.5)],
            permissions: 2,
            variants: vec![PortalVariant {
                mask: 0x108,
                points: [end(0.25), end(1.5), end(1.5), end(0.75)],
            }],
            ..Default::default()
        };
        let tables = &mut std::sync::Arc::get_mut(&mut world.portals).unwrap()[0].1;
        tables.connectivity_mut().portal_list = vec![portal.into()];
        world.filter.options[0] = OVERRIDE;
        assert_eq!(world.direct_slot(41, 1, false, 0, 0, true), Ok(0));
        assert_eq!(world.direct_slot(41, 1, false, 0, 0x2108, false), Ok(0));
        assert_eq!(world.direct_slot(41, 1, false, 0, 0x2108, true), Ok(8));
    });
}

#[test]
fn wall_mount_default_and_explicit_tests_have_distinct_people_rules() {
    let selected = |bits, wall| Tests::select(check(bits).options, wall);
    assert_eq!(
        selected(0, false),
        Tests {
            geometry: true,
            line_of_sight: false,
            people: false
        }
    );
    assert_eq!(
        selected(0, true),
        Tests {
            geometry: false,
            line_of_sight: true,
            people: true
        }
    );
    assert_eq!(
        selected(OVERRIDE, true),
        Tests {
            geometry: false,
            line_of_sight: false,
            people: false
        }
    );
    assert_eq!(
        selected(OVERRIDE | 0x38000, false),
        Tests {
            geometry: true,
            line_of_sight: true,
            people: false
        }
    );
    assert_eq!(
        selected(OVERRIDE | 0x20000, false),
        Tests {
            geometry: false,
            line_of_sight: false,
            people: true
        }
    );
}

#[test]
fn slot_destination_checks_a_real_saved_shape_and_keeps_its_owner_only_when_rejected() {
    with_shapes(&[1], |world| {
        let mut goal = SlotDestination {
            object: 41,
            reference: 0,
            snap: true,
            slot_type: 0,
            tag: 17,
            weight: 2.0,
            slots: &[(9, 5.0), (1, 0.25)],
        };
        let refused = generate(&goal, 0, check(0).options, world).unwrap();
        assert_eq!(refused.blocker, Some(101));
        assert_eq!(refused.rejected.len(), 1);
        assert!(refused.accepted.is_empty());
        let point = refused.rejected[0];
        assert_eq!(point.xyz(), [0.25, 5.0, 0.5]);
        assert_eq!((point.slot_hash, point.tag, point.weight), (1, 17, 0.5));
        for (bits, reference) in [(PASS_THROUGH_OBJECTS, 0), (0, 101), (OVERRIDE, 0)] {
            goal.reference = reference;
            let allowed = generate(&goal, 0, check(bits).options, world).unwrap();
            assert_eq!(allowed.blocker, None);
            assert_eq!(allowed.accepted, [point]);
            assert!(allowed.rejected.is_empty());
        }
    });
}

#[test]
fn visibility_requires_a_body_and_no_lot_means_no_segment() {
    with_shapes(&[1], |world| {
        let clear = Ok(SlotGoalVerdict::default());
        assert_eq!(world.check_slot_goal(&check(OVERRIDE | 0x10000)), clear);
        let mut query = check(0);
        query.lot = None;
        assert_eq!(world.check_slot_goal(&query), clear);
        world.slots.catalogs.borrow_mut().insert(
            CATALOG,
            Some(objd::Routing {
                wall_placement: 0x4000,
                ..Default::default()
            }),
        );
        assert_eq!(world.check_slot_goal(&check(0)), clear);
        assert_eq!(
            world.check_slot_goal(&check(OVERRIDE | 0x8000)),
            Ok(SlotGoalVerdict {
                blocked: true,
                blocker: 101
            })
        );
    });
}

#[test]
fn strict_priority_replaces_the_complete_reason_and_retains_the_first_equal_owner() {
    for (categories, code, owner) in [
        ([1, 1], 3, 101),
        ([1, 9], 6, 102),
        ([9, 1], 6, 101),
        ([9, 10], 7, 0),
        ([19, 24], 0, 0),
    ] {
        with_shapes(&categories, |world| {
            assert_eq!(
                world.slot_geometry(&check(0)),
                Ok(Obstruction { code, owner })
            );
        });
    }
}

#[test]
fn a_slot_inside_its_owner_skips_the_other_crossing_shape() {
    with_shapes(&[1, 1], |world| {
        let mut request = check(0);
        request.object = 101;
        request.point = RoutePoint::at([1.0, 5.0, 0.5], 0);
        assert_eq!(world.slot_geometry(&request), Ok(Obstruction::CLEAR));
    });
}

#[test]
fn a_long_projected_approach_rechecks_walls_even_with_pass_through_enabled() {
    with_shapes(&[1], |world| {
        let mut request = check(primary::PASS_THROUGH_WALLS);
        request.object = 101;
        for (left, expected) in [(1.1, Obstruction::CLEAR), (1.75, Obstruction::WALL)] {
            let mut fixture = Fixture::on_floor(0);
            let target =
                fixture.outlined_shape(9, &[[left, 0.3], [1.9, 0.3], [1.9, 0.7], [left, 0.7]]);
            let wall =
                fixture.outlined_shape(12, &[[1.01, 0.3], [1.08, 0.3], [1.08, 0.7], [1.01, 0.7]]);
            // The root starts at (-1,-1). Tile (1,0) is bit 10, outside
            // the initial slot query in (0,0), but in the segment.
            fixture.leaf(0, &[(target, 1 << 10), (wall, 1 << 10)]);
            world.portals = vec![(0x77, fixture.lot())].into();
            assert_eq!(
                world.route_footprints_near(&request.point, 0.123, true, 0),
                Ok(Some(Vec::new()))
            );
            assert_eq!(world.slot_geometry(&request), Ok(expected));
        }
    });
}

#[test]
fn a_dynamic_obstacle_uses_both_blocking_bits_but_does_not_name_an_owner() {
    with_shapes(&[20], |world| {
        assert_eq!(world.slot_geometry(&check(0)), Ok(Obstruction::CLEAR));
        for bits in [0x4, 0x1000] {
            assert_eq!(
                world.slot_geometry(&check(bits)),
                Ok(Obstruction { code: 1, owner: 0 })
            );
        }
    });
}

#[test]
fn near_walls_take_precedence_but_segment_only_options_are_local_to_the_segment() {
    with_shapes(&[12], |world| {
        let query = check(primary::PASS_THROUGH_WALLS);
        assert_eq!(world.slot_geometry(&query), Ok(Obstruction::WALL));
        assert_eq!(
            world.slot_segment(&query, 0x77, [1.75, 0.5], Segment::Normal),
            Ok(Obstruction::CLEAR)
        );
        assert_eq!(
            world.slot_segment(&query, 0x77, [1.75, 0.5], Segment::WallsOnly),
            Ok(Obstruction::WALL)
        );
        assert_eq!(
            world.slot_segment(&check(0), 0x77, [1.75, 0.5], Segment::ThroughWall),
            Ok(Obstruction::CLEAR)
        );
        assert_eq!(
            world.slot_segment(&check(0), 0x77, [0.6, 0.5], Segment::Normal),
            Ok(Obstruction::CLEAR)
        );
    });
    with_shapes(&[16], |world| {
        assert_eq!(world.slot_geometry(&check(0)), Ok(Obstruction::CLEAR));
        assert_eq!(
            world.slot_geometry(&check(INCLUDE_LOT_TERRAIN)),
            Ok(Obstruction { code: 7, owner: 0 })
        );
    });
}

#[test]
fn approach_slot_ignores_its_enabled_flag_and_can_shortcut_the_segment() {
    with_shapes(&[1], |world| {
        world.slots.catalogs.borrow_mut().insert(
            CATALOG,
            Some(objd::Routing {
                build_categories: 0x20000,
                ..Default::default()
            }),
        );
        assert_eq!(
            world.slot_geometry(&check(0)),
            Ok(Obstruction { code: 8, owner: 0 })
        );
        world
            .slots
            .tables
            .borrow_mut()
            .get_mut(&TABLE)
            .unwrap()
            .push(slot(APPROACH_SLOT, -1.25));
        assert_eq!(world.slot_matrix(41, APPROACH_SLOT), Ok(None));
        assert_eq!(world.slot_geometry(&check(0)), Ok(Obstruction::CLEAR));
    });
}

#[test]
fn a_platform_and_a_route_exclusion_ignore_only_the_marked_owner() {
    with_shapes(&[1, 1], |world| {
        assert!(!world.is_platform_owner(0x77, 101).unwrap());
        world.slots.platforms.borrow_mut().insert(0x77, vec![101]);
        let query = check(PLATFORMS_NOT_BLOCKING);
        assert_eq!(
            world.slot_geometry(&query),
            Ok(Obstruction {
                code: 3,
                owner: 102
            })
        );
        world.filter.ignored.push(102);
        assert_eq!(world.slot_geometry(&query), Ok(Obstruction::CLEAR));
        assert_eq!(
            world.slot_geometry(&check(0)),
            Ok(Obstruction {
                code: 3,
                owner: 101
            })
        );
    });
}

#[test]
fn parent_and_immediate_child_exclusions_are_independent() {
    let mut states = Vec::new();
    for id in 40..=43 {
        let mut state = object(id, [0.0; 3], None);
        state.spatial.slots = true;
        if id > 40 {
            state.transform.as_mut().unwrap().parent = Some(NativeParent {
                guid: id - 1,
                slot_hash: 1,
                flags: [1, 0],
            });
        }
        states.push(state);
    }
    let objects = NativeObjects::from_saved(states).unwrap();
    let package = lot_package(0.0, [0, 0]);
    let world = SavedSearchWorld::new(&objects, &package, [], None, &|_, _| None).unwrap();
    for flags in [
        0,
        IGNORE_PARENT,
        IGNORE_CHILDREN,
        IGNORE_PARENT | IGNORE_CHILDREN,
    ] {
        let request = check(flags);
        assert_eq!(
            world.slot_excludes(&request, 40),
            flags & IGNORE_PARENT != 0
        );
        assert!(world.slot_excludes(&request, 41));
        assert_eq!(
            world.slot_excludes(&request, 42),
            flags & IGNORE_CHILDREN != 0
        );
        assert!(!world.slot_excludes(&request, 43));
    }
}

#[test]
fn a_segment_between_two_points_names_the_highest_cause() {
    let ends = [[0.25, 0.5], [1.75, 0.5]];
    for (category, options, code) in [
        (1, 0, 3),
        (1, PASS_THROUGH_OBJECTS, 0),
        (9, 0, 6),
        (12, 0, 4),
        (12, primary::PASS_THROUGH_WALLS, 0),
        (10, 0, 7),
        (16, 0, 0),
        (16, INCLUDE_LOT_TERRAIN, 7),
        (19, 0, 7),
        (24, 0, 7),
        (20, 0, 0),
        (20, primary::BLOCKED_BY_PEOPLE, 1),
    ] {
        with_shapes(&[category], |world| {
            world.filter.options[0] = options;
            assert_eq!(
                world.segment_blocker(ends, 0, [0; 2], 0),
                Ok(code),
                "category {category}, options {options:x}"
            );
        });
    }
    with_shapes(&[1, 1], |world| {
        let ask = |ignored| world.segment_blocker(ends, 0, ignored, 0);
        assert_eq!(ask([101, 0]), Ok(3));
        assert_eq!(ask([0, 102]), Ok(3));
        assert_eq!(ask([101, 102]), Ok(0));
        // An object that left the world excludes nothing.
        assert_eq!(ask([900, 102]), Ok(3));
        // A clear segment, a floor without shapes and a start off the lots.
        assert_eq!(
            world.segment_blocker([ends[0], [0.6, 0.5]], 0, [0; 2], 0),
            Ok(0)
        );
        assert_eq!(world.segment_blocker(ends, 1, [0; 2], 0), Ok(0));
        assert_eq!(
            world.segment_blocker([[-9., 0.5], ends[1]], 0, [0; 2], 0),
            Ok(8)
        );
    });
}

#[test]
fn the_highest_code_wins_whatever_the_order_of_the_shapes() {
    let ends = [[0.25, 0.5], [1.75, 0.5]];
    for (categories, code) in [
        ([1, 12], 4),
        ([12, 1], 4),
        ([20, 1], 3),
        ([9, 12], 6),
        ([9, 10], 7),
    ] {
        with_shapes(&categories, |world| {
            world.filter.options[0] = primary::BLOCKED_BY_PEOPLE;
            let answer = world.segment_blocker(ends, 0, [0; 2], 0);
            assert_eq!(answer, Ok(code), "{categories:?}");
        });
    }
}

/// Only a contour around a standing Sim answers with code 1.
#[test]
#[cfg(native_stubs)]
fn contours_of_scripts_meet_a_segment_by_their_group_and_kind() {
    use crate::saved_world_routing::Settled;

    let outline = || vec![CROSSING.to_vec()];
    let around = |high| Settled::around_sim(102, (0x77, 0), outline(), high);
    for (contour, code) in [
        (around(true), 1),
        (around(false), 0),
        (Settled::private(102, (0x77, 0), outline(), 35.0), 0),
    ] {
        with_shapes(&[], |world| {
            world.filter.options[0] = primary::BLOCKED_BY_PEOPLE;
            let lots = std::sync::Arc::make_mut(&mut world.portals);
            lots[0].1.geometry.as_mut().unwrap().arrive(&contour);
            let answer = world.segment_blocker([[0.25, 0.5], [1.75, 0.5]], 0, [0; 2], 0);
            assert_eq!(answer, Ok(code));
        });
    }
}

#[test]
#[cfg(native_stubs)]
fn an_unreadable_shape_of_an_ignored_object_refuses_nothing() {
    with_shapes(&[1], |world| {
        let lots = std::sync::Arc::make_mut(&mut world.portals);
        lots[0].1.geometry.as_mut().unwrap().mark_stale(101);
        let ask = |ignored| world.segment_blocker([[0.25, 0.5], [1.75, 0.5]], 0, ignored, 0);
        assert_eq!(ask([0; 2]), Err(Unsupported));
        assert_eq!(ask([101, 0]), Ok(0));
        assert_eq!(ask([0, 101]), Ok(0));
    });
}

#[test]
fn secondary_wall_segment_requires_more_than_nine_tenths() {
    assert_eq!(wall_check_end([0.9, 0.0], [0.0, 0.0]), None);
    assert_eq!(wall_check_end([1.0, 2.0], [3.0, 2.0]), Some([2.5, 2.0]));
}
