use super::{drain, lot_before_destruction, next, start, LotUpdate, OnReturn};
use crate::{
    route_search::world_lot::tests::lot_package,
    save_resource_scope::mount_saved_world,
    saved_native_reader::{
        motion, tool_edit, Reader, SavedLotBinding, SavedNativeReader, SavedPlacedLocation,
        READERS, TEST_WORLD,
    },
};
use oh_dbpf::Package;
use oh_formats::lot::rooms::definition_key;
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

static SEEN: Mutex<Vec<(u32, u64, u64)>> = Mutex::new(Vec::new());

/// The handler can use the world: no lock is held around it.
extern "system" fn record(event: u32, object: u64, lot: u64, _level: i32, _room: i32) {
    if event == 17 && object == 77 {
        assert!(READERS.try_lock().is_ok());
        if lot == OTHER {
            with(|reader| reader.locations.insert(78, placed(OTHER, 1, 1)));
            drop(OnReturn);
        }
    }
    SEEN.lock().unwrap().push((event, object, lot));
}

#[test]
fn a_native_call_delivers_its_updates_before_it_returns() -> anyhow::Result<()> {
    let _guard = TEST_WORLD.lock().unwrap_or_else(PoisonError::into_inner);
    let _mounted = mount([object(77, None), object(78, None), object(79, None)])?;
    assert_eq!(
        crate::script_events::oh_world_object_event_enable_v1(Some(record)),
        1
    );
    with(start);
    {
        let _call = OnReturn;
        with(|reader| {
            reader.locations.insert(77, placed(OTHER, 0, 1));
            reader.locations.insert(79, placed(OTHER, 0, 1));
        });
        assert!(SEEN.lock().unwrap().is_empty());
    }
    // The inner call of the handler delivers before the outer one goes on;
    // the queue is shared, so the third object comes with it.
    let mut seen = std::mem::take(&mut *SEEN.lock().unwrap());
    seen.sort_unstable();
    assert_eq!(seen, [77, 78, 79].map(|id| (17, id, OTHER)));
    drain();
    assert!(SEEN.lock().unwrap().is_empty());
    Ok(())
}
