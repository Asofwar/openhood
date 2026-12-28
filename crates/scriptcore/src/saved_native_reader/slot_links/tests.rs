use super::super::{
    detach_from_parent, parent_id, NativeLocation, NativeObjectState, NativeObjects,
    SavedNativeReader, SavedPlacedLocation, READERS, TEST_WORLD,
};
use oh_world::native_objects::{
    appearance::Appearance, NativeGroupFrame, NativeParent, NativeSpatialComponents,
    NativeTransform,
};

const FRAME: [[f32; 4]; 3] = [[1., 0., 0., 2.], [0., 1., 0., 1.], [0., 0., 1., 3.]];
const RIDER: u64 = 0x8000_0001_0000_0003;
const SEAT: u32 = 0x9012_0011;

#[cfg(native_stubs)]
#[test]
fn rig_change_distinguishes_a_missing_object_component_and_resource() -> anyhow::Result<()> {
    let _fixture = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let world = NativeObjects::from_saved([object(1, None)])?;
    let _mount = SavedNativeReader::mount(world, [], vec![], 42, vec![], Default::default(), None)?;
    let key = oh_dbpf::Tgi {
        type_id: 0,
        group: 0,
        instance: 0,
    };
    assert_eq!(super::set_rig(5, key), -9);
    assert_eq!(super::set_rig(1, key), -8);
    {
        let mut readers = READERS.lock().unwrap();
        let r = readers.active.as_mut().unwrap();
        r.components.insert(
            1,
            super::super::component_queries::SavedComponents::created_object(true),
        );
        r.animation_rigs.insert(
            1,
            (
                oh_dbpf::Tgi {
                    type_id: oh_formats::types::RIG,
                    ..key
                },
                true,
            ),
        );
    }
    assert_eq!(super::set_rig(1, key), 0);
    let readers = READERS.lock().unwrap();
    let r = readers.active.as_ref().unwrap();
    assert!(!r.animation_rigs.contains_key(&1));
    assert_eq!(r.components[&1].rig_request, Some(key));
    Ok(())
}

#[cfg(native_stubs)]
#[test]
fn highlight_changes_only_its_visual_flag_and_only_on_transitions() -> anyhow::Result<()> {
    let mut world = NativeObjects::from_saved([object(1, None)])?;
    world.restore_appearance(1, Appearance::from_catalog(true, true));
    let flags = |world: &NativeObjects| {
        world
            .inventory_appearance(1)
            .unwrap()
            .visual
            .unwrap()
            .inventory_flags()
    };
    let initial = flags(&world);
    assert!(!world.set_object_highlight(2, true));
    assert!(world.set_object_highlight(1, true));
    assert_eq!(flags(&world), initial | 2);
    let revision = world.revision();
    assert!(!world.set_object_highlight(1, true));
    assert_eq!(world.revision(), revision);
    assert!(world.set_object_highlight(1, false));
    assert_eq!(flags(&world), initial);
    Ok(())
}

#[cfg(native_stubs)]
#[test]
fn object_snow_distinguishes_parent_catalog_and_script_exclusions() -> anyhow::Result<()> {
    use super::super::snow::allows;
    let mut parent = object(1, None);
    parent.catalog = Some(oh_dbpf::Tgi {
        type_id: oh_formats::types::OBJD,
        group: 0,
        instance: 11,
    });
    let mut world =
        NativeObjects::from_saved_with_slots([parent, object(2, Some(1))], [((1, SEAT), FRAME)])?;
    for id in [1, 2] {
        world.restore_appearance(id, Appearance::from_catalog(true, true));
    }
    assert!(allows(&world, 0, false, |_| true));
    assert!(!allows(&world, 2, false, |key| key.instance == 11));
    assert!(allows(&world, 2, true, |_| panic!(
        "unexpected OBJD lookup"
    )));
    assert!(allows(&world, 2, false, |_| false));
    world.set_leaf_snow(1, false, true);
    assert!(!allows(&world, 1, true, |_| false));
    assert!(!allows(&world, 2, false, |_| false));
    assert!(allows(&world, 2, true, |_| false));
    Ok(())
}

pub(in crate::saved_native_reader) fn object(guid: u64, parent: Option<u64>) -> NativeObjectState {
    NativeObjectState {
        guid,
        group: 42,
        group_origin: [0.; 3],
        group_heading: 0.,
        destination_frame: Some(NativeGroupFrame::default()),
        spatial: NativeSpatialComponents {
            slots: true,
            sim: guid == RIDER,
            ..Default::default()
        },
        lighting_dimmer: None,
        sacs: false,
        audio: false,
        catalog: None,
        preset: None,
        visual: None,
        slot_resource: None,
        managed_record: None,
        location: Some(NativeLocation {
            flags: 0,
            x: 0.,
            z: 0.,
            level: i32::MAX,
        }),
        transform: Some(NativeTransform {
            position: if parent.is_some() {
                [0.; 3]
            } else {
                [10., 1., 20.]
            },
            rotation: [0., 0., 0., 1.],
            parent: parent.map(|guid| NativeParent {
                guid,
                slot_hash: SEAT,
                flags: [1, 0],
            }),
        }),
    }
}

