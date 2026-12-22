use super::{drain, lot_before_destruction, next, restore_survivors, start, LotUpdate, OnReturn};
use crate::{
    route_search::world_lot::tests::lot_package,
    save_resource_scope::mount_saved_world,
    saved_native_reader::{
        can_get_proxy, lot_roster, lot_state, motion, rooms, route_candidates::Tree, tool_edit,
        Reader, SavedLotBinding, SavedNativeReader, SavedPlacedLocation, READERS, TEST_WORLD,
    },
    script_events::take_lot_events,
};
use oh_dbpf::{Package, Tgi};
use oh_formats::{
    lot::{rooms::definition_key, PlantGroup},
    types,
};
use oh_world::native_objects::{
    NativeGroupFrame, NativeLocation, NativeObjectState, NativeObjects, NativeParent,
    NativeSpatialComponents, NativeTransform,
};
use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

const GLOBAL: u64 = 57;
const LOT: u64 = 0x77;
const OTHER: u64 = 0x78;

fn object(guid: u64, parent: Option<u64>) -> NativeObjectState {
    NativeObjectState {
        guid,
        group: LOT,
        group_origin: [0.; 3],
        group_heading: 0.,
        destination_frame: Some(NativeGroupFrame::default()),
        spatial: NativeSpatialComponents::default(),
        lighting_dimmer: None,
        sacs: false,
        audio: false,
        catalog: None,
        preset: None,
        visual: None,
        slot_resource: None,
        managed_record: Some(1),
        transform: Some(NativeTransform {
            position: [0.5, 0., 0.25],
            rotation: [0., 0., 0., 1.],
            parent: parent.map(|guid| NativeParent {
                guid,
                slot_hash: 0,
                flags: [0; 2],
            }),
        }),
        location: Some(NativeLocation {
            flags: 0x10,
            x: 0.5,
            z: 0.25,
            level: 0,
        }),
    }
}

fn placed(lot: u64, level: i32, room: i16) -> SavedPlacedLocation {
    SavedPlacedLocation {
        lot,
        level,
        room: Some(room),
    }
}

fn update(object: u64, lot: u64, level: i32, room: i32) -> LotUpdate {
    LotUpdate {
        object,
        lot,
        level,
        room,
    }
}

fn mount(
    objects: impl IntoIterator<Item = NativeObjectState>,
) -> anyhow::Result<SavedNativeReader> {
    let objects: Vec<_> = objects.into_iter().collect();
    let locations: HashMap<_, _> = objects
        .iter()
        .map(|object| (object.guid, placed(LOT, 0, 3)))
        .collect();
    SavedNativeReader::mount(
        NativeObjects::from_saved(objects)?,
        [],
        Vec::new(),
        GLOBAL,
        [LOT, OTHER]
            .map(|id| SavedLotBinding {
                id,
                editable: 1,
                reserved: 0,
            })
            .to_vec(),
        locations,
        None,
    )
}

fn with<T>(f: impl FnOnce(&mut Reader) -> T) -> T {
    let mut readers = READERS.lock().unwrap_or_else(PoisonError::into_inner);
    f(readers.active.as_mut().expect("mounted reader"))
}

fn updates() -> Vec<LotUpdate> {
    with(|reader| std::iter::from_fn(|| next(reader)).collect())
}

#[test]
fn a_change_of_lot_level_or_room_is_reported_once() -> anyhow::Result<()> {
    let _guard = TEST_WORLD.lock().unwrap_or_else(PoisonError::into_inner);
    let _mounted = mount([object(1, None)])?;
    // The scripts read every location themselves while the world loads.
    with(|reader| reader.locations.insert(1, placed(OTHER, 0, 1)));
    assert!(updates().is_empty());
    with(start);
    assert!(updates().is_empty());

    let steps = [
        (placed(LOT, 0, 1), Some(update(1, LOT, 0, 1))),
        (placed(LOT, 0, 1), None),
        (placed(LOT, 1, 1), Some(update(1, LOT, 1, 1))),
        (placed(LOT, 1, 4), Some(update(1, LOT, 1, 4))),
        (placed(0, 0, -1), Some(update(1, 0, 0, -1))),
        // Level and room mean nothing outside the lots.
        (placed(0, i32::MAX, -1), None),
    ];
    for (location, expected) in steps {
        with(|reader| reader.locations.insert(1, location));
        assert_eq!(updates(), Vec::from_iter(expected));
    }
    Ok(())
}

