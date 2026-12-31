use super::*;
use crate::save_resource_scope::{mount_saved_world, SavedWorldMount};
use crate::saved_native_reader::{self as reader, component_queries, sacs};
use oh_dbpf::{Package, PackageWriter};
use oh_formats::{
    save_native::sacs::{Action, ClipSource, State},
    types,
};

pub(super) const PROP: Tgi = Tgi {
    type_id: 0x139f_7591,
    group: 7,
    instance: 71,
};
pub(super) const CLIP: Tgi = Tgi {
    type_id: types::CLIP,
    group: 4,
    instance: 73,
};

/// The clip that hides its actor.
pub(super) const HIDING: u64 = 78;

pub(super) const RIG: Tgi = Tgi {
    type_id: types::RIG,
    group: 0,
    instance: 74,
};

pub(super) fn resources() -> Result<SavedWorldMount> {
    let mut body = vec![7];
    for component in [
        0x54cb_7ebbu32,
        0x6693_c8b3,
        0x1a8f_eb14,
        0x2954_e734,
        0xee17_c6ad,
        0x3ae9_a8e7,
        0x2317_7498,
    ] {
        body.extend(component.to_le_bytes());
    }
    body.push(1);
    body.extend(11u32.to_le_bytes());
    body.extend(b"scriptClass");
    body.push(0);
    body.extend(12u32.to_le_bytes());
    body.extend(b"Fixture.Prop");
    body.push(0);
    let mut bytes = 7u32.to_le_bytes().to_vec();
    bytes.extend((4 + body.len() as u32).to_le_bytes());
    bytes.extend(4u32.to_le_bytes());
    bytes.extend(body);
    bytes.extend(0u32.to_le_bytes());
    let mut writer = PackageWriter::new();
    writer.add(
        Tgi {
            type_id: types::OBJK,
            ..PROP
        },
        &bytes,
        false,
    )?;
    let instance = crate::game_locale::string_key(&"Cup".encode_utf16().collect::<Vec<_>>());
    writer.add(
        Tgi {
            type_id: types::OBJK,
            group: 0,
            instance,
        },
        &bytes,
        false,
    )?;
    writer.add(
        CLIP,
        &component_queries::playback::fixture_clip(5, 0.125),
        false,
    )?;
    // Half a second each, like the first one.
    for (instance, events) in [
        (76, [(100, 0.), (101, 0.25), (102, 0.5)].as_slice()),
        (77, &[(103, 0.125)]),
    ] {
        writer.add(
            Tgi { instance, ..CLIP },
            &component_queries::playback::fixture_clip_with_events(5, 0.125, events),
            false,
        )?;
    }
    // Gone for a quarter of a second, twice, between script events.
    let (hide, show) = ([0f32.to_bits()], [1f32.to_bits()]);
    writer.add(
        Tgi {
            instance: HIDING,
            ..CLIP
        },
        &component_queries::playback::fixture_clip_with_table(
            5,
            0.125,
            &[
                (4, 100, 0., &[]),
                (6, 0, 0., &hide),
                (4, 101, 0.125, &[]),
                (6, 0, 0.25, &show),
                (4, 102, 0.25, &[]),
                (6, 0, 0.375, &hide),
                (6, 0, 0.5, &show),
            ],
        ),
        false,
    )?;
    writer.add(RIG, b"rig", false)?;
    mount_saved_world(Package::from_bytes(writer.finish()?)?.into(), None, None)
}

fn fixture() -> u32 {
    let mut graph = graph();
    let definitions = Arc::get_mut(&mut graph).unwrap();
    definitions.actors.insert(23);
    let entry = |actor, parameter, resource, play_actor| State {
        flags: 3,
        overlay: 6,
        successors: vec![],
        roots: vec![1],
        nodes: [
            (
                1,
                Action::Prop {
                    actor,
                    parameter,
                    resource,
                    links: vec![2],
                },
            ),
            (
                2,
                Action::Animate {
                    ik: Default::default(),
                    actor: Some(play_actor),
                    clip: Some(ClipSource::Key(CLIP)),
                    mask: None,
                    flags: 0,
                    priority: 0,
                    blend: [0; 2],
                    speed: 1f32.to_bits(),
                    links: vec![],
                },
            ),
        ]
        .into(),
    };
    let unknown = Tgi {
        type_id: 17,
        ..PROP
    };
    definitions.transitions = [
        (1, entry(Some(23), None, PROP, 23)),
        (2, entry(Some(23), Some(1), unknown, 23)),
        (3, entry(Some(23), None, PROP, 99)),
        (4, entry(Some(23), None, unknown, 22)),
        (5, entry(None, None, unknown, 22)),
        (
            6,
            State {
                flags: 3,
                overlay: 6,
                successors: Vec::new(),
                roots: Vec::new(),
                nodes: Default::default(),
            },
        ),
    ]
    .into();
    definitions.states = definitions.transitions.keys().copied().collect();
    let handle = acquire_driver_with(HOST, key(2), -2, |_| Ok(Some(graph)));
    assert_eq!(handle >> 24, u32::from(DRIVER_TAG));
    reader::set_driver_actor(handle, 22, HOST);
    let mut readers = READERS.lock().unwrap();
    let mut host = component_queries::SavedComponents::created_object(true);
    host.apply_animation_options(true, false);
    readers
        .active
        .as_mut()
        .unwrap()
        .components
        .insert(HOST, host);
    handle
}