#[cfg(native_stubs)]
#[test]
fn saved_actor_slot_models_follow_the_parent_lot_visibility_and_detach() -> anyhow::Result<()> {
    use super::super::scene_entry;
    use crate::sim_models;
    let _fixture = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let _models = sim_models::SERIAL
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let key = oh_dbpf::Tgi {
        type_id: oh_formats::types::MODL,
        group: 8,
        instance: 17,
    };
    let mut child = object(2, Some(RIDER));
    child
        .transform
        .as_mut()
        .unwrap()
        .parent
        .as_mut()
        .unwrap()
        .flags = [0, 0];
    child.location = None;
    child.spatial.model = true;
    let mut world = NativeObjects::from_saved_with_slots(
        [object(RIDER, None), child, object(3, Some(RIDER))],
        [((RIDER, SEAT), FRAME)],
    )?;
    world.restore_appearance(RIDER, Appearance::from_catalog(true, true));
    world.restore_appearance(
        2,
        Appearance {
            model_source: Some(key),
            ..Appearance::from_saved(Some(0), Some((0, 0xff82_06ab)))
        },
    );
    let mounted = SavedNativeReader::mount(
        world,
        [],
        vec![],
        42,
        vec![],
        [(
            RIDER,
            SavedPlacedLocation {
                lot: 23,
                level: -1,
                room: Some(4),
            },
        )]
        .into_iter()
        .collect(),
        None,
    )?;
    let _jobs = sim_models::begin(mounted.handle(), [RIDER]);
    let frame = || scene_entry::slot_models(23).unwrap();
    let nodes = frame();
    assert_eq!(nodes.len(), 1);
    assert_eq!(
        (nodes[0].guid, nodes[0].actor, nodes[0].level),
        (2, RIDER, -1)
    );
    assert_eq!(nodes[0].world[3], [12., 2., 23.]);
    assert_eq!(nodes[0].argb, 0xff82_06ab);
    assert_eq!(nodes[0].instance, 17);
    assert!(scene_entry::slot_models(42).unwrap().is_empty());
    assert!(scene_entry::frame(23).unwrap().is_empty());
    let show = |owner, visible| {
        let mut readers = READERS.lock().unwrap();
        let reader = readers.active.as_mut().unwrap();
        reader.world.set_object_visible(owner, visible);
        reader.world.advance_material_blends(0.);
    };
    for owner in [RIDER, 2] {
        show(owner, false);
        assert!(frame().is_empty());
        show(owner, true);
        assert_eq!(frame().len(), 1);
    }
    // A prop is as transparent as its actor only if the actor passes the fade on.
    // An actor that never fades stays solid and still passes its opacity on.
    for (never, passes, target, expected) in [
        (false, true, 0.5, &[(RIDER, 5.), (2, 5.)][..]),
        (false, false, 0.5, &[(RIDER, 5.)]),
        (true, true, 0.5, &[(2, 5.)]),
        (false, true, 1., &[]),
    ] {
        use oh_world::native_objects::appearance::Command;
        let mut readers = READERS.lock().unwrap();
        let world = &mut readers.active.as_mut().unwrap().world;
        world.propagate_fade(RIDER, passes);
        world.set_never_fade(RIDER, never);
        let duration = 0.;
        world.update_appearance(RIDER, Command::Opacity { target, duration });
        world.advance_material_blends(0.);
        drop(readers);
        let faded: Vec<_> = scene_entry::faded_models(&[RIDER, 2])
            .unwrap()
            .into_iter()
            .map(|model| (model.guid, (model.opacity * 10.).round()))
            .collect();
        assert_eq!(faded, expected, "{never} {passes} {target}");
        assert_eq!(frame().len(), 1);
    }
    // A prop goes with its transparent actor only if the actor passes the fade on.
    for (passes, shown) in [(false, 1), (true, 0)] {
        use oh_world::native_objects::appearance::Command;
        let mut readers = READERS.lock().unwrap();
        let world = &mut readers.active.as_mut().unwrap().world;
        world.propagate_fade(RIDER, passes);
        let (target, duration) = (0., 0.);
        world.update_appearance(RIDER, Command::Opacity { target, duration });
        world.advance_material_blends(0.);
        drop(readers);
        assert_eq!(frame().len(), shown);
    }
    assert_eq!(detach_from_parent(2), 1);
    assert!(frame().is_empty());
    sim_models::clear(mounted.handle());
    Ok(())
}

