//! Clips attach the objects of a driver's roles to bones and destroy its props.

use super::release::*;
use super::*;
use crate::saved_native_reader::{self as reader, component_queries, look_target, sacs};
use oh_dbpf::{Package, PackageWriter};
use oh_formats::{lot::RSLT_TYPE, types};
use oh_world::native_objects::{NativeParent, NativeTransform};

const ITEM: u64 = HOST + 1;
const SHELF: u64 = HOST + 2;
/// Bone 3 of the fixture rig has the containment slot 10, bone 2 has no slot
/// that takes an object. Their places in the model follow.
const HELD: u32 = 3;
const BARE: u32 = 2;
const SLOT: u32 = 10;
const HELD_AT: [f32; 3] = [1., 1.5, 0.];
const BARE_AT: [f32; 3] = [0., 1., 0.];

const PARENT: u32 = 1;
const UNPARENT: u32 = 2;
const DESTROY: u32 = 9;
const DISABLED: u32 = 0x1000;
const RESTORE: u32 = 0x2000;
const OCCUPY: u32 = 0x4000;

/// The data of a parent event that puts the item half a metre from a bone.
fn to_bone(bone: u32) -> [u32; 20] {
    let mut data = [CUP, SOURCE, bone, 0].to_vec();
    let rows = [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.], [0.5, 0., 0.25]];
    for (row, [x, y, z]) in rows.into_iter().enumerate() {
        let w = if row == 3 { 1f32 } else { 0. };
        data.extend([x, y, z, w].map(f32::to_bits));
    }
    data.try_into().unwrap()
}

macro_rules! stage {
    ($handle:ident, $events:expr) => {
        let _guard = TEST_WORLD
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let _world = mount()?;
        let _resources = package($events)?;
        let $handle = acquire_on_host();
        place($handle)?;
    };
}

/// State 2 plays the clip with these events.
fn package(
    events: &[(u32, u32, f32, &[u32])],
) -> Result<crate::save_resource_scope::SavedWorldMount> {
    let mut writer = PackageWriter::new();
    let bytes = component_queries::playback::fixture_clip_with_table(5, 0.125, events);
    writer.add(clip(2), &bytes, false)?;
    writer.add(rig(), &look_target::fixture_rig(), false)?;
    writer.add(slots(), &look_target::fixture_slots(0), false)?;
    let package = Package::from_bytes(writer.finish()?)?;
    crate::save_resource_scope::mount_saved_world(package.into(), None, None)
}

fn rig() -> Tgi {
    Tgi {
        type_id: types::RIG,
        ..clip(1)
    }
}

fn slots() -> Tgi {
    Tgi {
        type_id: RSLT_TYPE,
        ..clip(1)
    }
}

/// The host and a shelf ten metres away have the fixture's bones, the item
/// stands on the floor.
fn place(handle: u32) -> Result<()> {
    active(|reader| {
        let host = reader.world.handle_for_guid(HOST).unwrap();
        let host = reader.world.get(host).unwrap().clone();
        let object = |guid, position| {
            let mut object = host.clone();
            object.guid = guid;
            object.spatial.slots = guid != ITEM;
            object.slot_resource = (guid != ITEM).then(slots);
            object.destination_frame = Some(Default::default());
            object.transform = Some(NativeTransform {
                position,
                rotation: [0., 0., 0., 1.],
                parent: None,
            });
            object
        };
        reader.world = NativeObjects::from_saved([
            object(HOST, [0.; 3]),
            object(ITEM, [4., 0., 4.]),
            object(SHELF, [10., 0., 0.]),
        ])?;
        let item = component_queries::SavedComponents::created_object(true);
        reader.components.insert(ITEM, item);
        for guid in [HOST, SHELF] {
            reader.animation_rigs.insert(guid, (rig(), false));
        }
        Ok::<_, anyhow::Error>(())
    })?;
    with_driver(handle, |driver| driver.set_actor(CUP, ITEM));
    Ok(())
}

fn enter(handle: u32) {
    sacs::enter_sacs_state(handle, SOURCE, 2);
    sacs::update_sacs();
}

fn play(seconds: f32) {
    assert!(component_queries::playback::advance(seconds, seconds));
}

fn link() -> Option<NativeParent> {
    reader::parent_attachment(ITEM).flatten()
}

fn holder(object: u64) -> Option<u64> {
    active(|reader| reader.world.slot_occupant(object, SLOT))
}

fn position() -> [f32; 3] {
    active(|reader| reader.world.world_pose(ITEM).unwrap().position)
}

fn unsupported() -> Vec<&'static str> {
    active(|reader| reader.unimplemented.keys().copied().collect())
}

#[test]
fn a_clip_puts_an_object_in_a_hand_and_back_on_the_floor() -> Result<()> {
    stage!(
        handle,
        &[
            (PARENT | OCCUPY | RESTORE, 1, 0., &to_bone(HELD)),
            (UNPARENT | RESTORE, 2, 0.25, &[CUP]),
        ]
    );
    enter(handle);
    // A script finds the object in the slot of the hand.
    let held = NativeParent {
        guid: HOST,
        slot_hash: SLOT,
        flags: [1, 0],
    };
    assert_eq!(link(), Some(held));
    assert_eq!(holder(HOST), Some(ITEM));
    let [x, y, z] = HELD_AT;
    assert_eq!(position(), [x + 0.5, y, z + 0.25]);
    play(0.125);
    assert_eq!(link(), Some(held));
    play(0.125);
    assert_eq!(link(), None);
    assert_eq!(holder(HOST), None);
    assert_eq!(position(), [4., 0., 4.]);
    assert_eq!(unsupported(), [""; 0]);
    Ok(())
}