/// Every running clip ends; the next frame's update sees it.
pub(super) fn end_clips() {
    assert!(component_queries::playback::advance(10., 10.));
    sacs::update_sacs();
}

fn only_prop() -> u64 {
    let mut readers = READERS.lock().unwrap();
    let world = readers.active.as_mut().unwrap();
    world.world.advance_material_blends(0.);
    assert_eq!(world.dynamic.len(), 1);
    let (&guid, object) = world.dynamic.iter().next().unwrap();
    assert!(object.published && object.script.is_none());
    assert!(world.disabled_scripts.contains(&guid));
    assert_eq!(object.manager, Some(world.global_object_group));
    assert!(reader::scene_entry::visible(world, guid));
    let state = world
        .world
        .get(world.world.handle_for_guid(guid).unwrap())
        .unwrap();
    assert!(state.sacs && state.audio && state.spatial.model);
    assert_eq!(state.spatial.physics_visible_for_los, Some(true));
    assert_eq!(state.transform.unwrap().position, [0.; 3]);
    let tracks = &world.components[&guid];
    assert_ne!(
        tracks.animation_flags().unwrap() & component_queries::RUNS_IN_REALTIME,
        0
    );
    let samples = tracks.samples().unwrap();
    assert_eq!(samples.len(), 1);
    assert_eq!(samples[0].clip_instance, CLIP.instance);
    guid
}

#[test]
fn prop_play_replaces_an_owned_object_and_driver_release_retires_the_last_one() -> Result<()> {
    let _guard = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let world = mount()?;
    let _resources = resources()?;
    let handle = fixture();
    sacs::enter_sacs_state(handle, 22, 1);
    assert_eq!(sacs::update_sacs(), 1);
    let first = only_prop();
    assert!(!reader::can_get_proxy(first, true));
    sacs::set_text(handle, 1, Some("cuP".encode_utf16().collect()));
    sacs::enter_sacs_state(handle, 22, 2);
    assert_eq!(sacs::update_sacs(), 1);
    let second = only_prop();
    assert_ne!(first, second);
    assert_eq!(reader::object_is_valid(first), 0);
    release_object(handle, u32::from(DRIVER_TAG));
    // The clip the state started still holds the prop.
    assert_eq!(reader::object_is_valid(second), 1);
    end_clips();
    assert_eq!(reader::object_is_valid(second), 0);
    assert_eq!(reader::object_is_valid(HOST), 1);
    assert!(world.unsupported_calls()?.is_empty());
    Ok(())
}

#[test]
fn an_object_bound_to_a_prop_role_becomes_the_drivers_prop() -> Result<()> {
    let _guard = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let world = mount()?;
    let _resources = resources()?;
    let handle = fixture();
    sacs::enter_sacs_state(handle, 22, 1);
    assert_eq!(sacs::update_sacs(), 1);
    let first = only_prop();
    // The node took role 23 for the driver, so the role stays owned.
    reader::set_driver_actor(handle, 23, HOST + 1);
    assert_eq!(reader::object_is_valid(first), 0);
    // Nodes of a resource type nothing is built from, and nodes without a
    // role, leave the bound object where it is.
    for state in [4, 5] {
        sacs::enter_sacs_state(handle, 22, state);
        assert_eq!(sacs::update_sacs(), 1);
        let readers = READERS.lock().unwrap();
        let reader = readers.active.as_ref().unwrap();
        assert!(reader.dynamic.is_empty());
        assert_eq!(
            reader.components[&HOST].samples().unwrap()[0].clip_instance,
            CLIP.instance
        );
    }
    assert_eq!(reader::object_is_valid(HOST + 1), 1);
    // A saved object can only be destroyed in a published world.
    READERS
        .lock()
        .unwrap()
        .active
        .as_mut()
        .unwrap()
        .pending_adds_started = true;
    release_object(handle, u32::from(DRIVER_TAG));
    end_clips();
    assert_eq!(reader::object_is_valid(HOST + 1), 0);
    assert_eq!(reader::object_is_valid(HOST), 1);
    assert!(world.unsupported_calls()?.is_empty());
    Ok(())
}