/// A prop without a script that a clip puts in the hand of a Sim is drawn at
/// the slot, on the floor of the Sim, with the opacity the script gave it.
#[cfg(native_stubs)]
#[test]
fn a_scriptless_prop_in_a_slot_of_an_actor_is_drawn_there() -> anyhow::Result<()> {
    use super::super::{scene_entry, update_appearance};
    use crate::object_factory::tests::{create_entry, objk_naming};
    use anyhow::Context;
    use oh_world::native_objects::{appearance::Command, SlotAttachment};
    let _fixture = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut world =
        NativeObjects::from_saved_with_slots([object(RIDER, None)], [((RIDER, SEAT), FRAME)])?;
    world.restore_appearance(RIDER, Appearance::from_catalog(true, true));
    let placed = SavedPlacedLocation {
        lot: 23,
        level: -1,
        room: Some(4),
    };
    let mounted = SavedNativeReader::mount(
        world,
        [],
        vec![],
        42,
        vec![],
        [(RIDER, placed)].into_iter().collect(),
        None,
    )?;
    let model = oh_dbpf::Tgi {
        type_id: oh_formats::types::MODL,
        group: 8,
        instance: 17,
    };
    let data = objk_naming(&[0x54CB_7EBB, 0x2954_E734], "modelKey", model);
    let prop = create_entry(&data, &[])?.context("no prop")?;
    let pump = || {
        let mut readers = READERS.lock().unwrap();
        let world = &mut readers.active.as_mut().unwrap().world;
        world.advance_material_blends(0.);
    };
    let outside = [-20_000.; 3];
    assert_eq!(
        super::super::add_object_to_managers(prop, 0, outside, [0., 0., 1.]),
        1
    );
    pump();
    assert!(scene_entry::frame(23).unwrap().is_empty());
    // A clip event resolves the slot to a frame, then links the prop to it.
    {
        let mut readers = READERS.lock().unwrap();
        let world = &mut readers.active.as_mut().unwrap().world;
        let link = NativeTransform {
            position: [0.; 3],
            rotation: [0., 0., 0., 1.],
            parent: Some(NativeParent {
                guid: RIDER,
                slot_hash: SEAT,
                flags: [0, 0],
            }),
        };
        let status = world.attach_with_offset(prop, link, FRAME, false);
        assert_eq!(status, Some(SlotAttachment::Attached));
    }
    pump();
    let nodes = scene_entry::frame(23).unwrap();
    assert_eq!(nodes.len(), 1);
    let node = nodes[0].model;
    assert_eq!((node.guid, node.instance), (prop, model.instance));
    assert_eq!((node.level, node.room), (-1, 4));
    assert_eq!(node.world[3], [12., 2., 23.]);
    let argb = || {
        let readers = READERS.lock().unwrap();
        let world = &readers.active.as_ref().unwrap().world;
        world.scene_argb(prop)
    };
    for (target, alpha) in [(0., 0), (1., 0xff)] {
        let command = Command::Opacity {
            target,
            duration: 0.,
        };
        update_appearance(prop, Some(command), "World_ObjectSetOpacity");
        pump();
        assert_eq!(argb().map(|argb| argb >> 24), Some(alpha));
        let shown = usize::from(alpha != 0);
        assert_eq!(scene_entry::frame(23).unwrap().len(), shown);
        let suppressed = scene_entry::suppressed_models(&[prop, RIDER]).unwrap();
        assert_eq!(suppressed, vec![prop; 1 - shown]);
    }
    assert!(mounted.unsupported_calls()?.is_empty());
    Ok(())
}

#[cfg(native_stubs)]
#[test]
fn parent_visibility_keeps_self_hiding_and_footprint_registration_independent() -> anyhow::Result<()>
{
    use super::super::{
        object_hidden_flags, reset_parent_visibility, scene_entry, set_object_hidden,
    };
    use crate::footprints::SavedFootprint;
    let _fixture = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut rider = object(RIDER, Some(1));
    rider.spatial.footprint = true;
    let mut world = NativeObjects::from_saved([object(1, None), rider])?;
    let model = Appearance::from_catalog(true, true);
    world.restore_appearance(1, model.with_saved_visibility(0x810));
    world.restore_appearance(RIDER, model);
    let mounted =
        SavedNativeReader::mount(world, [], vec![], 42, vec![], Default::default(), None)?;
    mounted.set_footprints(std::collections::HashMap::from([(
        RIDER,
        SavedFootprint {
            registered: true,
            angle: None,
            resources: [None; 2],
            states: Default::default(),
        },
    )]))?;
    let visible = || {
        let mut readers = READERS.lock().unwrap();
        let reader = readers.active.as_mut().unwrap();
        reader.world.advance_material_blends(0.);
        scene_entry::visible(reader, RIDER)
    };
    assert!(visible());
    assert_eq!(object_hidden_flags(1), 1);
    reset_parent_visibility(RIDER);
    assert!(!visible());
    assert_eq!(object_hidden_flags(RIDER), 0);
    set_object_hidden(RIDER, u32::MAX);
    assert_eq!(object_hidden_flags(RIDER), 3);
    set_object_hidden(1, 0);
    assert!(!visible());
    set_object_hidden(RIDER, 2);
    assert_eq!(object_hidden_flags(RIDER), 2);
    assert!(visible());
    set_object_hidden(RIDER, 4);
    assert_eq!(object_hidden_flags(RIDER), 1);
    assert!(!visible());
    reset_parent_visibility(0);
    set_object_hidden(0, u32::MAX);
    assert_eq!(object_hidden_flags(0), 0);
    assert!(mounted.unsupported_calls()?.is_empty());
    Ok(())
}

#[cfg(native_stubs)]
#[test]
fn object_location_fields_follow_the_root_across_managers_and_detach() -> anyhow::Result<()> {
    use super::super::{
        object_level, object_location, object_lot_id, object_manager_id, object_room_id,
        SavedLotBinding,
    };
    let _fixture = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    const LOT: u64 = 0x8000_0002_0000_0003;
    let mut root = object(RIDER, None);
    root.location.as_mut().unwrap().level = -2;
    let mut child = object(2, Some(RIDER));
    child.group = LOT;
    let mut bare = object(4, Some(RIDER));
    bare.location = None;
    let world = NativeObjects::from_saved_with_slots(
        [root, child, object(3, Some(2)), bare],
        [((RIDER, SEAT), FRAME), ((2, SEAT), FRAME)],
    )?;
    let mount = SavedNativeReader::mount(
        world,
        [],
        vec![],
        42,
        vec![SavedLotBinding {
            id: LOT,
            editable: 1,
            reserved: 0,
        }],
        [(
            RIDER,
            SavedPlacedLocation {
                lot: LOT,
                level: -2,
                room: Some(-3),
            },
        )]
        .into_iter()
        .collect(),
        None,
    )?;
    let fields = |id| (object_lot_id(id), object_level(id), object_room_id(id));
    assert_eq!(object_manager_id(RIDER), 42);
    for id in [RIDER, 2, 3] {
        assert_eq!(fields(id), (LOT, -2, -3));
        assert_eq!(object_location(id), Some(fields(id)));
    }
    for id in [0, 4, u64::MAX] {
        assert_eq!(fields(id), (0, i32::MAX, -1));
        assert_eq!(object_location(id), None);
    }
    assert_eq!(detach_from_parent(2), 1);
    assert_eq!(fields(2), (0, i32::MAX, -1));
    assert_eq!(fields(3), (0, i32::MAX, -1));
    assert!(mount.unsupported_calls()?.is_empty());
    Ok(())
}

