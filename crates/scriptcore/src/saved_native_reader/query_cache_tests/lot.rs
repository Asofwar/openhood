//! Synthetic lot-manager snapshots exercise both lookup paths.

use super::*;
use anyhow::Context;
use oh_world::native_objects;

mod contours;
mod loaded;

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

/// Owner 17 of the shoreline fixture's single lot shape, standing at world
/// (30, 0, 40.5) on lot 5. The saved shape covers lot X/Z 0.2..1.2 and
/// 0.3..1.3; the lot origin is at world (30, 40) without rotation.
fn mount_shape_owner() -> anyhow::Result<SavedNativeReader> {
    mount_shape_owner_with(0, None)
}

/// The owner's shape and placement are on `level`; `others` stand beside it
/// on the same level.
/// Loads a footprint for the owner whose areas have these flags and floor
/// offsets. Area `n` is named `n + 1`; the first one makes the saved shape.
fn load_areas(areas: &[(u32, i8)]) -> anyhow::Result<()> {
    load_slot_areas(areas, &[])
}

/// The names of the slot areas follow those of the placement areas.
fn load_slot_areas(areas: &[(u32, i8)], slots: &[(u32, i8)]) -> anyhow::Result<()> {
    use crate::footprints::{FootprintState, SavedFootprint};
    use oh_formats::footprint::{Area, Footprint};

    let mut list = (0_u8..)
        .zip(areas.iter().chain(slots))
        .map(|(n, &(flags, level_offset))| {
            let [x, far] = [0.2, 1.2].map(|x| x + f32::from(n) * 1.5);
            Area {
                name: u32::from(n) + 1,
                priority: 0,
                flags,
                points: vec![[x, -0.2], [far, -0.2], [far, 0.8], [x, 0.8]],
                intersection: 0,
                surface_type: 0,
                extra_mask: None,
                surface_attributes: 0,
                level_offset,
                height: None,
                bounds: [x, -0.2, far, 0.8],
            }
        })
        .collect::<Vec<_>>();
    let resource = Footprint {
        version: 6,
        slots: list.split_off(areas.len()),
        areas: list,
    };
    let saved = SavedFootprint {
        registered: true,
        angle: None,
        resources: [None; 2],
        states: [areas, slots].map(|list| list.iter().map(|area| area.0).collect()),
    };
    let state = FootprintState::new(saved, [Some(&resource); 2]).context("footprint state")?;
    let mut readers = READERS.lock().unwrap();
    let reader = readers.active.as_mut().unwrap();
    reader
        .footprints
        .insert(17, footprints::ObjectFootprint::Loaded(state));
    Ok(())
}

/// The saved flags of a chair at a table enable an area that its saved shape
/// lacks. The shape it does have still tells where the areas are.
#[test]
fn a_saved_shape_without_one_of_the_enabled_areas_can_be_rebuilt() -> anyhow::Result<()> {
    let _guard = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let _mounted = mount_shape_owner()?;
    load_areas(&[(0x7, 0), (0x7, 0), (0x2, 0)])?;
    footprints::enable(17, 2, false);
    assert_outline(&shape_outline(), &SAVED_SHAPE);
    footprints::enable(17, 1, false);
    assert!(shape_outline().is_empty());
    footprints::enable(17, 1, true);
    assert_outline(&shape_outline(), &SAVED_SHAPE);
    // A shape that none of the areas makes says nothing about them.
    footprints::enable(17, 2, true);
    load_areas(&[(0x2, 1), (0x6, 0)])?;
    footprints::enable(17, 2, false);
    assert!(is_stale());
    Ok(())
}

/// A shape is for one floor and has no areas for the others.
#[test]
fn an_area_of_another_floor_does_not_belong_to_the_shape() -> anyhow::Result<()> {
    let _guard = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let _mounted = mount_shape_owner()?;
    load_areas(&[(0x6, 0), (0x6, 1)])?;
    footprints::enable(17, 2, false);
    assert_outline(&shape_outline(), &SAVED_SHAPE);
    footprints::enable(17, 1, false);
    assert!(shape_outline().is_empty());
    footprints::enable(17, 1, true);
    assert_outline(&shape_outline(), &SAVED_SHAPE);
    Ok(())
}

/// An object over several floors, such as a diving board, has a shape for
/// each. Every shape is made of the areas for its own floor.
#[test]
fn a_footprint_over_two_floors_is_rebuilt_floor_by_floor() -> anyhow::Result<()> {
    let _guard = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let _mounted = mount_shape_owner()?;
    let upper = {
        let mut readers = READERS.lock().unwrap();
        let routing = readers.active.as_mut().unwrap().routing.as_mut().unwrap();
        routing
            .add_floor_shape(5, 1, 1, &shifted(1.5))
            .context("second shape")?
    };
    let outline = |index| {
        let readers = READERS.lock().unwrap();
        let routing = readers.active.as_ref().unwrap().routing.as_ref().unwrap();
        routing.outlines().get(&(5, index)).cloned()
    };
    load_areas(&[(0x6, 0), (0x6, 1), (0x2, 1)])?;
    footprints::enable(17, 1, false);
    assert!(!is_stale());
    assert_eq!(outline(1), Some(vec![]));
    assert_outline(&outline(upper).context("upper outline")?, &shifted(1.5));
    footprints::enable(17, 3, true);
    assert_eq!(outline(upper).context("upper outline")?.len(), 2);
    footprints::enable(17, 2, false);
    assert_outline(&outline(upper).context("upper outline")?, &shifted(3.));
    // Areas that do not make one of the saved shapes make new ones.
    load_areas(&[(0x6, 0), (0x2, 0), (0x6, 1)])?;
    footprints::enable(17, 1, false);
    assert!(!is_stale());
    let shapes = built_shapes().context("no shapes")?;
    let [(1, [first, _], 1)] = &shapes[..] else {
        panic!("{shapes:?}");
    };
    assert_outline(first, &shifted(3.));
    Ok(())
}

/// The original adds a shape for the floor of an area that was enabled, also
/// where the lot has no routing data for it.
#[test]
fn an_area_on_a_floor_that_the_lot_lacks_adds_its_shape() -> anyhow::Result<()> {
    let _guard = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    // Refused around the object, which covers every floor.
    let refuses = || {
        let readers = READERS.lock().unwrap();
        let routing = readers.active.as_ref().unwrap().routing.as_ref().unwrap();
        let around = routing
            .misplaced()
            .any(|(id, reach)| id == 17 && reach.is_some());
        (routing.stale_shapes().contains(&17), around)
    };
    let on = || {
        let shapes = built_shapes().unwrap_or_default().into_iter();
        shapes.map(|(floor, ..)| floor).collect::<Vec<_>>()
    };
    for floors in [1, 2] {
        let _mounted = mount_shape_owner()?;
        if floors == 2 {
            let mut readers = READERS.lock().unwrap();
            let routing = readers.active.as_mut().unwrap().routing.as_mut().unwrap();
            routing
                .add_floor_shape(5, 1, 1, &shifted(1.5))
                .context("second shape")?;
        }
        load_areas(&[(0x6, 0), (0x6, 1), (0x2, 2), (0xa, 2)])?;
        for area in [3, 4] {
            footprints::enable(17, area, true);
            assert_eq!(refuses(), (false, false), "area {area}, {floors} shapes");
            assert_eq!(on(), [0, 1, 2], "area {area}, {floors} shapes");
            footprints::enable(17, 1, false);
            assert_eq!(on(), [1, 2], "area {area}, {floors} shapes");
            footprints::enable(17, 2, false);
            assert_eq!(refuses(), (false, false), "area {area}, {floors} shapes");
            assert_eq!(on(), [2], "area {area}, {floors} shapes");
            footprints::enable(17, 2, true);
            assert_eq!(on(), [1, 2], "area {area}, {floors} shapes");
            footprints::enable(17, area, false);
            assert_eq!(refuses(), (false, false), "area {area}, {floors} shapes");
            assert!(shape_outline().is_empty());
            footprints::enable(17, 1, true);
            assert_eq!(refuses(), (false, false), "area {area}, {floors} shapes");
        }
    }
    Ok(())
}

/// Areas with this flag make the second group of the shape. A change of it
/// builds the whole shape anew.
#[test]
fn an_area_of_the_second_group_stays_out_of_the_first() -> anyhow::Result<()> {
    let _guard = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let _mounted = mount_shape_owner()?;
    load_areas(&[(0x6, 0), (0xe, 0), (0x2, 0)])?;
    footprints::enable(17, 3, true);
    assert_eq!(shape_outline().len(), 2);
    footprints::enable(17, 2, false);
    assert_eq!(shape_outline().len(), 2);
    footprints::enable(17, 2, true);
    assert_eq!(shape_outline().len(), 2);
    Ok(())
}

/// The floor, the first two groups and the number of references of each
/// shape that was built anew for the owner.
type BuiltShape = (i8, [Vec<Vec<[f32; 2]>>; 2], usize);

fn built_shapes() -> Option<Vec<BuiltShape>> {
    let readers = READERS.lock().unwrap();
    let routing = readers.active.as_ref().unwrap().routing.as_ref().unwrap();
    let settled = routing.settled().get(&17)?;
    let shapes = settled.geometry.object_shapes().map(|shape| {
        let group = |at: usize| shape.groups[at].contours.clone();
        let references = settled.geometry.proxies(shape.index).unwrap_or_default();
        let level = shape.level_offset;
        (level, [group(0), group(1)], references.len())
    });
    Some(shapes.collect())
}

fn carry_refusals() -> Vec<(u64, String)> {
    motion::CARRY_REFUSED.with(|refused| std::mem::take(&mut *refused.borrow_mut()))
}

/// The trace names a refusal once, also when changed flags started it.
#[test]
fn a_refusal_after_changed_flags_has_a_trace_line() -> anyhow::Result<()> {
    let _guard = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let _mounted = mount_shape_owner()?;
    let refused = |cause: &str| vec![(17, cause.to_owned())];
    // None of these areas makes the saved shape.
    load_areas(&[(0x2, 1), (0x6, 0)])?;
    carry_refusals();
    footprints::enable(17, 2, false);
    assert!(is_stale());
    assert_eq!(carry_refusals(), refused("no_outline"));
    motion::recarry(17);
    assert_eq!(carry_refusals(), []);
    Ok(())
}

/// The flags of an object with several shapes can go back on another lot.
#[test]
fn a_dive_on_another_lot_ends_with_the_shapes_there() -> anyhow::Result<()> {
    let _fixture = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let _resources = mount_stage_and_lots(&[(5, 30.), (99, 60.)])?;
    let _mounted = mount_shape_owner()?;
    {
        let mut readers = READERS.lock().unwrap();
        let reader = readers.active.as_mut().unwrap();
        reader.lot_ids.insert(99);
        let routing = reader.routing.as_mut().unwrap();
        routing.add_fixture_lot((99, 18), [60., 40.])?;
        routing
            .add_floor_shape(5, 1, 1, &shifted(1.5))
            .context("second shape")?;
    }
    load_areas(&[(0x6, 0), (0x6, 1), (0xa, 1)])?;
    footprints::enable(17, 3, true);
    set_position_of(17, [60.25, 0., 40.5]);
    assert!(!is_stale());
    carry_refusals();
    footprints::enable(17, 3, false);
    assert!(!is_stale());
    assert_eq!(carry_refusals(), []);
    let shapes = built_shapes().context("no shapes")?;
    let [(0, [ground, none], 1), (1, [upper, closed], 1)] = &shapes[..] else {
        panic!("{shapes:?}");
    };
    assert!(none.is_empty() && closed.is_empty());
    assert_outline(ground, &shifted(0.25));
    assert_outline(upper, &shifted(1.75));
    Ok(())
}

/// A saved object whose only area is closed again takes up no place.
#[test]
fn an_object_without_an_open_area_leaves_its_place() -> anyhow::Result<()> {
    let _guard = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mounted = mount_shape_owner()?;
    load_areas(&[(0xe, 0)])?;
    footprints::enable(17, 1, false);
    assert_eq!(built_shapes(), Some(Vec::new()));
    let readers = READERS.lock().unwrap();
    let routing = readers.active.as_ref().unwrap().routing.as_ref().unwrap();
    assert!(!routing.stale_shapes().contains(&17));
    drop(readers);
    assert!(mounted.unsupported_calls()?.is_empty());
    Ok(())
}

/// The script of a pool ladder or a diving board opens the slot area of the
/// lane that a Sim is using.
#[test]
fn a_lane_in_use_closes_its_place() -> anyhow::Result<()> {
    let _guard = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mounted = mount_shape_owner()?;
    load_slot_areas(&[(0x6, 0), (0xa, 0)], &[(0x3, 0)])?;
    let groups = || {
        let readers = READERS.lock().unwrap();
        let routing = readers.active.as_ref().unwrap().routing.as_ref().unwrap();
        assert!(!routing.stale_shapes().contains(&17));
        let shape = routing.settled().get(&17)?.shape()?;
        let groups = shape.groups.iter().map(|group| group.contours.clone());
        Some(groups.collect::<Vec<_>>())
    };
    footprints::enable(17, 3, true);
    let shape = groups().context("no shape")?;
    let [first, second, slots] = &shape[..] else {
        panic!("{shape:?}");
    };
    assert_eq!((first.len(), second.len(), slots.len()), (2, 0, 1));
    assert_outline(&first[1..], &shifted(3.));
    assert_outline(slots, &shifted(3.));
    // A dive opens the landing place as well.
    footprints::enable(17, 2, true);
    let shape = groups().context("no shape")?;
    assert_eq!(shape.iter().map(Vec::len).collect::<Vec<_>>(), [2, 1, 1]);
    footprints::enable(17, 2, false);
    footprints::enable(17, 3, false);
    assert_eq!(groups(), None);
    assert!(mounted.unsupported_calls()?.is_empty());
    Ok(())
}