#[test]
fn an_object_returns_to_the_slot_it_came_from() -> Result<()> {
    stage!(
        handle,
        &[
            (PARENT | RESTORE, 1, 0., &to_bone(BARE)),
            (UNPARENT | RESTORE, 2, 0.25, &[CUP]),
        ]
    );
    assert_eq!(
        reader::slot_links::attach_to_slot(ITEM, SHELF, SLOT, 1, 0),
        0
    );
    let shelved = (link(), position());
    enter(handle);
    let bare = NativeParent {
        guid: HOST,
        slot_hash: BARE,
        flags: [0, 1],
    };
    assert_eq!(link(), Some(bare));
    assert_eq!(holder(SHELF), None);
    let [x, y, z] = BARE_AT;
    assert_eq!(position(), [x + 0.5, y, z + 0.25]);
    play(0.25);
    assert_eq!((link(), position()), shelved);
    assert_eq!(holder(SHELF), Some(ITEM));
    // The link was spent, so another release has nothing to undo.
    sacs::enter_sacs_state(handle, SOURCE, IDLE);
    sacs::update_sacs();
    assert_eq!((link(), position()), shelved);
    assert_eq!(unsupported(), [""; 0]);
    Ok(())
}

#[test]
fn a_bone_without_a_slot_takes_only_what_does_not_occupy_it() -> Result<()> {
    stage!(handle, &[(PARENT | OCCUPY, 1, 0., &to_bone(BARE))]);
    enter(handle);
    assert_eq!(link(), None);
    assert_eq!(unsupported(), [""; 0]);
    Ok(())
}

#[test]
fn a_disabled_event_and_a_role_without_an_object_do_nothing() -> Result<()> {
    let mut stranger = to_bone(HELD);
    stranger[0] = 99;
    stage!(
        handle,
        &[
            (PARENT | DISABLED, 1, 0., &to_bone(HELD)),
            (PARENT, 2, 0., &stranger),
            (UNPARENT | RESTORE, 3, 0., &[CUP]),
        ]
    );
    enter(handle);
    play(60.);
    assert_eq!(link(), None);
    assert_eq!(position(), [4., 0., 4.]);
    assert_eq!(unsupported(), [""; 0]);
    Ok(())
}

#[test]
fn a_mirrored_clip_uses_the_opposite_bone() -> Result<()> {
    use crate::saved_sacs::{ActiveClip, Listener, TrackChange};
    stage!(handle, &[(PARENT, 1, 0., &to_bone(HELD))]);
    active(|reader| {
        let change = TrackChange::Play {
            object: HOST,
            priority: 1,
            clip: clip(2),
            speed: 1.,
            flags: 1,
            ticket: Arc::new(ActiveClip {
                mirrored: true,
                ..ActiveClip::default()
            }),
        };
        let host = reader.components.get_mut(&HOST).unwrap();
        assert!(host.apply_sacs(change, Listener::Live(handle)).is_ok());
    });
    play(0.125);
    assert_eq!(link().map(|link| link.slot_hash), Some(BARE));
    let [x, y, z] = BARE_AT;
    assert_eq!(position(), [x - 0.5, y, z + 0.25]);
    assert_eq!(unsupported(), [""; 0]);
    Ok(())
}

#[test]
fn a_clip_stopped_with_its_driver_still_attaches() -> Result<()> {
    stage!(handle, &[(PARENT, 1, 0.5, &to_bone(HELD))]);
    enter(handle);
    assert_eq!(link(), None);
    // The stop drops the driver, whose roles the event still needs.
    assert_eq!(reader::stop_all_animation(HOST), 0);
    assert_eq!(link().map(|link| link.slot_hash), Some(SLOT));
    assert_eq!(unsupported(), [""; 0]);
    Ok(())
}

#[test]
fn a_prop_of_the_driver_does_not_occupy_the_hand() -> Result<()> {
    stage!(handle, &[(PARENT | OCCUPY, 1, 0., &to_bone(HELD))]);
    with_driver(handle, |driver| driver.own_role(CUP));
    enter(handle);
    assert_eq!(link().map(|link| link.flags), Some([0, 0]));
    assert_eq!(holder(HOST), None);
    assert_eq!(unsupported(), [""; 0]);
    Ok(())
}

#[test]
fn a_clip_destroys_only_the_props_of_its_own_driver() -> Result<()> {
    stage!(handle, &[(DESTROY, 1, 0.25, &[CUP])]);
    enter(handle);
    play(60.);
    // A script bound this object, so the driver leaves it alone.
    assert_eq!(reader::object_is_valid(ITEM), 1);
    assert_eq!(unsupported(), [""; 0]);
    Ok(())
}

#[test]
fn a_destroyed_prop_leaves_its_role_empty() -> Result<()> {
    stage!(handle, &[(DESTROY, 1, 0.25, &[CUP])]);
    // Any object created in this world will do for a prop.
    let item = reader::swarm::create(Some("fixture".into()));
    with_driver(handle, |driver| {
        driver.set_actor(CUP, item);
        driver.own_role(CUP);
    });
    enter(handle);
    assert_eq!(reader::object_is_valid(item), 1);
    play(0.25);
    assert_eq!(reader::object_is_valid(item), 0);
    let left = with_driver(handle, |driver| {
        (driver.role_object(CUP), driver.owns_role(CUP))
    });
    assert_eq!(left, Some((None, true)));
    // Nothing is left for the end of the driver to destroy again.
    close(handle);
    play(60.);
    play(60.);
    sacs::update_sacs();
    assert!(!driver_lives(handle));
    assert_eq!(unsupported(), [""; 0]);
    Ok(())
}