/// A Sim outside every lot is drawn, and what it carries with it: the umbrella
/// goes along the street too.
#[cfg(native_stubs)]
#[test]
fn what_hangs_on_a_sim_outside_every_lot_is_drawn_with_it() -> anyhow::Result<()> {
    use super::super::{scene_entry, SavedLotBinding};
    const LOT: u64 = 0x8000_0002_0000_0003;
    const SIM: u64 = 1;
    let _fixture = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let on = |guid, parent| {
        let mut state = object(guid, parent);
        state.group = LOT;
        state.spatial.model = true;
        state.spatial.sim = guid == SIM;
        state
    };
    // A tray in the hands, a glass on the tray, and a car that nobody holds.
    let mut world = NativeObjects::from_saved_with_slots(
        [on(SIM, None), on(2, Some(SIM)), on(3, Some(2)), on(4, None)],
        [((SIM, SEAT), FRAME), ((2, SEAT), FRAME)],
    )?;
    let model = oh_dbpf::Tgi {
        type_id: oh_formats::types::MODL,
        group: 8,
        instance: 17,
    };
    for guid in 1..=4 {
        world.restore_appearance(
            guid,
            Appearance {
                model_source: Some(model),
                ..Appearance::from_catalog(true, true)
            },
        );
        world.displace(guid);
    }
    let lot = SavedLotBinding {
        id: LOT,
        editable: 1,
        reserved: 0,
    };
    let _mount =
        SavedNativeReader::mount(world, [], vec![], 42, vec![lot], Default::default(), None)?;
    let drawn_at = |at: fn() -> SavedPlacedLocation| {
        let mut readers = READERS.lock().unwrap();
        let reader = readers.active.as_mut().unwrap();
        for guid in 1..=4 {
            reader.locations.insert(guid, at());
        }
        drop(readers);
        let nodes = scene_entry::frame(LOT).unwrap();
        nodes.iter().map(|n| n.model.guid).collect::<Vec<_>>()
    };
    let home = || SavedPlacedLocation {
        lot: LOT,
        level: 0,
        room: Some(0),
    };
    assert_eq!(drawn_at(home), [2, 3, 4]);
    let outside = || SavedPlacedLocation::outside(i32::MAX);
    assert_eq!(drawn_at(outside), [2, 3, 4]);
    Ok(())
}

/// An object of the save that a Sim or a script takes from one lot to a slot
/// on another is drawn there, not where the files have it.
#[cfg(native_stubs)]
#[test]
fn a_saved_object_in_a_slot_on_another_lot_is_drawn_and_kept_there() -> anyhow::Result<()> {
    use super::super::{object_manager_id, scene_entry, SavedLotBinding};
    const LOTS: [u64; 2] = [0x8000_0002_0000_0003, 0x8000_0002_0000_0004];
    let _fixture = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let on = |guid, parent, group| {
        let mut state = object(guid, parent);
        state.group = group;
        state.spatial.model = true;
        state
    };
    let states = [
        on(1, None, LOTS[0]),
        on(2, None, LOTS[1]),
        on(3, Some(2), LOTS[1]),
        on(4, None, LOTS[1]),
    ];
    let mut world = NativeObjects::from_saved_with_slots(states, [((2, SEAT), FRAME)])?;
    let model = oh_dbpf::Tgi {
        type_id: oh_formats::types::MODL,
        group: 8,
        instance: 17,
    };
    for guid in 1..=4 {
        world.restore_appearance(
            guid,
            Appearance {
                model_source: Some(model),
                ..Appearance::from_catalog(true, true)
            },
        );
    }
    let lots = LOTS.map(|id| SavedLotBinding {
        id,
        editable: 1,
        reserved: 0,
    });
    let place = |lot| SavedPlacedLocation {
        lot,
        level: 0,
        room: Some(0),
    };
    let places = [(1, LOTS[0]), (2, LOTS[1]), (3, LOTS[1]), (4, LOTS[1])];
    let places = places.map(|(guid, lot)| (guid, place(lot)));
    let _mount = SavedNativeReader::mount(world, [], vec![], 42, lots.into(), places.into(), None)?;
    let drawn = |lot| {
        let nodes = scene_entry::frame(lot).unwrap();
        nodes.iter().map(|n| n.model.guid).collect::<Vec<_>>()
    };
    let left = || scene_entry::suppressed_models(&[1, 2, 3, 4]).unwrap();
    // The files show what stands where they say.
    assert_eq!(LOTS.map(drawn), [Vec::<u64>::new(), vec![]]);
    assert!(left().is_empty());
    {
        let mut readers = READERS.lock().unwrap();
        let reader = readers.active.as_mut().unwrap();
        let slot = NativeParent {
            guid: 1,
            slot_hash: SEAT,
            flags: [0; 2],
        };
        let status = reader.world.attach_to_slot(2, slot, FRAME, true);
        assert_eq!(
            status,
            Some(oh_world::native_objects::SlotAttachment::Attached)
        );
        super::attach::attached(reader, 2, 1, None);
    }
    assert_eq!(
        [1, 2, 3, 4].map(object_manager_id),
        [LOTS[0], LOTS[0], LOTS[0], LOTS[1]]
    );
    assert_eq!(LOTS.map(drawn), [vec![2, 3], vec![]]);
    assert_eq!(left(), [2, 3]);
    // Outside every lot they are in the view of each.
    {
        let mut readers = READERS.lock().unwrap();
        let reader = readers.active.as_mut().unwrap();
        for guid in 1..=3 {
            let outside = SavedPlacedLocation::outside(i32::MAX);
            reader.locations.insert(guid, outside);
        }
    }
    assert_eq!(LOTS.map(drawn), [[2, 3]; 2]);
    let levels = scene_entry::frame(LOTS[1]).unwrap();
    assert!(levels
        .iter()
        .all(|n| (n.model.level, n.model.room) == (0, -1)));
    assert_eq!(left(), [2, 3]);
    READERS
        .lock()
        .unwrap()
        .active
        .as_mut()
        .unwrap()
        .unmanaged
        .insert(3, true);
    assert_eq!(LOTS.map(drawn), [[2]; 2], "one that was taken away");
    Ok(())
}

