use super::*;
use crate::saved_native_reader::{with_driver, SavedNativeReader, SavedPayload, TEST_WORLD};
use oh_formats::save_native::sacs::{parse_graph_definitions, Driver};
use oh_world::native_objects::{NativeObjectState, NativeObjects};

const HOST: u64 = 0xfedc_ba98_7654_3210;

#[cfg(native_stubs)]
mod carried;
#[cfg(native_stubs)]
mod clip_carry;
#[cfg(native_stubs)]
mod clip_events;
#[cfg(native_stubs)]
mod clip_links;
#[cfg(native_stubs)]
mod death;
#[cfg(native_stubs)]
mod long_wait;
#[cfg(native_stubs)]
mod props;
#[cfg(native_stubs)]
mod release;
#[cfg(native_stubs)]
mod saved_objects;
#[cfg(native_stubs)]
mod schedule;
#[cfg(native_stubs)]
mod timing;

fn key(group: u32) -> Tgi {
    Tgi {
        type_id: GRAPH_TYPE,
        group,
        instance: 0x1111_2222_3333_4444,
    }
}

#[cfg(native_stubs)]
#[test]
fn catalog_animation_and_sacs_are_independent_before_publication() -> Result<()> {
    use crate::saved_native_reader as reader;
    use oh_world::native_objects::appearance::Appearance;

    let _guard = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let world = mount()?;
    let catalog = Tgi {
        type_id: oh_formats::types::OBJD,
        group: 0,
        instance: 41,
    };
    let rig = Tgi {
        type_id: oh_formats::types::RIG,
        ..catalog
    };
    for (sacs, animation_rig) in [
        (false, Some(Some(rig))),
        (true, None),
        (true, Some(None)),
        (true, Some(Some(rig))),
    ] {
        let object = reader::stage_catalog_object(
            catalog,
            reader::CatalogModel {
                visual: None,
                slots: None,
                footprint: None,
                has_transform: true,
                appearance: Appearance::from_catalog(true, true),
                steering: None,
                lighting: None,
            },
            reader::CatalogAnimation {
                sacs,
                animation_rig,
            },
        )?;
        let guid = object.guid;
        {
            let readers = READERS.lock().unwrap();
            let current = readers.active.as_ref().unwrap();
            assert!(!current.dynamic[&guid].published);
            let components = &current.components[&guid];
            assert!(!components.is_sim());
            assert_eq!(
                components.has_animation_component(),
                animation_rig.is_some()
            );
        }
        assert_eq!(reader::static_slot_rig(guid), animation_rig.flatten());
        let driver = cached(guid, key(1));
        if sacs {
            assert_eq!(driver >> 24, u32::from(DRIVER_TAG));
            assert!(with_driver(driver, |d| d.has_actor(22)).unwrap());
        } else {
            assert_eq!(driver, MISSING_SACS);
        }
        reader::rollback_object(object);
        assert_eq!(cached(guid, key(1)), UNAVAILABLE);
        assert!(with_driver(driver, |_| ()).is_none());
        let readers = READERS.lock().unwrap();
        let current = readers.active.as_ref().unwrap();
        assert!(!current.components.contains_key(&guid));
        assert!(!current.animation_rigs.contains_key(&guid));
        assert!(!current.runtime_driver_hosts.contains_key(&driver));
    }
    assert!(world.unsupported_calls()?.is_empty());
    Ok(())
}