#[test]
fn carried_objects_follow_their_root_and_only_scripts_are_told() -> anyhow::Result<()> {
    let _guard = TEST_WORLD.lock().unwrap_or_else(PoisonError::into_inner);
    let mut bare = object(2, Some(1));
    bare.managed_record = None;
    let _mounted = mount([
        object(1, None),
        bare,
        object(3, Some(2)),
        object(4, Some(1)),
    ])?;
    with(start);
    with(|reader| reader.locations.insert(1, placed(OTHER, 2, 5)));
    assert_eq!(updates(), [1, 3, 4].map(|id| update(id, OTHER, 2, 5)));
    Ok(())
}

#[test]
fn an_update_is_read_when_it_is_sent() -> anyhow::Result<()> {
    let _guard = TEST_WORLD.lock().unwrap_or_else(PoisonError::into_inner);
    let _mounted = mount([object(1, None), object(2, None)])?;
    with(start);
    with(|reader| {
        reader.locations.insert(1, placed(OTHER, 0, 1));
        reader.locations.insert(2, placed(OTHER, 0, 1));
        assert_eq!(next(reader), Some(update(1, OTHER, 0, 1)));
        // The handler of the first update puts the second object back.
        reader.locations.insert(2, placed(LOT, 0, 3));
        assert_eq!(next(reader), None);
    });
    Ok(())
}

/// The synthetic lot with `room` in the tile under the first object.
fn package_with_room(room: i16) -> anyhow::Result<Arc<Package>> {
    let mut grid: Vec<u8> = [1_u32, 2, 2, 2]
        .into_iter()
        .flat_map(u32::to_le_bytes)
        .collect();
    let sectors = (0..32).map(|sector| if sector < 4 { room } else { 0 });
    grid.extend(sectors.flat_map(i16::to_le_bytes));
    let edits = [1, 2].map(|kind| (definition_key(LOT, kind), Some(grid.clone())));
    Ok(Arc::new(lot_package(0., [0; 2]).with_overlay(edits)?))
}

#[test]
fn a_rebuilt_room_updates_the_objects_in_it() -> anyhow::Result<()> {
    let _guard = TEST_WORLD.lock().unwrap_or_else(PoisonError::into_inner);
    let mut far = object(2, None);
    far.transform.as_mut().unwrap().position = [1.5, 0., 1.25];
    let _mounted = mount([object(1, None), far])?;
    let world = mount_saved_world(package_with_room(3)?, None, None)?;
    let rooms = with(|reader| {
        motion::refresh_rooms(reader, LOT)?;
        let rooms = [1, 2].map(|id| reader.locations[&id].room);
        start(reader);
        motion::refresh_rooms(reader, LOT).map(|()| rooms)
    })?;
    assert_eq!(rooms, [Some(3), Some(0)]);
    assert!(updates().is_empty());

    drop(world);
    let _world = mount_saved_world(package_with_room(8)?, None, None)?;
    with(|reader| motion::refresh_rooms(reader, LOT))?;
    assert_eq!(updates(), [update(1, LOT, 0, 8)]);
    Ok(())
}

/// A Sim stays when the lot is bulldozed, and its room is gone.
#[test]
fn a_bulldozed_lot_updates_the_room_of_what_stays() -> anyhow::Result<()> {
    let _guard = TEST_WORLD.lock().unwrap_or_else(PoisonError::into_inner);
    let mut sim = object(1, None);
    sim.spatial.sim = true;
    let _mounted = mount([sim])?;
    let _world = mount_saved_world(package_with_room(3)?, None, None)?;
    with(start);
    listen();
    take_lot_events();
    rooms::demolition::bulldoze(LOT, false, false);
    // The scripts hear of the object before the new bounds of the lot.
    assert_eq!(seen(), [(17, 1, LOT)]);
    let room = with(|reader| reader.locations.get(&1).and_then(|place| place.room));
    assert_eq!(room, Some(0));
    assert_eq!(take_lot_events(), [(15, LOT, 0)]);
    assert!(with(|reader| reader.unimplemented.is_empty()));
    Ok(())
}