/// A diving board opens an area of the second group under itself while a Sim
/// dives. The board has a shape for each of its floors, and it does not move.
#[test]
fn a_diving_board_stays_readable_during_a_dive() -> anyhow::Result<()> {
    let _guard = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let _resources = mount_stage_and_lots(&[(5, 30.)])?;
    let mounted = mount_shape_owner()?;
    {
        let mut readers = READERS.lock().unwrap();
        let routing = readers.active.as_mut().unwrap().routing.as_mut().unwrap();
        routing
            .add_floor_shape(5, 1, 1, &shifted(1.5))
            .context("second shape")?;
    }
    load_areas(&[(0x6, 0), (0x6, 1), (0xa, 1)])?;
    let usable = || {
        let readers = READERS.lock().unwrap();
        let routing = readers.active.as_ref().unwrap().routing.as_ref().unwrap();
        !routing.stale_shapes().contains(&17) && routing.misplaced().count() == 0
    };
    // Hiding the board, or an edit that gives its place another room number,
    // records its pose although the board does not move.
    let hide_and_show = || {
        set_hidden(true);
        set_hidden(false);
    };
    let edit_a_wall = || set_position_of(17, [30., 0., 40.5]);
    let nothing = || {};
    let ways: [&dyn Fn(); 3] = [&nothing, &hide_and_show, &edit_a_wall];
    for before in ways {
        before();
        assert!(usable());
        footprints::enable(17, 3, true);
        assert!(usable());
        let shapes = built_shapes().context("no shapes")?;
        let [(0, [first, none], 1), (1, [upper, landing], 0)] = &shapes[..] else {
            panic!("{shapes:?}");
        };
        assert!(none.is_empty());
        assert_outline(first, &SAVED_SHAPE);
        assert_outline(upper, &shifted(1.5));
        assert_outline(landing, &shifted(3.));
        // Another change in the meantime keeps the landing place.
        footprints::enable(17, 1, false);
        assert!(usable());
        let shapes = built_shapes().context("no shapes")?;
        let [(1, [_, landing], 0)] = &shapes[..] else {
            panic!("{shapes:?}");
        };
        assert_outline(landing, &shifted(3.));
        footprints::enable(17, 1, true);
        // Afterwards the saved shapes apply again.
        footprints::enable(17, 3, false);
        assert!(usable());
        assert_eq!(built_shapes(), None);
    }
    assert!(mounted.unsupported_calls()?.is_empty());
    Ok(())
}

fn mount_shape_owner_with(
    level: i32,
    others: impl IntoIterator<Item = NativeObjectState>,
) -> anyhow::Result<SavedNativeReader> {
    let spatial = NativeSpatialComponents {
        footprint: true,
        ..Default::default()
    };
    mount_shape_owner_as(spatial, level, others)
}

fn mount_shape_owner_as(
    spatial: NativeSpatialComponents,
    level: i32,
    others: impl IntoIterator<Item = NativeObjectState>,
) -> anyhow::Result<SavedNativeReader> {
    mount_shape_owner_of(None, spatial, level, others)
}

fn mount_shape_owner_of(
    catalog: Option<oh_dbpf::Tgi>,
    spatial: NativeSpatialComponents,
    level: i32,
    others: impl IntoIterator<Item = NativeObjectState>,
) -> anyhow::Result<SavedNativeReader> {
    let others = Vec::from_iter(others);
    use crate::footprints::{FootprintState, SavedFootprint};
    use oh_formats::footprint::{Area, Footprint};

    let mut owner = placed(17, [30., 0., 40.5], spatial, None);
    owner.catalog = catalog;
    let lot = 5;
    let locations = [17]
        .into_iter()
        .chain(others.iter().map(|object| object.guid))
        .map(|guid| {
            let room = Some(0);
            (guid, SavedPlacedLocation { lot, level, room })
        })
        .collect();
    let world = NativeObjects::from_saved([owner].into_iter().chain(others))?;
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
        locations,
        None,
    )?;
    let mut routing =
        crate::saved_world_routing::SavedWorldRouting::shoreline_fixture_on(level.try_into()?)?;
    routing.restore_saved_shapes(17);
    // One enabled routing area that reproduces the saved shape at the saved pose.
    let area = Area {
        name: 1,
        priority: 0,
        flags: 0x6,
        points: vec![[0.2, -0.2], [1.2, -0.2], [1.2, 0.8], [0.2, 0.8]],
        intersection: 0,
        surface_type: 0,
        extra_mask: None,
        surface_attributes: 0,
        level_offset: 0,
        height: None,
        bounds: [0.2, -0.2, 1.2, 0.8],
    };
    let resource = Footprint {
        version: 6,
        areas: vec![area],
        slots: Vec::new(),
    };
    let saved = SavedFootprint {
        registered: true,
        angle: None,
        resources: [None; 2],
        states: [vec![0x6], Vec::new()],
    };
    let state = FootprintState::new(saved, [Some(&resource), None]).context("footprint state")?;
    let mut readers = READERS.lock().unwrap();
    let reader = readers.active.as_mut().unwrap();
    reader.routing = Some(routing);
    reader
        .footprints
        .insert(17, footprints::ObjectFootprint::Loaded(state));
    Ok(mounted)
}

const SAVED_SHAPE: [[f32; 2]; 4] = [[0.2, 0.3], [1.2, 0.3], [1.2, 1.3], [0.2, 1.3]];

/// The owner's usable outline, which must not be stale.
fn shape_outline() -> Vec<Vec<[f32; 2]>> {
    // Assert after releasing the lock, which a panic would poison.
    let (stale, outline) = {
        let readers = READERS.lock().unwrap();
        let routing = readers.active.as_ref().unwrap().routing.as_ref().unwrap();
        (
            routing.stale_shapes().contains(&17),
            match routing.settled().get(&17) {
                Some(settled) => settled.shape().map(|s| s.groups[0].contours.clone()),
                None => routing.outlines().get(&(5, 1)).cloned(),
            },
        )
    };
    assert!(!stale);
    outline.expect("rebuilt outline")
}

fn assert_outline(actual: &[Vec<[f32; 2]>], expected: &[[f32; 2]]) {
    assert_eq!(actual.len(), 1);
    assert_eq!(actual[0].len(), expected.len());
    for (a, e) in actual[0].iter().zip(expected) {
        assert!(
            (a[0] - e[0]).abs() < 1e-4 && (a[1] - e[1]).abs() < 1e-4,
            "{a:?} {e:?}"
        );
    }
}

fn shifted(dx: f32) -> [[f32; 2]; 4] {
    SAVED_SHAPE.map(|[x, z]| [x + dx, z])
}

/// Objects_SetTransform to an unrotated pose at world X `x`.
fn move_to(x: f32) {
    move_to_height(x, 0.);
}

fn move_to_height(x: f32, y: f32) {
    move_object_to(17, x, y);
}

fn move_object_to(guid: u64, x: f32, y: f32) {
    let rows: [[f32; 4]; 4] = [
        [1., 0., 0., 0.],
        [0., 1., 0., 0.],
        [0., 0., 1., 0.],
        [x, y, 40.5, 1.],
    ];
    let mut bytes = [0; 64];
    for (at, value) in rows.into_iter().flatten().enumerate() {
        bytes[at * 4..at * 4 + 4].copy_from_slice(&value.to_le_bytes());
    }
    motion::set_object_transform(guid, bytes);
}

/// Pretends the owner's Location is on lot `lot`, where its shape cannot follow.
fn set_location_lot(lot: u64) {
    let mut readers = READERS.lock().unwrap();
    let reader = readers.active.as_mut().unwrap();
    reader.locations.get_mut(&17).unwrap().lot = lot;
}

fn set_hidden(hidden: bool) {
    let mut readers = READERS.lock().unwrap();
    footprints::set_registered(readers.active.as_mut().unwrap(), 17, !hidden);
}

#[test]
fn moving_an_owner_carries_its_cached_lot_shape() -> anyhow::Result<()> {
    let _fixture = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mounted = mount_shape_owner()?;
    move_to(30.5);
    assert_outline(&shape_outline(), &shifted(0.5));

    // A quarter turn about the object's position.
    motion::set_object_rotation(17, std::f32::consts::FRAC_PI_2);
    let pose = READERS
        .lock()
        .unwrap()
        .active
        .as_ref()
        .unwrap()
        .world
        .world_pose(17)
        .context("rotated pose")?;
    let turned = SAVED_SHAPE.map(|[x, z]| {
        // Offsets from the object, which stands at lot (0.5, 0.5).
        let [x, _, z] = pose.transform_point([x, 0., z - 0.5]);
        [x - 30., z - 40.]
    });
    assert_outline(&shape_outline(), &turned);
    assert!(mounted.unsupported_calls()?.is_empty());
    Ok(())
}

#[test]
fn an_owner_leaving_every_lot_takes_its_shape_into_the_world() -> anyhow::Result<()> {
    let _fixture = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mounted = mount_shape_owner()?;
    let owners_at = |point: [f32; 2]| {
        let readers = READERS.lock().unwrap();
        let routing = readers.active.as_ref().unwrap().routing.as_ref().unwrap();
        routing
            .blockers
            .point_overlaps(point, 0.1, true, 0, 0, |_| Ok(true))
            .map(|hits| hits.into_iter().map(|(_, owner)| owner).collect::<Vec<_>>())
    };
    // The fixture lot covers world X 30..32. Protruding past its edge, the
    // shape is a world blocker on its lot.
    move_to(31.5);
    assert_eq!(owners_at([32.2, 40.8]), Ok(vec![17]), "protruding pose");
    // Outside every lot the Location reports lot 0, and the original
    // registers no ordinary footprint there.
    set_location_lot(0);
    move_to(40.);
    assert_eq!(owners_at([40.7, 40.8]), Ok(vec![]), "new pose");
    assert_eq!(owners_at([32.2, 40.8]), Ok(vec![]), "old pose");
    assert_unregistered();
    // Another lot's navigation space cannot take the shape yet.
    set_location_lot(99);
    move_to(36.);
    let stale = {
        let readers = READERS.lock().unwrap();
        let routing = readers.active.as_ref().unwrap().routing.as_ref().unwrap();
        routing.stale_shapes().contains(&17)
    };
    assert!(stale);
    assert!(mounted.unsupported_calls()?.is_empty());
    Ok(())
}

/// Objects_SetTransform to world X `x`, tilted about the local X axis and
/// then turned by `yaw` about the world Y axis.
fn tilt_to(x: f32, angle: f32, yaw: f32) {
    let (s, c) = angle.sin_cos();
    let (sy, cy) = yaw.sin_cos();
    let turn = |[x, y, z]: [f32; 3]| [x * cy + z * sy, y, z * cy - x * sy, 0.];
    let rows: [[f32; 4]; 4] = [
        turn([1., 0., 0.]),
        turn([0., c, s]),
        turn([0., -s, c]),
        [x, 0., 40.5, 1.],
    ];
    let mut bytes = [0; 64];
    for (at, value) in rows.into_iter().flatten().enumerate() {
        bytes[at * 4..at * 4 + 4].copy_from_slice(&value.to_le_bytes());
    }
    motion::set_object_transform(17, bytes);
}

#[test]
fn a_tilted_owner_projects_its_shape_onto_the_ground() -> anyhow::Result<()> {
    let _fixture = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mounted = mount_shape_owner()?;
    let projected = || -> anyhow::Result<[[f32; 2]; 4]> {
        let pose = READERS
            .lock()
            .unwrap()
            .active
            .as_ref()
            .unwrap()
            .world
            .world_pose(17)
            .context("tilted pose")?;
        // The footprint point (x, 0, z) through the whole transform, height dropped.
        Ok(SAVED_SHAPE.map(|[x, z]| {
            let [x, _, z] = pose.transform_point([x, 0., z - 0.5]);
            [x - 30., z - 40.]
        }))
    };
    tilt_to(30.5, 0.5, 0.);
    assert_outline(&shape_outline(), &projected()?);
    // Tilt and yaw together mix both axes.
    tilt_to(31., -0.3, 0.7);
    assert_outline(&shape_outline(), &projected()?);
    // Lying on its side collapses the outline to a strip; the next move
    // projects the footprint anew instead of inverting the strip.
    tilt_to(30.5, std::f32::consts::FRAC_PI_2, 0.4);
    assert_outline(&shape_outline(), &projected()?);
    tilt_to(31., 0.2, -0.5);
    assert_outline(&shape_outline(), &projected()?);
    move_to(31.);
    assert_outline(&shape_outline(), &shifted(1.));
    assert!(mounted.unsupported_calls()?.is_empty());
    Ok(())
}

#[test]
fn the_carry_trace_names_the_cause_poses_and_location() -> anyhow::Result<()> {
    let _fixture = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let _mounted = mount_shape_owner()?;
    let pose = READERS
        .lock()
        .unwrap()
        .active
        .as_ref()
        .unwrap()
        .world
        .world_pose(17)
        .context("pose")?;
    assert_eq!(
        motion::carry_refused_line(17, "other_lot", Some(pose), None, Some(99), Some(0)),
        "ROUTE_NOTE stage=carry carry_refused=0000000000000011 cause=other_lot \
         before=30,0,40.5/up:0,1,0 after=none lot=0000000000000063 level=0"
    );
    Ok(())
}

/// Drops the owner's cached placement, as detaching an object the global
/// manager holds does.
fn forget_location() {
    let mut readers = READERS.lock().unwrap();
    readers.active.as_mut().unwrap().locations.remove(&17);
}

#[test]
fn a_carried_owner_starts_a_new_footprint_lag_episode() -> anyhow::Result<()> {
    let _fixture = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mounted = mount_shape_owner()?;
    {
        let mut readers = READERS.lock().unwrap();
        let reader = readers.active.as_mut().unwrap();
        reader
            .footprint_lag
            .insert(17, crate::saved_native_reader::motion::FootprintLag::Noted);
    }
    move_to(31.);
    assert_outline(&shape_outline(), &shifted(1.));
    let readers = READERS.lock().unwrap();
    assert!(!readers
        .active
        .as_ref()
        .unwrap()
        .footprint_lag
        .contains_key(&17));
    drop(readers);
    assert!(mounted.unsupported_calls()?.is_empty());
    Ok(())
}

#[test]
fn an_owner_without_a_cached_placement_carries_by_its_position() -> anyhow::Result<()> {
    let _fixture = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mounted = mount_shape_owner()?;
    // Still over the fixture lot (world X 30..32): the shape stays on it.
    forget_location();
    move_to(31.);
    assert_outline(&shape_outline(), &shifted(1.));
    // Off every lot it is registered nowhere until it returns.
    forget_location();
    move_to(40.);
    assert_unregistered();
    move_to(30.5);
    assert_outline(&shape_outline(), &shifted(0.5));
    assert!(mounted.unsupported_calls()?.is_empty());
    Ok(())
}