/// The street belongs to the view of every lot: a pedestrian with a prop, a car
/// with its driver, and a lamp that nobody has touched. Their Location in the
/// save is empty. A row out of the world, as in an inventory, stays out.
#[cfg(native_stubs)]
#[test]
fn the_street_of_a_save_is_in_the_view_of_each_lot() -> anyhow::Result<()> {
    use super::super::{scene_entry, sim_frame};
    use crate::sim_models;
    const LOTS: [u64; 2] = [23, 24];
    const WALKER: u64 = 1;
    const PROP: u64 = 2;
    const CAR: u64 = 3;
    const DRIVER: u64 = 4;
    const LAMP: u64 = 5;
    const AWAY: u64 = 6;
    let _fixture = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let _models = sim_models::SERIAL
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let row = |guid, parent, sim: bool| {
        let mut state = object(guid, parent);
        state.spatial.sim = sim;
        state.spatial.model = !sim;
        let location = state.location.as_mut().unwrap();
        (location.x, location.z, location.level, location.flags) = (0., 0., i32::MAX, 0);
        state
    };
    let mut prop = row(PROP, Some(WALKER), false);
    prop.location = None;
    // The street lamps of a town are in groups of their own, which are no lots.
    let mut lamp = row(LAMP, None, false);
    lamp.group = 43;
    let mut away = row(AWAY, None, false);
    away.transform.as_mut().unwrap().position = [-20_000.; 3];
    let states = [
        row(WALKER, None, true),
        prop,
        row(CAR, None, false),
        row(DRIVER, Some(CAR), true),
        lamp,
        away,
    ];
    let slots = [((WALKER, SEAT), FRAME), ((CAR, SEAT), FRAME)];
    let mut world = NativeObjects::from_saved_with_slots(states, slots)?;
    let model = oh_dbpf::Tgi {
        type_id: oh_formats::types::MODL,
        group: 8,
        instance: 17,
    };
    for guid in [WALKER, PROP, CAR, DRIVER, LAMP, AWAY] {
        let look = Appearance {
            model_source: Some(model),
            ..Appearance::from_catalog(true, true)
        };
        world.restore_appearance(guid, look);
    }
    // The loader knows that the lamp is outside, and of the others nothing.
    let places = [(LAMP, SavedPlacedLocation::outside(0))].into();
    let mounted = SavedNativeReader::mount(world, [], vec![], 42, vec![], places, None)?;
    let _jobs = sim_models::begin(mounted.handle(), [WALKER, DRIVER]);
    for lot in LOTS {
        let sims = sim_frame(lot).unwrap();
        let sims: Vec<_> = sims.iter().map(|sim| (sim.guid, sim.level)).collect();
        assert_eq!(sims, [(WALKER, 0), (DRIVER, 0)]);
        let held = scene_entry::slot_models(lot).unwrap();
        let held: Vec<_> = held.iter().map(|m| (m.guid, m.actor, m.level)).collect();
        assert_eq!(held, [(PROP, WALKER, 0)]);
        let models = scene_entry::frame(lot).unwrap();
        let models: Vec<_> = models
            .iter()
            .map(|n| (n.model.guid, n.model.level))
            .collect();
        assert_eq!(models, [(CAR, 0), (LAMP, 0)]);
    }
    sim_models::clear(mounted.handle());
    Ok(())
}

#[cfg(native_stubs)]
#[test]
fn object_location_fields_distinguish_an_unknown_room_from_no_location() -> anyhow::Result<()> {
    use super::super::{object_level, object_lot_id, object_room_id};
    let _fixture = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut outside = object(4, Some(3));
    outside.location.as_mut().unwrap().level = -1;
    let mut leaving = object(5, Some(3));
    leaving.location.as_mut().unwrap().level = 2;
    let world = NativeObjects::from_saved([
        object(1, None),
        object(2, Some(1)),
        object(3, None),
        outside,
        leaving,
    ])?;
    let mount = SavedNativeReader::mount(
        world,
        [],
        vec![],
        42,
        vec![super::super::SavedLotBinding {
            id: 17,
            editable: 1,
            reserved: 0,
        }],
        std::collections::HashMap::from([
            (
                1,
                SavedPlacedLocation {
                    lot: 17,
                    level: i32::MAX,
                    room: None,
                },
            ),
            (
                5,
                SavedPlacedLocation {
                    lot: 17,
                    level: 2,
                    room: Some(7),
                },
            ),
        ]),
        None,
    )?;
    assert_eq!(object_lot_id(1), 17);
    assert_eq!(object_level(1), i32::MAX);
    assert_eq!(object_lot_id(2), 17);
    assert_eq!(object_level(2), 0);
    assert_eq!(object_level(4), -1);
    assert_eq!(object_lot_id(5), 0);
    assert_eq!(object_level(5), i32::MAX);
    assert_eq!(object_room_id(5), -1);
    assert!(mount.unsupported_calls()?.is_empty());
    assert_eq!(object_room_id(2), -1);
    let unsupported = mount.unsupported_calls()?;
    assert_eq!(unsupported.len(), 1);
    assert_eq!(unsupported.get("Objects_GetRoomId"), Some(&1));
    Ok(())
}