// Exercises the actual OBJD → OBJK → VPXY and JAZZ → CLIP links without a save.
#[cfg(native_stubs)]
#[test]
#[allow(unsafe_code)]
#[ignore = "requires the installed catalog, JAZZ and animation packages"]
fn installed_catalog_toy_can_enter_its_pose_during_script_construction() -> Result<()> {
    use crate::{object_factory, resources, saved_event_queues, saved_native_reader as reader};
    use std::sync::atomic::{AtomicU32, Ordering};

    const ACTOR: u32 = 0xf94f_d9b6;
    const POSE: u32 = 0x60e2_831a;
    const CARRY: Tgi = Tgi {
        type_id: GRAPH_TYPE,
        group: 0,
        instance: 0xc05b_85f5_33cd_5ba3,
    };
    static RESULT: AtomicU32 = AtomicU32::new(0);
    extern "system" fn create(guid: u64, _: *const u8, _: usize) -> i32 {
        // The script requests its driver before the factory publishes the object.
        let handle = acquire_driver(guid, CARRY, -2);
        RESULT.store(handle, Ordering::Release);
        if handle >> 24 != u32::from(DRIVER_TAG) {
            return 0;
        }
        let queue = saved_event_queues::create(std::ptr::null_mut());
        with_driver(handle, |driver| {
            driver.attach_queue(saved_event_queues::retain(queue));
            driver.update_event_filter(0, 2, 0, 1);
        });
        saved_event_queues::release(queue);
        reader::set_driver_actor(handle, ACTOR, guid);
        reader::enter_sacs_state(handle, ACTOR, POSE);
        1
    }
    extern "system" fn remove(_: u64) -> i32 {
        1
    }
    extern "system" fn unused_parser(_: *const u8, _: usize, _: *const u16) -> *mut c_void {
        std::ptr::null_mut()
    }
    let _guard = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let world = mount()?;
    assert_eq!(resources::oh_xml_enable(Some(unused_parser)), 1);
    let _proxies = object_factory::test_proxies::bind(create, remove);
    let instance = resources::guid_by_name(Some("TeddyBear"));
    assert_ne!(instance, 0);
    let args = 0u32.to_le_bytes();
    let guid = unsafe {
        object_factory::oh_object_create(
            instance,
            0,
            oh_formats::types::OBJD,
            args.as_ptr(),
            args.len(),
        )
    };
    let handle = RESULT.load(Ordering::Acquire);
    assert_eq!(
        handle >> 24,
        u32::from(DRIVER_TAG),
        "acquisition result {}",
        handle as i32
    );
    assert_ne!(guid, 0);
    assert!(reader::has_pending_sacs());
    let graph = with_driver(handle, |driver| driver.definition().1).unwrap();
    let clip = graph.play_states[&POSE][0].clip;
    assert!(reader::static_slot_rig(guid).is_some());
    assert_eq!(reader::update_sacs(), 1);
    let samples = READERS.lock().unwrap().active.as_ref().unwrap().components[&guid]
        .samples()
        .unwrap();
    assert_eq!(samples.len(), 1);
    assert_eq!(samples[0].clip_instance, clip.instance);
    assert_eq!(samples[0].clip_group, clip.group);
    assert_eq!(
        reader::component_queries::has_animation(guid, samples[0].priority),
        1
    );
    assert!(reader::static_slot_rig(guid).is_none());
    assert_eq!(reader::destroy_dynamic(guid), Some(true));
    assert!(with_driver(handle, |_| ()).is_none());
    assert!(!reader::has_pending_sacs());
    assert!(world.unsupported_calls()?.is_empty());
    Ok(())
}

fn graph() -> Arc<GraphDefinitions> {
    Arc::new(GraphDefinitions {
        flags: 0,
        clip_names: Default::default(),
        name: 12,
        actors: [22].into(),
        parameters: [(1, 23), (0x1dc8_5dfc, 8)].into(),
        states: Default::default(),
        empty_states: Default::default(),
        play_states: Default::default(),
        transitions: Default::default(),
        priority: 17_500,
        overlay: 0,
    })
}

fn mount() -> Result<SavedNativeReader> {
    let object = NativeObjectState {
        guid: HOST,
        group: 13,
        group_origin: [0.; 3],
        group_heading: 0.,
        destination_frame: None,
        spatial: Default::default(),
        sacs: true,
        audio: false,
        lighting_dimmer: None,
        catalog: None,
        preset: None,
        visual: None,
        slot_resource: None,
        managed_record: None,
        location: None,
        transform: None,
    };
    let world = NativeObjects::from_saved([
        object.clone(),
        NativeObjectState {
            guid: HOST + 1,
            sacs: false,
            ..object
        },
    ])?;
    let driver = SavedDriver::new(
        Driver {
            graph: key(1),
            priority: Some(10_000),
            header_reserved: 0,
            extra_options: vec![],
            actors: vec![],
            selected_actor: 0,
            parameter_flags: [0; 2],
            parameters: vec![(1, 55)],
            text_parameters: vec![],
        },
        graph(),
    )?;
    SavedNativeReader::mount(
        world,
        [],
        vec![Some(SavedPayload::Driver(Box::new(driver)))],
        13,
        vec![],
        Default::default(),
        #[cfg(native_stubs)]
        None,
    )
}

fn cached(host: u64, key: Tgi) -> u32 {
    acquire(
        host,
        key,
        20_000,
        |_| unreachable!(),
        Some(|_| unreachable!()),
    )
}