/// `SetPropActor` of an object the script side has no proxy for.
#[test]
fn a_scriptless_catalog_object_takes_a_prop_role() -> Result<()> {
    use crate::object_factory::tests::{create_entry, objk_naming};
    use anyhow::Context;
    let _guard = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let world = mount()?;
    let _resources = resources()?;
    let handle = fixture();
    sacs::enter_sacs_state(handle, 22, 1);
    assert_eq!(sacs::update_sacs(), 1);
    let first = only_prop();
    let model = Tgi {
        type_id: types::MODL,
        group: 8,
        instance: 17,
    };
    let data = objk_naming(&[0x54CB_7EBB, 0x2954_E734], "modelKey", model);
    let prop = create_entry(&data, &[])?.context("no prop")?;
    assert!(!reader::can_get_proxy(prop, true));
    reader::set_driver_actor(handle, 23, prop);
    assert_eq!(reader::object_is_valid(first), 0);
    assert_eq!(reader::object_is_valid(prop), 1);
    release_object(handle, u32::from(DRIVER_TAG));
    end_clips();
    assert_eq!(reader::object_is_valid(prop), 0);
    assert!(world.unsupported_calls()?.is_empty());
    Ok(())
}

#[test]
fn set_actor_leaves_the_role_to_an_animated_object_without_a_rig() -> Result<()> {
    let _guard = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let world = mount()?;
    let _resources = resources()?;
    let handle = fixture();
    sacs::enter_sacs_state(handle, 22, 1);
    assert_eq!(sacs::update_sacs(), 1);
    let first = only_prop();
    let with_reader = |change: &dyn Fn(&mut Reader)| {
        change(READERS.lock().unwrap().active.as_mut().unwrap());
    };
    with_reader(&|reader| {
        let animated = component_queries::SavedComponents::from_catalog(true);
        reader.components.insert(HOST + 1, animated);
        reader.animation_rigs.remove(&(HOST + 1));
    });
    // Neither written nor destroyed: the role keeps the prop of the node.
    reader::set_driver_actor(handle, 23, HOST + 1);
    assert_eq!(reader::object_is_valid(first), 1);
    // A rig key nothing can be loaded from is no rig either.
    let missing = Tgi {
        instance: 75,
        ..RIG
    };
    with_reader(&|reader| {
        reader.animation_rigs.insert(HOST + 1, (missing, false));
    });
    reader::set_driver_actor(handle, 23, HOST + 1);
    assert_eq!(reader::object_is_valid(first), 1);
    // A failed SetRig releases the rig the object had.
    with_reader(&|reader| {
        reader.animation_rigs.insert(HOST + 1, (RIG, false));
    });
    assert_eq!(reader::slot_links::set_rig(HOST + 1, missing), 0);
    reader::set_driver_actor(handle, 23, HOST + 1);
    assert_eq!(reader::object_is_valid(first), 1);
    with_reader(&|reader| {
        reader.animation_rigs.insert(HOST + 1, (RIG, false));
    });
    reader::set_driver_actor(handle, 23, HOST + 1);
    assert_eq!(reader::object_is_valid(first), 0);
    // The role took the object: it goes with the driver.
    with_reader(&|reader| reader.pending_adds_started = true);
    release_object(handle, u32::from(DRIVER_TAG));
    end_clips();
    assert_eq!(reader::object_is_valid(HOST + 1), 0);
    assert!(world.unsupported_calls()?.is_empty());
    Ok(())
}