#[cfg(native_stubs)]
#[test]
fn display_position_follows_the_moved_lot_and_slot_chain_once() -> anyhow::Result<()> {
    use super::super::object_display_position;

    let _fixture = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut root = object(1, None);
    root.destination_frame = Some(NativeGroupFrame {
        origin: [100., 2., 50.],
        heading: 0.,
    });
    root.location = None;
    let mut rider = object(RIDER, Some(1));
    rider.location.as_mut().unwrap().flags = 0x1000;
    let world = NativeObjects::from_saved_with_slots(
        [root, rider, object(3, Some(RIDER)), object(4, Some(3))],
        [((1, SEAT), FRAME), ((RIDER, SEAT), FRAME)],
    )?;
    let mount = SavedNativeReader::mount(world, [], vec![], 42, vec![], Default::default(), None)?;
    assert_eq!(object_display_position(1), [110., 3., 70.]);
    assert_eq!(object_display_position(RIDER), [112., 4., 73.]);
    assert_eq!(object_display_position(3), [114., 5., 76.]);
    assert_eq!(object_display_position(0), [0.; 3]);
    assert!(mount.unsupported_calls()?.is_empty());
    // The last object's slot on its parent is missing.
    assert_eq!(object_display_position(4), [0.; 3]);
    assert_eq!(
        mount.unsupported_calls()?.get("Objects_GetDisplayPosition"),
        Some(&1)
    );
    Ok(())
}

#[cfg(native_stubs)]
#[test]
fn destroying_a_saved_parent_releases_its_children_without_destroying_them() -> anyhow::Result<()> {
    use super::super::{
        begin_initialization, begin_pending_adds, destroy_saved, object_position,
        remove_object_from_manager, set_publication_order, swarm,
    };
    use oh_world::native_objects::{attachment::NativeSlotFrame, effect::EffectCommand};

    let _fixture = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut parent = object(1, None);
    parent.managed_record = Some(0);
    let mut child = object(RIDER, Some(1));
    child.managed_record = Some(1);
    let local = [3., 1., 5.];
    child.transform.as_mut().unwrap().position = local;
    let mut saved_effect = object(4, Some(1));
    saved_effect.transform.as_mut().unwrap().parent = Some(NativeParent {
        guid: 1,
        slot_hash: 7,
        flags: [0, 0],
    });
    let world = NativeObjects::from_saved_with_slots(
        [parent, child, object(3, Some(RIDER)), saved_effect],
        [((1, SEAT), FRAME), ((RIDER, SEAT), FRAME)],
    )?;
    let place = SavedPlacedLocation {
        lot: 17,
        level: 2,
        room: Some(4),
    };
    let places = [RIDER, 3].map(|id| (id, SavedPlacedLocation { ..place }));
    let places = places.into_iter().collect();
    let mounted = SavedNativeReader::mount(world, [], vec![], 42, vec![], places, None)?;
    let handle = mounted.handle();
    assert!(begin_initialization(handle));
    assert!(begin_pending_adds(handle));
    assert!(set_publication_order(handle, &[1, RIDER]));
    let effect = swarm::create(Some(String::new()));
    assert_ne!(effect, 0);
    let offset = NativeTransform {
        position: [1., 2., 3.],
        rotation: [0., 1., 0., 0.],
        parent: Some(NativeParent {
            guid: 1,
            slot_hash: 7,
            flags: [0, 0],
        }),
    };
    {
        let mut readers = READERS.lock().unwrap();
        let world = &mut readers.active.as_mut().unwrap().world;
        assert!(world.attach_effect_to_saved_slot(
            effect,
            offset,
            NativeSlotFrame {
                matrix: FRAME,
                record: FRAME,
                bone_hash: 8,
                resting_bone_frame: Some(FRAME),
            }
        ));
        assert_eq!(world.slot_occupant(1, SEAT), Some(RIDER));
        assert!(world.world_pose(4).is_none());
        assert_eq!(world.world_pose(effect).unwrap().position, [15., 5., 29.]);
    }
    assert_eq!(
        swarm::transition(
            effect,
            EffectCommand::Start {
                transition: 0,
                notify: false
            }
        ),
        1
    );
    assert_eq!(object_position(RIDER), [15., 3., 28.]);
    remove_object_from_manager(1);
    assert_eq!(destroy_saved(1)?, Some(true));
    assert_eq!(destroy_saved(1)?, None);
    assert_eq!(parent_id(RIDER), 0);
    assert_eq!(parent_id(3), RIDER);
    assert_eq!(object_position(RIDER), local);
    assert_eq!(object_position(3), [5., 2., 8.]);
    assert_eq!(parent_id(4), 0);
    assert_eq!(object_position(4), [0.; 3]);
    assert_eq!(parent_id(effect), 0);
    assert_eq!(object_position(effect), offset.position);
    assert_eq!(swarm::has_started(effect), 1);
    assert_eq!(
        crate::simulator_table::with(handle, |tables| tables.published_objects()),
        Some(vec![RIDER])
    );
    {
        let readers = READERS.lock().unwrap();
        let reader = readers.active.as_ref().unwrap();
        assert!(reader.world.handle_for_guid(1).is_none());
        assert!(!reader.unmanaged.contains_key(&1));
        // No pose is set, so the children keep the place they had.
        for id in [RIDER, 3] {
            assert_eq!(reader.locations[&id], place);
        }
        assert!(reader.world.world_pose(4).is_some());
        assert_eq!(reader.world.slot_occupant(1, SEAT), None);
        assert_eq!(reader.world.slot_occupant(RIDER, SEAT), Some(3));
        let child = reader
            .world
            .get(reader.world.handle_for_guid(effect).unwrap())
            .unwrap();
        assert_eq!(child.transform.unwrap().rotation, offset.rotation);
    }
    crate::object_factory::destroy(effect);
    assert_eq!(swarm::has_started(effect), 0);
    assert!(mounted.unsupported_calls()?.is_empty());
    Ok(())
}