#[cfg(native_stubs)]
#[test]
#[allow(unsafe_code)]
fn composite_parameters_update_only_declared_slots_on_each_driver() -> Result<()> {
    use crate::saved_native_reader::{load_object, sacs::composite};

    let _guard = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let world = mount()?;
    let saved = load_object(world.handle(), 0);
    let runtime = cached(HOST, key(1));
    let x: Vec<_> = "X\0".encode_utf16().collect();
    let age: Vec<_> = "Age\0ignored".encode_utf16().collect();
    let text: Vec<_> = "0x2B\0".encode_utf16().collect();
    let param = |handle| with_driver(handle, |driver| driver.param(0x1dc8_5dfc));
    for handle in [saved, runtime] {
        assert_eq!(param(handle), Some(8));
        // All inputs are live, terminated UTF-16 buffers or null.
        unsafe {
            composite::set(handle, x.as_ptr(), age.as_ptr(), 31);
            composite::set(handle, std::ptr::null(), age.as_ptr(), 19);
        }
        assert_eq!(param(handle), Some(31));
        unsafe { composite::set_string(handle, x.as_ptr(), age.as_ptr(), text.as_ptr()) };
        assert_eq!(param(handle), Some(0x76d7_def5));
        unsafe { composite::set_string(handle, x.as_ptr(), age.as_ptr(), std::ptr::null()) };
        assert_eq!(param(handle), Some(0x811c_9dc5));
        unsafe { composite::set(handle, x.as_ptr(), age.as_ptr(), 0) };
        assert_eq!(param(handle), Some(8));
        release_object(handle, u32::from(DRIVER_TAG));
        unsafe { composite::set(handle, x.as_ptr(), age.as_ptr(), 1) };
        assert_eq!(param(handle), None);
    }
    assert!(world.unsupported_calls()?.is_empty());
    Ok(())
}

#[test]
fn default_priority_uses_the_graph_for_saved_and_new_handles() -> Result<()> {
    use crate::saved_native_reader::{load_object, sacs::default_priority};
    let _guard = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let world = mount()?;
    let saved = load_object(world.handle(), 0);
    let runtime = cached(HOST, key(1));
    assert_ne!(saved, runtime);
    assert_eq!(default_priority(0), 0xffff_fffd);
    for handle in [saved, runtime] {
        for _ in 0..3 {
            assert_eq!(default_priority(handle), 17_500);
        }
        release_object(handle, u32::from(DRIVER_TAG));
        assert_eq!(default_priority(handle), 0xffff_fffd);
    }
    assert!(world.unsupported_calls()?.is_empty());
    Ok(())
}

/// The answer for a damaged mod graph is that of a missing one. Only a sound
/// container that cannot be understood here is a refusal.
#[cfg(native_stubs)]
#[test]
fn a_damaged_graph_is_not_loaded_and_an_unknown_one_is_an_error() {
    let read = |bytes: Vec<u8>| read_graph(key(0), Ok(Some(Cow::Owned(bytes))));
    assert!(read_graph(key(0), Ok(None)).unwrap().is_none());
    assert!(read_graph(key(0), Err(anyhow::anyhow!("no stream")))
        .unwrap()
        .is_none());
    assert!(read(b"not a container".to_vec()).unwrap().is_none());
    // One internal block: a graph without actors, parameters and states.
    let container = |version: u32| {
        let mut root = b"S_SM".to_vec();
        for word in [
            version,
            12,
            0,
            0,
            0,
            0,
            0xdead_beef,
            0,
            17_500,
            0,
            0,
            0,
            0,
            0,
        ] {
            root.extend(word.to_le_bytes());
        }
        let mut bytes = Vec::new();
        for word in [3, 1, 0, 0, 1, 0, 0, GRAPH_TYPE, 0, 44, root.len() as u32] {
            bytes.extend(word.to_le_bytes());
        }
        bytes.extend(root);
        bytes
    };
    let sound = container(0x202);
    assert!(read(sound[..60].to_vec()).unwrap().is_none());
    assert!(read(sound).unwrap().is_some());
    assert!(read(container(0x203)).is_err());
}

#[test]
fn cached_graphs_return_independent_drivers_and_only_cold_requests_yield() -> Result<()> {
    let _guard = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let world = mount()?;
    assert_eq!(cached(0, key(2)), UNAVAILABLE);
    assert_eq!(cached(HOST + 1, key(2)), MISSING_SACS);
    let restored = cached(HOST, key(1));
    assert_eq!(with_driver(restored, |driver| driver.param(1)), Some(23));
    let mut received = None;
    let status = acquire(
        HOST,
        key(2),
        20_000,
        |resource| {
            assert_eq!(resource, key(2));
            assert!(READERS.try_lock().is_ok());
            Some(Ok(Some(graph())))
        },
        Some(|handle| {
            assert!(READERS.try_lock().is_ok());
            with_driver(handle, |driver| driver.set_param(1, 77)).unwrap();
            received = Some(handle);
            1
        }),
    );
    assert_eq!(status, VIA_CALLBACK);
    let first = received.unwrap();
    assert_eq!(with_driver(first, |driver| driver.param(1)), Some(77));
    let second = cached(HOST, key(2));
    assert_ne!(first, second);
    assert_eq!(with_driver(second, |driver| driver.param(1)), Some(23));
    assert!(world.unsupported_calls()?.is_empty());
    Ok(())
}