/// Removing a proxy enters the scripts, and they already see the new lot.
#[test]
fn a_bulldozed_lot_shows_only_its_ground_to_the_handlers() -> anyhow::Result<()> {
    use crate::{display_levels, object_factory::test_proxies, saved_native_reader::display_level};
    static HIGHEST: Mutex<Vec<i32>> = Mutex::new(Vec::new());
    extern "system" fn create(_: u64, _: *const u8, _: usize) -> i32 {
        0
    }
    extern "system" fn remove(_: u64) -> i32 {
        let info = display_level::display_level_info(LOT);
        let highest = i32::from_le_bytes(info[8..12].try_into().unwrap());
        HIGHEST.lock().unwrap().push(highest);
        1
    }
    let _guard = TEST_WORLD.lock().unwrap_or_else(PoisonError::into_inner);
    let _mounted = mount([object(1, None)])?;
    let _world = mount_saved_world(package_with_room(3)?, None, None)?;
    with(|reader| reader.pending_adds_started = true);
    let _proxies = test_proxies::bind(create, remove);
    let storeys = display_levels::DisplayLevels::loaded(1, [0, 1], false);
    display_levels::with_lot(LOT, || Some(storeys), |levels| *levels = storeys);
    rooms::demolition::bulldoze(LOT, false, false);
    assert_eq!(*HIGHEST.lock().unwrap(), [0]);
    Ok(())
}

#[test]
fn a_destroyed_object_names_the_lot_it_leaves() -> anyhow::Result<()> {
    let _guard = TEST_WORLD.lock().unwrap_or_else(PoisonError::into_inner);
    let mut bare = object(2, None);
    bare.managed_record = None;
    let _mounted = mount([object(1, None), bare, object(3, Some(1))])?;
    with(|reader| {
        let lots = [1, 2, 3, 9].map(|id| lot_before_destruction(reader, id));
        assert_eq!(lots, [Some(LOT), None, Some(LOT), None]);
        reader.locations.insert(1, placed(0, 0, -1));
        assert_eq!(lot_before_destruction(reader, 1), Some(0));
    });
    Ok(())
}

/// The undo history keeps a removed object, which stands on no lot meanwhile.
#[test]
fn a_removed_object_leaves_its_lot_until_an_undo() -> anyhow::Result<()> {
    let _guard = TEST_WORLD.lock().unwrap_or_else(PoisonError::into_inner);
    let _mounted = mount([object(1, None)])?;
    with(start);
    let member = tool_edit::suspend(1);
    assert_eq!(updates(), [update(1, 0, i32::MAX, -1)]);
    assert_eq!(with(|r| lot_before_destruction(r, 1)), Some(0));
    tool_edit::restore_suspended(member);
    assert_eq!(updates(), [update(1, LOT, 0, 3)]);
    Ok(())
}

pub(crate) type Seen = Vec<(u32, u64, u64)>;
static SEEN: Mutex<Seen> = Mutex::new(Vec::new());

/// Collect the events sent from now on. The callback binds only once.
pub(crate) fn listen() {
    crate::script_events::oh_world_object_event_enable_v1(Some(record));
    seen();
}

pub(crate) fn seen() -> Seen {
    std::mem::take(&mut *SEEN.lock().unwrap_or_else(PoisonError::into_inner))
}

/// The handler can use the world: no lock is held around it, and the scripts
/// can still look the object up.
extern "system" fn record(event: u32, object: u64, lot: u64, _level: i32, _room: i32) {
    assert!(can_get_proxy(object, false));
    if event == 17 && object == 77 {
        assert!(READERS.try_lock().is_ok());
        if lot == OTHER {
            with(|reader| reader.locations.insert(78, placed(OTHER, 1, 1)));
            drop(OnReturn);
        }
    }
    if event == 19 && object == 79 {
        with(|reader| lot_roster::transfer_saved(reader, 80, LOT));
    }
    let mut seen = SEEN.lock().unwrap_or_else(PoisonError::into_inner);
    seen.push((event, object, lot));
}

#[test]
fn a_native_call_delivers_its_updates_before_it_returns() -> anyhow::Result<()> {
    let _guard = TEST_WORLD.lock().unwrap_or_else(PoisonError::into_inner);
    let _mounted = mount([object(77, None), object(78, None), object(79, None)])?;
    listen();
    with(start);
    {
        let _call = OnReturn;
        with(|reader| {
            reader.locations.insert(77, placed(OTHER, 0, 1));
            reader.locations.insert(79, placed(OTHER, 0, 1));
        });
        assert!(seen().is_empty());
    }
    // The inner call of the handler delivers before the outer one goes on;
    // the queue is shared, so the third object comes with it.
    let mut sent = seen();
    sent.sort_unstable();
    assert_eq!(sent, [77, 78, 79].map(|id| (17, id, OTHER)));
    drain();
    assert!(seen().is_empty());
    Ok(())
}

