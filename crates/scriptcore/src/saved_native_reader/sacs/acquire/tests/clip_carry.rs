//! The installed clips that take a dish out of the hand of a Sim.
//!
//! The scripts drop their carry state machine before they play these clips
//! and fail when the dish is still in the hand afterwards.
use super::release::active;
use super::*;
use crate::saved_native_reader::{
    component_queries::{playback, SavedComponents},
    enter_sacs_state, sacs,
};
use anyhow::Context as _;
use oh_formats::{audio_layers::name_hash, lot, objd, types};
use oh_world::native_objects::{NativeParent, NativeTransform};

const DISH: u64 = HOST + 1;
const MICROWAVE: u64 = HOST + 2;
/// The slot of the hand the scripts look into, `ContainmentSlot_RightHand`.
const HAND: u32 = 0x5cd3_0aaf;

/// Slots and rig of an installed object, by the end of its script class.
fn model_of(class: &str) -> Result<(Tgi, Tgi)> {
    let vfs = crate::resources::player_vfs()?;
    let read = |key: &Tgi| vfs.get(key).map(|entry| vfs.read(&entry)).transpose();
    for entry in vfs.iter_type(types::OBJK) {
        let object = vfs.read(&entry)?;
        if !objd::parse_objk_script_class(&object)?.is_some_and(|name| name.ends_with(class)) {
            continue;
        }
        let Some(visual) = objd::parse_objk(&object)? else {
            continue;
        };
        let Some(visual) = read(&visual)? else {
            continue;
        };
        let references = objd::parse_vpxy_references(&visual)?;
        let find = |kind| {
            let mut keys = references.iter().map(|reference| reference.key);
            keys.find(|key| key.type_id == kind)
        };
        if let (Some(slots), Some(rig)) = (find(lot::RSLT_TYPE), find(types::RIG)) {
            return Ok((slots, rig));
        }
    }
    anyhow::bail!("no installed {class} has slots and a rig")
}

fn holder() -> Option<NativeParent> {
    crate::saved_native_reader::parent_attachment(DISH).flatten()
}

#[test]
#[ignore = "requires the installed JAZZ and animation packages"]
fn installed_microwave_clips_leave_no_dish_in_the_hand() -> Result<()> {
    let _guard = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let world = mount()?;
    let (slots, rig) = model_of("Appliances.Microwave")?;
    let outfit = Tgi {
        type_id: types::SIMO,
        group: 0,
        instance: crate::clip_ids::name_hash(b"YmDeath"),
    };
    active(|reader| {
        let host = reader.world.handle_for_guid(HOST).unwrap();
        let host = reader.world.get(host).unwrap().clone();
        let object = |guid, position, parent| {
            let mut object = host.clone();
            object.guid = guid;
            object.spatial.slots = guid != DISH;
            object.slot_resource = (guid == MICROWAVE).then_some(slots);
            object.destination_frame = Some(Default::default());
            object.transform = Some(NativeTransform {
                position,
                rotation: [0., 0., 0., 1.],
                parent,
            });
            object
        };
        let hand = NativeParent {
            guid: HOST,
            slot_hash: HAND,
            flags: [1, 0],
        };
        let frame = [[1., 0., 0., 0.], [0., 1., 0., 1.], [0., 0., 1., 0.]];
        reader.world = NativeObjects::from_saved_with_slots(
            [
                object(HOST, [0.; 3], None),
                object(DISH, [0.; 3], Some(hand)),
                object(MICROWAVE, [0., 1., 1.], None),
            ],
            [((HOST, HAND), frame)],
        )?;
        let sim = SavedComponents::catalog_sim(outfit, true);
        reader.components.insert(HOST, sim);
        for guid in [DISH, MICROWAVE] {
            let object = SavedComponents::created_object(true);
            reader.components.insert(guid, object);
        }
        reader.animation_rigs.insert(MICROWAVE, (rig, false));
        Ok::<_, anyhow::Error>(())
    })?;
    assert_eq!(holder().map(|link| link.guid), Some(HOST));

    let graph = Tgi {
        type_id: GRAPH_TYPE,
        group: 0,
        instance: crate::clip_ids::name_hash(b"MicrowaveSim"),
    };
    let vfs = crate::resources::player_vfs()?;
    let entry = vfs.get(&graph).context("the graph is not installed")?;
    let definitions = Arc::new(parse_graph_definitions(&vfs.read(&entry)?)?);
    let handle = acquire_driver_with(MICROWAVE, graph, -2, |_| Ok(Some(definitions)));
    let x = name_hash("x");
    with_driver(handle, |driver| {
        for (role, guid) in [("Microwave", MICROWAVE), ("Plate", DISH), ("x", HOST)] {
            assert!(driver.has_actor(name_hash(role)), "no role {role}");
            driver.set_actor(name_hash(role), guid);
        }
        driver.update_event_filter(0, 5, 0x4220_7261, 1);
    });
    // What the script asks for, in its order.
    enter_sacs_state(handle, x, name_hash("Enter - Holding Plate"));
    let mut seconds = 0.;
    for state in ["Start Microwave", "Exit - Hands Empty"] {
        let target = name_hash(state);
        assert_eq!(sacs::request_state(handle, x, target, 0x40, 0, 0, 0), 0);
        let arrived = (0..900).find(|_| {
            sacs::update_sacs();
            playback::advance(1. / 30., 1. / 30.);
            seconds += 1. / 30.;
            with_driver(handle, |driver| driver.waiting_script())
                .flatten()
                .is_some_and(|place| {
                    let actor = &place.actors[0];
                    actor.current == target && actor.clips == 0
                })
        });
        assert!(arrived.is_some(), "{state} never ends");
        eprintln!("{state} after {seconds} s: {:?}", holder());
    }
    // The next interaction looks for the dish in this slot.
    let shelf = NativeParent {
        guid: MICROWAVE,
        slot_hash: name_hash("ContainmentSlot_0"),
        flags: [1, 0],
    };
    assert_eq!(holder(), Some(shelf));
    let occupant = |guid, slot| active(|reader| reader.world.slot_occupant(guid, slot));
    assert_eq!(occupant(MICROWAVE, shelf.slot_hash), Some(DISH));
    assert_eq!(occupant(HOST, HAND), None);
    assert!(world.unsupported_calls()?.is_empty());
    Ok(())
}