#[test]
fn a_hidden_owner_returns_where_it_stands_after_leaving_its_lot() -> anyhow::Result<()> {
    let _fixture = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mounted = mount_shape_owner()?;
    set_hidden(true);
    set_location_lot(99);
    move_to(35.);
    set_location_lot(5);
    move_to(31.);
    set_hidden(false);
    assert_outline(&shape_outline(), &shifted(1.));
    assert!(mounted.unsupported_calls()?.is_empty());
    Ok(())
}

/// Whether a short walk near world X/Z has an answer.
fn walk_known(x: f32, z: f32) -> bool {
    let readers = READERS.lock().unwrap();
    let routing = readers.active.as_ref().unwrap().routing.as_ref().unwrap();
    let params = Default::default();
    routing
        .blockers
        .segment_blocked([x, z], [x + 0.5, z], &params, false, &[], |_| Ok(true))
        .is_ok()
}

fn is_stale() -> bool {
    let readers = READERS.lock().unwrap();
    let routing = readers.active.as_ref().unwrap().routing.as_ref().unwrap();
    routing.stale_shapes().contains(&17)
}

#[test]
fn an_owner_that_cannot_be_carried_refuses_only_around_itself() -> anyhow::Result<()> {
    let _fixture = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mounted = mount_shape_owner()?;
    set_location_lot(99);
    move_to(36.);
    assert!(is_stale());
    assert!(!walk_known(36., 40.5));
    assert!(walk_known(60., 5.), "far away");
    let clear = |x: f32| {
        let readers = READERS.lock().unwrap();
        let routing = readers.active.as_ref().unwrap().routing.as_ref().unwrap();
        routing.blocker_clear([[x, 40.2], [x, 41.8]], 0, [0; 2])
    };
    assert!(clear(30.8), "the place it left");
    set_location_lot(99);
    move_to(31.);
    assert!(!clear(31.8), "it may stand there on any floor");
    // The refusal follows the object.
    move_to(60.);
    assert!(!walk_known(60., 40.5));
    assert!(walk_known(30., 5.));
    // Back on its lot, even at the pose it was last registered at.
    set_location_lot(5);
    move_to(30.);
    assert!(!is_stale());
    assert_outline(&shape_outline(), &shifted(0.));
    assert!(walk_known(60., 40.5));
    assert!(mounted.unsupported_calls()?.is_empty());
    Ok(())
}

#[test]
fn hiding_or_destroying_an_uncarried_owner_lifts_its_refusal() -> anyhow::Result<()> {
    let _fixture = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mounted = mount_shape_owner()?;
    set_location_lot(99);
    move_to(36.);
    set_hidden(true);
    assert!(walk_known(36., 40.5));
    // Shown on the other lot it refuses again, and is readable back home.
    set_hidden(false);
    assert!(!walk_known(36., 40.5));
    set_hidden(true);
    set_location_lot(5);
    move_to(31.);
    set_hidden(false);
    assert_outline(&shape_outline(), &shifted(1.));
    set_location_lot(99);
    move_to(36.);
    assert!(begin_initialization(mounted.handle()));
    assert!(begin_pending_adds(mounted.handle()));
    assert!(set_publication_order(mounted.handle(), &[17]));
    assert_eq!(destroy_saved(17)?, Some(true));
    assert!(walk_known(36., 40.5));
    assert!(mounted.unsupported_calls()?.is_empty());
    Ok(())
}

#[test]
fn flags_changed_away_from_the_lot_do_not_make_the_shape_usable_there() -> anyhow::Result<()> {
    let _fixture = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mounted = mount_shape_owner()?;
    set_location_lot(99);
    move_to(36.);
    footprints::enable(17, 1, false);
    assert!(is_stale());
    // Back on the lot the shape shows the new flags, then the old ones.
    set_location_lot(5);
    move_to(31.);
    assert!(shape_outline().iter().all(Vec::is_empty));
    footprints::enable(17, 1, true);
    assert_outline(&shape_outline(), &shifted(1.));
    assert!(mounted.unsupported_calls()?.is_empty());
    Ok(())
}

#[test]
fn flags_changed_on_a_tilted_owner_are_read_once_it_stands_upright() -> anyhow::Result<()> {
    let _fixture = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mounted = mount_shape_owner()?;
    tilt_to(30.5, 0.5, 0.);
    footprints::enable(17, 1, false);
    assert!(is_stale());
    move_to(31.);
    assert!(shape_outline().iter().all(Vec::is_empty));
    footprints::enable(17, 1, true);
    assert_outline(&shape_outline(), &shifted(1.));
    assert!(mounted.unsupported_calls()?.is_empty());
    Ok(())
}

/// The only one of the lot's two floors where the owner stands in the way of
/// a line at world X `x`.
fn blocked_floor(x: f32) -> Option<i32> {
    let readers = READERS.lock().unwrap();
    let routing = readers.active.as_ref().unwrap().routing.as_ref().unwrap();
    let blocked = |floor: &i32| !routing.blocker_clear([[x, 40.2], [x, 41.8]], *floor, [0; 2]);
    let floors: Vec<_> = [0, 1].into_iter().filter(blocked).collect();
    <[i32; 1]>::try_from(floors).ok().map(|[floor]| floor)
}

/// Climbing stairs changes the level of a Sim within her lot. Her footprint
/// is registered on the new level, and nothing refuses.
#[test]
fn a_change_of_level_takes_the_shape_to_the_new_level() -> anyhow::Result<()> {
    let _fixture = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mounted = mount_shape_owner()?;
    let set_level = |level| {
        let mut readers = READERS.lock().unwrap();
        let locations = &mut readers.active.as_mut().unwrap().locations;
        locations.get_mut(&17).unwrap().level = level;
    };
    let protrudes = || {
        let readers = READERS.lock().unwrap();
        let routing = readers.active.as_ref().unwrap().routing.as_ref().unwrap();
        let shapes = routing.blockers.outlines_for(Some(17));
        shapes.count() > 0
    };
    move_to(31.);
    assert_eq!(blocked_floor(31.8), Some(0));
    // Only the ground level reaches into the world around the lot.
    assert!(protrudes());
    set_level(1);
    move_to_height(30.5, 3.);
    assert_outline(&shape_outline(), &shifted(0.5));
    assert_eq!(blocked_floor(31.3), Some(1));
    move_to_height(31., 3.);
    assert_eq!(blocked_floor(31.8), Some(1));
    assert!(!protrudes());
    assert!(walk_known(31., 40.5));
    // Hidden and shown again she is still upstairs.
    set_hidden(true);
    set_hidden(false);
    assert_eq!(blocked_floor(31.8), Some(1));
    set_level(0);
    move_to(31.);
    assert_eq!(blocked_floor(31.8), Some(0));
    assert!(protrudes());
    assert!(mounted.unsupported_calls()?.is_empty());
    Ok(())
}

/// A car from one lot parks on another one 370 m away, and drives home later.
#[test]
fn a_visitor_stands_in_the_way_on_the_other_lot() -> anyhow::Result<()> {
    let _fixture = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let _resources = mount_stage_and_lots(&[(5, 30.), (99, 399.5)])?;
    let mounted = mount_owner_stage_and_sim(Default::default())?;
    let set_place = |lot, level| {
        let mut readers = READERS.lock().unwrap();
        let locations = &mut readers.active.as_mut().unwrap().locations;
        let room = Some(0);
        locations.insert(17, SavedPlacedLocation { lot, level, room });
    };
    // The owners in the way of a line at world X `x` on each floor, and
    // whether the world sees the owner beside its lot.
    let clear = |x: f32| {
        let readers = READERS.lock().unwrap();
        let routing = readers.active.as_ref().unwrap().routing.as_ref().unwrap();
        let line = [[x, 40.2], [x, 41.8]];
        [0, 1].map(|floor| routing.blocker_clear(line, floor, [0; 2]))
    };
    let world_owners = |x: f32| {
        let readers = READERS.lock().unwrap();
        let routing = readers.active.as_ref().unwrap().routing.as_ref().unwrap();
        let hits = routing
            .blockers
            .point_overlaps([x, 40.6], 0.1, true, 0, 0, |_| Ok(true));
        hits.map(|hits| hits.into_iter().map(|(_, owner)| owner).collect::<Vec<_>>())
    };
    {
        let mut readers = READERS.lock().unwrap();
        let reader = readers.active.as_mut().unwrap();
        reader.locations.get_mut(&STAGE).unwrap().lot = 99;
        let place = [396., 0., 39.5];
        reader.world.set_saved_position(STAGE, place).unwrap();
        let routing = reader.routing.as_mut().unwrap();
        routing.blockers =
            crate::route_search::planner::world_blockers::WorldBlockers::new([0., 0., 512., 512.])
                .unwrap();
        routing.add_fixture_lot((99, 18), [399.5, 40.])?;
        routing.set_footprint_registration(18, false);
        routing.restore_saved_shapes(17);
    }
    assert_eq!(clear(400.), [true; 2]);
    attach_to(STAGE);
    // It is registered as at home: turned by the slot, on the ground floor.
    assert_outline(&shape_outline(), &outline_on_the_stage());
    assert_eq!(clear(400.), [false, true]);
    assert_eq!(
        world_owners(399.4),
        Ok(vec![17]),
        "its reference sticks out"
    );
    assert_eq!(clear(30.7), [true; 2], "the place it left");
    assert_eq!(world_owners(29.9), Ok(vec![]), "the place it left");
    assert!(walk_known(400., 40.5) && walk_known(30.5, 40.5) && walk_known(200., 40.5));
    // Hidden and shown again it is still there.
    set_hidden(true);
    assert_eq!(clear(400.), [true; 2]);
    set_hidden(false);
    assert_eq!(clear(400.), [false, true]);
    // Changed flags are read there as well.
    footprints::enable(17, 1, false);
    assert_eq!(clear(400.), [true; 2]);
    footprints::enable(17, 1, true);
    assert_outline(&shape_outline(), &outline_on_the_stage());
    assert_eq!(clear(400.), [false, true]);
    detach_from_parent(17);
    // Upstairs on the other lot.
    set_place(99, 1);
    move_to_height(400., 3.);
    assert_eq!(clear(400.7), [true, false]);
    assert_eq!(world_owners(399.4), Ok(vec![]));
    set_place(5, 0);
    move_to(30.5);
    assert_outline(&shape_outline(), &shifted(0.5));
    assert_eq!(clear(400.7), [true; 2]);
    assert_eq!(clear(31.3), [false, true]);
    assert!(mounted.unsupported_calls()?.is_empty());
    Ok(())
}

/// The lists follow attaching, moving and detaching through the calls the
/// scripts use, also when several of them come between two queries.
#[test]
fn lot_lists_follow_a_holder_with_its_children() -> anyhow::Result<()> {
    use lot_roster::assert_lots_follow as follows;

    const HOME: [f32; 3] = [30.5, 0., 40.5];
    const AWAY: [f32; 3] = [401.2, 0., 40.5];
    let _fixture = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let _resources = mount_stage_and_lots(&[(5, 30.), (99, 399.5)])?;
    let mounted = mount_owner_stage_and_sim(Default::default())?;
    {
        let mut readers = READERS.lock().unwrap();
        let reader = readers.active.as_mut().unwrap();
        reader.lot_ids.insert(99);
        let routing = reader.routing.as_mut().unwrap();
        routing.add_fixture_lot((99, 18), [399.5, 40.])?;
    }
    // A move joins the holder to the manager of the lot, so the order changes.
    // `follows` compares it with the full walk.
    let on = |lot| {
        let found = QueryCandidates::from_reader(|reader, candidates| {
            lot_candidates_cached(reader, lot, -1, candidates);
        });
        let mut found = found.unwrap().confirmed;
        found.sort_unstable();
        found
    };
    assert_eq!(on(5), [17, STAGE, SIM]);
    // A Sim keeps its manager, and so does what it holds: only the place of
    // the held object changes, and no step names it.
    attach_to(SIM);
    follows("taken by a Sim", true, &[]);
    set_position_of(SIM, AWAY);
    follows("Sim walked on with it", true, &[17, SIM]);
    assert_eq!(on(99), [17, SIM]);
    set_position_of(SIM, HOME);
    detach_from_parent(17);
    follows("Sim came back and put it down", true, &[17, SIM]);
    set_position_of(STAGE, AWAY);
    follows("holder moved alone", true, &[STAGE]);
    assert_eq!(on(99), [STAGE]);
    attach_to(STAGE);
    follows("attached", true, &[17]);
    assert_eq!(on(99), [17, STAGE]);
    set_position_of(STAGE, HOME);
    follows("holder moved with its child", true, &[17, STAGE]);
    assert_eq!(on(5), [17, STAGE, SIM]);
    // The child stays behind on the lot the holder only passed through.
    set_position_of(STAGE, AWAY);
    detach_from_parent(17);
    set_position_of(STAGE, HOME);
    follows("moved, let go and moved back", true, &[17, STAGE]);
    assert_eq!(on(99), [17]);
    // A demolished lot names no object.
    lot_state::lifecycle::retire(READERS.lock().unwrap().active.as_mut().unwrap(), 99);
    follows("demolished", false, &[17]);
    assert_eq!(on(5), [STAGE, SIM]);
    assert!(mounted.unsupported_calls()?.is_empty());
    Ok(())
}

