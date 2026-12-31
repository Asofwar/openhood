//! Clips attach the objects of a driver's roles to bones and destroy its props, and objects
//! sound at the events of clips.

use super::release::*;
use super::*;
use crate::saved_native_reader::{self as reader, component_queries, look_target, sacs};
use crate::saved_sacs::{ClipAction, ClipEvent};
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
const SOUND: u32 = 3;
const EFFECT: u32 = 5;
const DESTROY: u32 = 9;
const STOP_EFFECT: u32 = 10;
/// The name an effect is kept under.
const SPARKS: u32 = 77;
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
        stage!($handle, $events, |_: &mut GraphDefinitions| {});
    };
    ($handle:ident, $events:expr, $graph:expr) => {
        let _guard = TEST_WORLD
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let _world = mount()?;
        let _resources = package($events)?;
        let mut graph = graph_with_exit();
        $graph(Arc::get_mut(&mut graph).unwrap());
        let $handle = acquire_graph_on_host(graph);
        place($handle)?;
    };
}

/// State 2 plays the clip with these events.
fn package(
    events: &[(u32, u32, f32, &[u32])],
) -> Result<crate::save_resource_scope::SavedWorldMount> {
    let bytes = component_queries::playback::fixture_clip_with_table(5, 0.125, events);
    package_of(&bytes)
}