#[test]
fn detach_updates_script_queries_and_removes_inherited_state() -> anyhow::Result<()> {
    let _fixture = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut world = NativeObjects::from_saved_with_slots(
        [
            object(1, None),
            object(RIDER, Some(1)),
            object(3, Some(RIDER)),
        ],
        [((1, SEAT), FRAME), ((RIDER, SEAT), FRAME)],
    )?;
    for id in [RIDER, 3] {
        world.restore_appearance(id, Appearance::from_catalog(true, true));
        assert!(world.restore_snow_reasons(id, Some(false), true));
    }
    let locations = [RIDER, 3]
        .into_iter()
        .map(|id| {
            (
                id,
                SavedPlacedLocation {
                    lot: 17,
                    level: 2,
                    room: Some(4),
                },
            )
        })
        .collect();
    let mount = SavedNativeReader::mount(
        world,
        [],
        vec![],
        42,
        vec![],
        locations,
        #[cfg(native_stubs)]
        None,
    )?;
    assert_eq!(parent_id(RIDER), 1);
    #[cfg(native_stubs)]
    {
        assert_eq!(
            super::super::component_queries::contained_object(1, SEAT),
            RIDER
        );
        let readers = READERS.lock().unwrap();
        let world = &readers.active.as_ref().unwrap().world;
        assert_eq!(super::child_words(world, 1, SEAT), [3, 0x8000_0001]);
    }
    #[cfg(native_stubs)]
    #[allow(unsafe_code)]
    {
        use crate::native::safearray;
        let array = super::native_children(1, SEAT);
        assert!(!array.is_null());
        // SAFETY: This caller owns the returned SAFEARRAY until destruction.
        let children = unsafe { safearray::read::<u64>(array) };
        unsafe { safearray::destroy(array) };
        assert_eq!(children, Some(Some(vec![RIDER])));
        assert!(super::native_children(1, 0).is_null());
    }
    assert_eq!(detach_from_parent(RIDER), 1);
    assert_eq!(parent_id(RIDER), 0);
    assert_eq!(parent_id(3), RIDER);
    assert_eq!(detach_from_parent(1), 0);
    assert_eq!(detach_from_parent(RIDER), 0);
    #[cfg(native_stubs)]
    {
        assert_eq!(
            super::super::component_queries::contained_object(1, SEAT),
            0
        );
        assert!(super::children(1, SEAT).is_null());
        assert!(super::native_children(1, SEAT).is_null());
    }
    {
        let readers = READERS.lock().unwrap();
        let reader = readers.active.as_ref().unwrap();
        assert_eq!(reader.query_revision, 1);
        assert_eq!(
            reader.world.saved_world_transform(RIDER).unwrap().position,
            [12., 2., 23.]
        );
        for id in [RIDER, 3] {
            assert!(!reader.locations.contains_key(&id));
            assert_eq!(reader.world.snow_blocked(id), Some(false));
        }
    }
    assert!(mount.unsupported_calls()?.is_empty());
    Ok(())
}

#[test]
fn detached_owner_restores_its_own_lot_and_preserves_a_catalog_snow_block() -> anyhow::Result<()> {
    let _fixture = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut owner = object(2, Some(1));
    owner.group = 17;
    owner.location.as_mut().unwrap().level = 3;
    let mut world = NativeObjects::from_saved_with_slots(
        [object(1, None), owner, object(3, Some(2))],
        [((1, SEAT), FRAME), ((2, SEAT), FRAME)],
    )?;
    for id in [2, 3] {
        world.restore_appearance(id, Appearance::from_catalog(true, true));
        assert!(world.restore_snow_reasons(id, Some(id == 2), true));
    }
    let _mount = SavedNativeReader::mount(
        world,
        [],
        vec![],
        42,
        vec![super::super::SavedLotBinding {
            id: 17,
            editable: 1,
            reserved: 0,
        }],
        Default::default(),
        #[cfg(native_stubs)]
        None,
    )?;
    assert_eq!(detach_from_parent(2), 1);
    let readers = READERS.lock().unwrap();
    let reader = readers.active.as_ref().unwrap();
    for id in [2, 3] {
        let placed = &reader.locations[&id];
        assert_eq!((placed.lot, placed.level), (17, 3));
        assert_eq!(reader.world.snow_blocked(id), Some(true));
    }
    Ok(())
}