/// Its lot is gone, so it stands outside every lot, where the original
/// registers no footprint. Its place at home stays free.
#[test]
fn a_visitor_does_not_return_home_when_its_lot_is_deleted() -> anyhow::Result<()> {
    let _fixture = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let _resources = mount_stage_and_lots(&[(5, 30.), (99, 399.5)])?;
    let mounted = mount_owner_stage_and_sim(Default::default())?;
    // Whether its saved place is free, and who sticks out of the other lot.
    let seen = || {
        let readers = READERS.lock().unwrap();
        let routing = readers.active.as_ref().unwrap().routing.as_ref().unwrap();
        let blockers = &routing.blockers;
        let hits = blockers.point_overlaps([401.9, 40.6], 0.1, true, 0, 0, |_| Ok(true));
        let owners = hits.unwrap().into_iter().map(|(_, owner)| owner);
        let home = [[30.7, 40.2], [30.7, 41.8]];
        let free = routing.blocker_clear(home, 0, [0; 2]);
        (free, owners.collect::<Vec<_>>())
    };
    {
        let mut readers = READERS.lock().unwrap();
        let routing = readers.active.as_mut().unwrap().routing.as_mut().unwrap();
        routing.blockers =
            crate::route_search::planner::world_blockers::WorldBlockers::new([0., 0., 512., 512.])
                .unwrap();
        routing.add_fixture_lot((99, 18), [399.5, 40.])?;
        routing.set_footprint_registration(18, false);
        routing.restore_saved_shapes(17);
    }
    move_to(401.2);
    assert_eq!(seen(), (true, vec![17]));
    lot_state::lifecycle::retire(READERS.lock().unwrap().active.as_mut().unwrap(), 99);
    assert!(!is_stale());
    assert_eq!(seen(), (true, vec![]));
    // Outside the lots it is on no floor, and stays so when it moves on.
    let levels = || {
        let readers = READERS.lock().unwrap();
        let reader = readers.active.as_ref().unwrap();
        let object = reader.world.handle_for_guid(17);
        let object = object.and_then(|handle| reader.world.get(handle));
        let own = object.unwrap().location.unwrap().level;
        [reader.locations[&17].level, own]
    };
    assert_eq!(levels(), [i32::MAX; 2]);
    set_position_of(17, [401.2, 3., 40.5]);
    assert_eq!(levels(), [i32::MAX; 2]);
    // Turning on the spot finds no lot either, so nothing is refused.
    motion::set_object_rotation(17, 1.);
    assert!(!is_stale());
    assert_eq!(seen(), (true, vec![]));
    move_to(30.5);
    assert_outline(&shape_outline(), &shifted(0.5));
    assert!(!seen().0);
    assert!(mounted.unsupported_calls()?.is_empty());
    Ok(())
}

/// Every new point gives the Location its lot, floor and room, and the scripts
/// hear of a change once. The manager stays, and a turn on the spot finds
/// nothing new.
#[test]
fn a_transform_takes_the_location_along_and_keeps_the_manager() -> anyhow::Result<()> {
    let _fixture = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let _resources = mount_stage_and_lots(&[(5, 30.), (99, 60.)])?;
    let mounted = mount_shape_owner_with(0, None)?;
    {
        let mut readers = READERS.lock().unwrap();
        let reader = readers.active.as_mut().unwrap();
        reader.lot_ids.insert(99);
        let routing = reader.routing.as_mut().unwrap();
        routing.add_fixture_lot((99, 18), [60., 40.])?;
        location_events::start(reader);
    }
    let place = |x, y| {
        move_to_height(x, y);
        let mut readers = READERS.lock().unwrap();
        let reader = readers.active.as_mut().unwrap();
        let told = std::iter::from_fn(|| location_events::next(reader));
        let told: Vec<_> = told.map(|update| (update.lot, update.level)).collect();
        let placed = &reader.locations[&17];
        let manager = crate::saved_native_reader::manager_of_object(reader, 17);
        (placed.lot, placed.level, manager, told)
    };
    let home = place(30.5, 0.).2;
    assert_eq!(place(30.25, 0.), (5, 0, home, vec![]));
    assert_eq!(place(30.25, 3.1), (5, 1, home, vec![(5, 1)]));
    let street = (0, i32::MAX);
    assert_eq!(place(50., 0.), (0, i32::MAX, home, vec![street]));
    assert_eq!(place(51., 0.), (0, i32::MAX, home, vec![]));
    assert_eq!(place(60.25, 0.), (99, 0, home, vec![(99, 0)]));
    motion::set_object_rotation(17, 1.);
    assert_eq!(place(60.25, 0.), (99, 0, home, vec![]));
    assert!(mounted.unsupported_calls()?.is_empty());
    Ok(())
}

/// The point on the shared border of two lots belongs to both frames. The
/// world takes the lot that its manager list names first, whatever the order
/// of the routing records is.
#[test]
fn a_point_on_two_lots_belongs_to_the_one_listed_first() -> anyhow::Result<()> {
    let _fixture = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let roots = oh_dbpf::Tgi {
        type_id: 0x9062_0000,
        group: 1,
        instance: 1,
    };
    for [first, second] in [[5_u64, 99], [99, 5]] {
        let mut list = [2_u32, 2].map(u32::to_le_bytes).concat();
        for lot in [first, second] {
            list.extend(lot.to_le_bytes());
            list.extend(1_u32.to_le_bytes());
        }
        let lots = [(5, 30.), (99, 32.)];
        let _resources = mount_stage_lots_and(&lots, Some((roots, &list)))?;
        let mounted = mount_shape_owner_with(0, None)?;
        {
            let mut readers = READERS.lock().unwrap();
            let reader = readers.active.as_mut().unwrap();
            reader.lot_ids.insert(99);
            let routing = reader.routing.as_mut().unwrap();
            routing.add_fixture_lot((99, 18), [32., 40.])?;
        }
        for (x, lot) in [(31.999, 5), (32., first), (32.001, 99), (32., first)] {
            move_to(x);
            let placed = READERS.lock().unwrap().active.as_ref().unwrap().locations[&17].lot;
            assert_eq!(placed, lot, "{x}");
        }
        assert!(mounted.unsupported_calls()?.is_empty());
    }
    Ok(())
}

/// Without a readable manager list the first of two lots is not known: the
/// object keeps its place, and the refusal names the check.
#[test]
fn a_transform_onto_the_shared_border_of_two_lots_keeps_the_place() -> anyhow::Result<()> {
    let _fixture = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let _resources = mount_stage_and_lots(&[(5, 30.), (99, 32.)])?;
    let mounted = mount_shape_owner_with(0, None)?;
    {
        let mut readers = READERS.lock().unwrap();
        let reader = readers.active.as_mut().unwrap();
        reader.lot_ids.insert(99);
        let routing = reader.routing.as_mut().unwrap();
        routing.add_fixture_lot((99, 18), [32., 40.])?;
    }
    let refused = || mounted.unsupported_calls().map(Vec::from_iter);
    for (x, lot, refusals) in [
        (31., 5, 0),
        (31.999, 5, 0),
        (32., 5, 1),
        (32.001, 99, 1),
        (32., 99, 2),
    ] {
        move_to(x);
        let placed = READERS.lock().unwrap().active.as_ref().unwrap().locations[&17].lot;
        assert_eq!(placed, lot, "{x}");
        let expected = [("OnObjectLotUpdate_Lot", refusals)];
        let expected = if refusals == 0 { &[] } else { &expected[..] };
        assert_eq!(refused()?, expected, "{x}");
    }
    Ok(())
}

/// A chair in the slot of a table follows it to another lot, floor or the
/// street, whichever call moves the table.
#[test]
fn an_object_in_a_slot_copies_every_new_place_of_its_holder() -> anyhow::Result<()> {
    let _fixture = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let _resources = mount_stage_and_lots(&[(5, 30.), (99, 60.)])?;
    let _mounted = mount_owner_on_a_stage_at(0.)?;
    {
        let mut readers = READERS.lock().unwrap();
        let reader = readers.active.as_mut().unwrap();
        reader.lot_ids.insert(99);
        let routing = reader.routing.as_mut().unwrap();
        routing.add_fixture_lot((99, 18), [60., 40.])?;
    }
    let places = || {
        let readers = READERS.lock().unwrap();
        let locations = &readers.active.as_ref().unwrap().locations;
        let place = |guid| {
            let placed: Option<&SavedPlacedLocation> = locations.get(&guid);
            placed.map(|placed| (placed.lot, placed.level))
        };
        [place(STAGE), place(17)]
    };
    // Its own point is under its own pose, in the frame of the new lot.
    let own_point = |lot: Option<f32>| {
        let readers = READERS.lock().unwrap();
        let world = &readers.active.as_ref().unwrap().world;
        let chair = world.get(world.handle_for_guid(17).unwrap()).unwrap();
        let at = chair.location.unwrap();
        let pose = world.world_pose(17).unwrap().position;
        let point = lot.map_or([0.; 2], |x| [pose[0] - x, pose[2] - 40.]);
        assert_eq!([at.x, at.z], point, "{lot:?}");
        assert_eq!(at.flags & 0x80, 0);
        at.level
    };
    for (x, y, place) in [
        (30.5, 0., (5, 0)),
        (30.5, 3.1, (5, 1)),
        (60.5, 0., (99, 0)),
        (50., 0., (0, i32::MAX)),
        (30.5, 0., (5, 0)),
    ] {
        move_object_to(STAGE, x, y);
        assert_eq!(places(), [Some(place); 2], "transform {x} {y}");
        let lot = (place.0 != 0).then_some(x - 0.5);
        assert_eq!(own_point(lot), place.1);
        set_object_position(STAGE, [40., 0., 40.5]);
        assert_eq!(places(), [Some((0, i32::MAX)); 2], "position");
        assert_eq!(own_point(None), i32::MAX);
        set_object_position(STAGE, [x, y, 40.5]);
        assert_eq!(places(), [Some(place); 2], "position {x} {y}");
        assert_eq!(own_point(lot), place.1);
    }
    Ok(())
}

/// Lying on its side, the pose gives no base outline to carry, and without
/// the footprint nothing tells how far the owner reaches.
#[test]
fn an_owner_of_unknown_size_refuses_everywhere_until_its_footprint_is_read() -> anyhow::Result<()> {
    let _guard = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let _mounted = mount_shape_owner()?;
    let footprint = {
        let mut readers = READERS.lock().unwrap();
        let reader = readers.active.as_mut().unwrap();
        // Its X axis points up, so the outline collapses into a line.
        let half = std::f32::consts::FRAC_1_SQRT_2;
        reader.world.set_saved_rotation(17, [0., 0., half, half]);
        reader.footprints.remove(&17).unwrap()
    };
    move_to(31.);
    assert!(is_stale());
    assert!(!walk_known(31.5, 40.5) && !walk_known(200., 40.5));
    READERS
        .lock()
        .unwrap()
        .active
        .as_mut()
        .unwrap()
        .footprints
        .insert(17, footprint);
    move_to(31.5);
    assert!(!walk_known(32., 40.5), "around the owner");
    assert!(walk_known(200., 40.5), "far from it");
    // A hidden footprint is in nobody's way.
    set_hidden(true);
    assert!(walk_known(32., 40.5));
    Ok(())
}

/// The other lot's routing data is not known, so nothing can be registered.
#[test]
fn a_visit_to_an_unread_lot_refuses_only_there_and_ends_at_home() -> anyhow::Result<()> {
    let _fixture = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let _resources = mount_stage_and_lots(&[(5, 30.)])?;
    let mounted = mount_owner_stage_and_sim(Default::default())?;
    {
        let mut readers = READERS.lock().unwrap();
        let reader = readers.active.as_mut().unwrap();
        reader.locations.get_mut(&STAGE).unwrap().lot = 99;
        let place = [396., 0., 39.5];
        reader.world.set_saved_position(STAGE, place).unwrap();
        let routing = reader.routing.as_mut().unwrap();
        routing.blockers =
            crate::route_search::planner::world_blockers::WorldBlockers::new([0., 0., 512., 512.])
                .unwrap();
        routing.restore_saved_shapes(17);
    }
    attach_to(STAGE);
    assert!(is_stale());
    // The lot has no shape for it, so its new place refuses instead.
    assert!(!walk_known(400., 40.5));
    assert!(walk_known(200., 40.5), "far from both places");
    assert!(walk_known(30.5, 40.5), "the place it left");
    assert_eq!(blocked_floor(30.7), None);
    let clear_floors = {
        let readers = READERS.lock().unwrap();
        let routing = readers.active.as_ref().unwrap().routing.as_ref().unwrap();
        let line = [[30.7, 40.2], [30.7, 41.8]];
        [0, 1].map(|floor| routing.blocker_clear(line, floor, [0; 2]))
    };
    assert_eq!(clear_floors, [true; 2]);
    detach_from_parent(17);
    move_to(30.5);
    assert_outline(&shape_outline(), &shifted(0.5));
    assert!(walk_known(400., 40.5));
    assert!(mounted.unsupported_calls()?.is_empty());
    Ok(())
}

/// An object without a saved shape that a carrier lets go of has nothing to
/// register, and is not left behind as out of date.
#[test]
fn a_released_object_without_a_shape_is_not_stale() -> anyhow::Result<()> {
    let _fixture = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mounted = mount_owner_stage_and_sim(Default::default())?;
    let (removed, stale) = {
        let mut readers = READERS.lock().unwrap();
        let reader = readers.active.as_mut().unwrap();
        reader.routing.as_mut().unwrap().wait_for_place(STAGE);
        motion::carry_shapes(reader, STAGE);
        let routing = reader.routing.as_ref().unwrap();
        (
            routing.owner_removed(STAGE),
            routing.stale_shapes().contains(&STAGE),
        )
    };
    assert!(!removed && !stale);
    assert!(mounted.unsupported_calls()?.is_empty());
    Ok(())
}

/// Clears the level of the owner's own Location, as leaving every lot does.
fn clear_own_level() {
    let mut readers = READERS.lock().unwrap();
    let world = &mut readers.active.as_mut().unwrap().world;
    let (group, location) = {
        let object = world.get(world.handle_for_guid(17).unwrap()).unwrap();
        (object.group, object.location.unwrap())
    };
    let level = i32::MAX;
    world
        .set_placement(17, group, NativeLocation { level, ..location })
        .unwrap();
}

const STAGE: u64 = 20;
const STAGE_SLOT: u32 = 10;

/// An object whose slot [`STAGE_SLOT`] is a quarter turned at (30.5, 40.5).
fn stage(spatial: NativeSpatialComponents) -> NativeObjectState {
    let mut stage = placed(STAGE, [26.5, 0., 39.5], spatial, None);
    stage.slot_resource = Some(STAGE_SLOTS);
    stage
}

const STAGE_SLOTS: oh_dbpf::Tgi = oh_dbpf::Tgi {
    type_id: oh_formats::lot::RSLT_TYPE,
    group: 0,
    instance: 7,
};