#[test]
fn an_unreadable_room_does_not_hide_the_change_of_lot() -> anyhow::Result<()> {
    let _guard = TEST_WORLD.lock().unwrap_or_else(PoisonError::into_inner);
    let _mounted = mount([object(1, None)])?;
    with(start);
    let unknown = SavedPlacedLocation {
        room: None,
        ..placed(OTHER, 0, 0)
    };
    with(|reader| reader.locations.insert(1, unknown));
    assert_eq!(updates(), [update(1, OTHER, 0, 0)]);
    assert_eq!(with(|r| r.unimplemented["OnObjectLotUpdate"]), 1);
    Ok(())
}

#[test]
fn destroying_an_object_announces_it_once_while_it_exists() -> anyhow::Result<()> {
    let _guard = TEST_WORLD.lock().unwrap_or_else(PoisonError::into_inner);
    let _mounted = mount([object(1, None)])?;
    listen();
    // An unpublished world refuses the destruction, so nothing is announced.
    crate::object_factory::destroy(1);
    assert!(seen().is_empty());
    with(|reader| reader.pending_adds_started = true);
    crate::object_factory::destroy(1);
    assert_eq!(seen(), [(19, 1, LOT)]);
    assert!(!can_get_proxy(1, false));
    crate::object_factory::destroy(1);
    assert!(seen().is_empty());
    Ok(())
}

#[test]
fn an_object_that_survives_its_announcement_returns_to_its_lot() -> anyhow::Result<()> {
    let _guard = TEST_WORLD.lock().unwrap_or_else(PoisonError::into_inner);
    let _mounted = mount([object(1, None)])?;
    with(start);
    restore_survivors(&[1, 2]);
    assert_eq!(updates(), [update(1, LOT, 0, 3)]);
    Ok(())
}

#[test]
fn clearing_a_lot_announces_its_objects_while_they_exist() -> anyhow::Result<()> {
    let _guard = TEST_WORLD.lock().unwrap_or_else(PoisonError::into_inner);
    let _mounted = mount([object(1, None), object(2, Some(1))])?;
    with(|reader| {
        reader.pending_adds_started = true;
        start(reader);
    });
    listen();
    rooms::demolition::clear_objects(LOT)?;
    drain();
    assert_eq!(seen(), [(19, 2, LOT), (19, 1, LOT)]);
    assert!([1, 2].iter().all(|&guid| !can_get_proxy(guid, false)));
    Ok(())
}

#[test]
fn an_object_brought_to_a_lot_being_cleared_is_not_destroyed_unannounced() -> anyhow::Result<()> {
    let _guard = TEST_WORLD.lock().unwrap_or_else(PoisonError::into_inner);
    let mut late = object(80, None);
    late.group = OTHER;
    let _mounted = mount([object(79, None), late])?;
    with(|reader| {
        reader.pending_adds_started = true;
        start(reader);
    });
    listen();
    rooms::demolition::clear_objects(LOT)?;
    assert_eq!(seen(), [(19, 79, LOT)]);
    assert_eq!(
        [79, 80].map(|guid| can_get_proxy(guid, false)),
        [false, true]
    );
    Ok(())
}

#[test]
fn joining_trees_announces_the_ones_that_go() -> anyhow::Result<()> {
    let _guard = TEST_WORLD.lock().unwrap_or_else(PoisonError::into_inner);
    let trees = [1, 2].map(|guid| {
        let mut tree = object(guid, None);
        tree.spatial.tree = true;
        tree
    });
    let _mounted = mount(trees)?;
    let model = PlantGroup {
        model: Tgi {
            type_id: types::SPT2,
            group: 0,
            instance: 5,
        },
        object_id_low: 0,
        instances: Vec::new(),
    };
    with(|reader| {
        reader.pending_adds_started = true;
        start(reader);
        for guid in [1, 2] {
            let tree = Some(Box::new(Tree::from_group(&model)));
            reader.components.entry(guid).or_default().tree = tree;
        }
    });
    listen();
    lot_state::trees::cluster(LOT, true);
    drain();
    assert_eq!(seen(), [(19, 2, LOT)]);
    assert!(can_get_proxy(1, false) && !can_get_proxy(2, false));
    Ok(())
}
