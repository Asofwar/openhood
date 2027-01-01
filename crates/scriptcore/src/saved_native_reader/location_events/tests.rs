use super::{drain, lot_before_destruction, next, restore_survivors, start, LotUpdate, OnReturn};
use crate::{
    route_search::world_lot::tests::lot_package,
    save_resource_scope::mount_saved_world,
    saved_native_reader::{
        can_get_proxy, lot_roster, lot_state, manager_of_object, motion, rooms,
        route_candidates::Tree, scene_entry, tool_edit, CreatedScript, Reader, SavedLotBinding,
        SavedNativeReader, SavedPlacedLocation, READERS, TEST_WORLD,
    },
    script_events::take_lot_events,
};
use oh_dbpf::{Package, Tgi};
use oh_formats::{
    lot::{rooms::definition_key, PlantGroup},
    types,
};
use oh_world::native_objects::{
    appearance::{Appearance, ColorMessage},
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
    take_lot_events();
    // An unfinished demolition leaves the bounds to whoever finishes it.
    rooms::demolition::bulldoze(LOT, false, false);
    assert_eq!(updates(), [update(1, LOT, 0, 0)]);
    assert_eq!(take_lot_events(), []);
    rooms::demolition::bulldoze(LOT, false, true);
    assert_eq!(take_lot_events(), [(15, LOT, 0)]);
    assert!(with(|reader| reader.unimplemented.is_empty()));
    Ok(())
}

/// The plant of a soil stands at its local position once the soil is gone.
#[test]
fn what_a_demolition_leaves_off_the_lot_does_not_stop_the_rest() -> anyhow::Result<()> {
    let _guard = TEST_WORLD.lock().unwrap_or_else(PoisonError::into_inner);
    let mut left = object(1, None);
    left.transform.as_mut().unwrap().position = [500., 0., 500.];
    let mut sim = object(2, None);
    sim.spatial.sim = true;
    let _mounted = mount([left, sim])?;
    let _world = mount_saved_world(package_with_room(3)?, None, None)?;
    let rooms = with(|reader| {
        reader.locations.insert(1, placed(LOT, 0, 7));
        motion::refresh_rooms(reader, LOT)?;
        anyhow::Ok([1, 2].map(|id| reader.locations[&id].room))
    })?;
    assert_eq!(rooms, [Some(7), Some(3)]);
    Ok(())
}