fn mount_stage_slots() -> anyhow::Result<crate::save_resource_scope::SavedWorldMount> {
    let mut package = oh_dbpf::PackageWriter::new();
    let table = look_target::tests::table_with_flags(0);
    package.add(STAGE_SLOTS, &table, false)?;
    let package = oh_dbpf::Package::from_bytes(package.finish()?)?;
    crate::save_resource_scope::mount_saved_world(package.into(), None, None)
}

/// Hides the owner, takes it out of the world and hangs it into the slot, as
/// a venue does with the tables of its show floor.
fn hang_hidden_owner_on_the_stage() {
    set_hidden(true);
    clear_own_level();
    move_to(-20000.);
    assert_eq!(crate::slots::attach_to_slot(17, STAGE, STAGE_SLOT, 1, 0), 0);
}

/// The slot turns the shape a quarter about the owner's new position.
fn outline_on_the_stage() -> [[f32; 2]; 4] {
    SAVED_SHAPE.map(|[x, z]| [0.5 - (z - 0.5), 0.5 + x])
}

/// The slot gives a table the lot and level of its parent, while its own
/// Location still names no level.
#[test]
fn an_owner_hung_back_into_a_slot_registers_on_the_level_of_its_parent() -> anyhow::Result<()> {
    let _fixture = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let _slots = mount_stage_slots()?;
    for level in [0, 1] {
        let mounted = mount_shape_owner_with(level, Some(stage(Default::default())))?;
        hang_hidden_owner_on_the_stage();
        set_hidden(false);
        assert_outline(&shape_outline(), &outline_on_the_stage());
        assert!(mounted.unsupported_calls()?.is_empty());
    }
    Ok(())
}

#[test]
fn an_owner_hung_onto_another_level_registers_there_if_a_lot_can_have_it() -> anyhow::Result<()> {
    let _fixture = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let _slots = mount_stage_slots()?;
    // The lot has routing data for the first two floors.
    for (level, usable) in [(1, true), (2, true), (12, true), (13, false)] {
        let mounted = mount_shape_owner_with(0, Some(stage(Default::default())))?;
        {
            let mut readers = READERS.lock().unwrap();
            let locations = &mut readers.active.as_mut().unwrap().locations;
            locations.get_mut(&STAGE).unwrap().level = level;
        }
        hang_hidden_owner_on_the_stage();
        set_hidden(false);
        assert_eq!(!is_stale(), usable, "{level}");
        assert!(mounted.unsupported_calls()?.is_empty());
    }
    Ok(())
}

/// Without a placement or a level of its own, the owner takes the level of
/// the floor beneath it.
#[test]
fn an_owner_without_a_placement_or_level_registers_on_the_floor_beneath() -> anyhow::Result<()> {
    let _fixture = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let package = crate::route_search::world_lot::tests::lot_package_at(
        5,
        [30., 0., 40.],
        0.,
        [0; 2],
        &[0, 1, 2],
    );
    let _resources = crate::save_resource_scope::mount_saved_world(package.into(), None, None)?;
    for (height, level) in [(3.1, 1), (0.1, 0)] {
        let mounted = mount_shape_owner_with(1, None)?;
        forget_location();
        clear_own_level();
        move_to_height(30.25, height);
        assert_outline(&shape_outline(), &shifted(0.25));
        assert_eq!(blocked_floor(30.95), Some(level), "{height}");
        assert!(mounted.unsupported_calls()?.is_empty());
    }
    Ok(())
}

/// The original registers no footprint below an object with Steering, and
/// registers it again once the object is taken off.
#[test]
fn an_owner_on_a_vehicle_has_no_shape_until_it_is_taken_off() -> anyhow::Result<()> {
    let _fixture = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let _resources = mount_stage_and_lots(&[(5, 30.)])?;
    let steering = NativeSpatialComponents {
        steering: true,
        ..Default::default()
    };
    let mounted = mount_shape_owner_with(0, Some(stage(steering)))?;
    set_hidden(true);
    assert_eq!(crate::slots::attach_to_slot(17, STAGE, STAGE_SLOT, 1, 0), 0);
    set_hidden(false);
    let removed = || {
        let readers = READERS.lock().unwrap();
        let routing = readers.active.as_ref().unwrap().routing.as_ref().unwrap();
        routing.owner_removed(17)
    };
    assert!(removed());
    // Hiding it on the vehicle and showing it there changes nothing.
    set_hidden(true);
    assert!(removed());
    set_hidden(false);
    assert!(removed());
    detach_from_parent(17);
    assert!(!removed());
    assert_outline(&shape_outline(), &outline_on_the_stage());
    assert!(mounted.unsupported_calls()?.is_empty());
    Ok(())
}

const SIM: u64 = 21;

/// Mounts the owner beside the stage and a Sim whose slot holds it at (30, 40).
fn mount_owner_stage_and_sim(
    stage_spatial: NativeSpatialComponents,
) -> anyhow::Result<SavedNativeReader> {
    let mut sim = stage(NativeSpatialComponents {
        sim: true,
        steering: true,
        ..Default::default()
    });
    sim.guid = SIM;
    sim.managed_record = Some(SIM as u32);
    if let Some(transform) = &mut sim.transform {
        transform.position = [26., 0., 39.];
    }
    mount_shape_owner_with(0, [stage(stage_spatial), sim])
}

fn attach_to(parent: u64) {
    assert_eq!(
        crate::slots::attach_to_slot(17, parent, STAGE_SLOT, 1, 0),
        0
    );
}

/// The owner's shape is registered nowhere, and no query is refused.
fn assert_unregistered() {
    let (removed, known) = {
        let readers = READERS.lock().unwrap();
        let routing = readers.active.as_ref().unwrap().routing.as_ref().unwrap();
        let params = Default::default();
        let known =
            routing
                .blockers
                .segment_blocked([1., 1.], [60., 60.], &params, false, &[], |_| Ok(true));
        (routing.owner_removed(17), known)
    };
    assert!(removed);
    assert_eq!(known, Ok(false));
}

#[test]
fn a_shown_owner_takes_its_shape_along_into_a_slot() -> anyhow::Result<()> {
    let _fixture = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let _slots = mount_stage_slots()?;
    let mounted = mount_owner_stage_and_sim(Default::default())?;
    attach_to(STAGE);
    assert_outline(&shape_outline(), &outline_on_the_stage());
    assert!(mounted.unsupported_calls()?.is_empty());
    Ok(())
}

/// A Sim lets go of a book and puts it onto a surface, or takes it again.
#[test]
fn every_attachment_registers_the_shape_again() -> anyhow::Result<()> {
    let _fixture = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let _resources = mount_stage_and_lots(&[(5, 30.)])?;
    let mounted = mount_owner_stage_and_sim(Default::default())?;
    attach_to(SIM);
    assert_unregistered();
    detach_from_parent(17);
    // The Sim's slot stands half a metre less in X and Z than the stage's.
    let in_hand = outline_on_the_stage().map(|[x, z]| [x - 0.5, z - 0.5]);
    assert_outline(&shape_outline(), &in_hand);
    attach_to(SIM);
    assert_unregistered();
    detach_from_parent(17);
    attach_to(STAGE);
    assert_outline(&shape_outline(), &outline_on_the_stage());
    // From one slot straight into the other.
    attach_to(SIM);
    assert_unregistered();
    attach_to(STAGE);
    assert_outline(&shape_outline(), &outline_on_the_stage());
    assert!(mounted.unsupported_calls()?.is_empty());
    Ok(())
}

#[test]
fn a_rig_change_leaves_a_carried_owner_without_a_shape() -> anyhow::Result<()> {
    let _fixture = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let _resources = mount_stage_and_lots(&[(5, 30.)])?;
    let mounted = mount_owner_stage_and_sim(Default::default())?;
    READERS
        .lock()
        .unwrap()
        .active
        .as_mut()
        .unwrap()
        .components
        .insert(
            SIM,
            component_queries::SavedComponents::created_object(true),
        );
    attach_to(SIM);
    let rig = oh_dbpf::Tgi {
        type_id: 0,
        group: 0,
        instance: 0,
    };
    assert_eq!(slot_links::set_rig(SIM, rig), 0);
    assert_unregistered();
    detach_from_parent(17);
    assert_outline(
        &shape_outline(),
        &outline_on_the_stage().map(|[x, z]| [x - 0.5, z - 0.5]),
    );
    assert!(mounted.unsupported_calls()?.is_empty());
    Ok(())
}

/// A table that is moved or turned takes the outlines of the chairs along.
#[test]
fn a_moved_parent_registers_the_shapes_of_its_children_again() -> anyhow::Result<()> {
    let _fixture = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let _resources = mount_stage_and_lots(&[(5, 30.)])?;
    let mounted = mount_owner_on_a_stage_at(0.1)?;
    // The stage stands 3.75 m and 0.75 m from where the outline has it.
    let attached = outline_on_the_stage().map(|[x, z]| [x + 3.75, z + 0.75]);
    assert_outline(&shape_outline(), &attached);
    move_stage_to([30.75, 0.1, 40.25]);
    assert_outline(&shape_outline(), &attached.map(|[x, z]| [x + 0.5, z]));
    // Half a turn about the stage at local (0.25, 0.25).
    motion::set_object_transform(STAGE, half_turn_at([30.25, 0.1, 40.25]));
    let turned = attached.map(|[x, z]| [0.5 - x, 0.5 - z]);
    assert_outline(&shape_outline(), &turned);
    assert!(mounted.unsupported_calls()?.is_empty());
    Ok(())
}

fn half_turn_at([x, y, z]: [f32; 3]) -> [u8; 64] {
    let rows: [[f32; 4]; 4] = [
        [-1., 0., 0., 0.],
        [0., 1., 0., 0.],
        [0., 0., -1., 0.],
        [x, y, z, 1.],
    ];
    let mut bytes = [0; 64];
    for (at, value) in rows.into_iter().flatten().enumerate() {
        bytes[at * 4..at * 4 + 4].copy_from_slice(&value.to_le_bytes());
    }
    bytes
}

/// Something hanging on the attached object goes along with it.
#[test]
fn a_shape_below_the_attached_object_is_registered_again_too() -> anyhow::Result<()> {
    let _fixture = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let _resources = mount_stage_and_lots(&[(5, 30.)])?;
    let mounted = mount_owner_stage_and_sim(Default::default())?;
    // Both slots together put the stage at (31, 41) on the lot and the owner
    // at (30, 45), half a turn round.
    READERS
        .lock()
        .unwrap()
        .active
        .as_mut()
        .unwrap()
        .world
        .set_saved_position(SIM, [27., 0., 40.])
        .context("Sim position")?;
    attach_to(STAGE);
    assert_eq!(
        crate::slots::attach_to_slot(STAGE, SIM, STAGE_SLOT, 1, 0),
        0
    );
    assert_unregistered();
    detach_from_parent(STAGE);
    let turned = SAVED_SHAPE.map(|[x, z]| [-x, 5.5 - z]);
    assert_outline(&shape_outline(), &turned);
    assert!(mounted.unsupported_calls()?.is_empty());
    Ok(())
}

/// A road or any other place outside the lots takes no ordinary footprint.
#[test]
fn an_owner_let_go_outside_every_lot_has_no_shape_there() -> anyhow::Result<()> {
    let _fixture = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let _resources = mount_stage_and_lots(&[(5, 30.)])?;
    let mounted = mount_owner_stage_and_sim(Default::default())?;
    {
        let mut readers = READERS.lock().unwrap();
        let reader = readers.active.as_mut().unwrap();
        reader.locations.get_mut(&SIM).unwrap().lot = 0;
        let far = [46., 0., 39.];
        reader.world.set_saved_position(SIM, far).unwrap();
    }
    attach_to(SIM);
    detach_from_parent(17);
    assert_unregistered();
    // Moved back onto its lot it is registered there.
    move_to(30.5);
    assert_outline(&shape_outline(), &shifted(0.5));
    assert!(mounted.unsupported_calls()?.is_empty());
    Ok(())
}

/// The original registers a footprint without a level on level 0.
#[test]
fn a_placement_without_a_level_registers_on_level_zero() -> anyhow::Result<()> {
    let _fixture = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mounted = mount_shape_owner()?;
    READERS
        .lock()
        .unwrap()
        .active
        .as_mut()
        .unwrap()
        .locations
        .get_mut(&17)
        .unwrap()
        .level = i32::MAX;
    clear_own_level();
    move_to(31.);
    assert_outline(&shape_outline(), &shifted(1.));
    assert!(mounted.unsupported_calls()?.is_empty());
    Ok(())
}

#[test]
fn an_undone_deletion_returns_the_shape_where_the_object_stands() -> anyhow::Result<()> {
    let _fixture = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mounted = mount_shape_owner()?;
    // Without a loaded footprint the tool suspends the routing owner directly.
    READERS
        .lock()
        .unwrap()
        .active
        .as_mut()
        .unwrap()
        .footprints
        .remove(&17);
    let suspended = tool_edit::suspend(17);
    move_to(31.);
    tool_edit::restore_suspended(suspended);
    assert_outline(&shape_outline(), &shifted(1.));
    assert!(mounted.unsupported_calls()?.is_empty());
    Ok(())
}

