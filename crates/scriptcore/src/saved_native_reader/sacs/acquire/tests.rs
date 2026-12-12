use super::*;
use crate::saved_native_reader::{with_driver, SavedNativeReader, SavedPayload, TEST_WORLD};
use oh_formats::save_native::sacs::{parse_graph_definitions, Driver};
use oh_world::native_objects::{NativeObjectState, NativeObjects};

const HOST: u64 = 0xfedc_ba98_7654_3210;

fn key(group: u32) -> Tgi {
    Tgi {
        type_id: GRAPH_TYPE,
        group,
        instance: 0x1111_2222_3333_4444,
    }
}

fn graph() -> Arc<GraphDefinitions> {
    Arc::new(GraphDefinitions {
        name: 12,
        actors: [22].into(),
        parameters: [(1, 23)].into(),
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
            true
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
            Some(|code| code == LOAD_FAILURE)
        ),
        VIA_CALLBACK
    );
    assert!(world.unsupported_calls()?.is_empty());
    let mut rejected = 0;
    assert_eq!(
        acquire(
            HOST,
            key(2),
            -2,
            |_| Some(Ok(Some(graph()))),
            Some(|handle| {
                rejected = handle;
                false
            })
        ),
        NULL_RESULT
    );
    assert_eq!(rejected >> 24, u32::from(DRIVER_TAG));
    assert!(with_driver(rejected, |_| ()).is_none());
    assert_eq!(world.unsupported_calls()?.get(YIELDING), Some(&1));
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
            Some(|code| code == UNAVAILABLE)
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
            true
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
        assert!(driver.enter(x, 0x8d31_b469, &mut frame));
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