#[cfg(native_stubs)]
#[cfg(native_stubs)]
#[test]
#[ignore = "requires the installed vehicle catalog, slot table and rig"]
fn installed_catalog_vehicle_accepts_a_saved_passenger() -> anyhow::Result<()> {
    use super::super::{add_object_to_managers, stage_catalog_object};
    use crate::{object_factory, slots::attach_to_slot};
    use anyhow::Context;
    use oh_formats::{objd, types};
    let _fixture = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let world = NativeObjects::from_saved([object(RIDER, None)])?;
    let mounted =
        SavedNativeReader::mount(world, [], vec![], 42, vec![], Default::default(), None)?;
    let vehicle = oh_dbpf::Tgi {
        type_id: types::OBJD,
        group: 0,
        instance: 0xaa2,
    };
    let definition = object_factory::saved_or_catalog(vehicle)?.context("missing definition")?;
    let link = objd::parse(&definition)?
        .model_link
        .context("missing object key")?;
    let bytes = object_factory::saved_or_catalog(link)?.context("missing catalog key")?;
    let (model, _, animation) = object_factory::catalog_parts(&bytes, false, false, None)?;
    let slots = model
        .slots
        .flatten()
        .context("missing implicit slot table")?;
    let joint = crate::slots::read_slot_resource(slots, |bytes| {
        let table = oh_formats::lot::parse_slot_table(bytes)?;
        Ok(table
            .named_slot(0xa820_f8a7)
            .context("missing seat")?
            .bone_hash)
    })?;
    let rig = animation
        .animation_rig
        .flatten()
        .context("missing vehicle rig")?;
    let bytes = object_factory::saved_or_catalog(rig)?.context("missing skeleton")?;
    let frame = oh_world::native_objects::attachment::resting_bone_frame(
        &oh_formats::rig::parse(&bytes)?,
        joint,
    )
    .context("missing joint")?;
    let owner = stage_catalog_object(vehicle, model, animation)?.guid;
    assert_eq!(
        add_object_to_managers(owner, 42, [2., 3., 4.], [0., 0., 1.]),
        1
    );
    assert_eq!(attach_to_slot(RIDER, owner, 0xa820_f8a7, 1, 0), 0);
    assert_eq!(parent_id(RIDER), owner);
    let point = {
        let readers = READERS.lock().unwrap();
        let world = &readers.active.as_ref().unwrap().world;
        assert_eq!(world.slot_occupant(owner, 0xa820_f8a7), Some(RIDER));
        let expected = world.world_pose(owner).unwrap().transform_affine(frame);
        let point = world.world_pose(RIDER).unwrap().position;
        assert_eq!(point, expected.map(|row| row[3]));
        point
    };
    assert_eq!(detach_from_parent(RIDER), 1);
    assert_eq!(super::super::object_display_position(RIDER), point);
    assert!(mounted.unsupported_calls()?.is_empty());
    Ok(())
}

#[test]
#[ignore = "requires the installed bicycle slot table"]
fn installed_bicycle_seat_has_a_resolved_static_pose() -> anyhow::Result<()> {
    use anyhow::Context;
    use oh_formats::lot;
    use oh_vfs::{GameInstall, Vfs};
    let root = std::env::var_os("OPENHOOD_GAME_DIR").context("missing OPENHOOD_GAME_DIR")?;
    let installation = GameInstall::discover(std::path::Path::new(&root))?;
    let vfs = Vfs::new(installation.sources().to_vec())?;
    let key = oh_dbpf::Tgi {
        type_id: lot::RSLT_TYPE,
        group: 0,
        instance: 0xe7a0_639c_d737_0b8b,
    };
    let slot = 0xa820_f8a7;
    let bytes = vfs.read(&vfs.get(&key).context("missing RSLT")?)?;
    let frame = lot::parse_slot_table(&bytes)?
        .static_placement_matrix(slot)
        .context("unresolved bicycle slot")?;
    let mut rider = object(RIDER, Some(1));
    rider
        .transform
        .as_mut()
        .unwrap()
        .parent
        .as_mut()
        .unwrap()
        .slot_hash = slot;
    let mut world =
        NativeObjects::from_saved_with_slots([object(1, None), rider], [((1, slot), frame)])?;
    let pose = world
        .saved_world_transform(RIDER)
        .context("missing rider pose")?;
    assert_eq!(world.detach_from_parent(RIDER), Some(true));
    assert_eq!(world.saved_world_transform(RIDER), Some(pose));
    Ok(())
}

#[cfg(native_stubs)]
#[test]
fn a_joint_on_a_sim_whose_model_is_still_building_keeps_its_frame() -> anyhow::Result<()> {
    use super::super::component_queries::SavedComponents;
    use crate::sim_models;
    let _fixture = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let _models = sim_models::SERIAL
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let world = NativeObjects::from_saved_with_slots(
        [object(RIDER, None), object(3, Some(RIDER))],
        [((RIDER, SEAT), FRAME)],
    )?;
    let mounted =
        SavedNativeReader::mount(world, [], vec![], 42, vec![], Default::default(), None)?;
    let _jobs = sim_models::begin(mounted.handle(), [RIDER]);
    let rig = |instance| oh_dbpf::Tgi {
        type_id: oh_formats::types::RIG,
        group: 0,
        instance,
    };
    let unsupported = {
        let mut readers = READERS.lock().unwrap();
        let reader = readers.active.as_mut().unwrap();
        let outfit = oh_dbpf::Tgi {
            type_id: oh_formats::types::SIMO,
            group: 0,
            instance: 5,
        };
        reader
            .components
            .insert(RIDER, SavedComponents::created_sim(outfit, true));
        reader.animation_rigs.insert(RIDER, (rig(1), false));
        let link = NativeParent {
            guid: RIDER,
            slot_hash: SEAT,
            flags: [1, 0],
        };
        let joint = super::attach::Joint::new(reader, link, 9).unwrap();
        reader.slot_joints.insert(3, joint);
        // A new rig forces the joint to sample the Sim pose again.
        reader.animation_rigs.insert(RIDER, (rig(2), false));
        super::advance(reader);
        assert!(reader.slot_joints.contains_key(&3));
        reader.unimplemented.clone()
    };
    sim_models::clear(mounted.handle());
    assert!(unsupported.is_empty(), "{unsupported:?}");
    Ok(())
}