#[test]
fn restoring_saved_flags_puts_the_shape_back_at_the_saved_pose() -> anyhow::Result<()> {
    let _fixture = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mounted = mount_shape_owner()?;
    move_to(30.5);
    // Disabling the only area at the new pose leaves an empty outline.
    footprints::enable(17, 1, false);
    assert!(shape_outline().iter().all(Vec::is_empty));
    // Returning to the saved pose from another lot cannot carry the outline.
    set_location_lot(99);
    move_to(30.);
    set_location_lot(5);
    // The saved flags restore the saved shape where it was built.
    footprints::enable(17, 1, true);
    move_to(31.);
    assert_outline(&shape_outline(), &shifted(1.));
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

#[test]
fn slot_children_follow_an_inventory_item_to_its_manager() {
    let _fixture = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let slotted = |guid, owner| {
        let mut item = inventory(guid);
        item.spatial.slots = true;
        item.transform.as_mut().unwrap().parent = owner;
        item
    };
    let slot = |guid| native_objects::NativeParent {
        guid,
        slot_hash: guid as u32,
        flags: [0; 2],
    };
    // A saved child and its own child, and the same two created in the game.
    let saved = [
        slotted(9, None),
        slotted(8, Some(slot(9))),
        slotted(6, Some(slot(8))),
        inventory(7),
    ];
    let mut world = NativeObjects::from_saved(saved).unwrap();
    for (guid, owner) in [(5, 9), (4, 5)] {
        let mut created = slotted(guid, None);
        created.managed_record = None;
        world.insert_dynamic(created).unwrap();
        let frame = [[1., 0., 0., 0.], [0., 1., 0., 0.], [0., 0., 1., 0.]];
        let attached = world.attach_to_slot(guid, slot(owner), frame, true);
        assert_eq!(attached, Some(native_objects::SlotAttachment::Attached));
    }
    let _reader = mount(world, HashMap::new());
    for guid in [5, 4] {
        let mut registry = READERS.lock().unwrap();
        registry.active.as_mut().unwrap().dynamic.insert(
            guid,
            DynamicObject {
                manager: Some(GLOBAL),
                published: true,
                ..Default::default()
            },
        );
    }
    let family = [9, 8, 6, 5, 4];
    for manager in [LOTS[0], LOTS[1], GLOBAL] {
        move_object_to_manager(9, manager);
        assert_eq!(family.map(object_manager_id), [manager; 5]);
        let lot = if manager == GLOBAL { 0 } else { manager };
        assert_eq!(family.map(object_lot_id), [lot; 5]);
        assert_eq!(object_manager_id(7), GLOBAL);
    }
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
    move_object_to_manager(9, LOTS[0]);
    assert_eq!(object_manager_id(9), LOTS[0]);
    check(LOTS[0], -1, &[1, 9], &[]);
    check(LOTS[1], -1, &[], &[]);
    move_object_to_manager(9, LOTS[1]);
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

/// Only the changed object and what hangs from it is filed again, and every
/// answer keeps the order of lists built afresh.
#[test]
fn lot_lists_follow_each_change_of_an_object() {
    use lot_roster::assert_lots_follow as follows;

    let _fixture = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let edit = |change: &dyn Fn(&mut Reader)| {
        change(READERS.lock().unwrap().active.as_mut().unwrap());
    };
    let global = |guid| {
        let slots = NativeSpatialComponents {
            slots: true,
            ..Default::default()
        };
        placed(guid, [0.5, 0., 0.5], slots, None)
    };
    let mut world = NativeObjects::from_saved([
        inventory(9),
        global(20),
        global(30),
        global(31),
        global(32),
        member(1, None),
        member(2, None),
        member(3, None),
    ])
    .unwrap();
    range::hang(&mut world, 31, 30, 0.);
    range::hang(&mut world, 32, 31, 0.);
    let in_room = |guid| (guid, at(Some(15)));
    let _reader = mount(world, [1, 2, 3, 30].map(in_room).into());
    edit(&|reader| reader.pending_adds_started = true);
    check(LOTS[0], -1, &[1, 2, 3, 30, 31, 32], &[20]);
    follows("untouched", true, &[]);
    move_object_to_manager(9, LOTS[0]);
    follows("into an inventory of the lot", true, &[9]);
    move_object_to_manager(9, LOTS[1]);
    follows("to another lot", true, &[9]);
    move_object_to_manager(9, GLOBAL);
    follows("back to the global manager", true, &[9]);
    edit(&|reader| {
        let there = SavedPlacedLocation {
            lot: LOTS[1],
            ..at(Some(3))
        };
        reader.locations.insert(30, there);
        reader.touch(30);
    });
    follows("holder on another lot", true, &[30, 31, 32]);
    set_object_hidden(20, 1);
    follows("hidden", true, &[]);
    // An undo puts a saved object back in the middle of its list.
    let suspended = tool_edit::suspend(2);
    follows("taken out by an edit", true, &[2]);
    tool_edit::restore_suspended(suspended);
    follows("undone", true, &[2]);
    remove_object_from_manager(3);
    follows("out of its manager", true, &[3]);
    add_object_to_manager(3);
    follows("joined the global manager", true, &[3]);
    edit(&|reader| {
        let mut created = placed(40, [0.5, 0., 0.5], Default::default(), None);
        created.managed_record = None;
        let handle = reader.world.insert_dynamic(created).unwrap();
        reader.dynamic.insert(40, DynamicObject::default());
        assert!(register_created_object(reader, handle, 40, LOTS[1], None).is_some());
    });
    follows("created", true, &[40]);
    assert_eq!(detach_from_parent(32), 1);
    follows("detached", true, &[32]);
    assert!(destroy_saved(1).unwrap().is_some());
    follows("destroyed", true, &[1]);
    // A lot that comes or goes names no object.
    edit(&|reader| {
        reader.lot_ids.insert(99);
        reader.query_revision += 1;
    });
    follows("another lot", false, &[]);
    edit(&|reader| (1000..1080).for_each(|guid| reader.touch(guid)));
    follows("more changes than a rebuild is worth", false, &[]);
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

/// A Sim of a new town asks for all objects of a type while it loads. The
/// original then finds only the objects created so far, in its pending table.
#[test]
fn a_loading_world_lists_the_objects_created_so_far() {
    let _fixture = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let reader = mount(
        NativeObjects::from_saved([member(1, None)]).unwrap(),
        HashMap::from([(1, at(Some(15)))]),
    );
    let created: Vec<u64> = (0..6)
        .map(|_| {
            let object = stage_object(
                STAGE_SLOTS,
                None,
                None,
                None,
                true,
                native_objects::appearance::Appearance::from_catalog(false, true),
            )
            .unwrap();
            let guid = object.guid;
            assert!(publish_object(object));
            guid
        })
        .collect();
    let answers = |walk| {
        let found = table_query_candidates(walk).unwrap();
        (found.confirmed, found.uncertain)
    };
    let order = crate::simulator_table::iteration_order(&created).unwrap();
    assert_ne!(order, created, "the table orders by bucket");
    // A saved object is in neither table. The managed side knows its stage.
    assert_eq!(answers(SimulatorTables::all_objects), (order, vec![1]));
    assert_eq!(
        answers(SimulatorTables::published_objects),
        (vec![], vec![1])
    );
    // Between the start of `PendingAdds` and its result nothing is known.
    assert!(begin_initialization(reader.handle()));
    assert!(begin_pending_adds(reader.handle()));
    let (known, open) = answers(SimulatorTables::all_objects);
    assert!(known.is_empty());
    assert_eq!(open.len(), 7);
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

/// The resources of [`mount_stage_slots`] and of 2 by 2 lots with an upper
/// floor over their first tile.
fn mount_stage_and_lots(
    lots: &[(u64, f32)],
) -> anyhow::Result<crate::save_resource_scope::SavedWorldMount> {
    mount_stage_lots_and(lots, None)
}

fn mount_stage_lots_and(
    lots: &[(u64, f32)],
    extra: Option<(oh_dbpf::Tgi, &[u8])>,
) -> anyhow::Result<crate::save_resource_scope::SavedWorldMount> {
    use crate::route_search::world_lot::tests::lot_package_at;
    let mut all = oh_dbpf::PackageWriter::new();
    let table = look_target::tests::table_with_flags(0);
    all.add(STAGE_SLOTS, &table, false)?;
    for &(id, x) in lots {
        let lot = lot_package_at(id, [x, 0., 40.], 0., [0; 2], &[0, 1, 2]);
        for entry in lot.entries() {
            all.add(entry.tgi, &lot.read(entry)?, false)?;
        }
    }
    if let Some((key, data)) = extra {
        all.add(key, data, false)?;
    }
    let package = oh_dbpf::Package::from_bytes(all.finish()?)?;
    crate::save_resource_scope::mount_saved_world(package.into(), None, None)
}

/// The owner in the slot of a stage that stands on the first tile of its lot.
fn mount_owner_on_a_stage_at(height: f32) -> anyhow::Result<SavedNativeReader> {
    let mut stage = stage(Default::default());
    stage.location = Some(NativeLocation {
        flags: 0,
        x: 0.25,
        z: 0.25,
        level: 0,
    });
    if let Some(transform) = &mut stage.transform {
        transform.position = [30.25, height, 40.25];
    }
    let mounted = mount_shape_owner_with(0, Some(stage))?;
    attach_to(STAGE);
    assert_eq!(registered_place(), None);
    Ok(mounted)
}

/// The lot and level of the owner's shape, unless they are the saved ones.
fn registered_place() -> Option<(u64, i32)> {
    assert!(!is_stale());
    let readers = READERS.lock().unwrap();
    let routing = readers.active.as_ref().unwrap().routing.as_ref().unwrap();
    routing.settled().get(&17).map(|s| (s.lot, s.level))
}

fn set_position_of(guid: u64, place: [f32; 3]) {
    let mut readers = READERS.lock().unwrap();
    let reader = readers.active.as_mut().unwrap();
    let handle = reader.world.handle_for_guid(guid).unwrap();
    motion::set_position(reader, guid, handle, place).unwrap();
}

fn move_stage_to(place: [f32; 3]) {
    set_position_of(STAGE, place);
}

/// The chairs of a table that is moved upstairs stand upstairs too.
#[test]
fn a_parent_moved_to_another_floor_takes_the_shapes_of_its_children_there() -> anyhow::Result<()> {
    let _fixture = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let _resources = mount_stage_and_lots(&[(5, 30.)])?;
    let mounted = mount_owner_on_a_stage_at(0.1)?;
    move_stage_to([30.25, 3.1, 40.25]);
    assert_eq!(registered_place(), Some((5, 1)));
    move_stage_to([30.25, 0.1, 40.25]);
    assert_eq!(registered_place(), None);
    assert!(mounted.unsupported_calls()?.is_empty());
    Ok(())
}

#[test]
fn a_parent_moved_to_another_lot_and_floor_takes_the_shapes_of_its_children_there(
) -> anyhow::Result<()> {
    let _fixture = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let _resources = mount_stage_and_lots(&[(5, 30.), (99, 60.)])?;
    let mounted = mount_owner_on_a_stage_at(0.1)?;
    {
        let mut readers = READERS.lock().unwrap();
        let reader = readers.active.as_mut().unwrap();
        reader.lot_ids.insert(99);
        let routing = reader.routing.as_mut().unwrap();
        routing.add_fixture_lot((99, 18), [60., 40.])?;
    }
    move_stage_to([60.25, 3.1, 40.25]);
    assert_eq!(registered_place(), Some((99, 1)));
    move_stage_to([60.25, 0.1, 40.25]);
    assert_eq!(registered_place(), Some((99, 0)));
    assert!(mounted.unsupported_calls()?.is_empty());
    Ok(())
}

/// A floor built or removed under a table changes its level where it stands.
#[test]
fn a_parent_on_another_level_without_a_move_takes_the_shapes_of_its_children_there(
) -> anyhow::Result<()> {
    let _fixture = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let _resources = mount_stage_and_lots(&[(5, 30.)])?;
    for refresh in [true, false] {
        let mounted = mount_owner_on_a_stage_at(3.1)?;
        if refresh {
            let mut readers = READERS.lock().unwrap();
            motion::refresh_rooms(readers.active.as_mut().unwrap(), 5)?;
        } else {
            let mut readers = READERS.lock().unwrap();
            let locations = &mut readers.active.as_mut().unwrap().locations;
            locations.get_mut(&STAGE).unwrap().room = None;
            drop(readers);
            move_stage_to([30.25, 3.1, 40.25]);
        }
        assert_eq!(registered_place(), Some((5, 1)), "{refresh}");
        assert!(mounted.unsupported_calls()?.is_empty());
    }
    Ok(())
}

/// Nothing is registered for the chairs of a table outside every lot.
#[test]
fn a_parent_outside_every_lot_leaves_its_children_without_shapes() -> anyhow::Result<()> {
    let _fixture = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let _resources = mount_stage_and_lots(&[(5, 30.)])?;
    let mounted = mount_owner_on_a_stage_at(0.1)?;
    move_stage_to([50.25, 0.1, 40.25]);
    assert_unregistered();
    move_stage_to([30.25, 0.1, 40.25]);
    assert_eq!(registered_place(), None);
    let on_the_stage = outline_on_the_stage().map(|[x, z]| [x + 3.75, z + 0.75]);
    assert_outline(&shape_outline(), &on_the_stage);
    assert!(mounted.unsupported_calls()?.is_empty());
    Ok(())
}

/// The lot that the owner's shape is registered on and its outline there.
/// An owner has at most one.
fn standing() -> Option<(u64, Vec<Vec<[f32; 2]>>)> {
    let lot = {
        let readers = READERS.lock().unwrap();
        let routing = readers.active.as_ref().unwrap().routing.as_ref().unwrap();
        if routing.owner_removed(17) {
            return None;
        }
        routing.settled().get(&17).map_or(5, |settled| settled.lot)
    };
    Some((lot, shape_outline()))
}

/// Moves the owner along X and gives the lot and the shapes that it then
/// has, if they are known.
fn shapes_at(x: f32) -> Option<(u64, Vec<BuiltShape>)> {
    set_position_of(17, [x, 0., 40.5]);
    let lot = {
        let readers = READERS.lock().unwrap();
        let routing = readers.active.as_ref().unwrap().routing.as_ref().unwrap();
        let settled = routing.settled().get(&17)?;
        (!routing.stale_shapes().contains(&17)).then_some(settled.lot)?
    };
    Some((lot, built_shapes()?))
}

fn change_routing(change: impl FnOnce(&mut crate::saved_world_routing::SavedWorldRouting)) {
    let mut readers = READERS.lock().unwrap();
    change(readers.active.as_mut().unwrap().routing.as_mut().unwrap());
}

/// The owner on lot 5 and a second lot, 99, 30 m further along X.
fn mount_owner_between_lots() -> anyhow::Result<SavedNativeReader> {
    let mounted = mount_shape_owner()?;
    READERS
        .lock()
        .unwrap()
        .active
        .as_mut()
        .unwrap()
        .lot_ids
        .insert(99);
    change_routing(|routing| routing.add_fixture_lot((99, 18), [60., 40.]).unwrap());
    Ok(mounted)
}

/// A toy keeps its areas in the second group of its shape. They move along
/// like those of the first, on the same lot and to another one.
#[test]
fn the_second_group_of_a_shape_moves_with_its_object() -> anyhow::Result<()> {
    let _fixture = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let _resources = mount_stage_and_lots(&[(5, 30.), (99, 60.)])?;
    let mounted = mount_owner_between_lots()?;
    load_areas(&[(0xe, 0)])?;
    change_routing(|routing| routing.use_second_group(5, 1).unwrap());
    for (x, lot, dx) in [(30.5, 5, 0.5), (60.25, 99, 0.25), (30.25, 5, 0.25)] {
        let (on, shapes) = shapes_at(x).with_context(|| format!("refused at {x}"))?;
        let [(0, [first, second], 0)] = &shapes[..] else {
            panic!("{shapes:?} at {x}");
        };
        assert_eq!((on, first.len()), (lot, 0), "{x}");
        assert_outline(second, &shifted(dx));
    }
    assert!(mounted.unsupported_calls()?.is_empty());
    Ok(())
}

/// A save can hold the shape of an open landing place. Closed and opened
/// again after a move on the lot, the place is at the object.
#[test]
fn a_saved_second_group_does_not_return_to_its_old_place() -> anyhow::Result<()> {
    let _fixture = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let _resources = mount_stage_and_lots(&[(5, 30.)])?;
    let mounted = mount_shape_owner()?;
    load_areas(&[(0xe, 0)])?;
    change_routing(|routing| routing.use_second_group(5, 1).unwrap());
    shapes_at(30.5).context("refused")?;
    footprints::enable(17, 1, false);
    assert_eq!(built_shapes(), Some(Vec::new()));
    footprints::enable(17, 1, true);
    assert!(!is_stale());
    let shapes = built_shapes().context("no shapes")?;
    let [(0, [first, second], 0)] = &shapes[..] else {
        panic!("{shapes:?}");
    };
    assert!(first.is_empty());
    assert_outline(second, &shifted(0.5));
    assert!(mounted.unsupported_calls()?.is_empty());
    Ok(())
}

/// A diving board that was moved on its lot, and one that is hidden while a
/// Sim dives.
#[test]
fn a_moved_or_hidden_board_keeps_its_shapes_during_a_dive() -> anyhow::Result<()> {
    let _fixture = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let _resources = mount_stage_and_lots(&[(5, 30.)])?;
    let mounted = mount_shape_owner()?;
    change_routing(|routing| {
        routing.add_floor_shape(5, 1, 1, &shifted(1.5)).unwrap();
    });
    load_areas(&[(0x6, 0), (0x6, 1), (0xa, 1)])?;
    let stands = |dx: f32, open: bool| {
        assert!(!is_stale(), "{dx} {open}");
        let shapes = built_shapes().expect("built shapes");
        let [(0, [ground, _], 1), (1, [upper, landing], _)] = &shapes[..] else {
            panic!("{shapes:?}");
        };
        assert_outline(ground, &shifted(dx));
        assert_outline(upper, &shifted(1.5 + dx));
        assert_eq!(landing.len(), usize::from(open));
        if open {
            assert_outline(landing, &shifted(3. + dx));
        }
    };
    // Hidden during the dive, and shown before or after its end.
    footprints::enable(17, 3, true);
    set_hidden(true);
    set_hidden(false);
    stands(0., true);
    set_hidden(true);
    footprints::enable(17, 3, false);
    set_hidden(false);
    assert!(!is_stale());
    assert_eq!(built_shapes(), None);
    // Moved, then used, then hidden during the dive.
    shapes_at(30.5).context("refused")?;
    stands(0.5, false);
    footprints::enable(17, 3, true);
    stands(0.5, true);
    set_hidden(true);
    footprints::enable(17, 3, false);
    set_hidden(false);
    stands(0.5, false);
    assert!(mounted.unsupported_calls()?.is_empty());
    Ok(())
}

/// Changed flags after a move leave both groups at the object.
#[test]
fn a_rebuilt_first_group_stays_with_the_second() -> anyhow::Result<()> {
    let _fixture = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let _resources = mount_stage_and_lots(&[(5, 30.)])?;
    let mounted = mount_shape_owner()?;
    load_areas(&[(0xe, 0), (0x2, 0)])?;
    change_routing(|routing| routing.use_second_group(5, 1).unwrap());
    shapes_at(30.5).context("refused")?;
    footprints::enable(17, 2, true);
    let shapes = built_shapes().context("no shapes")?;
    let [(0, [first, second], 0)] = &shapes[..] else {
        panic!("{shapes:?}");
    };
    // The second area is 1.5 m further along X than the first.
    assert_outline(first, &shifted(2.));
    assert_outline(second, &shifted(0.5));
    assert!(mounted.unsupported_calls()?.is_empty());
    Ok(())
}

/// A balloon has a shape for every floor that it reaches. All of them move,
/// also to a lot without routing data for one of the floors.
#[test]
fn the_shapes_for_several_floors_move_together() -> anyhow::Result<()> {
    let _fixture = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let _resources = mount_stage_and_lots(&[(5, 30.), (99, 60.)])?;
    let _mounted = mount_owner_between_lots()?;
    load_areas(&[(0x6, 0), (0x6, 2)])?;
    change_routing(|routing| {
        routing.add_floor(5, 2);
        routing.add_floor_shape(5, 1, 2, &shifted(1.5)).unwrap();
    });
    let stands = |x: f32, lot: u64, dx: f32| {
        let (on, shapes) = shapes_at(x).expect("usable shapes");
        let [(0, [ground, _], 1), (2, [upper, _], 1)] = &shapes[..] else {
            panic!("{shapes:?} at {x}");
        };
        assert_eq!(on, lot);
        assert_outline(ground, &shifted(dx));
        assert_outline(upper, &shifted(1.5 + dx));
    };
    stands(30.5, 5, 0.5);
    // The other lot has no third floor yet.
    stands(60.25, 99, 0.25);
    change_routing(|routing| routing.add_floor(99, 2));
    stands(60.5, 99, 0.5);
    stands(30.25, 5, 0.25);
    Ok(())
}

fn vehicle() -> NativeSpatialComponents {
    NativeSpatialComponents {
        footprint: true,
        steering: true,
        ..Default::default()
    }
}

/// A vehicle that hangs on nothing keeps its footprint where it was last
/// registered: SetPosition, turning and driving on the lot leave it there.
/// Another lot, a parking space, hiding and showing register it again.
#[test]
fn a_loose_vehicle_leaves_its_footprint_on_the_parking_space() -> anyhow::Result<()> {
    let _fixture = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    const ELSEWHERE: u64 = 22;
    let _resources = mount_stage_and_lots(&[(5, 30.), (99, 60.)])?;
    let mut other = stage(Default::default());
    other.guid = ELSEWHERE;
    other.managed_record = Some(ELSEWHERE as u32);
    let mut space = stage(Default::default());
    for (stage, lot, x) in [(&mut space, 5, 26.5), (&mut other, 99, 56.5)] {
        // A parked vehicle joins the manager of its space.
        stage.group = lot;
        if let Some(transform) = &mut stage.transform {
            // Their slots stand on the lots.
            transform.position = [x, 0., 39.5];
        }
    }
    let mounted = mount_shape_owner_as(vehicle(), 0, [space, other])?;
    {
        let mut readers = READERS.lock().unwrap();
        let reader = readers.active.as_mut().unwrap();
        reader.lot_ids.insert(99);
        reader.locations.get_mut(&ELSEWHERE).unwrap().lot = 99;
        let routing = reader.routing.as_mut().unwrap();
        routing.add_fixture_lot((99, 18), [60., 40.])?;
    }
    let put = |x: f32| set_position_of(17, [x, 0., 40.5]);
    // The saved owner is not in the manager of its lot yet.
    put(30.5);
    attach_to(STAGE);
    let parked = standing();
    let on_the_space = outline_on_the_stage();
    assert_outline(&parked.as_ref().unwrap().1, &on_the_space);
    // Out of the space and along the drive.
    detach_from_parent(17);
    assert_eq!(standing(), parked);
    put(31.);
    assert_eq!(standing(), parked, "SetPosition");
    motion::set_object_rotation(17, 1.);
    assert_eq!(standing(), parked, "SetRotation");
    // Another lot takes it over, where it stays put again.
    put(60.5);
    let visiting = standing();
    assert_eq!(visiting.as_ref().map(|(lot, _)| *lot), Some(99));
    put(61.);
    assert_eq!(standing(), visiting);
    assert_eq!(
        crate::slots::attach_to_slot(17, ELSEWHERE, STAGE_SLOT, 1, 0),
        0
    );
    let (lot, outline) = standing().unwrap();
    assert_eq!(lot, 99);
    assert_outline(&outline, &on_the_space);
    // Sent out of the world, and back to another place at home.
    detach_from_parent(17);
    put(-200.);
    assert_eq!(standing(), None);
    put(30.5);
    let back = standing();
    assert_eq!(back.as_ref().map(|(lot, _)| *lot), Some(5));
    // Hidden it blocks nothing; it is shown where it stands by then.
    set_hidden(true);
    put(31.);
    assert_eq!(standing(), None);
    set_hidden(false);
    let shown = back.unwrap().1.remove(0);
    let shown: Vec<_> = shown.into_iter().map(|[x, z]| [x + 0.5, z]).collect();
    assert_outline(&standing().unwrap().1, &shown);
    assert!(mounted.unsupported_calls()?.is_empty());
    Ok(())
}

/// A refused place of a vehicle stays refused while it drives off, and goes
/// with the lot that it is on.
#[test]
fn the_refused_place_of_a_loose_vehicle_ends_with_its_lot() -> anyhow::Result<()> {
    let _fixture = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let _resources = mount_stage_and_lots(&[(5, 30.), (99, 60.)])?;
    let mounted = mount_shape_owner_as(vehicle(), 0, None)?;
    {
        let mut readers = READERS.lock().unwrap();
        let reader = readers.active.as_mut().unwrap();
        reader.lot_ids.insert(99);
        let routing = reader.routing.as_mut().unwrap();
        routing.add_fixture_lot((99, 18), [60., 40.])?;
        routing.drop_fixture_spaces(99);
    }
    let put = |x: f32| set_position_of(17, [x, 0., 40.5]);
    put(60.5);
    assert!(!walk_known(60.5, 40.5));
    put(61.5);
    assert!(!walk_known(60.5, 40.5), "where it was to be registered");
    lot_state::lifecycle::retire(READERS.lock().unwrap().active.as_mut().unwrap(), 99);
    assert!(walk_known(60.5, 40.5) && walk_known(61.5, 40.5));
    put(50.);
    assert!(walk_known(60.5, 40.5) && walk_known(50., 40.5));
    put(30.5);
    assert_outline(&shape_outline(), &shifted(0.5));
    assert!(mounted.unsupported_calls()?.is_empty());
    Ok(())
}

/// A lot whose walls or floors changed registers all its objects again.
#[test]
fn a_rebuilt_lot_registers_a_loose_vehicle_where_it_stands() -> anyhow::Result<()> {
    let _fixture = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let _resources = mount_stage_and_lots(&[(5, 30.)])?;
    let mounted = mount_shape_owner_as(vehicle(), 0, None)?;
    let put = |x: f32| set_position_of(17, [x, 0., 40.5]);
    put(30.5);
    put(31.);
    assert_outline(&shape_outline(), &shifted(0.5));
    motion::refresh_rooms(READERS.lock().unwrap().active.as_mut().unwrap(), 5)?;
    assert_outline(&shape_outline(), &shifted(1.));
    assert!(mounted.unsupported_calls()?.is_empty());
    Ok(())
}

/// Mounts the vehicle at home on lot 5, with lot 99 to visit.
fn mount_visiting_vehicle(
    steering_kind: u32,
    catalog: Option<oh_dbpf::Tgi>,
) -> anyhow::Result<SavedNativeReader> {
    let mut parts = vehicle();
    parts.steering_kind = steering_kind;
    let mounted = mount_shape_owner_of(catalog, parts, 0, None)?;
    let mut readers = READERS.lock().unwrap();
    let reader = readers.active.as_mut().unwrap();
    reader.lot_ids.insert(99);
    let routing = reader.routing.as_mut().unwrap();
    routing.add_fixture_lot((99, 18), [60., 40.])?;
    // The saved owner is not in the manager of its lot yet.
    lot_roster::transfer_saved(reader, 17, 5);
    drop(readers);
    Ok(mounted)
}

/// The other lot that the vehicle's footprint is registered on.
fn visited_lot() -> Option<u64> {
    let readers = READERS.lock().unwrap();
    let routing = readers.active.as_ref().unwrap().routing.as_ref().unwrap();
    routing.settled().get(&17).map(|settled| settled.lot)
}

/// Cars and bicycles join the lot that SetPosition puts them on. Boats and
/// trains stay in their manager, and so does the place they block.
#[test]
fn the_kind_of_steering_decides_whether_a_vehicle_joins_a_lot() -> anyhow::Result<()> {
    let _fixture = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let _resources = mount_stage_and_lots(&[(5, 30.), (99, 60.)])?;
    for (kind, joins) in [
        (0, true),
        (1, false),
        (2, true),
        (3, true),
        (4, false),
        (5, false),
    ] {
        let mounted = mount_visiting_vehicle(kind, None)?;
        set_position_of(17, [60.5, 0., 40.5]);
        let readers = READERS.lock().unwrap();
        let reader = readers.active.as_ref().unwrap();
        let expected = if joins { 99 } else { 5 };
        assert_eq!(manager_of_object(reader, 17), Some(expected), "kind {kind}");
        assert_eq!(reader.locations[&17].lot, 99, "kind {kind}");
        drop(readers);
        assert_eq!(visited_lot(), joins.then_some(99), "kind {kind}");
        assert!(mounted.unsupported_calls()?.is_empty());
    }
    Ok(())
}

fn manager_of_vehicle() -> Option<u64> {
    let readers = READERS.lock().unwrap();
    manager_of_object(readers.active.as_ref().unwrap(), 17)
}

/// A script may put a car down that still follows a route.
#[test]
fn a_car_on_a_route_joins_the_lot_it_is_put_on() -> anyhow::Result<()> {
    let _fixture = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let _resources = mount_stage_and_lots(&[(5, 30.), (99, 60.)])?;
    let mounted = mount_visiting_vehicle(2, None)?;
    {
        let mut readers = READERS.lock().unwrap();
        let followers = &mut readers.active.as_mut().unwrap().routes.followers;
        followers.insert(17, routes::follow::Follower::without_paths());
    }
    set_position_of(17, [60.5, 0., 40.5]);
    assert_eq!(manager_of_vehicle(), Some(99));
    assert_eq!(visited_lot(), Some(99));
    assert!(mounted.unsupported_calls()?.is_empty());
    Ok(())
}

const PRODUCT: oh_dbpf::Tgi = oh_dbpf::Tgi {
    type_id: oh_formats::types::OBJD,
    group: 0,
    instance: 3,
};

/// No lot takes a stroller over, but the world does.
#[test]
fn a_stroller_joins_only_the_world() -> anyhow::Result<()> {
    let _fixture = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut product = placement::lot_mounted::tests::catalog_definition(0x15, &[0; 5]);
    // The first subcategories are followed by three more words.
    let high = product.len() - 16;
    for stroller in [true, false] {
        product[high..][..4].copy_from_slice(&(u32::from(stroller) << 23).to_le_bytes());
        assert_eq!(oh_formats::objd::catalog_is_stroller(&product)?, stroller);
        let lots = [(5, 30.), (99, 60.)];
        let _resources = mount_stage_lots_and(&lots, Some((PRODUCT, &product)))?;
        let mounted = mount_visiting_vehicle(2, Some(PRODUCT))?;
        set_position_of(17, [60.5, 0., 40.5]);
        let expected = if stroller { 5 } else { 99 };
        assert_eq!(manager_of_vehicle(), Some(expected));
        set_position_of(17, [-200., 0., 40.5]);
        assert_eq!(manager_of_vehicle(), Some(GLOBAL));
        assert!(mounted.unsupported_calls()?.is_empty());
    }
    Ok(())
}

/// A car whose product cannot be read may be a stroller.
#[test]
fn a_car_with_an_unreadable_product_is_not_moved() -> anyhow::Result<()> {
    let _fixture = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let lots = [(5, 30.), (99, 60.)];
    let _resources = mount_stage_lots_and(&lots, Some((PRODUCT, &[1, 2, 3])))?;
    let mounted = mount_visiting_vehicle(2, Some(PRODUCT))?;
    let pose = || {
        let readers = READERS.lock().unwrap();
        readers.active.as_ref().unwrap().world.world_pose(17)
    };
    let before = pose();
    placement::REFUSED.with(|refused| refused.borrow_mut().take());
    set_object_position(17, [60.5, 0., 40.5]);
    assert_eq!(pose(), before);
    assert_eq!(manager_of_vehicle(), Some(5));
    let refused = placement::REFUSED.with(|refused| refused.borrow_mut().take());
    assert_eq!(refused.as_deref(), Some("set_position"));
    let calls = mounted.unsupported_calls()?;
    assert!(calls
        .iter()
        .any(|call| format!("{call:?}").contains("Objects_SetPosition")));
    Ok(())
}

/// The lot under a vehicle registers it, whatever lot it belongs to.
#[test]
fn a_rebuilt_lot_registers_only_the_vehicles_that_stand_on_it() -> anyhow::Result<()> {
    let _fixture = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let _resources = mount_stage_and_lots(&[(5, 30.), (99, 60.)])?;
    let mounted = mount_visiting_vehicle(4, None)?;
    set_position_of(17, [60.5, 0., 40.5]);
    let rebuild =
        |lot| motion::refresh_rooms(READERS.lock().unwrap().active.as_mut().unwrap(), lot);
    rebuild(5)?;
    assert_eq!(visited_lot(), None);
    rebuild(99)?;
    assert_eq!(visited_lot(), Some(99));
    assert!(mounted.unsupported_calls()?.is_empty());
    Ok(())
}

/// The scripts put a contour around a Sim whenever it comes to rest.
#[test]
fn a_script_contour_follows_its_sim_through_the_routing_tables() -> anyhow::Result<()> {
    use native_objects::DynamicFootprintKind::{Discourage, Private};

    const SIM: u64 = 18;
    let _fixture = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let spatial = NativeSpatialComponents {
        sim: true,
        footprint: true,
        ..Default::default()
    };
    let mut sim = placed(SIM, [30.5, 0., 40.5], spatial, None);
    sim.location = Some(native_objects::NativeLocation {
        x: 0.5,
        z: 0.5,
        level: 0,
        flags: 0,
    });
    let mounted = mount_shape_owner_with(0, [sim])?;
    let package = crate::route_search::world_lot::tests::lot_package_at(
        5,
        [30., 0., 40.],
        0.,
        [0; 2],
        &[0, 1, 2],
    );
    let _lot = crate::save_resource_scope::mount_saved_world(package.into(), None, None)?;
    let kind = Discourage {
        high_impassable: true,
        placement: false,
    };
    let around = |x: f32| {
        [[-0.2, -0.3], [-0.2, 0.3], [0.2, 0.3], [0.2, -0.3]].map(|[u, v]| [x + u, 0., 40.5 + v])
    };
    // Horses put contours down in every step. Each names the horse, so the
    // query caches keep the records of all others.
    let change = |kind, contour| {
        let key = READERS.lock().unwrap().active.as_ref().unwrap().query_key();
        let changed = change_dynamic_footprint(SIM, kind, contour);
        let readers = READERS.lock().unwrap();
        let reader = readers.active.as_ref().unwrap();
        let named = reader.changed_since(key, &Default::default());
        assert_eq!(named, Some([SIM].into()));
        changed
    };
    let add = |x| change(kind, Some((around(x).to_vec(), false)));
    let registered = || {
        let readers = READERS.lock().unwrap();
        let routing = readers.active.as_ref().unwrap().routing.as_ref().unwrap();
        let settled = routing
            .settled()
            .get(&SIM)
            .filter(|_| !routing.owner_removed(SIM));
        settled.and_then(|settled| Some(settled.shape()?.groups[0].contours.clone()))
    };
    let expect = |x: f32| {
        // The lot starts at world X 30, Z 40.
        let outline = registered().expect("a registered contour");
        assert_outline(&outline, &around(x).map(|[x, _, z]| [x - 30., z - 40.]));
    };
    assert_eq!(registered(), None);
    assert!(add(30.5));
    expect(30.5);

    set_object_position(SIM, [31., 0., 40.5]);
    expect(31.);
    let hide = |hidden: bool| {
        let mut readers = READERS.lock().unwrap();
        let reader = readers.active.as_mut().unwrap();
        reader
            .footprints
            .entry(SIM)
            .or_insert(footprints::ObjectFootprint::Saved(
                crate::footprints::SavedFootprint {
                    registered: true,
                    angle: None,
                    resources: [None; 2],
                    states: Default::default(),
                },
            ));
        footprints::set_registered(reader, SIM, !hidden);
    };
    hide(true);
    assert_eq!(registered(), None);
    hide(false);
    expect(31.);

    assert!(change(kind, None));
    assert_eq!(registered(), None);
    hide(true);
    hide(false);
    assert_eq!(registered(), None, "nothing to show");
    assert!(add(31.));
    expect(31.);
    assert!(mounted.unsupported_calls()?.is_empty());

    // The strip that keeps a horse from turning follows it as well, but a
    // hidden footprint leaves it where it is.
    let strip = || {
        let readers = READERS.lock().unwrap();
        let routing = readers.active.as_ref().unwrap().routing.as_ref().unwrap();
        let key = crate::saved_world_routing::private_key(SIM);
        let settled = routing.settled().get(&key);
        let settled = settled.filter(|_| !routing.owner_removed(key));
        settled.and_then(|settled| Some(settled.shape()?.groups[0].contours[0][0][0]))
    };
    let near = |x: f32| strip().is_some_and(|found| (found - x).abs() < 1e-4);
    assert_eq!(strip(), None);
    let add_strip = || {
        let strip = Some((around(31.).to_vec(), false));
        change(Private, strip)
    };
    assert!(add_strip());
    assert!(near(0.8));
    set_object_position(SIM, [30.5, 0., 40.5]);
    assert!(near(0.3));
    hide(true);
    assert!(near(0.3));
    set_object_position(SIM, [31., 0., 40.5]);
    assert!(near(0.3));
    hide(false);
    assert!(near(0.8));
    assert!(change(Private, None));
    assert_eq!(strip(), None);
    expect(31.);
    assert!(add_strip());

    assert!(begin_initialization(mounted.handle()));
    assert!(begin_pending_adds(mounted.handle()));
    assert_eq!(destroy_saved(SIM)?, Some(true));
    assert_eq!((registered(), strip()), (None, None));
    {
        let readers = READERS.lock().unwrap();
        let routing = readers.active.as_ref().unwrap().routing.as_ref().unwrap();
        assert!(!routing.has_scripted_contour(SIM));
    }
    assert!(mounted.unsupported_calls()?.is_empty());
    Ok(())
}

/// A child in arms or a rider has no footprint, one on a chair has. The
/// private contour does not care, and costs a boat more than a horse. Both
/// stand where the script put them, not where an animated seat shows the Sim.
#[test]
fn a_contour_is_registered_unless_a_sim_or_a_vehicle_carries_its_owner() -> anyhow::Result<()> {
    use native_objects::{
        DynamicFootprintKind::{Discourage, Private},
        NativeLocation, NativeParent, NativeTransform,
    };

    const SIM: u64 = 18;
    const HOLDER: u64 = 19;
    let _fixture = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let package = crate::route_search::world_lot::tests::lot_package_at(
        5,
        [30., 0., 40.],
        0.,
        [0; 2],
        &[0, 1, 2],
    );
    let _lot = crate::save_resource_scope::mount_saved_world(package.into(), None, None)?;
    let discourage = Discourage {
        high_impassable: false,
        placement: false,
    };
    let around =
        [[-0.2, -0.3], [-0.2, 0.3], [0.2, 0.3], [0.2, -0.3]].map(|[u, v]| [30.5 + u, 0., 40.5 + v]);
    let chair = NativeSpatialComponents {
        slots: true,
        ..Default::default()
    };
    let person = NativeSpatialComponents {
        sim: true,
        footprint: true,
        ..chair
    };
    let vehicle = NativeSpatialComponents {
        steering: true,
        ..chair
    };
    for (holder, species, footprint, cost) in [
        (chair, 0, true, 35.),
        (person, 0, false, 35.),
        (vehicle, 0xe00, false, 200.),
    ] {
        let at = |guid, spatial| {
            let mut object = placed(guid, [30.5, 0., 40.5], spatial, None);
            object.location = Some(NativeLocation {
                x: 0.5,
                z: 0.5,
                level: 0,
                flags: 0,
            });
            object
        };
        let mounted = mount_shape_owner_with(0, [at(HOLDER, holder), at(SIM, person)])?;
        let seated = NativeTransform {
            position: [0.; 3],
            rotation: [0., 0., 0., 1.],
            parent: Some(NativeParent {
                guid: HOLDER,
                slot_hash: 1,
                flags: [0, 0],
            }),
        };
        let frame = [[1., 0., 0., 0.], [0., 1., 0., 0.], [0., 0., 1., 0.]];
        // The bone of the seat turns the Sim about and carries it aside.
        let shown = |aside| [[-1., 0., 0., aside], [0., 1., 0., 0.], [0., 0., -1., 0.]];
        let attached = {
            let mut readers = READERS.lock().unwrap();
            let world = &mut readers.active.as_mut().unwrap().world;
            world.attach_with_record(SIM, seated, shown(0.25), frame, false, false)
        };
        assert_eq!(attached, Some(native_objects::SlotAttachment::Attached));
        let flags = SteeringFlags::Known(species);
        STEERING_FLAGS.lock().unwrap().insert(SIM, flags);
        for kind in [discourage, Private] {
            let contour = Some((around.to_vec(), false));
            assert!(change_dynamic_footprint(SIM, kind, contour));
        }
        let outlines = || {
            let readers = READERS.lock().unwrap();
            let routing = readers.active.as_ref().unwrap().routing.as_ref().unwrap();
            [SIM, crate::saved_world_routing::private_key(SIM)].map(|key| {
                let settled = routing.settled().get(&key);
                let settled = settled.filter(|_| !routing.owner_removed(key))?;
                let mut groups = settled.shape()?.groups.iter().map(|g| g.contours.clone());
                groups.find(|contours| !contours.is_empty())
            })
        };
        let put = outlines();
        assert_eq!(put.each_ref().map(Option::is_some), [footprint, true]);
        for outline in put.iter().flatten() {
            // The lot starts at world X 30, Z 40.
            assert_outline(outline, &around.map(|[x, _, z]| [x - 30., z - 40.]));
        }
        {
            let mut readers = READERS.lock().unwrap();
            let reader = readers.active.as_mut().unwrap();
            let parent = seated.parent.unwrap();
            slot_links::show_frame(reader, SIM, parent, shown(0.4)).unwrap();
            motion::carry_shapes(reader, SIM);
        }
        assert_eq!(outlines(), put, "a frame of the bone");
        let (registered, private) = {
            let readers = READERS.lock().unwrap();
            let routing = readers.active.as_ref().unwrap().routing.as_ref().unwrap();
            let key = crate::saved_world_routing::private_key(SIM);
            let record = routing.settled().get(&key).and_then(|settled| {
                let record = settled.geometry.record(1)?;
                Some(record.data)
            });
            let shape = routing.settled().get(&SIM);
            let shape = shape.filter(|_| !routing.owner_removed(SIM));
            let second =
                shape.map(|settled| !settled.shape().unwrap().groups[1].contours.is_empty());
            (second, record)
        };
        STEERING_FLAGS.lock().unwrap().remove(&SIM);
        assert_eq!(registered, footprint.then_some(true));
        let Some(oh_formats::lot_routing::GeometryData::Shape {
            cost: found,
            subject,
            ..
        }) = private
        else {
            anyhow::bail!("no private contour");
        };
        assert_eq!((found, subject), (cost, SIM));
        assert!(mounted.unsupported_calls()?.is_empty());
    }
    Ok(())
}