#[test]
fn independent_actor_protection_keeps_the_following_play_and_host_teardown_retires_props(
) -> Result<()> {
    let _guard = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let world = mount()?;
    let _resources = resources()?;
    let handle = fixture();
    sacs::enter_sacs_state(handle, 23, 6);
    assert_eq!(sacs::update_sacs(), 1);
    sacs::enter_sacs_state(handle, 22, 4);
    assert_eq!(sacs::update_sacs(), 1);
    {
        let readers = READERS.lock().unwrap();
        let reader = readers.active.as_ref().unwrap();
        assert!(reader.dynamic.is_empty());
        assert_eq!(
            reader.components[&HOST].samples().unwrap()[0].clip_instance,
            CLIP.instance
        );
    }
    assert_eq!(sacs::request_state(handle, 22, 0x6629_5bc8, 0, 0, 0, 0), 0);
    sacs::enter_sacs_state(handle, 22, 1);
    assert_eq!(sacs::update_sacs(), 1);
    let prop = only_prop();
    reader::release_sacs_drivers(READERS.lock().unwrap().active.as_mut().unwrap(), HOST);
    assert_eq!(reader::object_is_valid(prop), 0);
    assert!(with_driver(handle, |_| ()).is_none());
    assert!(world.unsupported_calls()?.is_empty());
    Ok(())
}

#[test]
fn a_refused_pass_takes_back_its_new_prop_and_reset_releases_the_original() -> Result<()> {
    let _guard = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let world = mount()?;
    let _resources = resources()?;
    let handle = fixture();
    sacs::enter_sacs_state(handle, 22, 1);
    assert_eq!(sacs::update_sacs(), 1);
    let original = only_prop();
    // The successor plays on an undeclared actor: the pass is refused and
    // the prop it had just created is taken back.
    sacs::enter_sacs_state(handle, 22, 3);
    assert_eq!(sacs::update_sacs(), 0);
    assert_eq!(only_prop(), original);
    // A node of a resource type nothing is built from creates nothing and
    // leaves the role's object alone; the pass goes on.
    sacs::enter_sacs_state(handle, 22, 4);
    assert_eq!(sacs::update_sacs(), 1);
    assert_eq!(only_prop(), original);
    assert_eq!(sacs::request_state(handle, 22, 0x6629_5bc8, 0, 0, 0, 0), 0);
    assert_eq!(reader::object_is_valid(original), 0);
    assert_eq!(
        world.unsupported_calls()?.get("SACS_RequestStateImpl"),
        Some(&1)
    );
    Ok(())
}

#[test]
#[ignore = "requires the installed JAZZ and object packages"]
fn installed_standalone_prop_nodes_enter_the_scene_and_release_their_models() -> Result<()> {
    let _guard = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let world = mount()?;
    let vfs = crate::resources::player_vfs()?;
    let mut loaded = 0;
    let mut absent = 0;
    for entry in vfs.iter_type(GRAPH_TYPE) {
        let Ok(graph) = parse_graph_definitions(&vfs.read(&entry)?) else {
            continue;
        };
        let graph = Arc::new(graph);
        for (&id, state) in &graph.transitions {
            if state.nodes.len() != 1 {
                continue;
            }
            let Some(Action::Prop {
                actor: Some(actor),
                parameter: None,
                resource,
                ..
            }) = state.nodes.values().next()
            else {
                continue;
            };
            let Some(&owner) = graph.actors.iter().find(|&name| name != actor) else {
                continue;
            };
            let key = Tgi {
                type_id: types::OBJK,
                ..*resource
            };
            if vfs.get(&key).is_none() {
                absent += 1;
                continue;
            }
            let handle = acquire_driver_with(HOST, entry.tgi(), -2, |_| Ok(Some(graph.clone())));
            reader::set_driver_actor(handle, owner, HOST);
            sacs::enter_sacs_state(handle, owner, id);
            assert_eq!(sacs::update_sacs(), 1, "prop {key}");
            {
                let mut readers = READERS.lock().unwrap();
                let world = readers.active.as_mut().unwrap();
                world.world.advance_material_blends(0.);
                assert_eq!(world.dynamic.len(), 1);
                let (&guid, object) = world.dynamic.iter().next().unwrap();
                assert!(reader::scene_entry::visible(world, guid));
                assert!(world.world.saved_model_source(guid).is_some());
                assert!(object.script.is_none());
            }
            release_object(handle, u32::from(DRIVER_TAG));
            // The next update drops the closed driver and what it owns.
            sacs::update_sacs();
            assert!(READERS
                .lock()
                .unwrap()
                .active
                .as_ref()
                .unwrap()
                .dynamic
                .is_empty());
            loaded += 1;
        }
    }
    eprintln!("Standalone prop states: {loaded} registered, {absent} without an installed OBJK");
    assert!(loaded > 0);
    assert!(world.unsupported_calls()?.is_empty());
    Ok(())
}