/// The scripts make some objects at the origin of the world and put them into
/// their slots only then.
#[test]
fn an_object_added_beside_its_lot_takes_the_lot_alone() -> anyhow::Result<()> {
    let _guard = TEST_WORLD.lock().unwrap_or_else(PoisonError::into_inner);
    let mut made = object(1, None);
    let far = [500., 0., 500.];
    made.transform.as_mut().unwrap().position = far;
    let unplaced = made.location.as_mut().unwrap();
    (unplaced.x, unplaced.z, unplaced.level) = (0., 0., i32::MAX);
    let _mounted = mount([made])?;
    let _world = mount_saved_world(package_with_room(3)?, None, None)?;
    with(|reader| {
        reader
            .locations
            .insert(1, SavedPlacedLocation::outside(i32::MAX));
        start(reader);
        motion::locate_added(reader, 1, LOT, far);
    });
    assert_eq!(updates(), [update(1, LOT, i32::MAX, -1)]);
    // On the lot it gets a floor and a room.
    with(|reader| motion::locate_added(reader, 1, LOT, [0.5, 5., 0.25]));
    assert_eq!(updates(), [update(1, LOT, 0, 3)]);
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

/// A scene that opens or rebuilds the lot must not clear what was built on it
/// after the demolition.
#[test]
fn what_is_built_on_a_bulldozed_lot_is_shown() -> anyhow::Result<()> {
    use crate::{
        save_resource_scope::active_package,
        saved_native_reader::{rooms::changes, scene_media},
    };
    let _guard = TEST_WORLD.lock().unwrap_or_else(PoisonError::into_inner);
    let world = {
        let mut sim = object(1, None);
        sim.spatial.sim = true;
        let _mounted = mount([sim])?;
        let _world = mount_saved_world(package_with_room(3)?, None, None)?;
        // The state that a newly opened scene receives.
        let cleared = || changes::frame(LOT, 0).map(|state| state.cleared);
        let shown = || scene_media::compositor_revision(LOT);
        rooms::demolition::bulldoze(LOT, false, false);
        assert_eq!(cleared(), Some(true));

        let key = oh_formats::lot::floors::floor_pattern_key(LOT);
        let floor = || -> anyhow::Result<Vec<u8>> {
            let package = active_package()?.unwrap();
            let entry = package.entries().iter().find(|e| e.tgi == key).unwrap();
            Ok(package.read(entry)?.into_owned())
        };
        let bare = floor()?;
        let mut built = bare.clone();
        built[16] = 1;
        let mut before = shown();
        assert!(tool_edit::structure::build(LOT, key, built.clone())?);
        assert_eq!((floor()?, cleared()), (built.clone(), Some(false)));
        assert_ne!(shown(), before, "an open scene reads the lot again");
        for (redo, streams) in [(false, &bare), (true, &built)] {
            before = shown();
            tool_edit::change_history(redo);
            assert_eq!((&floor()?, cleared()), (streams, Some(false)));
            assert_ne!(shown(), before);
        }

        // Another demolition clears the open scene again.
        rooms::demolition::bulldoze(LOT, false, false);
        assert_eq!(cleared(), Some(true));
        assert!(tool_edit::structure::build(LOT, key, built)?);
        active_package()?.unwrap()
    };
    // A loaded save has its own state and only the streams.
    let _mounted = mount([])?;
    let _world = mount_saved_world(world, None, None)?;
    assert!(changes::frame(LOT, 0).is_none());
    Ok(())
}

/// The game bulldozes a lot before it places a house of the library there.
#[test]
fn a_library_house_is_shown_on_a_bulldozed_lot() -> anyhow::Result<()> {
    use crate::{
        save_resource_scope as scope,
        saved_native_reader::{display_level, inventory, rooms::changes, scene_media},
    };
    use std::collections::BTreeSet;
    let _guard = TEST_WORLD.lock().unwrap_or_else(PoisonError::into_inner);
    let mut sim = object(1, None);
    sim.spatial.sim = true;
    let _mounted = mount([sim])?;
    let _world = mount_saved_world(package_with_room(3)?, None, None)?;
    rooms::demolition::bulldoze(LOT, false, false);
    assert!(with(|reader| reader.unimplemented.is_empty()));
    let bare = changes::frame(LOT, 0).unwrap();
    assert!(bare.cleared);
    let shown = scene_media::compositor_revision(LOT);

    let key = Tgi {
        type_id: types::LDES,
        group: 0,
        instance: LOT,
    };
    let package = scope::active_package()?.unwrap();
    let entry = package.entries().iter().find(|e| e.tgi == key).unwrap();
    let mut header = package.read(entry)?.into_owned();
    // The version, the text numbers, the name and the date come first.
    let name = u32::from_le_bytes(header[26..30].try_into()?) as usize;
    let dated = u16::from_le_bytes(header[..2].try_into()?) >= 32;
    let frame = 30 + 2 * name + if dated { 8 } else { 0 };
    for (at, level) in [(24, -1), (28, 2), (40, 1)] {
        header[frame + at..][..4].copy_from_slice(&i32::to_le_bytes(level));
    }
    let next = package.with_overlay([(key, Some(header))])?;
    scope::install_lot(&package, next, &BTreeSet::from([key]), || Some(())).unwrap();
    inventory::finish_lot(LOT, &[]);

    let built = changes::frame(LOT, bare.revision).expect("the scene hears of the house");
    assert!(!built.cleared);
    let levels = display_level::display_level_info(LOT);
    let level = |at: usize| i32::from_le_bytes(levels[at..at + 4].try_into().unwrap());
    assert_eq!([level(0), level(4), level(8)], [1, -1, 2]);
    // An open scene has let go of the building and reads the lot again.
    assert_ne!(scene_media::compositor_revision(LOT), shown);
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
        tree.catalog = Some(Tgi {
            type_id: types::OBJD,
            group: 0,
            instance: 4,
        });
        tree.transform.as_mut().unwrap().position[0] = guid as f32;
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
    // The files of the lot know one plant of the tree that stays.
    let nodes = scene_entry::frame(LOT).unwrap();
    let seen: Vec<_> = (nodes.iter())
        .map(|node| (node.model.guid, node.model.world[3][0]))
        .collect();
    assert_eq!(seen, [(1, 1.), (1, 2.)]);
    assert!(nodes[1].model.handle != 0 && nodes[0].model.handle != nodes[1].model.handle);
    Ok(())
}

thread_local! {
    /// Hand tool events that this test thread sent, once it listens.
    static HAND: std::cell::RefCell<Option<Seen>> = const { std::cell::RefCell::new(None) };
    /// The lot of an object when the scripts heard that it goes.
    static DELETED_ON: std::cell::Cell<Option<u64>> = const { std::cell::Cell::new(None) };
    /// What this test thread does itself when the scripts hear of a pickup.
    static ON_PICKUP: std::cell::Cell<Option<fn(u64)>> = const { std::cell::Cell::new(None) };
    /// The money of the family, while the family can be charged at all.
    static FUNDS: std::cell::Cell<Option<i32>> = const { std::cell::Cell::new(None) };
}

extern "system" fn ignore(_: usize) {}
extern "system" fn ignore_notice(_: u32, _: u32, _: u32) {}

/// Does what `PortalComponent` does: a pickup takes the portals away and a
/// placement adds them again. Other tests see the refusal they had before.
#[allow(unsafe_code)]
extern "system" fn hand_event(event: u32, id: u64, value: u64, data: *const u8) -> i32 {
    let listening = HAND.with_borrow_mut(|seen| {
        let Some(seen) = seen else { return false };
        // The last byte of slot data tells a placement from a movement.
        let value = if event == 36 {
            // SAFETY: slot events carry five bytes.
            u64::from(unsafe { *data.add(4) })
        } else {
            value
        };
        seen.push((event, id, value));
        true
    });
    if listening {
        match (event, value) {
            (32, _) => {
                crate::saved_native_reader::remove_portals(id);
                if let Some(handler) = ON_PICKUP.get() {
                    handler(id);
                }
            }
            (35, 2) => DELETED_ON.set(with(|reader| manager_of_object(reader, id))),
            (35, 0 | 7) => with(|reader| add_test_portal(reader, id)),
            (49, _) => return FUNDS.get().unwrap_or(0),
            (50, _) => FUNDS.set(FUNDS.get().map(|funds| funds + value as i32)),
            (51, _) => return i32::from(FUNDS.get().is_some()),
            _ => {}
        }
    }
    0
}

fn add_test_portal(reader: &mut Reader, owner: u64) {
    use oh_formats::lot_routing::{PortalCost, PortalEndpoint};
    let transform = reader.world.current_rigid_transform(owner).unwrap();
    let [x, _, z] = transform.position;
    let end = |x| PortalEndpoint { x, z, level: 0 };
    let portal = PortalCost {
        owner,
        cost: 1.,
        start: end(x),
        end: end(x + 1.),
    };
    assert!(reader.routing.as_mut().unwrap().add_portal(LOT, portal));
}

fn portals(id: u64) -> Vec<f32> {
    with(|reader| {
        let routing = reader.routing.as_ref().unwrap();
        let portals = routing.portals_for_owner(LOT, id);
        portals.map(|portal| portal.start.x).collect()
    })
}

/// Listens to the tools as the scripts do, for a family with this money.
/// `None` stands for tools that nobody pays for.
pub(in crate::saved_native_reader) fn family(funds: Option<i32>) {
    crate::user_tools::events::oh_user_tool_callbacks_v1(
        Some(ignore),
        Some(ignore_notice),
        Some(hand_event),
    );
    HAND.set(Some(Vec::new()));
    FUNDS.set(funds);
    crate::user_tools::funds::TEST_PRICES.set(None);
}

pub(in crate::saved_native_reader) fn family_funds() -> Option<i32> {
    FUNDS.get()
}

/// The numbers of the events since the last call.
pub(in crate::saved_native_reader) fn told() -> Vec<u32> {
    hand_events().into_iter().map(|event| event.0).collect()
}

fn start_hand() {
    use crate::route_search::planner::world_blockers::tests::placement_data_at;
    crate::user_tools::events::oh_user_tool_callbacks_v1(
        Some(ignore),
        Some(ignore_notice),
        Some(hand_event),
    );
    with(|reader| {
        start(reader);
        let mut routing = crate::saved_world_routing::routing_fixture(0, false);
        // Two by two tiles from the world origin.
        let lot = placement_data_at(0x80, 0, (LOT as u32, 17), [0.; 2]);
        let lot = oh_formats::lot_routing::parse(&lot).unwrap();
        routing.lots.push(lot.placement());
        reader.routing = Some(routing);
    });
    HAND.set(Some(Vec::new()));
    // Tests can share one thread.
    FUNDS.set(None);
    ON_PICKUP.set(None);
    crate::user_tools::funds::TEST_PRICES.set(None);
}

/// The events since the last call, without the counters of the queues.
fn hand_events() -> Seen {
    let mut seen = HAND.with_borrow_mut(|seen| std::mem::take(seen.as_mut().unwrap()));
    seen.retain(|event| event.0 != 66);
    seen
}

fn pose_at(x: f32) -> NativeTransform {
    NativeTransform {
        position: [x, 0., 0.25],
        rotation: [0., 0., 0., 1.],
        parent: None,
    }
}

/// Which objects the rooms of the lot are lit with.
fn lit() -> Vec<u64> {
    let lights = scene_entry::lights(LOT).unwrap();
    lights.iter().map(|light| light.guid).collect()
}

const LITE: Tgi = Tgi {
    type_id: 0x03B4_C61D,
    group: 0,
    instance: 9,
};

fn lamp(guid: u64) -> NativeObjectState {
    NativeObjectState {
        lighting_dimmer: Some(1.),
        ..object(guid, None)
    }
}

/// The streams of the lot name none of this.
#[test]
fn the_rooms_get_every_lamp_of_the_lot_as_it_is_now() -> anyhow::Result<()> {
    use crate::saved_native_reader as native;
    let _guard = TEST_WORLD.lock().unwrap_or_else(PoisonError::into_inner);
    let _mounted = mount([lamp(1), lamp(2), object(3, None)])?;
    with(|reader| reader.lites = vec![(2, LITE), (1, LITE)]);
    assert_eq!(lit(), [2, 1], "in the order of the save");
    let first = || {
        let lights = scene_entry::lights(LOT).unwrap();
        *lights.iter().find(|light| light.guid == 1).unwrap()
    };
    let saved = first();
    assert_eq!((saved.lite_type, saved.lite_instance), (LITE.type_id, 9));
    assert_eq!((saved.dimmer, saved.visible, saved.level), (1., 1, 0));
    assert_eq!(saved.color, [-1.; 3], "the resource names the colour");
    assert_eq!(saved.world[3], [0.5, 0., 0.25]);

    native::set_light_dimmer(1, 0.);
    assert_eq!(first().dimmer, 0.);
    native::set_light_color(1, 0.5, 0.25, 1.);
    assert_eq!(first().color, [0.5, 0.25, 1.]);
    with(|reader| reader.world.set_saved_position(1, [1.5, 0., 0.25]));
    assert_eq!(first().world[3], [1.5, 0., 0.25]);
    with(|reader| reader.locations.insert(1, placed(LOT, 2, 4)));
    assert_eq!(first().level, 2);
    with(|reader| {
        let world = &mut reader.world;
        world.restore_appearance(1, Appearance::from_catalog(true, true));
        world.set_object_visible(1, false);
    });
    assert_eq!(first().visible, 0);
    with(|reader| reader.locations.insert(1, placed(OTHER, 0, 1)));
    assert_eq!(lit(), [2]);
    // A value that is no number must not reach the solver.
    native::set_light_dimmer(2, f32::NAN);
    assert!(lit().is_empty());
    Ok(())
}

/// A street lamp belongs to a group of the world that is no lot.
#[test]
fn a_lamp_outside_the_lots_is_listed_for_lot_0_alone() -> anyhow::Result<()> {
    use crate::model_frame::{oh_saved_visit_lot_lights_v1 as visit, LotLightV1};
    extern "system" fn collect(context: *mut std::ffi::c_void, light: *const LotLightV1) {
        // SAFETY: both pointers are valid during the call of `seen`.
        #[allow(unsafe_code)]
        let (guids, light) = unsafe { (&mut *context.cast::<Vec<u64>>(), &*light) };
        guids.push(light.guid);
    }
    let seen = |lot| {
        let mut guids = Vec::<u64>::new();
        let count = visit(lot, Some(collect), (&mut guids as *mut Vec<u64>).cast());
        (count, guids)
    };
    let _guard = TEST_WORLD.lock().unwrap_or_else(PoisonError::into_inner);
    let _mounted = mount([lamp(1), lamp(2)])?;
    with(|reader| {
        reader.lites = vec![(1, LITE), (2, LITE)];
        reader.locations.insert(1, SavedPlacedLocation::outside(0));
    });
    assert_eq!(seen(0), (1, vec![1]));
    assert_eq!(seen(LOT), (1, vec![2]));
    // An object that only has occluders lights nothing outdoors.
    with(|reader| {
        reader.shining.get_mut().insert(LITE, false);
        reader.lot_lites = Default::default();
    });
    assert_eq!(seen(0), (0, vec![]));
    assert_eq!(seen(LOT), (1, vec![2]), "it still shades its room");
    Ok(())
}

/// The original asks for room 0 alone, never whose lot a lamp is on.
#[test]
fn the_lamps_outdoors_on_the_lots_round_a_lot_are_listed() -> anyhow::Result<()> {
    use crate::model_frame::{oh_saved_visit_near_lights_v1 as visit, LotLightV1};
    extern "system" fn collect(context: *mut std::ffi::c_void, light: *const LotLightV1) {
        // SAFETY: both pointers are valid during the call of `seen`.
        #[allow(unsafe_code)]
        let (guids, light) = unsafe { (&mut *context.cast::<Vec<u64>>(), &*light) };
        guids.push(light.guid);
    }
    let seen = || {
        let mut guids = Vec::<u64>::new();
        let count = visit(LOT, Some(collect), (&mut guids as *mut Vec<u64>).cast());
        assert_eq!(usize::try_from(count), Ok(guids.len()));
        guids
    };
    let _guard = TEST_WORLD.lock().unwrap_or_else(PoisonError::into_inner);
    let _world = mount_saved_world(Arc::new(lot_package(0., [0; 2])), None, None)?;
    let _mounted = mount([1, 2, 3, 4, 5, 6, 7].map(lamp))?;
    with(|reader| {
        reader.lites = [7, 6, 5, 4, 3, 2, 1].map(|guid| (guid, LITE)).to_vec();
        // The lot is 2 m wide. Lamp 1 stays on it and lamp 2 in the street.
        reader.locations.insert(1, placed(LOT, 0, 0));
        reader.locations.insert(2, SavedPlacedLocation::outside(0));
        let others = [
            (3, 65.9, 0, 0),
            (4, 66.1, 0, 0),
            (5, 3., 0, 7),
            (6, -63.9, 2, 0),
        ];
        for (guid, x, level, room) in others {
            reader.world.set_saved_position(guid, [x, 0., 1.]);
            reader.locations.insert(guid, placed(OTHER, level, room));
        }
        let unknown = SavedPlacedLocation {
            room: None,
            ..placed(OTHER, 0, 0)
        };
        reader.locations.insert(7, unknown);
    });
    assert_eq!(seen(), [3, 6]);
    with(|reader| reader.locations.insert(3, placed(LOT, 0, 0)));
    assert_eq!(seen(), [6]);
    with(|reader| reader.locations.insert(5, placed(OTHER, 0, 0)));
    assert_eq!(seen(), [5, 6], "it was carried out of its room");
    // An object that only has occluders lights nothing there.
    with(|reader| {
        reader.shining.get_mut().insert(LITE, false);
        reader.near_lites = None;
    });
    assert!(seen().is_empty());
    Ok(())
}

/// The original draws the lamps of the whole town into the ground.
#[test]
fn the_ground_takes_the_lamps_of_every_other_lot() -> anyhow::Result<()> {
    use crate::model_frame::{oh_saved_visit_ground_lights_v1 as visit, LotLightV1};
    extern "system" fn collect(context: *mut std::ffi::c_void, light: *const LotLightV1) {
        // SAFETY: both pointers are valid during the call of `seen`.
        #[allow(unsafe_code)]
        let (guids, light) = unsafe { (&mut *context.cast::<Vec<u64>>(), &*light) };
        guids.push(light.guid);
    }
    let seen = || {
        let mut guids = Vec::<u64>::new();
        let count = visit(LOT, Some(collect), (&mut guids as *mut Vec<u64>).cast());
        assert_eq!(usize::try_from(count), Ok(guids.len()));
        guids
    };
    let _guard = TEST_WORLD.lock().unwrap_or_else(PoisonError::into_inner);
    let _mounted = mount([1, 2, 3, 4, 5].map(lamp))?;
    let occluder = Tgi {
        instance: LITE.instance + 1,
        ..LITE
    };
    with(|reader| {
        reader.lites = vec![(5, occluder), (4, LITE), (3, LITE), (2, LITE), (1, LITE)];
        reader.grounding.get_mut().insert(LITE, true);
        reader.grounding.get_mut().insert(occluder, false);
        // The open lot has its own list and so have the streets.
        reader.locations.insert(1, placed(LOT, 0, 0));
        reader.locations.insert(2, SavedPlacedLocation::outside(0));
        reader.world.set_saved_position(3, [5000., 0., 1.]);
        reader.locations.insert(3, placed(OTHER, 0, 7));
        reader.locations.insert(4, placed(OTHER, 1, 0));
        reader.locations.insert(5, placed(OTHER, 0, 0));
    });
    assert_eq!(seen(), [3], "far away and in a room");
    with(|reader| reader.locations.insert(4, placed(OTHER, 0, 0)));
    assert_eq!(seen(), [3, 4]);
    with(|reader| reader.locations.insert(3, placed(LOT, 0, 0)));
    assert_eq!(seen(), [4]);
    Ok(())
}

/// Without it the rooms of a loaded save would stay dark.
#[test]
fn the_light_resource_of_a_saved_lamp_comes_from_its_placement() -> anyhow::Result<()> {
    let mut light = vec![2, 0];
    light.extend(
        [1_f32, -1., -1., -1.]
            .into_iter()
            .flat_map(f32::to_le_bytes),
    );
    let light = (0xda6c_50fd, 2, &light[..]);
    let saved = crate::saved_world_objects::tests::recorded(&[light])?;
    let _guard = TEST_WORLD.lock().unwrap_or_else(PoisonError::into_inner);
    let id = saved.guid;
    let mounted = mount([lamp(id)])?;
    assert!(lit().is_empty());
    mounted.set_components(&[saved])?;
    assert_eq!(lit(), [id]);
    let lights = scene_entry::lights(LOT).unwrap();
    assert_eq!(lights[0].lite_instance, 0x1_0000_0002);
    Ok(())
}

/// A room is lit again once its lamps rest, and a hand is never still.
#[test]
fn a_lamp_in_a_moving_hand_rests_as_long_as_its_holder_stands() -> anyhow::Result<()> {
    use oh_world::native_objects::{NativeParent, NativeTransform, SlotAttachment};
    let _guard = TEST_WORLD.lock().unwrap_or_else(PoisonError::into_inner);
    let mut holder = object(2, None);
    holder.spatial.slots = true;
    let _mounted = mount([lamp(1), holder])?;
    let hand = NativeParent {
        guid: 2,
        slot_hash: 1,
        flags: [0, 1],
    };
    let local = NativeTransform {
        position: [0.; 3],
        rotation: [0., 0., 0., 1.],
        parent: Some(hand),
    };
    let lift = |up| [[1., 0., 0., 0.], [0., 1., 0., up], [0., 0., 1., 0.]];
    with(|reader| {
        reader.lites = vec![(1, LITE)];
        let looks = Appearance::from_catalog(true, true);
        reader.world.restore_appearance(1, looks);
        // The hand is shown one metre up and rests at two.
        let attached = (reader.world).attach_with_record(1, local, lift(1.), lift(2.), false, true);
        assert_eq!(attached, Some(SlotAttachment::Attached));
    });
    let place = || scene_entry::lights(LOT).unwrap()[0].world[3];
    let rest = place();
    let holder = |reader: &mut Reader| reader.world.world_pose(2).unwrap().position;
    assert_eq!(rest[1], with(holder)[1] + 2.);
    with(|reader| {
        let moved = reader.world.update_slot_frame(1, hand, lift(3.));
        assert_eq!(moved, Some(true));
    });
    assert_eq!(place(), rest);
    with(|reader| reader.world.set_saved_position(2, [1.5, 0., 0.25]));
    assert_eq!(place(), [1.5, 2., 0.25]);
    Ok(())
}

/// A bought lamp is in no stream of the lot, and one in an inventory still is.
#[test]
fn a_bought_lamp_lights_its_lot_and_a_stowed_one_does_not() -> anyhow::Result<()> {
    use crate::saved_native_reader as native;
    let _guard = TEST_WORLD.lock().unwrap_or_else(PoisonError::into_inner);
    let _mounted = mount([lamp(1)])?;
    with(|reader| reader.lites = vec![(1, LITE)]);
    let catalog = Tgi {
        type_id: types::OBJD,
        ..LITE
    };
    let model = native::CatalogModel {
        visual: None,
        slots: None,
        footprint: None,
        has_transform: true,
        appearance: Appearance::from_catalog(true, true),
        steering: None,
        lighting: Some(true),
    };
    let bought = native::stage_catalog_object(catalog, model, Default::default())?;
    let id = bought.guid;
    let receivers = scene_entry::Receivers {
        realtime: false,
        sim_pose: false,
        physics: false,
        audio: false,
        effect: false,
        tree: false,
        allow_hiding: true,
        model_flags: 0,
        lite: Some(LITE),
        stays_afar: false,
    };
    scene_entry::configure(bought, receivers)?;
    let at = [1.5, 0., 0.25];
    let added = native::add_object_to_managers(id, LOT, at, [0., 0., 1.]);
    assert_eq!(added, 1);
    with(|reader| reader.locations.insert(id, placed(LOT, 0, 3)));
    assert_eq!(lit(), [1], "not before it is published");
    assert!(native::publish_object(bought));
    let pump = || {
        with(|reader| {
            reader.world.advance_material_blends(0.);
            native::report_unmanaged(reader);
        })
    };
    pump();
    assert_eq!(lit(), [1, id]);
    let lights = scene_entry::lights(LOT).unwrap();
    assert_eq!((lights[1].world[3], lights[1].dimmer), (at, 1.));

    native::remove_object_from_manager(id);
    pump();
    assert_eq!(lit(), [1]);
    native::remove_object_from_manager(1);
    pump();
    assert!(lit().is_empty());
    Ok(())
}

/// The scripts hear the pickup while the object is still on its lot. Later
/// it stands on lot 0, where its portals are not found.
#[test]
fn an_undone_purchase_takes_the_portals_away_and_a_redo_returns_them() -> anyhow::Result<()> {
    let _guard = TEST_WORLD.lock().unwrap_or_else(PoisonError::into_inner);
    let _mounted = mount([object(1, None)])?;
    start_hand();
    tool_edit::record_placed(LOT, 1, pose_at(0.5), pose_at(0.5), true, None, 0.);
    assert_eq!(hand_events(), [(18, 1, LOT), (35, 1, 0)]);
    assert_eq!(portals(1), [0.5]);
    tool_edit::change_history(false);
    assert_eq!(
        hand_events(),
        [(32, 1, 3), (35, 1, 2), (35, 1, 5), (35, 1, 3)]
    );
    assert_eq!(DELETED_ON.get(), Some(LOT));
    assert!(portals(1).is_empty());
    tool_edit::change_history(true);
    let returned = [
        (32, 1, 1),
        (39, 1, 0),
        (37, 1, 0),
        (18, 1, LOT),
        (35, 1, 0),
        (35, 1, 4),
    ];
    assert_eq!(hand_events(), returned);
    assert_eq!(portals(1), [0.5]);
    Ok(())
}

#[test]
fn an_undone_sale_places_the_object_again() -> anyhow::Result<()> {
    let _guard = TEST_WORLD.lock().unwrap_or_else(PoisonError::into_inner);
    let _mounted = mount([lamp(1)])?;
    start_hand();
    with(|reader| reader.lites = vec![(1, LITE)]);
    assert_eq!(lit(), [1]);
    // Without the first event the scripts take the return for a new purchase.
    assert!(tool_edit::record_delete(
        LOT,
        vec![1],
        false,
        true,
        || 0.,
        false
    ));
    assert_eq!(hand_events(), [(32, 1, 0), (35, 1, 2), (40, 1, 0)]);
    assert!(lit().is_empty());
    tool_edit::change_history(false);
    assert_eq!(lit(), [1]);
    let returned = [
        (32, 1, 1),
        (39, 1, 0),
        (37, 1, 0),
        (18, 1, LOT),
        (35, 1, 0),
        (35, 1, 3),
    ];
    assert_eq!(hand_events(), returned);
    assert_eq!(portals(1), [0.5]);
    // Clearing a lot of blueprints told the scripts nothing about a hand.
    assert!(tool_edit::record_delete(
        LOT,
        vec![1],
        true,
        true,
        || 0.,
        false
    ));
    tool_edit::change_history(false);
    assert_eq!(hand_events(), [(18, 1, LOT), (35, 1, 3)]);
    Ok(())
}

#[test]
fn an_undone_move_carries_the_portals_back() -> anyhow::Result<()> {
    let _guard = TEST_WORLD.lock().unwrap_or_else(PoisonError::into_inner);
    let _mounted = mount([object(1, None)])?;
    // A move reads the level and room of its new place from the lot.
    let _world = mount_saved_world(package_with_room(3)?, None, None)?;
    start_hand();
    crate::saved_native_reader::set_object_position(1, [1.5, 0., 0.25]);
    tool_edit::record_placed(LOT, 1, pose_at(0.5), pose_at(1.5), false, None, 0.);
    hand_events();
    assert_eq!(portals(1), [1.5]);
    for (redo, edit, x) in [(false, 3, 0.5), (true, 4, 1.5)] {
        tool_edit::change_history(redo);
        let moved = [
            (32, 1, 3),
            (39, 1, 0),
            (37, 1, 0),
            (35, 1, 7),
            (35, 1, edit),
        ];
        assert_eq!(hand_events(), moved);
        assert_eq!(portals(1), [x]);
    }
    Ok(())
}

/// Object 1 has a slot, and object 2 stands in it like a broom in its stand.
fn mount_stand() -> anyhow::Result<(
    SavedNativeReader,
    crate::save_resource_scope::SavedWorldMount,
    NativeParent,
)> {
    use crate::saved_native_reader::{look_target::fixture_slots, slot_links};
    let slots = Tgi {
        type_id: oh_formats::lot::RSLT_TYPE,
        group: 0,
        instance: 7,
    };
    let mut stand = object(1, None);
    stand.slot_resource = Some(slots);
    let mounted = mount([stand, object(2, None)])?;
    let package = package_with_room(3)?.with_overlay([(slots, Some(fixture_slots(0)))]);
    let world = mount_saved_world(Arc::new(package?), None, None)?;
    start_hand();
    let link = NativeParent {
        guid: 1,
        slot_hash: 10,
        flags: [0; 2],
    };
    let pose = NativeTransform {
        position: [0.; 3],
        rotation: [0., 0., 0., 1.],
        parent: Some(link),
    };
    let attached = with(|reader| slot_links::restore_attachment(reader, 2, pose))?;
    assert_eq!(attached, 0);
    // The pickup handler of a broom lets go of the stand itself.
    ON_PICKUP.set(Some(|id| {
        with(|reader| slot_links::detach(reader, id));
    }));
    Ok((mounted, world, link))
}

fn stands_in(id: u64) -> Option<u64> {
    with(|reader| {
        let object = reader.world.get(reader.world.handle_for_guid(id)?)?;
        Some(object.transform?.parent?.guid)
    })
}

#[test]
fn a_broom_returns_to_the_stand_that_its_pickup_handler_left() -> anyhow::Result<()> {
    let _guard = TEST_WORLD.lock().unwrap_or_else(PoisonError::into_inner);
    let (_mounted, _world, link) = mount_stand()?;
    let pose = NativeTransform {
        parent: Some(link),
        ..pose_at(0.)
    };
    tool_edit::record_placed(LOT, 2, pose, pose, true, None, 0.);
    hand_events();
    let taken = |edit| {
        [
            (32, 2, 3),
            (34, 2, 1),
            (35, 2, 2),
            (35, 2, 5),
            (35, 2, edit),
        ]
    };
    let returned = |edit| {
        [
            (32, 2, 1),
            (36, 2, 0),
            (36, 2, 1),
            (18, 2, LOT),
            (35, 2, 0),
            (35, 2, edit),
        ]
    };
    for _ in 0..2 {
        tool_edit::change_history(false);
        assert_eq!((hand_events(), stands_in(2)), (taken(3).to_vec(), None));
        tool_edit::change_history(true);
        assert_eq!(
            (hand_events(), stands_in(2)),
            (returned(4).to_vec(), Some(1))
        );
    }
    // The same for a sale by a click and its undo.
    assert!(tool_edit::record_delete(
        LOT,
        vec![2],
        false,
        true,
        || 0.,
        false
    ));
    let sold = [(32, 2, 0), (34, 2, 1), (35, 2, 2), (40, 2, 0)];
    assert_eq!(hand_events(), sold);
    for _ in 0..2 {
        tool_edit::change_history(false);
        assert_eq!(
            (hand_events(), stands_in(2)),
            (returned(3).to_vec(), Some(1))
        );
        tool_edit::change_history(true);
        assert_eq!((hand_events(), stands_in(2)), (taken(4).to_vec(), None));
    }
    Ok(())
}

/// The command wants a place that is gone by now, but the handler has already
/// taken the broom out of its stand.
#[test]
fn a_broom_stays_in_its_stand_when_the_undo_of_its_move_fails() -> anyhow::Result<()> {
    let _guard = TEST_WORLD.lock().unwrap_or_else(PoisonError::into_inner);
    let (_mounted, _world, link) = mount_stand()?;
    let in_slot = |guid| NativeTransform {
        parent: Some(NativeParent { guid, ..link }),
        ..pose_at(0.)
    };
    tool_edit::record_placed(LOT, 2, in_slot(99), in_slot(1), false, None, 0.);
    hand_events();
    tool_edit::change_history(false);
    assert_eq!(stands_in(2), Some(1));
    assert_eq!(hand_events(), [(32, 2, 3), (36, 2, 1), (35, 2, 7)]);
    Ok(())
}

/// Places an object for that price and returns the money left.
fn buy(id: u64, price: f32) -> Option<i32> {
    tool_edit::record_placed(LOT, id, pose_at(0.5), pose_at(0.5), true, None, price);
    FUNDS.get()
}

/// Half a unit stays aside and halves round to even, so the money on the way
/// can be one unit off. No number of undos and redos may lose or make any.
#[test]
fn undo_and_redo_return_what_a_purchase_took() -> anyhow::Result<()> {
    let _guard = TEST_WORLD.lock().unwrap_or_else(PoisonError::into_inner);
    let _mounted = mount([object(1, None), object(2, None)])?;
    start_hand();
    FUNDS.set(Some(1000));
    assert_eq!(buy(1, 10.5), Some(990));
    assert_eq!(
        hand_events(),
        [(18, 1, LOT), (35, 1, 0), (50, 0, -10_i64 as u64)]
    );
    assert_eq!(buy(2, 10.5), Some(979));
    for _ in 0..5 {
        tool_edit::change_history(false);
        assert_eq!(FUNDS.get(), Some(989));
        tool_edit::change_history(false);
        assert_eq!(FUNDS.get(), Some(1000));
        tool_edit::change_history(true);
        assert_eq!(FUNDS.get(), Some(990));
        tool_edit::change_history(true);
        assert_eq!(FUNDS.get(), Some(979));
    }
    Ok(())
}

/// A board moved from the wall to the ground changes its model and footprint
/// with the placement mode, so undo and redo must name it.
#[test]
fn undo_and_redo_carry_the_placement_mode() -> anyhow::Result<()> {
    use crate::saved_native_reader::wall_placement::stored;
    let _guard = TEST_WORLD.lock().unwrap_or_else(PoisonError::into_inner);
    let _mounted = mount([object(1, None), object(2, None)])?;
    let _world = mount_saved_world(package_with_room(3)?, None, None)?;
    start_hand();
    crate::saved_native_reader::set_object_position(1, [1.5, 0., 0.25]);
    tool_edit::record_placed(LOT, 1, pose_at(0.5), pose_at(1.5), false, Some(1), 0.);
    hand_events();
    assert_eq!(with(|reader| stored(reader, 1)), 1);
    for (redo, edit, mode) in [(false, 3, 0), (true, 4, 1)] {
        tool_edit::change_history(redo);
        let moved = [
            (32, 1, 3),
            (42, 1, mode),
            (39, 1, 0),
            (37, 1, 0),
            (42, 1, mode),
            (35, 1, 7),
            (35, 1, edit),
        ];
        assert_eq!(hand_events(), moved);
        assert_eq!(with(|reader| stored(reader, 1)), mode as u32);
    }
    tool_edit::record_placed(LOT, 2, pose_at(0.5), pose_at(0.5), true, Some(1), 0.);
    hand_events();
    tool_edit::change_history(false);
    assert_eq!(hand_events()[..3], [(32, 2, 3), (42, 2, 0), (35, 2, 2)]);
    tool_edit::change_history(true);
    let returned = [(32, 2, 1), (42, 2, 1), (39, 2, 0), (37, 2, 0), (42, 2, 1)];
    assert_eq!(hand_events()[..5], returned);
    Ok(())
}

/// The scripts took the portals away. When the command then fails, the object
/// stays where it is and must get them back.
#[test]
fn an_object_that_a_failed_undo_leaves_in_place_gets_its_portals_back() -> anyhow::Result<()> {
    use crate::user_tools::PlayMode;
    let _guard = TEST_WORLD.lock().unwrap_or_else(PoisonError::into_inner);
    let _mounted = mount([object(1, None), object(2, None)])?;
    start_hand();
    with(|reader| reader.play_mode = PlayMode::Blueprint);
    for id in [1, 2] {
        tool_edit::record_placed(LOT, id, pose_at(0.5), pose_at(0.5), true, None, 0.);
    }
    // Outside of the blueprint mode one undo takes both. Object 2 goes first.
    with(|reader| reader.play_mode = PlayMode::Build);
    ON_PICKUP.set(Some(|id| {
        if id == 1 {
            with(|reader| reader.unmanaged.insert(2, true));
        }
    }));
    hand_events();
    tool_edit::change_history(false);
    let seen = hand_events();
    assert_eq!(seen.last(), Some(&(35, 1, 7)));
    assert!(seen.contains(&(35, 1, 2)) && !seen.contains(&(35, 1, 3)));
    assert_eq!(portals(1), [0.5]);
    Ok(())
}

#[test]
fn a_sale_pays_the_depreciated_value_and_its_undo_takes_it_back() -> anyhow::Result<()> {
    use crate::user_tools::funds;
    let _guard = TEST_WORLD.lock().unwrap_or_else(PoisonError::into_inner);
    let _mounted = mount([object(1, None)])?;
    start_hand();
    funds::TEST_PRICES.set(Some((100., 37)));
    assert_eq!(funds::sale(1, None, true), 0.);
    FUNDS.set(Some(500));
    assert_eq!(funds::sale(1, None, false), -100.);
    let paid = funds::sale(1, None, true);
    assert_eq!(paid, -37.);
    hand_events();
    assert!(tool_edit::record_delete(
        LOT,
        vec![1],
        false,
        true,
        || paid,
        false
    ));
    assert_eq!(
        hand_events(),
        [(32, 1, 0), (35, 1, 2), (40, 1, 0), (50, 0, 37)]
    );
    assert_eq!(FUNDS.get(), Some(537));
    tool_edit::change_history(false);
    assert_eq!(FUNDS.get(), Some(500));
    tool_edit::change_history(true);
    assert_eq!(FUNDS.get(), Some(537));
    Ok(())
}

/// A visit to Edit Town or a save without a household makes a purchase free.
/// Its undo must not pay for it once a family can be charged.
#[test]
fn a_free_purchase_stays_free_when_it_is_undone() -> anyhow::Result<()> {
    use crate::user_tools::funds;
    let _guard = TEST_WORLD.lock().unwrap_or_else(PoisonError::into_inner);
    let _mounted = mount([object(1, None)])?;
    start_hand();
    funds::TEST_PRICES.set(Some((100., 0)));
    let price = funds::purchase(None).unwrap();
    buy(1, price);
    FUNDS.set(Some(20));
    for redo in [false, true] {
        tool_edit::change_history(redo);
        assert_eq!(FUNDS.get(), Some(20));
    }
    assert!(hand_events().iter().all(|event| event.0 != 50));
    // The part of a unit does not refuse a purchase.
    funds::TEST_PRICES.set(Some((20.9, 0)));
    assert_eq!(funds::purchase(None), Some(20.9));
    funds::TEST_PRICES.set(Some((21., 0)));
    assert_eq!(funds::purchase(None), None);
    Ok(())
}

/// An object from the catalog that no lot holds yet.
fn held_object() -> anyhow::Result<u64> {
    use crate::saved_native_reader::{publish_object, stage_object};
    use oh_world::native_objects::appearance::Appearance;
    let catalog = Tgi {
        type_id: types::OBJD,
        group: 0,
        instance: 9,
    };
    let look = Appearance::from_catalog(false, false);
    let staged = stage_object(catalog, None, None, None, true, look)?;
    let id = staged.guid;
    assert!(publish_object(staged));
    Ok(id)
}

#[test]
fn a_refused_purchase_leaves_nothing_behind() -> anyhow::Result<()> {
    use crate::{display_levels, user_tools::funds};
    let _guard = TEST_WORLD.lock().unwrap_or_else(PoisonError::into_inner);
    let _mounted = mount([object(1, None)])?;
    let _world = mount_saved_world(package_with_room(3)?, None, None)?;
    start_hand();
    let id = held_object()?;
    let put_down = || tool_edit::place(id, [0.5, 0., 0.25], true, 0, false, false);
    display_levels::set_active(LOT);
    funds::TEST_PRICES.set(Some((100., 0)));
    FUNDS.set(Some(99));
    let counts = || with(|reader| reader.tool_history.test_counts());
    let before = (counts(), with(|r| manager_of_object(r, id)));
    assert_eq!(put_down(), tool_edit::Placing::CannotAfford);
    assert_eq!(hand_events(), [(51, 0, 0), (49, 0, 0)]);
    assert_eq!(before, (counts(), with(|r| manager_of_object(r, id))));
    FUNDS.set(Some(100));
    assert_eq!(put_down(), tool_edit::Placing::Done);
    assert_eq!(FUNDS.get(), Some(0));
    assert_eq!(hand_events().last(), Some(&(50, 0, -100_i64 as u64)));
    display_levels::reset();
    Ok(())
}

/// The number in the catalog, the money in the panel and the amount that the
/// scripts are told belong to one purchase.
#[test]
#[ignore = "requires OPENHOOD_GAME_DIR with the installed object catalog"]
#[allow(unsafe_code)]
fn the_price_of_the_catalog_is_what_the_family_pays() -> anyhow::Result<()> {
    use crate::{catalog_products, resources, user_tools::funds};
    use std::ptr::null_mut;
    let _guard = TEST_WORLD.lock().unwrap_or_else(PoisonError::into_inner);
    extern "system" fn no_xml(_: *const u8, _: usize, _: *const u16) -> *mut std::ffi::c_void {
        null_mut()
    }
    // Another test in this process may have mounted the packages.
    resources::oh_xml_enable(Some(no_xml));
    let index = resources::catalog_index().expect("installed packages");
    let mut keys: Vec<Tgi> = index.iter_type(types::OBJD).map(|r| r.tgi()).collect();
    keys.sort_by_key(|key| (key.group, key.instance));
    let mut checked = 0;
    for key in keys.into_iter().step_by(97) {
        let handle = catalog_products::get(4, key.instance, key.group, key.type_id);
        let mut shown = f32::NAN;
        let none = null_mut();
        // SAFETY: operation 5 writes one float.
        unsafe {
            let value = std::ptr::from_mut(&mut shown).cast();
            catalog_products::generic(handle, 5, none, none, none, none, value);
        }
        if shown.is_nan() || shown <= 0. {
            continue;
        }
        let _mounted = mount([object(1, None)])?;
        start_hand();
        FUNDS.set(Some(1_000_000));
        let paid = funds::purchase(Some(key)).unwrap();
        assert_eq!(paid, shown, "{key:?}");
        assert_eq!(buy(1, paid), Some(1_000_000 - shown as i32), "{key:?}");
        let told = hand_events().last().map(|event| event.2 as i64);
        assert_eq!(told, Some(-(shown as i64)), "{key:?}");
        checked += 1;
    }
    eprintln!("{checked} prices compared");
    assert!(checked > 5);
    Ok(())
}

/// Leaving build mode clears the history. What stood on a stowed object is in
/// the family inventory by then, while a sold object must still go.
#[test]
fn clearing_the_history_keeps_what_the_family_inventory_took() -> anyhow::Result<()> {
    let _guard = TEST_WORLD.lock().unwrap_or_else(PoisonError::into_inner);
    let _mounted = mount([object(1, None), object(2, Some(1)), object(3, None)])?;
    with(|reader| {
        // Only a published world destroys a saved object.
        reader.pending_adds_started = true;
        start(reader);
    });
    let exists = |id| with(|reader| reader.world.handle_for_guid(id).is_some());
    assert!(tool_edit::record_delete(
        LOT,
        vec![2],
        false,
        true,
        || 0.,
        true
    ));
    // What the scripts do with an object that they put into an inventory.
    crate::saved_native_reader::detach_from_parent(2);
    crate::saved_native_reader::set_object_hidden(2, u32::MAX);
    crate::saved_native_reader::set_object_position(2, [-20_000.; 3]);
    assert!(tool_edit::record_delete(
        LOT,
        vec![3],
        false,
        true,
        || 0.,
        false
    ));
    tool_edit::flush(false);
    assert_eq!([1, 2, 3].map(exists), [true, true, false]);
    Ok(())
}

/// Object 1 is the plan, objects 2 and 3 are the furniture of its room.
fn build_room(price: f32) -> Option<f32> {
    use crate::user_tools::funds;
    let key = Tgi {
        type_id: types::OBJD,
        group: 0,
        instance: 9,
    };
    funds::TEST_PRICES.set(Some((price, price as i32)));
    let paid = funds::charge([0.; 3], |cost| Ok([key; 2].map(cost).iter().sum()))?;
    assert!(tool_edit::record_realized(LOT, &[1], &[2, 3], paid));
    Some(paid)
}

#[test]
fn the_furniture_of_a_room_sells_for_no_more_than_the_room_cost() -> anyhow::Result<()> {
    use crate::user_tools::funds;
    let _guard = TEST_WORLD.lock().unwrap_or_else(PoisonError::into_inner);
    let _mounted = mount([object(1, None), object(2, None), object(3, None)])?;
    start_hand();
    FUNDS.set(Some(199));
    assert_eq!(build_room(100.), None);
    FUNDS.set(Some(1000));
    assert_eq!(build_room(100.), Some(200.));
    assert_eq!(FUNDS.get(), Some(800));
    for id in [2, 3] {
        assert!(tool_edit::record_delete(
            LOT,
            vec![id],
            false,
            true,
            || funds::sale(id, None, true),
            false
        ));
    }
    assert_eq!(FUNDS.get(), Some(1000));
    Ok(())
}

/// The price belongs to the room and not to its furniture.
#[test]
fn a_room_without_furniture_is_paid_and_returned() -> anyhow::Result<()> {
    let _guard = TEST_WORLD.lock().unwrap_or_else(PoisonError::into_inner);
    let _mounted = mount([object(1, None)])?;
    start_hand();
    FUNDS.set(Some(1000));
    assert!(tool_edit::record_realized(LOT, &[1], &[], 350.));
    for (redo, left) in [(false, 1000), (true, 650), (false, 1000)] {
        assert_eq!(FUNDS.get(), Some(1650 - left));
        tool_edit::change_history(redo);
        assert_eq!(FUNDS.get(), Some(left));
    }
    Ok(())
}

#[test]
fn an_undone_room_returns_exactly_what_it_cost() -> anyhow::Result<()> {
    let _guard = TEST_WORLD.lock().unwrap_or_else(PoisonError::into_inner);
    let _mounted = mount([object(1, None), object(2, None), object(3, None)])?;
    start_hand();
    FUNDS.set(Some(1000));
    assert_eq!(build_room(100.25), Some(200.5));
    // The undo returns what the room cost, not what the catalog asks now.
    crate::user_tools::funds::TEST_PRICES.set(Some((7., 7)));
    for _ in 0..3 {
        assert_eq!(FUNDS.get(), Some(800));
        tool_edit::change_history(false);
        assert_eq!(FUNDS.get(), Some(1000));
        tool_edit::change_history(true);
    }
    Ok(())
}

/// Only the plan itself is free in the blueprint mode. A chair that is put
/// down there can be sold later.
#[test]
fn an_ordinary_object_costs_money_in_the_blueprint_mode() -> anyhow::Result<()> {
    use crate::{display_levels, user_tools::funds};
    let _guard = TEST_WORLD.lock().unwrap_or_else(PoisonError::into_inner);
    let _mounted = mount([object(1, None)])?;
    let _world = mount_saved_world(package_with_room(3)?, None, None)?;
    start_hand();
    with(|reader| reader.play_mode = crate::user_tools::PlayMode::Blueprint);
    let id = held_object()?;
    display_levels::set_active(LOT);
    funds::TEST_PRICES.set(Some((100., 0)));
    FUNDS.set(Some(99));
    let placed = tool_edit::place(id, [0.5, 0., 0.25], true, 0, false, false);
    display_levels::reset();
    assert_eq!(placed, tool_edit::Placing::CannotAfford);
    Ok(())
}

/// The original asks the object about its place before it looks at the money.
#[test]
fn an_object_may_refuse_its_place_before_the_funds_are_checked() -> anyhow::Result<()> {
    use crate::{display_levels, user_tools::funds};
    let _guard = TEST_WORLD.lock().unwrap_or_else(PoisonError::into_inner);
    let _mounted = mount([object(1, None)])?;
    let _world = mount_saved_world(package_with_room(3)?, None, None)?;
    start_hand();
    let id = held_object()?;
    with(|reader| {
        reader.components.entry(id).or_default().script_class = Some("Test.Chair".into());
    });
    display_levels::set_active(LOT);
    funds::TEST_PRICES.set(Some((100., 0)));
    let put_down = |funds| {
        FUNDS.set(Some(funds));
        let placed = tool_edit::place(id, [0.5, 0., 0.25], true, 0, false, false);
        (placed, hand_events())
    };
    let results = [put_down(99), put_down(100)];
    display_levels::reset();
    use tool_edit::Placing::Invalid;
    let asked = vec![(26, id, 0)];
    let no = "the object's script refused its place";
    let refused = (Invalid(no), asked.clone());
    assert_eq!(results, [refused.clone(), refused]);
    Ok(())
}

/// The script of a purchase refuses every place outside the edited lot, and it
/// knows its lot from this event alone.
#[test]
fn a_carried_purchase_tells_its_script_the_lot_under_the_pointer() -> anyhow::Result<()> {
    let _guard = TEST_WORLD.lock().unwrap_or_else(PoisonError::into_inner);
    let _mounted = mount([object(1, None)])?;
    let _world = mount_saved_world(package_with_room(3)?, None, None)?;
    start_hand();
    let id = held_object()?;
    with(|reader| {
        reader.dynamic.get_mut(&id).unwrap().script = Some(CreatedScript {
            class_name: "Test.Chair".into(),
            allow_catalog_class_update: false,
        });
    });
    updates();
    let carry = |x| {
        tool_edit::carry(id, [x, 0., 0.25], 0);
        updates()
    };
    assert_eq!(carry(0.5), [update(id, LOT, 0, 3)]);
    assert_eq!(carry(0.5), []);
    assert_eq!(carry(-40.), [update(id, 0, i32::MAX, -1)]);
    assert_eq!(with(|r| manager_of_object(r, id)), Some(0));
    // What a lot holds stays there until it is put down.
    tool_edit::carry(1, [1.5, 0., 0.25], 0);
    assert_eq!(updates(), []);
    Ok(())
}

/// One press and release write one line, whichever of them found the reason.
#[test]
fn a_press_that_does_nothing_names_its_tool_and_reason_once() -> anyhow::Result<()> {
    use crate::{display_levels, scene_pick::kind, user_tools, windows::pick};
    let _guard = TEST_WORLD.lock().unwrap_or_else(PoisonError::into_inner);
    let _mounted = mount([object(1, None)])?;
    let _world = mount_saved_world(package_with_room(3)?, None, None)?;
    start_hand();
    let click = |surface, id, x| {
        let [x, y] = pick::point_at(surface, id, [x, 0., 0.25]);
        user_tools::IDLE.take();
        for event in [0, 1] {
            user_tools::input::mouse(event, x, y, 1000, 0);
        }
        user_tools::IDLE.take()
    };
    let take = |tool| user_tools::generic_with_product(tool, 0, 0, 0, 0);
    user_tools::init_manager();
    display_levels::set_active(LOT);
    let idle = click(kind::FLOOR, 0, 0.5);
    take(1);
    let behind = click(kind::OBJECT, 1, 0.5);
    let outside = click(kind::WALL, 0, 60.);
    take(4);
    let empty = click(kind::FLOOR, 0, 0.5);
    pick::leave_scene();
    display_levels::reset();
    user_tools::shutdown_manager();
    let line = |tool: &str, reason: &str| vec![format!("BUILD_FAIL tool={tool} reason={reason}")];
    assert_eq!(idle, line("4294967295 name=Unknown", "no tool is taken"));
    let reason = "no wall under the pointer, but the object 0000000000000001";
    assert_eq!(behind, line("1 name=Wallpaper", reason));
    let reason = "the press is outside the lot";
    assert_eq!(outside, line("1 name=Wallpaper", reason));
    let reason = "no object under the pointer";
    assert_eq!(empty, line("4 name=Object", reason));
    Ok(())
}

#[test]
fn the_value_of_a_sale_is_asked_after_the_pickup() -> anyhow::Result<()> {
    let _guard = TEST_WORLD.lock().unwrap_or_else(PoisonError::into_inner);
    let _mounted = mount([object(1, None)])?;
    start_hand();
    let mut heard = Seen::new();
    let value = || {
        heard = hand_events();
        0.
    };
    assert!(tool_edit::record_delete(
        LOT,
        vec![1],
        false,
        true,
        value,
        false
    ));
    assert_eq!(heard, [(32, 1, 0)]);
    Ok(())
}

/// Not a number would stay in the money put aside, and no later command
/// could pay or return anything.
#[test]
fn a_price_that_is_not_a_number_does_not_spoil_the_next_ones() -> anyhow::Result<()> {
    use crate::user_tools::funds;
    let _guard = TEST_WORLD.lock().unwrap_or_else(PoisonError::into_inner);
    let _mounted = mount([object(1, None), object(2, None), object(3, None)])?;
    start_hand();
    FUNDS.set(Some(1000));
    for (id, price) in [(1, f32::NAN), (2, f32::INFINITY)] {
        funds::TEST_PRICES.set(Some((price, 0)));
        let paid = funds::purchase(None).unwrap();
        assert_eq!(buy(id, paid), Some(1000));
        assert_eq!(funds::sale(id, None, false), 0.);
    }
    funds::TEST_PRICES.set(Some((100., 0)));
    assert_eq!(buy(3, funds::purchase(None).unwrap()), Some(900));
    Ok(())
}

/// The distance model of a lot lacks a building that is an object. The view of
/// each other lot shows it instead, and that of its own lot has its row.
#[test]
fn a_building_that_is_an_object_is_in_the_view_of_every_other_lot() -> anyhow::Result<()> {
    let _guard = TEST_WORLD.lock().unwrap_or_else(PoisonError::into_inner);
    const STATUE: u64 = 1;
    const BUILDING: u64 = 2;
    let states = [STATUE, BUILDING].map(|guid| {
        let mut state = object(guid, None);
        state.spatial.model = true;
        state
    });
    let mounted = mount(states)?;
    let mut saved = Vec::new();
    for (guid, model_flags) in [(STATUE, 0x0100_0000), (BUILDING, 0x0102_0000)] {
        let mut object = crate::saved_world_objects::tests::recorded(&[])?;
        object.guid = guid;
        object
            .transfer
            .get_or_insert_with(Default::default)
            .model_flags = model_flags;
        saved.push(object);
    }
    mounted.set_components(&saved)?;
    let look = Appearance {
        model_source: Some(LITE),
        ..Appearance::from_catalog(true, true)
    };
    with(|reader| {
        for guid in [STATUE, BUILDING] {
            reader.world.restore_appearance(guid, look);
        }
    });
    let shown = |lot| {
        let models = scene_entry::frame(lot).unwrap();
        let models = models.iter().map(|n| (n.model.guid, n.model.level));
        models.collect::<Vec<_>>()
    };
    assert_eq!(shown(OTHER), [(BUILDING, 0)]);
    assert!(shown(LOT).is_empty(), "its row is there");
    // A building that was moved to the other lot is shown once in each view.
    with(|reader| {
        reader.locations.insert(BUILDING, placed(OTHER, 0, 1));
        reader.world.displace(BUILDING);
    });
    assert_eq!(shown(OTHER), [(BUILDING, 0)]);
    assert_eq!(shown(LOT), [(BUILDING, 0)]);
    Ok(())
}

/// The plants of a lot stay with its distance model too. Each plant of a group
/// is a node of its own, and the furniture is left out.
#[test]
fn the_plants_of_a_lot_are_in_the_view_of_every_other_lot() -> anyhow::Result<()> {
    use oh_formats::{objd, types};
    const CHAIR: u64 = 1;
    const TREES: u64 = 2;
    const TREE_CATEGORY: u32 = 0x800;
    let _guard = TEST_WORLD.lock().unwrap_or_else(PoisonError::into_inner);
    let product = |instance| Tgi {
        type_id: types::OBJD,
        group: 0,
        instance,
    };
    let states = [CHAIR, TREES].map(|guid| {
        let mut state = object(guid, None);
        state.catalog = Some(product(guid));
        state.spatial.model = guid == CHAIR;
        state.spatial.tree = guid == TREES;
        state.visual = (guid == TREES).then_some(Tgi {
            type_id: types::SPT2,
            group: 0,
            instance: 9,
        });
        state
    });
    let mounted = mount(states)?;
    let mut saved = Vec::new();
    for guid in [CHAIR, TREES] {
        let mut object = crate::saved_world_objects::tests::recorded(&[])?;
        object.guid = guid;
        object.catalog = Some(product(guid));
        if guid == TREES {
            let plant = |x| {
                let [right, up, forward] = [[1., 0., 0., 0.], [0., 1., 0., 0.], [0., 0., 1., 0.]];
                ([right, up, forward, [x, 0., 0.25, 1.]], 1.)
            };
            object.transfer.get_or_insert_with(Default::default).plants =
                vec![plant(0.5), plant(3.5)];
        }
        saved.push(object);
    }
    mounted.set_components(&saved)?;
    let record = |key: Tgi| {
        Some(Arc::new(objd::Object {
            build_categories: match key.instance {
                TREES => TREE_CATEGORY,
                _ => 0,
            },
            ..Default::default()
        }))
    };
    let look = Appearance {
        model_source: Some(LITE),
        ..Appearance::from_catalog(true, true)
    };
    with(|reader| {
        reader.kept_afar = scene_entry::kept_afar(&saved, record);
        for guid in [CHAIR, TREES] {
            reader.world.restore_appearance(guid, look);
        }
    });
    let nodes = scene_entry::frame(OTHER).unwrap();
    let seen = nodes.iter().map(|n| (n.model.guid, n.model.world[3][0]));
    assert_eq!(seen.collect::<Vec<_>>(), [(TREES, 0.5), (TREES, 3.5)]);
    let [first, second] = [0, 1].map(|i: usize| nodes[i].model.handle);
    assert!(first != 0 && second != 0 && first != second);
    assert_eq!(
        scene_entry::frame(OTHER).unwrap(),
        nodes,
        "the same handles"
    );
    assert!(
        scene_entry::frame(LOT).unwrap().is_empty(),
        "its row is there"
    );
    Ok(())
}

/// The trees of a town have an empty Location and a group that is neither a lot
/// nor the one of the world.
#[test]
fn the_plants_of_the_town_are_in_the_view_of_every_lot() -> anyhow::Result<()> {
    let _guard = TEST_WORLD.lock().unwrap_or_else(PoisonError::into_inner);
    const TOWN: u64 = 1;
    const ON_A_LOT: u64 = 2;
    const TOWN_GROUP: u64 = 0x5555;
    let mut states = [TOWN, ON_A_LOT].map(|guid| {
        let mut tree = object(guid, None);
        tree.spatial.tree = true;
        tree.catalog = Some(Tgi {
            type_id: types::OBJD,
            group: 0,
            instance: 4,
        });
        tree.visual = Some(Tgi {
            type_id: types::SPT2,
            group: 0,
            instance: 5,
        });
        tree.location = Some(NativeLocation {
            flags: 2,
            x: 0.,
            z: 0.,
            level: i32::MAX,
        });
        tree
    });
    states[0].group = TOWN_GROUP;
    states[1].group = LOT;
    let mounted = SavedNativeReader::mount(
        NativeObjects::from_saved(states)?,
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
        HashMap::new(),
        None,
    )?;
    let mut saved = crate::saved_world_objects::tests::recorded(&[])?;
    saved.guid = TOWN;
    let plant = |x: f32| {
        let mut columns = glam::Mat4::IDENTITY.to_cols_array_2d();
        columns[3][0] = x;
        (columns, 1.)
    };
    saved.transfer.get_or_insert_with(Default::default).plants = vec![plant(0.5), plant(3.5)];
    mounted.set_components(&[saved])?;
    for lot in [LOT, OTHER] {
        let nodes = scene_entry::frame(lot).unwrap();
        let owners: Vec<_> = nodes.iter().map(|node| node.model.guid).collect();
        assert_eq!(owners, [TOWN, TOWN]);
        let [first, second] = [0, 1].map(|i| nodes[i].model.handle);
        assert!(first != 0 && second != 0 && first != second);
        let apart = nodes[1].model.world[3][0] - nodes[0].model.world[3][0];
        assert_eq!(apart, 3.);
    }
    Ok(())
}

/// The rows of a town that stands still are not made again, and every change
/// of an object is in the next frame. Each call of `frame` in a test also
/// compares its rows with new ones.
#[test]
fn a_frame_makes_only_the_rows_that_changed() -> anyhow::Result<()> {
    const TREES: u64 = 1;
    const TREE: u64 = 2;
    const HOUSE: u64 = 3;
    let _guard = TEST_WORLD.lock().unwrap_or_else(PoisonError::into_inner);
    let key = |type_id, instance| Tgi {
        type_id,
        group: 0,
        instance,
    };
    let states = [TREES, TREE, HOUSE].map(|guid| {
        let mut state = object(guid, None);
        state.group = 0x5555;
        state.spatial.tree = guid != HOUSE;
        state.spatial.model = guid == HOUSE;
        state.catalog = Some(key(types::OBJD, 4));
        state.visual = Some(key(types::SPT2, 5));
        state.location = Some(NativeLocation {
            flags: 2,
            x: 0.,
            z: 0.,
            level: i32::MAX,
        });
        state
    });
    let lot = |id| SavedLotBinding {
        id,
        editable: 1,
        reserved: 0,
    };
    let mounted = SavedNativeReader::mount(
        NativeObjects::from_saved(states)?,
        [],
        Vec::new(),
        GLOBAL,
        [LOT, OTHER].map(lot).to_vec(),
        HashMap::new(),
        None,
    )?;
    let plant = |x: f32| {
        let mut columns = glam::Mat4::IDENTITY.to_cols_array_2d();
        columns[3][0] = x;
        (columns, 1.)
    };
    let mut saved = crate::saved_world_objects::tests::recorded(&[])?;
    saved.guid = TREES;
    saved.transfer.get_or_insert_with(Default::default).plants = vec![plant(0.5), plant(3.5)];
    mounted.set_components(&[saved])?;
    let look = |instance| Appearance {
        model_source: Some(key(types::MODL, instance)),
        ..Appearance::from_catalog(true, true)
    };
    with(|reader| {
        for guid in [TREES, TREE, HOUSE] {
            reader.world.restore_appearance(guid, look(6));
        }
    });
    // The owners in the view and how many of them it made.
    let view = |lot: u64| {
        let before = with(|reader| reader.saved_rows.built);
        let rows = scene_entry::frame(lot).unwrap();
        let owners: Vec<_> = rows.iter().map(|row| row.model.guid).collect();
        (owners, with(|reader| reader.saved_rows.built) - before)
    };
    let all = vec![TREES, TREES, TREE, HOUSE];
    assert_eq!(view(LOT), (all.clone(), 3));
    assert_eq!(view(LOT), (all.clone(), 0), "nothing changed");
    with(|reader| reader.world.advance_material_blends(0.1));
    assert_eq!(view(LOT).1, 0, "no message came");

    // A move, of the group too.
    for guid in [TREES, HOUSE] {
        with(|reader| reader.world.set_saved_position(guid, [7., 0., 7.]));
        assert_eq!(view(LOT), (all.clone(), 1));
    }
    // The scene hides an object when it takes the message.
    for (shown, owners) in [(false, vec![TREES, TREES, TREE]), (true, all.clone())] {
        with(|reader| reader.world.set_object_visible(HOUSE, shown));
        view(LOT);
        with(|reader| reader.world.advance_material_blends(0.1));
        assert_eq!(view(LOT).0, owners);
        assert_eq!(view(LOT).1, 0);
    }
    // A fade takes some frames, and its last steps come without a message.
    for (from, to, owners) in [
        (u32::MAX, 0x00FF_FFFF, vec![TREES, TREES, TREE]),
        (0x00FF_FFFF, u32::MAX, all.clone()),
    ] {
        let fade = ColorMessage {
            start_argb: from,
            target_argb: to,
            duration: 0.5,
            force: true,
        };
        with(|reader| reader.world.queue_model_opacity(HOUSE, fade));
        for _ in 0..8 {
            with(|reader| reader.world.advance_material_blends(0.1));
            view(LOT);
        }
        assert_eq!(view(LOT), (owners, 0));
    }
    // Another model, such as the one of a burnt or dead plant.
    with(|reader| reader.world.restore_appearance(HOUSE, look(7)));
    assert_eq!(view(LOT), (all.clone(), 1));
    with(|reader| {
        let components = reader.components.entry(TREES).or_default();
        components.tree = Some(Box::new(Tree::from_group(&PlantGroup {
            model: key(types::SPT2, 8),
            object_id_low: 1,
            instances: Vec::new(),
        })));
    });
    assert_eq!(view(LOT), (all.clone(), 1));
    // A plant joins the group and leaves it.
    for (count, owners) in [(3, [&[TREES][..], &all].concat()), (2, all.clone())] {
        with(|reader| {
            let components = reader.components.get_mut(&TREES).unwrap();
            components.transfer.as_mut().unwrap().plants =
                (0..count).map(|i| plant(i as f32)).collect();
        });
        assert_eq!(view(LOT), (owners, 1));
    }
    // The player holds it, sells it and takes the sale back.
    with(|reader| reader.hand.hide(HOUSE));
    assert_eq!(view(LOT).0, [TREES, TREES, TREE]);
    lot_state::hand::release();
    assert_eq!(view(LOT).0, all);
    with(|reader| reader.tool_history.removed.insert(HOUSE));
    assert_eq!(view(LOT).0, [TREES, TREES, TREE]);
    with(|reader| reader.tool_history.removed.remove(&HOUSE));
    assert_eq!(view(LOT).0, all);
    // It goes to a lot of its own, which another view does not have.
    let placed = |lot| SavedPlacedLocation {
        lot,
        level: 1,
        room: Some(2),
    };
    with(|reader| reader.locations.insert(HOUSE, placed(LOT)));
    assert_eq!(view(LOT), (all.clone(), 1));
    with(|reader| reader.locations.insert(HOUSE, placed(OTHER)));
    assert_eq!(view(LOT).0, [TREES, TREES, TREE]);
    assert_eq!(view(OTHER), (all.clone(), 3), "another lot");
    assert_eq!(view(OTHER), (all, 0));
    // The group of an object becomes a lot, so it is no part of the town.
    with(|reader| reader.lot_ids.insert(0x5555));
    assert_eq!(view(OTHER).0, [HOUSE]);
    with(|reader| reader.lot_ids.remove(&0x5555));
    with(|reader| {
        let handle = reader.world.handle_for_guid(TREE).unwrap();
        assert!(reader.world.remove_saved_leaf(handle));
    });
    assert_eq!(view(OTHER).0, [TREES, TREES, HOUSE]);
    Ok(())
}

/// The view of a lot has the Sims that are outdoors on the others near the
/// camera, with what they hold. Those in the houses and far away are left out.
#[test]
fn a_sim_outdoors_on_another_lot_is_in_the_view() -> anyhow::Result<()> {
    use crate::{saved_camera::SavedCameraView, saved_native_reader::sim_frame, sim_models};
    const SIM: u64 = 1;
    const PROP: u64 = 2;
    const YARD: i16 = 5;
    let _guard = TEST_WORLD.lock().unwrap_or_else(PoisonError::into_inner);
    let _models = (sim_models::SERIAL.lock()).unwrap_or_else(PoisonError::into_inner);
    let states = [(SIM, None), (PROP, Some(SIM))].map(|(guid, parent)| {
        let mut state = object(guid, parent);
        state.spatial.sim = guid == SIM;
        state.spatial.model = guid == PROP;
        state
    });
    let hand = [[1., 0., 0., 0.], [0., 1., 0., 1.], [0., 0., 1., 0.]];
    let world = NativeObjects::from_saved_with_slots(states, [((SIM, 0), hand)])?;
    let lot = |id| SavedLotBinding {
        id,
        editable: 1,
        reserved: 0,
    };
    let lots = [LOT, OTHER].map(lot).to_vec();
    let mounted =
        SavedNativeReader::mount(world, [], Vec::new(), GLOBAL, lots, HashMap::new(), None)?;
    let mut outdoors = 13_u16.to_le_bytes().to_vec();
    outdoors.extend(1_u32.to_le_bytes());
    outdoors.extend(YARD.to_le_bytes());
    outdoors.extend(0_u32.to_le_bytes());
    let key = oh_formats::lot::rooms::classification_key(OTHER);
    let package = lot_package(0., [0; 2]).with_overlay([(key, Some(outdoors))])?;
    let _world = mount_saved_world(Arc::new(package), None, None)?;
    let _jobs = sim_models::begin(mounted.handle(), [SIM]);
    let look = Appearance {
        model_source: Some(LITE),
        ..Appearance::from_catalog(true, true)
    };
    with(|reader| {
        reader.world.restore_appearance(SIM, look);
        reader.world.restore_appearance(PROP, look);
    });
    // The Sim stands at a height of 7 m on the second floor of its own lot.
    let shown = |room: Option<i16>, distance: f32| {
        with(|reader| {
            for guid in [SIM, PROP] {
                let place = SavedPlacedLocation {
                    room,
                    ..placed(OTHER, 1, 0)
                };
                reader.locations.insert(guid, place);
            }
            reader.world.set_saved_position(SIM, [0.5, 7., 0.25]);
            reader.applied_camera = Some(SavedCameraView {
                eye: [0.5 + distance, 7., 0.25],
                target: [0.5, 7., 0.25],
            });
        });
        let sims = sim_frame(LOT).unwrap();
        let sims = sims.iter().map(|sim| (sim.level, sim.world.unwrap()[3][1]));
        let held = scene_entry::slot_models(LOT).unwrap();
        let held = held.iter().map(|held| (held.guid, held.level));
        (sims.collect::<Vec<_>>(), held.collect::<Vec<_>>())
    };
    let seen = (vec![(0, 7.)], vec![(PROP, 0)]);
    let nobody = (vec![], vec![]);
    assert_eq!(shown(Some(0), 990.), seen, "on the open ground");
    assert_eq!(shown(Some(YARD), 990.), seen, "in a fenced yard");
    assert_eq!(shown(Some(YARD + 1), 10.), nobody, "in the house");
    assert_eq!(shown(None, 10.), nobody, "in a room that is unknown");
    assert_eq!(shown(Some(-1), 10.), nobody, "in no room");
    assert_eq!(shown(Some(0), 1010.), nobody, "far away");
    // The view of its own lot has it on its floor, wherever it is.
    let own = sim_frame(OTHER).unwrap();
    assert_eq!(own.iter().map(|sim| sim.level).collect::<Vec<_>>(), [1]);
    sim_models::clear(mounted.handle());
    Ok(())
}