fn package_of(bytes: &[u8]) -> Result<crate::save_resource_scope::SavedWorldMount> {
    let mut writer = PackageWriter::new();
    writer.add(clip(2), bytes, false)?;
    writer.add(rig(), &look_target::fixture_rig(), false)?;
    writer.add(
        unpaired_rig(),
        &without_pair(look_target::fixture_rig()),
        false,
    )?;
    let mut raised = look_target::fixture_rig();
    // The height of the first bone follows three counts and its X.
    raised[16..20].copy_from_slice(&3f32.to_le_bytes());
    writer.add(raised_rig(), &raised, false)?;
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

/// The same bones, of which the last one names no opposite.
fn unpaired_rig() -> Tgi {
    Tgi {
        type_id: types::RIG,
        ..clip(2)
    }
}

/// The same bones with [`BARE`] two metres higher.
fn raised_rig() -> Tgi {
    Tgi {
        type_id: types::RIG,
        ..clip(3)
    }
}

fn without_pair(mut rig: Vec<u8>) -> Vec<u8> {
    // The last bone ends with four words, the first of them its opposite,
    // and the table of chains is an empty count.
    let end = rig.len() - 20;
    rig[end..end + 4].fill(0xff);
    rig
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
            object.audio = true;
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

/// The body of an object in a slot stands on the slot's own frame, not where
/// the bone shows it, also when the two objects are of different groups.
#[test]
fn a_clip_leaves_the_body_on_the_frame_of_the_slot() -> Result<()> {
    use reader::sight::{self, bridge};
    stage!(handle, &[(PARENT | OCCUPY, 1, 0., &to_bone(HELD))]);
    active(|reader| {
        let item = reader.world.handle_for_guid(ITEM).unwrap();
        let mut item = reader.world.get(item).unwrap().clone();
        let host = reader.world.handle_for_guid(HOST).unwrap();
        let host = reader.world.get(host).unwrap().clone();
        item.group = host.group + 1;
        item.spatial.model = true;
        item.spatial.query_visible = true;
        reader.world = NativeObjects::from_saved([host, item])?;
        Ok::<_, anyhow::Error>(())
    })?;
    enter(handle);
    active(|reader| {
        assert_eq!(sight::chain_gap(reader, ITEM), None);
        let body = bridge::ray_state(reader, ITEM).unwrap();
        // The slot turns the offset by a quarter.
        assert_eq!(body.position, [4. - 0.25, 2., 1. + 0.5]);
        assert_ne!(
            body.position,
            reader.world.world_pose(ITEM).unwrap().position
        );
        // A query far away leaves the object out for certain.
        let reach = bridge::unshaped_reach(reader, ITEM);
        assert_eq!(reach.in_range([90., 0., 90.], 1.), Some(false));
    });
    Ok(())
}

/// A script that asks for a slot of the held object gets it at the static
/// place of the object, as it does for the object itself.
#[test]
fn a_slot_of_a_held_object_stands_on_the_static_frame() -> Result<()> {
    stage!(handle, &[(PARENT | OCCUPY, 1, 0., &to_bone(HELD))]);
    active(|reader| {
        let copy = |guid| {
            let handle = reader.world.handle_for_guid(guid).unwrap();
            reader.world.get(handle).unwrap().clone()
        };
        let (host, mut item) = (copy(HOST), copy(ITEM));
        item.spatial.slots = true;
        item.slot_resource = Some(slots());
        reader.world = NativeObjects::from_saved([host, item])?;
        Ok::<_, anyhow::Error>(())
    })?;
    enter(handle);
    let body = reader::object_position(ITEM);
    assert_eq!(body, [3.75, 2., 1.5]);
    assert_ne!(position(), body);
    // The slot of the hand turns the item a quarter, and the slot of the
    // item is at (4, 2, 1) in its axes.
    let place = [body[0] - 1., body[1] + 2., body[2] + 4.];
    let matrix = crate::slots::slot_matrix(ITEM, SLOT);
    let origin: Vec<_> = matrix[48..60]
        .chunks_exact(4)
        .map(|bytes| f32::from_le_bytes(bytes.try_into().unwrap()))
        .collect();
    let point = crate::slots::slot_position(ITEM, SLOT, 0, 0);
    assert_eq!(origin, point);
    // The turn of the slot rounds in the last place.
    let near = point.iter().zip(place).all(|(a, b)| (a - b).abs() < 1e-5);
    assert!(near, "{point:?} {place:?}");
    assert_eq!(unsupported(), [""; 0]);
    Ok(())
}

#[test]
fn the_body_of_an_object_on_a_bare_bone_stands_on_the_resting_bone() -> Result<()> {
    stage!(handle, &[(PARENT, 1, 0., &to_bone(BARE))]);
    enter(handle);
    let place = |frame: [[f32; 4]; 3]| frame.map(|row| row[3]);
    let record = || active(|reader| reader.world.record_frame(ITEM).map(place));
    assert_eq!(record(), Some(BARE_AT));
    // A script that names the bone itself gets the frame of its slot.
    let local = |bone| NativeTransform {
        position: [0.; 3],
        rotation: [0., 0., 0., 1.],
        parent: Some(NativeParent {
            guid: SHELF,
            slot_hash: bone,
            flags: [0, 1],
        }),
    };
    for (bone, at) in [(HELD, [4., 2., 1.]), (BARE, BARE_AT)] {
        assert_eq!(reader::slot_links::attach_bone(ITEM, local(bone), false), 0);
        assert_eq!(record(), Some(at));
    }
    Ok(())
}

/// A Sim that turns and walks takes the body of what it holds along, still on
/// the frame of the slot. The released object stands where its body was.
#[test]
fn a_walking_sim_carries_the_body_of_the_object_in_its_hand() -> Result<()> {
    use reader::sight::{self, bridge};
    stage!(
        handle,
        &[
            (PARENT | OCCUPY, 1, 0., &to_bone(HELD)),
            (UNPARENT, 2, 0.25, &[CUP]),
        ]
    );
    active(|reader| {
        let copy = |guid| {
            let handle = reader.world.handle_for_guid(guid).unwrap();
            reader.world.get(handle).unwrap().clone()
        };
        let (mut host, mut item) = (copy(HOST), copy(ITEM));
        (host.spatial.sim, host.spatial.steering) = (true, true);
        (item.spatial.model, item.spatial.query_visible) = (true, true);
        reader.world = NativeObjects::from_saved([host, item])?;
        Ok::<_, anyhow::Error>(())
    })?;
    let body = || {
        active(|reader| {
            assert_eq!(sight::chain_gap(reader, ITEM), None);
            bridge::ray_state(reader, ITEM).unwrap().position
        })
    };
    enter(handle);
    assert_eq!(body(), [3.75, 2., 1.5]);
    active(|reader| {
        let step = reader
            .world
            .set_route_pose(HOST, [20., 0., 30.], [0., 1., 0., 0.], |_, _| None);
        assert_eq!(step, Some(true));
    });
    assert_eq!(body(), [16.25, 2., 28.5]);
    play(0.25);
    assert_eq!(link(), None);
    assert_eq!(active(|reader| reader.world.record_frame(ITEM)), None);
    assert_eq!((body(), position()), ([16.25, 2., 28.5], [16.25, 2., 28.5]));
    Ok(())
}

#[test]
fn a_new_rig_gives_the_body_on_a_bare_bone_its_new_place() -> Result<()> {
    stage!(handle, &[(PARENT, 1, 0., &to_bone(BARE))]);
    enter(handle);
    let height = || active(|reader| reader.world.record_frame(ITEM).map(|frame| frame[1][3]));
    assert_eq!(height(), Some(1.));
    active(|reader| {
        let host = component_queries::SavedComponents::created_object(true);
        reader.components.entry(HOST).or_insert(host);
    });
    assert_eq!(reader::slot_links::set_rig(HOST, raised_rig()), 0);
    assert_eq!(height(), Some(3.));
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

/// A name in the events of a clip that is no role of the graph.
const PLATE: u32 = 99;
/// A role of the graph that no object was ever set for.
const VACANT: u32 = 98;
const OTHER: u32 = 97;
/// The hashes of `NamespaceMap0From`, `NamespaceMap0To` and of the third pair,
/// `NamespaceMap2From` and `NamespaceMap2To`.
const NAME_PAIRS: [[u32; 2]; 2] = [[0xdc15_1bb4, 0x9233_9a8f], [0xeb04_37aa, 0xa638_37e5]];

/// The clip of state 2 calls the item a plate.
fn plate_to_bone(bone: u32) -> [u32; 20] {
    let mut data = to_bone(bone);
    data[0] = PLATE;
    data
}

/// The clip of state 2 and a name, as the table of the graph has them.
fn table_key(name: u32) -> (u32, u32) {
    (clip(2).instance as u32, name)
}

#[test]
fn a_graph_gives_the_names_of_a_clip_their_roles() -> Result<()> {
    stage!(
        handle,
        &[
            (PARENT | OCCUPY | RESTORE, 1, 0., &plate_to_bone(HELD)),
            (UNPARENT | RESTORE, 2, 0.25, &[PLATE]),
        ],
        |graph: &mut GraphDefinitions| {
            graph.clip_names = [(table_key(PLATE), CUP)].into();
        }
    );
    enter(handle);
    assert_eq!(holder(HOST), Some(ITEM));
    play(0.25);
    assert_eq!((holder(HOST), link()), (None, None));
    assert_eq!(unsupported(), [""; 0]);
    Ok(())
}

#[test]
fn a_name_of_a_role_that_means_another_role_moves_only_that_one() -> Result<()> {
    stage!(
        handle,
        &[(PARENT, 1, 0., &to_bone(HELD))],
        |graph: &mut GraphDefinitions| {
            graph.actors.insert(OTHER);
            graph.clip_names = [(table_key(CUP), OTHER)].into();
        }
    );
    // The clip says the name of the item's role and means the shelf.
    with_driver(handle, |driver| driver.set_actor(OTHER, SHELF));
    enter(handle);
    assert_eq!(link(), None);
    assert_eq!(position(), [4., 0., 4.]);
    let moved = reader::parent_attachment(SHELF).flatten();
    assert_eq!(moved.map(|link| link.guid), Some(HOST));
    assert_eq!(unsupported(), [""; 0]);
    Ok(())
}

#[test]
fn a_graph_names_the_prop_a_clip_destroys() -> Result<()> {
    stage!(
        handle,
        &[(DESTROY, 1, 0., &[PLATE])],
        |graph: &mut GraphDefinitions| {
            graph.clip_names = [(table_key(PLATE), CUP)].into();
        }
    );
    let prop = reader::swarm::create(Some("fixture".into()));
    with_driver(handle, |driver| {
        driver.set_actor(CUP, prop);
        driver.own_role(CUP);
    });
    enter(handle);
    assert_eq!(reader::object_is_valid(prop), 0);
    assert_eq!(unsupported(), [""; 0]);
    Ok(())
}

#[test]
fn a_graph_names_an_effect_and_its_carrier() -> Result<()> {
    let mut data = sparks(HELD);
    (data[2], data[3]) = (PLATE, OTHER);
    stage!(
        handle,
        &[(EFFECT, 1, 0., &data), (STOP_EFFECT, 2, 0.25, &[PLATE, 0])],
        |graph: &mut GraphDefinitions| {
            graph.clip_names = [(table_key(PLATE), CUP), (table_key(OTHER), SOURCE)].into();
        }
    );
    // The role of the effect has one already, so it starts that one.
    let effect = reader::swarm::create(Some("fixture".into()));
    with_driver(handle, |driver| driver.set_actor(CUP, effect));
    enter(handle);
    assert!(started(effect));
    let link = reader::parent_attachment(effect).flatten();
    assert_eq!(link.map(|link| link.guid), Some(HOST));
    play(0.25);
    assert!(!started(effect));
    assert_eq!(unsupported(), [""; 0]);
    Ok(())
}

#[test]
fn a_graph_can_have_a_clip_by_its_source() -> Result<()> {
    let source = (oh_formats::audio_layers::name_hash("ma"), PLATE);
    // The key of the clip comes first, even when its row says nothing of use.
    for (rows, held) in [
        (vec![(source, CUP)], Some(HOST)),
        (vec![(source, CUP), (table_key(98), CUP)], None),
    ] {
        stage!(
            handle,
            &[(PARENT, 1, 0., &plate_to_bone(HELD))],
            |graph: &mut GraphDefinitions| graph.clip_names = rows.into_iter().collect()
        );
        enter(handle);
        assert_eq!(link().map(|link| link.guid), held);
    }
    Ok(())
}

#[test]
fn the_names_of_another_clip_mean_nothing() -> Result<()> {
    stage!(
        handle,
        &[(PARENT, 1, 0., &plate_to_bone(HELD))],
        |graph: &mut GraphDefinitions| {
            graph.clip_names = [((1, PLATE), CUP)].into();
        }
    );
    enter(handle);
    assert_eq!(link(), None);
    Ok(())
}

#[test]
fn a_vacant_role_leaves_a_name_to_the_role_called_so() -> Result<()> {
    stage!(
        handle,
        &[(PARENT, 1, 0., &to_bone(HELD))],
        |graph: &mut GraphDefinitions| {
            graph.actors.insert(VACANT);
            graph.clip_names = [(table_key(CUP), VACANT)].into();
        }
    );
    enter(handle);
    assert_eq!(link().map(|link| link.guid), Some(HOST));
    Ok(())
}

#[test]
fn a_graph_names_the_object_that_sounds() -> Result<()> {
    stage!(
        handle,
        &[(SOUND, 1, 0., &sound("shot"))],
        |graph: &mut GraphDefinitions| {
            // The hash of `object`.
            graph.clip_names = [(table_key(0xb61d_e6b4), CUP)].into();
        }
    );
    listen();
    enter(handle);
    assert_eq!(heard(), [Some(ITEM)]);
    Ok(())
}

#[test]
fn a_script_gives_a_name_its_role_by_parameters() -> Result<()> {
    let [[from, to], _] = NAME_PAIRS;
    stage!(
        handle,
        &[(PARENT, 1, 0., &plate_to_bone(HELD))],
        |graph: &mut GraphDefinitions| {
            // The name is the declared default, the role comes from a script.
            graph.parameters.extend([(from, PLATE), (to, 0)]);
        }
    );
    with_driver(handle, |driver| driver.set_param(to, CUP));
    enter(handle);
    assert_eq!(link().map(|link| link.guid), Some(HOST));
    Ok(())
}

#[test]
fn a_gap_ends_the_pairs_of_name_parameters() -> Result<()> {
    let [_, [from, to]] = NAME_PAIRS;
    stage!(
        handle,
        &[(PARENT, 1, 0., &plate_to_bone(HELD))],
        |graph: &mut GraphDefinitions| {
            graph.parameters.extend([(from, PLATE), (to, CUP)]);
        }
    );
    enter(handle);
    assert_eq!(link(), None);
    Ok(())
}

#[test]
fn the_table_of_a_graph_comes_before_the_parameters() -> Result<()> {
    let [[from, to], _] = NAME_PAIRS;
    stage!(
        handle,
        &[(PARENT, 1, 0., &plate_to_bone(HELD))],
        |graph: &mut GraphDefinitions| {
            graph.clip_names = [(table_key(PLATE), CUP)].into();
            graph.parameters.extend([(from, PLATE), (to, SOURCE)]);
        }
    );
    enter(handle);
    assert_eq!(link().map(|link| link.guid), Some(HOST));
    Ok(())
}

#[test]
fn a_mirrored_clip_uses_the_opposite_bone() -> Result<()> {
    stage!(handle, &[(PARENT, 1, 0., &to_bone(HELD))]);
    play_mirrored(handle);
    play(0.125);
    assert_eq!(link().map(|link| link.slot_hash), Some(BARE));
    let [x, y, z] = BARE_AT;
    assert_eq!(position(), [x - 0.5, y, z + 0.25]);
    // The clip is drawn on the side its item is attached to.
    let sample = active(|reader| reader.components[&HOST].samples().unwrap()[0]);
    assert_eq!((sample.clip_instance, sample.mirror), (clip(2).instance, 1));
    assert_eq!(unsupported(), [""; 0]);
    Ok(())
}

#[test]
fn a_mirrored_clip_skips_a_bone_without_an_opposite() -> Result<()> {
    stage!(
        handle,
        &[
            (PARENT | RESTORE, 1, 0., &to_bone(HELD)),
            (UNPARENT | RESTORE, 2, 0.25, &[CUP]),
        ]
    );
    active(|reader| reader.animation_rigs.insert(HOST, (unpaired_rig(), false)));
    assert_eq!(
        reader::slot_links::attach_to_slot(ITEM, SHELF, SLOT, 1, 0),
        0
    );
    let shelved = (link(), position());
    play_mirrored(handle);
    play(0.125);
    assert_eq!((link(), position()), shelved);
    // The skipped event kept no link, so there is nothing to restore.
    let kept = with_driver(handle, |driver| driver.take_link(CUP).is_some());
    assert_eq!(kept, Some(false));
    assert_eq!(unsupported(), [""; 0]);
    Ok(())
}

fn play_mirrored(handle: u32) {
    use crate::saved_sacs::{ActiveClip, Listener, TrackChange};
    active(|reader| {
        let change = TrackChange::Play {
            object: HOST,
            priority: 1,
            clip: clip(2),
            speed: 1.,
            turn: crate::saved_sacs::Turn::UnlessYielding,
            ticket: Arc::new(ActiveClip {
                mirrored: true,
                ..ActiveClip::default()
            }),
        };
        let host = reader.components.get_mut(&HOST).unwrap();
        assert!(host.apply_sacs(change, Listener::Live(handle)).is_ok());
    });
}

#[test]
fn the_last_clip_of_a_closed_driver_still_finds_its_roles() -> Result<()> {
    stage!(
        handle,
        &[
            (EFFECT, 1, 0., &sparks(HELD)),
            (PARENT, 2, 0.25, &to_bone(HELD)),
        ]
    );
    // The driver has no work left as soon as its state is entered.
    sacs::enter_sacs_state(handle, SOURCE, 2);
    close(handle);
    sacs::update_sacs();
    // No script reaches the driver any more.
    assert!(with_driver(handle, |_| ()).is_none());
    let sparks = effect().expect("an effect");
    assert!(started(sparks));
    assert_eq!(link(), None);
    play(0.125);
    sacs::update_sacs();
    play(0.125);
    assert_eq!(link().map(|link| link.slot_hash), Some(SLOT));
    play(60.);
    play(60.);
    sacs::update_sacs();
    assert!(!driver_lives(handle));
    assert_eq!(reader::object_is_valid(sparks), 0);
    // The item belongs to no driver and stays in the hand.
    assert_eq!(link().map(|link| link.slot_hash), Some(SLOT));
    assert_eq!(unsupported(), [""; 0]);
    Ok(())
}

#[test]
fn a_closed_driver_without_props_waits_for_the_roles_of_its_clip() -> Result<()> {
    stage!(handle, &[(PARENT, 1, 0.25, &to_bone(HELD))]);
    enter(handle);
    close(handle);
    sacs::update_sacs();
    play(0.25);
    assert_eq!(link().map(|link| link.slot_hash), Some(SLOT));
    play(60.);
    play(60.);
    sacs::update_sacs();
    assert!(!driver_lives(handle));
    assert_eq!(unsupported(), [""; 0]);
    Ok(())
}

/// A handler of an earlier event of the frame may let go of any driver.
#[test]
fn closing_a_driver_leaves_the_events_of_the_others_in_this_frame() -> Result<()> {
    stage!(handle, &[(PARENT, 1, 0.5, &to_bone(HELD))]);
    enter(handle);
    close(handle);
    sacs::update_sacs();
    // The last clip ends, and its event waits behind such a handler.
    let fired = active(|reader| {
        let host = reader.components.get_mut(&HOST).unwrap();
        for _ in 0..2 {
            host.animation_mut().unwrap().advance(60.);
        }
        host.take_clip_events(HOST)
    });
    let other = acquire_on_host();
    close(other);
    fired.into_iter().for_each(sacs::deliver_clip_event);
    assert_eq!(link().map(|link| link.slot_hash), Some(SLOT));
    sacs::update_sacs();
    assert!(!driver_lives(handle) && !driver_lives(other));
    assert_eq!(unsupported(), [""; 0]);
    Ok(())
}

/// The host becomes a Sim whose model is not there.
fn without_model(handle: u32) -> Result<()> {
    active(|reader| {
        let mut objects = Vec::new();
        for guid in [HOST, ITEM, SHELF] {
            let object = reader.world.handle_for_guid(guid).unwrap();
            let mut object = reader.world.get(object).unwrap().clone();
            object.spatial.sim = guid == HOST;
            objects.push(object);
        }
        reader.world = NativeObjects::from_saved(objects)?;
        let outfit = Tgi {
            type_id: types::SIMO,
            ..clip(1)
        };
        let sim = component_queries::SavedComponents::created_sim(outfit, true);
        reader.components.insert(HOST, sim);
        Ok::<_, anyhow::Error>(())
    })?;
    enter(handle);
    assert_eq!(link().map(|link| link.slot_hash), Some(SLOT));
    let [x, y, z] = HELD_AT;
    assert_eq!(position(), [x + 0.5, y, z + 0.25]);
    play(0.125);
    // The item waits for the pose, whatever the clip has shown so far.
    let waits = active(|reader| reader.slot_joints.get(&ITEM).map(|joint| joint.waits()));
    assert_eq!(waits, Some(true));
    assert_eq!(unsupported(), [""; 0]);
    Ok(())
}

#[test]
fn an_object_waits_at_the_resting_bone_for_the_model_of_a_sim() -> Result<()> {
    use crate::sim_models;
    stage!(handle, &[(PARENT, 1, 0., &to_bone(HELD))]);
    let _models = sim_models::SERIAL
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let world = active(|reader| reader.handle);
    let _jobs = sim_models::begin(world, [HOST]);
    let result = without_model(handle);
    sim_models::clear(world);
    result
}

#[test]
fn a_sim_whose_model_failed_still_takes_an_object() -> Result<()> {
    stage!(handle, &[(PARENT, 1, 0., &to_bone(HELD))]);
    without_model(handle)
}

#[test]
fn a_bone_the_rig_lacks_takes_nothing() -> Result<()> {
    stage!(handle, &[(PARENT, 1, 0., &to_bone(0x55))]);
    count_refusals();
    enter(handle);
    assert_eq!(link(), None);
    assert_eq!(position(), [4., 0., 4.]);
    assert_eq!(failures(), 0);
    assert_eq!(unsupported(), [""; 0]);
    Ok(())
}

/// Refusals only count in a world that is about to run.
fn count_refusals() {
    assert!(reader::begin_initialization(active(|reader| reader.handle)));
}

fn failures() -> usize {
    active(|reader| reader.clip_failures.len())
}

/// Gives the host a rig that is not in any package.
fn lose_rig() {
    let rig = Tgi {
        instance: 0x4d15,
        ..rig()
    };
    active(|reader| reader.animation_rigs.insert(HOST, (rig, false)));
}

#[test]
fn an_unreadable_rig_at_an_event_does_not_stop_the_session() -> Result<()> {
    stage!(handle, &[(PARENT, 1, 0., &to_bone(HELD))]);
    count_refusals();
    lose_rig();
    enter(handle);
    assert_eq!(link(), None);
    assert_eq!(failures(), 1);
    // The same clip fails again without another report.
    sacs::enter_sacs_state(handle, SOURCE, IDLE);
    enter(handle);
    assert_eq!(failures(), 1);
    assert_eq!(unsupported(), [""; 0]);
    Ok(())
}

#[test]
fn only_a_script_link_that_loses_its_rig_is_a_refusal() -> Result<()> {
    stage!(handle, &[(PARENT, 1, 0., &to_bone(HELD))]);
    count_refusals();
    enter(handle);
    assert_eq!(link().map(|link| link.guid), Some(HOST));
    let held = position();
    lose_rig();
    play(0.125);
    play(0.125);
    // The object keeps its last place in the hand.
    assert_eq!(position(), held);
    assert_eq!(failures(), 1);
    assert_eq!(unsupported(), [""; 0]);
    active(|reader| reader.animation_rigs.insert(HOST, (rig(), false)));
    let place = NativeTransform {
        position: [0.; 3],
        rotation: [0., 0., 0., 1.],
        parent: Some(NativeParent {
            guid: HOST,
            slot_hash: BARE,
            flags: [0, 1],
        }),
    };
    assert_eq!(reader::slot_links::attach_bone(ITEM, place, false), 0);
    lose_rig();
    play(0.125);
    assert_eq!(unsupported(), ["Slots_AttachToBoneWithOffsetImpl"]);
    Ok(())
}

/// A clip puts the item on `bone`, and a script asks for the same place.
fn a_script_takes_over(bone: u32, script: fn(NativeTransform) -> i32) -> Result<()> {
    stage!(handle, &[(PARENT, 1, 0., &to_bone(bone))]);
    count_refusals();
    enter(handle);
    let place = active(|reader| {
        let item = reader.world.handle_for_guid(ITEM).unwrap();
        reader.world.get(item).unwrap().transform.unwrap()
    });
    assert_eq!(place.parent.map(|link| link.guid), Some(HOST));
    // It is there already.
    assert_eq!(script(place), 1);
    lose_rig();
    play(0.125);
    let entry = if bone == BARE {
        "Slots_AttachToBoneWithOffsetImpl"
    } else {
        "Slots_AttachToSlotImpl"
    };
    assert_eq!(unsupported(), [entry]);
    Ok(())
}

#[test]
fn a_script_that_repeats_the_link_of_a_clip_takes_it_over() -> Result<()> {
    use reader::slot_links::{attach_bone, attach_to_slot, attach_with_offset};
    a_script_takes_over(HELD, |_| attach_to_slot(ITEM, HOST, SLOT, 0, 0))?;
    a_script_takes_over(HELD, |place| attach_with_offset(ITEM, place, false))?;
    a_script_takes_over(BARE, |place| attach_bone(ITEM, place, false))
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

/// The data of a sound event: a name with zero bytes up to its fixed length.
fn sound(name: &str) -> [u32; 32] {
    let mut bytes = [0; 128];
    bytes[..name.len()].copy_from_slice(name.as_bytes());
    std::array::from_fn(|word| u32::from_le_bytes(std::array::from_fn(|i| bytes[word * 4 + i])))
}

/// Lets every object be heard. The sound itself ends at once.
fn listen() {
    active(|reader| {
        let source = crate::object_audio::Source::Deleted;
        reader.sound_sources.insert("shot".into(), source);
        reader.applied_camera = Some(crate::saved_camera::SavedCameraView {
            eye: [0., 2., 5.],
            target: [0.; 3],
        });
    });
}

/// The owners of the sounds that ended since the last call.
fn heard() -> Vec<Option<u64>> {
    active(|reader| {
        reader.sounds.process_completions();
        let finished = reader.sounds.take_finished();
        finished.into_iter().map(|(_, owner)| owner).collect()
    })
}

#[test]
fn the_object_that_plays_a_clip_sounds_at_its_event() -> Result<()> {
    stage!(handle, &[(SOUND, 1, 0.25, &sound("shot"))]);
    listen();
    enter(handle);
    play(0.125);
    assert_eq!(heard(), []);
    play(0.125);
    assert_eq!(heard(), [Some(HOST)]);
    play(60.);
    assert_eq!(heard(), []);
    assert_eq!(unsupported(), [""; 0]);
    Ok(())
}

#[test]
fn a_role_named_object_sounds_instead() -> Result<()> {
    stage!(handle, &[(SOUND, 1, 0., &sound("shot"))]);
    listen();
    with_driver(handle, |driver| {
        // The hash of `object`.
        driver.bind_role(0xb61d_e6b4, ITEM);
    });
    enter(handle);
    assert_eq!(heard(), [Some(ITEM)]);
    Ok(())
}

#[test]
fn a_clip_without_a_state_machine_sounds_too() -> Result<()> {
    stage!(handle, &[(SOUND, 1, 0.125, &sound("shot"))]);
    listen();
    let key = component_queries::key_bytes(Some(clip(2)));
    component_queries::playback::play_animation(HOST, 5, key, 1., false);
    play(0.125);
    assert_eq!(heard(), [Some(HOST)]);
    close(handle);
    Ok(())
}

#[test]
fn a_sound_that_cannot_be_built_does_not_stop_the_session() -> Result<()> {
    stage!(handle, &[(SOUND, 1, 0., &sound("shot"))]);
    listen();
    let world = active(|reader| {
        let source = crate::object_audio::Source::Unsupported("fixture");
        reader.sound_sources.insert("shot".into(), source);
        reader.handle
    });
    // Refusals only count in a world that is about to run.
    assert!(reader::begin_initialization(world));
    enter(handle);
    let reported = || active(|reader| reader.clip_failures.len());
    assert_eq!(reported(), 1);
    sacs::enter_sacs_state(handle, SOURCE, IDLE);
    enter(handle);
    assert_eq!(reported(), 1);
    assert_eq!(unsupported(), [""; 0]);
    Ok(())
}

/// The mixer finds these errors only when it hears the sample. A script that
/// sounds it as well waits for it, whoever was first.
#[test]
fn a_clip_sound_that_fails_in_the_mixer_does_not_stop_the_session() -> Result<()> {
    stage!(handle, &[(SOUND, 1, 0., &sound("shot"))]);
    listen();
    let [_, corrupt] = crate::object_audio::tests::sound_and_corrupt()?;
    let world = active(|reader| {
        reader.sound_sources.insert("shot".into(), corrupt);
        reader.handle
    });
    assert!(reader::begin_initialization(world));
    let mix = || {
        active(|reader| {
            reader.sounds.render(&mut [[0.; 2]; 99]);
            reader::refuse_failed_samples(reader);
            reader.clip_failures.len()
        })
    };
    let again = || {
        sacs::enter_sacs_state(handle, SOURCE, IDLE);
        enter(handle);
    };
    enter(handle);
    assert_eq!((mix(), unsupported()), (1, vec![]));
    again();
    assert_eq!((mix(), unsupported()), (1, vec![]));
    again();
    let script = "Audio_StartObjectSoundImpl";
    assert_ne!(reader::start_object_sound(HOST, "shot", 0, script), 0);
    assert_eq!((mix(), unsupported()), (1, vec!["Audio_Mixer"]));
    Ok(())
}

/// Starts an effect without a name at a bone of the shelf. The renderer
/// builds nothing for it. The words hold no name, an empty one is stored.
fn sparks(bone: u32) -> [u32; 6] {
    [0, 0, SPARKS, SOURCE, bone, 0]
}

/// The only effect of the world outside of gaits.
fn effect() -> Option<u64> {
    let gait = gait_effect();
    active(|reader| {
        let made = reader.dynamic.keys().copied();
        let mut effects = made.filter(|&id| reader.world.effect(id).is_some() && gait != Some(id));
        let effect = effects.next();
        assert_eq!(effects.next(), None);
        effect
    })
}

/// Plays past the end of the clip, to the frame that takes it away.
fn play_out() {
    for _ in 0..3 {
        play(60.);
    }
}

fn place_of(object: u64) -> [f32; 3] {
    active(|reader| reader.world.world_pose(object).unwrap().position)
}

#[test]
fn an_effect_without_a_role_ends_with_its_clip() -> Result<()> {
    stage!(handle, &[(EFFECT, 1, 0., &sparks(HELD))]);
    enter(handle);
    let first = effect().expect("an effect");
    play(0.125);
    assert!(started(first));
    // The next clip of the same driver starts its own.
    sacs::enter_sacs_state(handle, SOURCE, IDLE);
    enter(handle);
    play(0.125);
    let second = effect().expect("an effect");
    assert_ne!(first, second);
    play_out();
    assert!(driver_lives(handle));
    assert_eq!(effect(), None);
    assert_eq!(unsupported(), [""; 0]);
    Ok(())
}

#[test]
fn a_graph_that_holds_poses_keeps_the_effect_of_an_ended_clip() -> Result<()> {
    stage!(
        handle,
        &[(EFFECT, 1, 0., &sparks(HELD))],
        |graph: &mut GraphDefinitions| graph.flags |= 8
    );
    enter(handle);
    let first = effect().expect("an effect");
    play_out();
    assert_eq!(effect(), Some(first));
    assert!(started(first));
    // Another clip takes the track.
    sacs::enter_sacs_state(handle, SOURCE, IDLE);
    enter(handle);
    play(0.125);
    let second = effect().expect("an effect");
    assert_ne!(first, second);
    play_out();
    assert_eq!(effect(), Some(second));
    assert_eq!(reader::stop_all_animation(HOST), 0);
    play_out();
    assert_eq!(effect(), None);
    assert_eq!(unsupported(), [""; 0]);
    Ok(())
}

/// Whether the effect of a clip of `priority` is there after its end.
fn outlives_its_clip(priority: u32, sacs: bool) -> Result<bool> {
    stage!(
        handle,
        &[(EFFECT, 1, 0., &sparks(HELD))],
        |graph: &mut GraphDefinitions| graph.priority = priority
    );
    // The clip takes the priority of the graph.
    active(|reader| {
        let objects = [HOST, ITEM, SHELF].map(|guid| {
            let handle = reader.world.handle_for_guid(guid).unwrap();
            let mut object = reader.world.get(handle).unwrap().clone();
            object.sacs = sacs;
            object
        });
        reader.world = NativeObjects::from_saved(objects)?;
        Ok::<_, anyhow::Error>(())
    })?;
    enter(handle);
    let first = effect().expect("an effect");
    play_out();
    let left = effect();
    assert!(left.is_none() || left == Some(first));
    assert_eq!(reader::stop_all_animation(HOST), 0);
    play_out();
    assert_eq!(effect(), None);
    assert_eq!(unsupported(), [""; 0]);
    Ok(left.is_some())
}

#[test]
fn a_clip_of_the_usual_priority_holds_its_effect_on_an_object_with_sacs() -> Result<()> {
    assert!(outlives_its_clip(10_000, true)?);
    assert!(!outlives_its_clip(10_000, false)?);
    assert!(!outlives_its_clip(17_500, true)?);
    Ok(())
}

#[test]
fn an_effect_in_a_role_outlives_its_clip() -> Result<()> {
    stage!(
        handle,
        &[(EFFECT, 1, 0., &sparks(HELD))],
        |graph: &mut GraphDefinitions| {
            graph.actors.insert(SPARKS);
        }
    );
    // The driver has the role, though nothing is in it.
    with_driver(handle, |driver| driver.own_role(SPARKS));
    enter(handle);
    let first = effect().expect("an effect");
    play_out();
    assert_eq!(effect(), Some(first));
    assert!(started(first));
    close(handle);
    play_out();
    sacs::update_sacs();
    assert!(!driver_lives(handle));
    assert_eq!(effect(), None);
    assert_eq!(unsupported(), [""; 0]);
    Ok(())
}

/// The hash of the name a clip has when it gives none.
const NAMELESS: u32 = 0x8412_2b3d;

#[test]
fn the_own_name_of_a_clip_means_the_object_that_plays_it() -> Result<()> {
    let mut sparks = sparks(HELD);
    sparks[3] = NAMELESS;
    stage!(
        handle,
        &[(EFFECT, 1, 0., &sparks)],
        // This name comes before the table of the graph.
        |graph: &mut GraphDefinitions| {
            graph.clip_names = [(table_key(NAMELESS), CUP)].into();
        }
    );
    enter(handle);
    assert_eq!(place_of(effect().expect("an effect")), HELD_AT);
    assert_eq!(unsupported(), [""; 0]);
    Ok(())
}

#[test]
fn a_clip_can_give_its_own_name() -> Result<()> {
    let mut sparks = sparks(HELD);
    // The hash of `plate`.
    sparks[3] = 0x10d5_d4d3;
    let events: &[(u32, u32, f32, &[u32])] = &[(EFFECT, 1, 0., &sparks)];
    let mut bytes = component_queries::playback::fixture_clip_with_table(5, 0.125, events);
    let name = bytes.len() as u32 - 20;
    bytes[20..24].copy_from_slice(&name.to_le_bytes());
    bytes.extend(b"plate\0\0\0");
    let _guard = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let _world = mount()?;
    let _resources = package_of(&bytes)?;
    let handle = acquire_graph_on_host(graph_with_exit());
    place(handle)?;
    enter(handle);
    assert_eq!(place_of(effect().expect("an effect")), HELD_AT);
    Ok(())
}

fn started(effect: u64) -> bool {
    reader::swarm::has_started(effect) == 1
}

#[test]
fn an_effect_starts_at_a_bone_and_stops_under_its_name() -> Result<()> {
    stage!(
        handle,
        &[
            (EFFECT, 1, 0., &sparks(HELD)),
            (STOP_EFFECT, 2, 0.25, &[SPARKS, 0]),
            (EFFECT, 3, 0.375, &sparks(BARE)),
        ]
    );
    enter(handle);
    let first = effect().expect("an effect");
    assert!(started(first));
    assert_eq!(place_of(first), HELD_AT);
    // It shares the hand with whatever is held there.
    assert_eq!(holder(HOST), None);
    play(0.25);
    assert!(!started(first));
    play(0.125);
    assert_eq!(effect(), Some(first));
    assert!(started(first));
    assert_eq!(place_of(first), BARE_AT);
    close(handle);
    play(60.);
    play(60.);
    sacs::update_sacs();
    assert!(!driver_lives(handle));
    assert_eq!(reader::object_is_valid(first), 0);
    assert_eq!(unsupported(), [""; 0]);
    Ok(())
}

/// Lets the host walk with the clip of state 2 and sends all its events.
fn walk() {
    let bytes = crate::object_factory::saved_or_catalog(clip(2))
        .unwrap()
        .unwrap();
    let events = component_queries::playback::GaitEvents::read(clip(2), &bytes, false);
    let next = std::iter::once(ClipAction::NextGait);
    for action in next.chain(events.reach(&mut 0, 9.)) {
        let object = HOST;
        sacs::deliver_clip_event(ClipEvent { object, action });
    }
}

fn gait_effect() -> Option<u64> {
    active(|reader| reader.routes.gait_effects.get(&HOST)?.get(&SPARKS).copied())
}

#[test]
fn an_effect_of_a_gait_ends_with_the_clip_that_started_it() -> Result<()> {
    const WALKER: u32 = 0x050c_5d67;
    let sparks = [0, 0, SPARKS, WALKER, HELD, 0];
    stage!(_handle, &[(EFFECT, 1, 0., &sparks)]);
    walk();
    let first = gait_effect().expect("an effect");
    assert!(started(first));
    assert_eq!(place_of(first), HELD_AT);
    // The next clip starts its own, though the event has the same name.
    walk();
    let second = gait_effect().expect("an effect");
    assert_ne!(first, second);
    assert_eq!(reader::object_is_valid(first), 0);
    // Nobody walks any more.
    assert!(reader::advance_routes(1, 0.125));
    assert_eq!(gait_effect(), None);
    assert_eq!(reader::object_is_valid(second), 0);
    assert_eq!(unsupported(), [""; 0]);
    Ok(())
}

#[test]
fn a_gait_stops_only_the_effects_of_its_own_clip() -> Result<()> {
    const WALKER: u32 = 0x050c_5d67;
    let sparks = [0, 0, SPARKS, WALKER, HELD, 0];
    let stop = (STOP_EFFECT, 2, 0.25, [SPARKS, 0]);
    stage!(
        handle,
        &[(EFFECT, 1, 0., &sparks), (stop.0, stop.1, stop.2, &stop.3)]
    );
    enter(handle);
    walk();
    assert!(!started(gait_effect().expect("an effect")));
    // The driver of the same object has an effect of the same name.
    assert!(started(effect().expect("an effect")));
    assert_eq!(unsupported(), [""; 0]);
    Ok(())
}

#[test]
fn an_object_without_a_skeleton_carries_an_effect_in_its_slot() -> Result<()> {
    stage!(handle, &[(EFFECT, 1, 0., &sparks(HELD))]);
    active(|reader| reader.animation_rigs.remove(&HOST));
    enter(handle);
    let effect = effect().expect("an effect");
    let link = reader::parent_attachment(effect).flatten();
    assert_eq!(
        link.map(|link| (link.guid, link.slot_hash)),
        Some((HOST, SLOT))
    );
    assert_eq!(unsupported(), [""; 0]);
    Ok(())
}

/// Prints how many effects of the installed game's clips can be read.
#[test]
#[ignore = "uses the installed game through the player mount"]
fn installed_clip_effects_are_read() -> Result<()> {
    use std::collections::BTreeMap;
    let vfs = crate::resources::player_vfs()?;
    let mut names = BTreeMap::<String, usize>::new();
    for entry in vfs.iter_type(types::CLIP) {
        let Ok(bytes) = vfs.read(&entry) else {
            continue;
        };
        let Ok(table) = oh_formats::clip::parse_events(&bytes) else {
            continue;
        };
        for event in table.events.iter().filter(|event| event.effect().is_some()) {
            *names
                .entry(String::from_utf8_lossy(event.name).into_owned())
                .or_default() += 1;
        }
    }
    let mut found = BTreeMap::<String, [usize; 2]>::new();
    for (name, events) in &names {
        let kind = match oh_assets::swarm::load_particle_effect(vfs, name) {
            Ok(Some(_)) => "read".into(),
            Ok(None) => "unknown".into(),
            Err(error) => format!("error {error:#}"),
        };
        let count = found.entry(kind).or_default();
        *count = [count[0] + 1, count[1] + events];
    }
    eprintln!("R75 clip effects names={} {found:#?}", names.len());
    Ok(())
}

/// Prints how the installed game's clips name their sounds: counters only.
#[test]
#[ignore = "uses the installed game through the player mount"]
fn installed_clip_sounds_are_resolved() -> Result<()> {
    use std::collections::BTreeMap;
    let vfs = crate::resources::player_vfs()?;
    let mut names = BTreeMap::<String, usize>::new();
    for entry in vfs.iter_type(types::CLIP) {
        let Ok(bytes) = vfs.read(&entry) else {
            continue;
        };
        let Ok(table) = oh_formats::clip::parse_events(&bytes) else {
            continue;
        };
        for name in table.events.iter().filter_map(|event| event.sound()) {
            *names
                .entry(String::from_utf8_lossy(name).into_owned())
                .or_default() += 1;
        }
    }
    let mut found = BTreeMap::<String, [usize; 2]>::new();
    for (name, events) in &names {
        use crate::object_audio::Source;
        let kind = match crate::object_audio::resolve(vfs, name, Some(3)) {
            Ok(Source::Deleted) => "deleted".into(),
            Ok(Source::QualityRejected) => "quality".into(),
            Ok(Source::Unplayable) => "unplayable".into(),
            Ok(Source::Resident(_)) => "resident".into(),
            Ok(Source::Unsupported(check)) => format!("unsupported {check}"),
            Err(error) => format!("error {error:#}"),
        };
        // A voice gets its full name from the Sim that speaks.
        let voice = if name.starts_with("vo_") {
            "voice "
        } else {
            ""
        };
        let count = found.entry(format!("{voice}{kind}")).or_default();
        *count = [count[0] + 1, count[1] + events];
    }
    eprintln!("R75 clip sounds names={} {found:#?}", names.len());
    Ok(())
}