#[test]
fn cancelled_or_unowned_acquisitions_never_leak_into_a_replacement_world() -> Result<()> {
    let _guard = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let world = mount()?;
    assert_eq!(
        acquire(HOST, key(2), -2, |_| None, Some(|_| unreachable!())),
        INTERRUPTED
    );
    assert_eq!(
        acquire(
            HOST,
            key(2),
            -2,
            |_| Some(Ok(None)),
            Some(|code| i32::from(code == LOAD_FAILURE))
        ),
        VIA_CALLBACK
    );
    assert!(world.unsupported_calls()?.is_empty());
    // A receiver that threw got no driver either, but its error is counted
    // as a script failure and not as an unsupported call.
    for (graph_id, answer, unsupported) in
        [(2, crate::callback::SCRIPT_FAULT, None), (4, 0, Some(&1))]
    {
        let mut rejected = 0;
        assert_eq!(
            acquire(
                HOST,
                key(graph_id),
                -2,
                |_| Some(Ok(Some(graph()))),
                Some(|handle| {
                    rejected = handle;
                    answer
                })
            ),
            NULL_RESULT
        );
        assert_eq!(rejected >> 24, u32::from(DRIVER_TAG));
        assert!(with_driver(rejected, |_| ()).is_none());
        assert_eq!(world.unsupported_calls()?.get(YIELDING), unsupported);
    }
    let mut next = None;
    assert_eq!(
        acquire(
            HOST,
            key(3),
            -2,
            |_| {
                drop(world);
                next = Some(mount().unwrap());
                Some(Ok(Some(graph())))
            },
            Some(|code| i32::from(code == UNAVAILABLE))
        ),
        VIA_CALLBACK
    );
    assert!(next.unwrap().unsupported_calls()?.is_empty());
    Ok(())
}

#[test]
#[ignore = "uses local JAZZ package"]
fn installed_yielding_request_loads_the_graph_for_the_first_live_host() -> Result<()> {
    let root = std::env::var("OPENHOOD_GAME_DIR")?;
    let package =
        oh_dbpf::Package::open(std::path::Path::new(&root).join("Game/Bin/Jazz/JazzData.package"))?;
    let key = Tgi {
        type_id: GRAPH_TYPE,
        instance: 0xfa74_4ec1_ff90_a9a8,
        group: 0,
    };
    let _guard = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let world = mount()?;
    let mut got = None;
    let result = acquire(
        HOST,
        key,
        20_000,
        |tgi| {
            let entry = package
                .entries()
                .iter()
                .find(|entry| entry.tgi == tgi)
                .unwrap();
            Some(Ok(Some(Arc::new(
                parse_graph_definitions(&package.read(entry).unwrap()).unwrap(),
            ))))
        },
        Some(|id| {
            got = with_driver(id, |driver| driver.definition());
            1
        }),
    );
    assert_eq!(result, VIA_CALLBACK);
    let (loaded, graph) = got.unwrap();
    assert_eq!(loaded, key);
    assert_eq!(graph.actors.len(), 2);
    assert_eq!(graph.states.len(), 17);
    assert_eq!(graph.parameters.len(), 6);
    assert_eq!(graph.transitions.len(), graph.states.len());
    assert!(graph.transitions.contains_key(&0x8d31_b469));
    let x = 0x050c_5d67;
    for enable in [false, true] {
        let mut driver = SavedDriver::new_runtime(key, Arc::clone(&graph), 20_000);
        driver.set_actor(x, HOST);
        if enable {
            driver.set_param(0xb142_6b5f, 0x3a61_89a6);
        }
        let mut frame = crate::saved_sacs::Frame::default();
        assert!(driver.enter(x, 0x8d31_b469, &mut frame).is_ok());
        assert!(driver.advance(&mut frame, |id| id == HOST, || 0.));
        assert!(frame.changes.is_empty());
        assert!(!driver.needs_update());
        let animation = "a_fixture_x";
        driver.set_param_text(
            0x5e51_f1a1,
            Some(&animation.encode_utf16().collect::<Vec<_>>()),
        )?;
        assert_eq!(driver.request(x, 0x06b4_2934, 0x40, &mut frame), 0);
        assert!(driver.advance(&mut frame, |id| id == HOST, || 0.));
        let [crate::saved_sacs::TrackChange::Play {
            object,
            clip,
            priority,
            ticket,
            ..
        }] = &frame.changes[..]
        else {
            panic!("expected one dynamic clip, got {:?}", frame.changes);
        };
        assert_eq!(*object, HOST);
        assert_eq!(*priority, 20_000);
        assert_eq!(clip.type_id, oh_formats::types::CLIP);
        assert_eq!(clip.group, 0);
        assert_eq!(
            Some(clip.instance),
            crate::clip_ids::clip_instance_from_name(animation)
        );
        assert_eq!(ticket.mirrored, enable);
        assert_eq!(ticket.mask.unwrap().type_id, oh_formats::types::TRACK_MASK);
    }
    assert!(world.unsupported_calls()?.is_empty());
    Ok(())
}
