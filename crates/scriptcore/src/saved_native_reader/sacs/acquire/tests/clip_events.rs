//! Script events of the clips a driver plays reach the driver's queue.

use super::props::{end_clips, resources, HIDING};
use super::release::*;
use super::*;
use crate::saved_event_queues::{
    release, retain,
    tests::{connect, drain},
};
use crate::saved_native_reader::{self as reader, component_queries, sacs};
use anyhow::Context;
use std::sync::{
    atomic::{AtomicU32, Ordering},
    Mutex,
};

const SACS: u32 = 0x50;
const ENTRY: u32 = 3;
const SCRIPT: u32 = 6;
const ONE_SHOT: u32 = 0;
const PERSISTENT: u32 = 1;

fn listen(handle: u32, subtype: u32, id: u32, operation: u32) {
    with_driver(handle, |driver| {
        driver.update_event_filter(SACS, subtype, id, operation);
    });
}

/// A driver whose script listens to every script event and state entry.
fn listening(handler: impl Fn([u32; 3]) + Send + Sync + 'static) -> (u32, u32) {
    let handle = acquire_on_host();
    let queue = connect(handler);
    with_driver(handle, |driver| driver.attach_queue(retain(queue)));
    listen(handle, SCRIPT, 0, PERSISTENT);
    listen(handle, ENTRY, 0, PERSISTENT);
    (handle, queue)
}

/// The same for a driver a save left on its way from state 1 to state 3.
fn restored() -> Result<(u32, u32)> {
    let saved = saved_on_the_way(LEAVE | WAIT_BRIDGE)?;
    close(acquire_on_host());
    let world = active(|reader| {
        reader.payloads[0] = Some(SavedPayload::Driver(Box::new(saved)));
        reader.sacs_drivers.insert(HOST, vec![0]);
        reader.handle
    });
    let handle = reader::load_object(world, 0);
    let queue = connect(|_| ());
    with_driver(handle, |driver| driver.attach_queue(retain(queue)));
    listen(handle, SCRIPT, 0, PERSISTENT);
    Ok((handle, queue))
}

fn enter(handle: u32, state: u32) {
    sacs::enter_sacs_state(handle, SOURCE, state);
    sacs::update_sacs();
}

fn play(seconds: f32) {
    assert!(component_queries::playback::advance(seconds, seconds));
}

#[test]
fn each_event_is_sent_once_when_playback_reaches_its_time() -> Result<()> {
    world!(world);
    let (handle, queue) = listening(|_| ());
    enter(handle, 2);
    // The clip starts before the script hears that the state was entered.
    assert_eq!(drain(queue), [(SCRIPT, 100), (ENTRY, 2)]);
    play(0.125);
    assert_eq!(drain(queue), []);
    play(0.125);
    assert_eq!(drain(queue), [(SCRIPT, 101)]);
    play(0.);
    assert_eq!(drain(queue), []);
    end_clips();
    assert_eq!(drain(queue), [(SCRIPT, 102)]);
    end_clips();
    assert_eq!(drain(queue), []);
    release(queue);
    assert!(world.unsupported_calls()?.is_empty());
    Ok(())
}

#[test]
fn one_long_frame_sends_all_events_in_order() -> Result<()> {
    world!(world);
    let (handle, queue) = listening(|_| ());
    enter(handle, 2);
    drain(queue);
    play(60.);
    assert_eq!(drain(queue), [(SCRIPT, 101), (SCRIPT, 102)]);
    release(queue);
    assert!(world.unsupported_calls()?.is_empty());
    Ok(())
}

#[test]
fn a_one_shot_handler_hears_one_event_and_a_persistent_one_every_replay() -> Result<()> {
    world!(world);
    let handle = acquire_on_host();
    let queue = connect(|_| ());
    with_driver(handle, |driver| driver.attach_queue(retain(queue)));
    listen(handle, SCRIPT, 102, ONE_SHOT);
    listen(handle, SCRIPT, 101, PERSISTENT);
    for expected in [[(SCRIPT, 101), (SCRIPT, 102)].as_slice(), &[(SCRIPT, 101)]] {
        enter(handle, 2);
        play(0.5);
        assert_eq!(drain(queue), expected);
        end_clips();
        end_clips();
    }
    release(queue);
    assert!(world.unsupported_calls()?.is_empty());
    Ok(())
}

#[test]
fn an_interrupted_clip_sends_the_rest_to_its_own_driver() -> Result<()> {
    world!(world);
    let (handle, queue) = listening(|_| ());
    enter(handle, 2);
    play(0.25);
    drain(queue);
    let (other, theirs) = listening(|_| ());
    enter(other, 3);
    assert_eq!(playing(), clip(3).instance);
    assert_eq!(drain(queue), [(SCRIPT, 102)]);
    assert_eq!(drain(theirs), [(ENTRY, 3)]);
    component_queries::stop_all_animation(HOST);
    assert_eq!(drain(theirs), [(SCRIPT, 103)]);
    component_queries::stop_all_animation(HOST);
    end_clips();
    assert_eq!(drain(queue), []);
    assert_eq!(drain(theirs), []);
    release(queue);
    release(theirs);
    assert!(world.unsupported_calls()?.is_empty());
    Ok(())
}

#[test]
fn a_driver_dropped_by_the_stop_of_its_host_still_sends_the_rest() -> Result<()> {
    world!(world);
    let (handle, queue) = listening(|_| ());
    enter(handle, 2);
    drain(queue);
    assert_eq!(reader::stop_all_animation(HOST), 0);
    assert!(with_driver(handle, |_| ()).is_none());
    assert_eq!(drain(queue), [(SCRIPT, 101), (SCRIPT, 102)]);
    release(queue);
    assert!(world.unsupported_calls()?.is_empty());
    Ok(())
}

#[test]
fn a_restored_driver_dropped_by_the_stop_of_its_host_sends_the_rest() -> Result<()> {
    world!(world);
    let (handle, queue) = restored()?;
    sacs::update_sacs();
    assert_eq!(playing(), clip(2).instance);
    assert_eq!(drain(queue), [(SCRIPT, 100)]);
    assert_eq!(reader::stop_all_animation(HOST), 0);
    assert!(!driver_lives(handle));
    assert_eq!(drain(queue), [(SCRIPT, 101), (SCRIPT, 102)]);
    release(queue);
    assert!(world.unsupported_calls()?.is_empty());
    Ok(())
}

/// The save keeps the pose of a clip, not the driver's hold on it.
#[test]
fn a_clip_restored_from_a_save_sends_nothing() -> Result<()> {
    world!(world);
    let (_, queue) = restored()?;
    active(|reader| {
        let host = reader.components.get_mut(&HOST).unwrap();
        host.restore_sample(clip(2), 0.125);
    });
    assert_eq!(playing(), clip(2).instance);
    play(60.);
    component_queries::stop_all_animation(HOST);
    assert_eq!(playing(), 0);
    assert_eq!(drain(queue), []);
    release(queue);
    assert!(world.unsupported_calls()?.is_empty());
    Ok(())
}

/// Saves the host and its driver in the middle of a clip and loads both, up
/// to the first frame.
fn save_and_load(handle: u32) -> Result<(u32, u32)> {
    use component_queries::playback::save::{Lost, Owner};
    use oh_formats::lot::ANIMATION_COMPONENT;
    let driver = with_driver(handle, |driver| driver.persisted(|_| None)).unwrap();
    let driver = driver.context("the driver was not saved")?;
    let owner = Owner {
        guid: HOST,
        sim: false,
        clock: false,
    };
    let mut lost = Lost::default();
    let record = active(|reader| {
        let tracks = reader.components[&HOST].tracks().unwrap();
        tracks.written(owner, &[1, 0, 0], &mut lost)
    })?;
    let record = record.context("no track was saved")?;
    assert!(lost.is_empty());
    // The world ends here. A closed driver would still go its way.
    component_queries::stop_all_animation(HOST);
    active(|reader| {
        reader.runtime_drivers.remove(&handle);
        reader.runtime_driver_hosts.remove(&handle);
        reader.object_handles.remove(&handle);
        reader.saved_sacs_resumed = false;
    });
    let object = crate::saved_world_objects::tests::recorded(&[(ANIMATION_COMPONENT, 7, &record)])?;
    restore(vec![SavedDriver::new(driver, graph_with_exit())?]);
    let world = active(|reader| {
        let host = component_queries::SavedComponents::from_saved(&object);
        reader.components.insert(HOST, host);
        reader.handle
    });
    let handle = reader::load_object(world, 0);
    let queue = connect(|_| ());
    with_driver(handle, |driver| driver.attach_queue(retain(queue)));
    listen(handle, SCRIPT, 0, PERSISTENT);
    listen(handle, ENTRY, 0, PERSISTENT);
    sacs::resume_saved_sacs();
    // A load reports one end to a script that slept over the save. No script
    // runs here, and only some tests register the callback that takes it.
    component_queries::playback::dispatch_finished(HOST);
    sacs::update_sacs();
    Ok((handle, queue))
}

/// The save catches a driver between two states. It goes on to the next one
/// when the clip of its save ends and not with the first frame, and its
/// script hears the rest of the clip.
#[test]
fn a_driver_saved_in_a_clip_waits_for_the_rest_of_it_after_a_load() -> Result<()> {
    world!(world);
    let (handle, queue) = listening(|_| ());
    enter(handle, 1);
    assert_eq!(sacs::request_state(handle, SOURCE, 3, LEAVE, 0, 0, 0), 0);
    while playing() != clip(2).instance {
        end_clips();
    }
    play(0.25);
    release(queue);

    let (handle, queue) = save_and_load(handle)?;
    let shown = || {
        active(|reader| {
            let sample = reader.components[&HOST].samples().unwrap()[0];
            (sample.clip_instance, sample.seconds)
        })
    };
    assert_eq!(shown(), (clip(2).instance, 0.25));
    assert!(reader::has_pending_sacs());
    assert_eq!(drain(queue), []);
    play(0.125);
    sacs::update_sacs();
    assert_eq!(shown().0, clip(2).instance);

    // A second save of the restored driver still names the clip.
    release(queue);
    let (_, queue) = save_and_load(handle)?;
    assert_eq!(shown(), (clip(2).instance, 0.375));
    assert!(reader::has_pending_sacs());
    end_clips();
    assert_eq!(playing(), clip(3).instance);
    assert_eq!(drain(queue), [(SCRIPT, 102), (ENTRY, 3)]);
    release(queue);
    assert!(world.unsupported_calls()?.is_empty());
    Ok(())
}

#[test]
fn a_released_driver_that_leaves_in_a_pass_still_sends_the_rest() -> Result<()> {
    const INTERRUPT: u32 = 2;
    world!(world);
    let (handle, queue) = listening(|_| ());
    enter(handle, 2);
    drain(queue);
    let flags = LEAVE | INTERRUPT;
    assert_eq!(sacs::request_state(handle, SOURCE, 3, flags, 0, 0, 0), 0);
    close(handle);
    assert!(driver_lives(handle));
    sacs::update_sacs();
    assert!(!driver_lives(handle));
    assert_eq!(playing(), clip(3).instance);
    assert_eq!(drain(queue), [(SCRIPT, 101), (SCRIPT, 102), (ENTRY, 3)]);
    release(queue);
    assert!(world.unsupported_calls()?.is_empty());
    Ok(())
}

#[test]
fn a_handler_may_change_the_state_machine_and_destroy_objects() -> Result<()> {
    world!(world);
    let maker = acquire_on_host();
    enter(maker, 1);
    let cup = prop();
    static DRIVER: AtomicU32 = AtomicU32::new(0);
    let (handle, queue) = listening(move |[_, subtype, id]| {
        if (subtype, id) == (SCRIPT, 101) {
            let handle = DRIVER.load(Ordering::Acquire);
            assert!(reader::destroy_dynamic(cup).is_some());
            sacs::enter_sacs_state(handle, SOURCE, 3);
            sacs::update_sacs();
        }
    });
    DRIVER.store(handle, Ordering::Release);
    enter(handle, 2);
    drain(queue);
    play(0.25);
    assert_eq!(playing(), clip(3).instance);
    assert_eq!(reader::object_is_valid(cup), 0);
    // The new entry stops the clip, which still owes its last event.
    assert_eq!(drain(queue), [(SCRIPT, 101), (SCRIPT, 102), (ENTRY, 3)]);
    release(queue);
    assert!(world.unsupported_calls()?.is_empty());
    Ok(())
}

#[test]
fn a_handler_decides_whether_the_next_event_of_the_frame_is_heard() -> Result<()> {
    world!(world);
    static DRIVER: AtomicU32 = AtomicU32::new(0);
    let handle = acquire_on_host();
    DRIVER.store(handle, Ordering::Release);
    let queue = connect(|[_, _, id]| {
        if id == 101 {
            listen(DRIVER.load(Ordering::Acquire), SCRIPT, 102, ONE_SHOT);
        }
    });
    with_driver(handle, |driver| driver.attach_queue(retain(queue)));
    listen(handle, SCRIPT, 101, ONE_SHOT);
    enter(handle, 2);
    play(1.);
    assert_eq!(drain(queue), [(SCRIPT, 101), (SCRIPT, 102)]);
    release(queue);
    assert!(world.unsupported_calls()?.is_empty());
    Ok(())
}

#[test]
fn events_after_the_host_was_destroyed_have_no_recipient() -> Result<()> {
    world!(world);
    let (handle, queue) = listening(|[_, _, id]| {
        if id == 101 {
            active(|world| world.pending_adds_started = true);
            assert!(reader::destroy_saved(HOST).unwrap().is_some());
        }
    });
    enter(handle, 2);
    drain(queue);
    play(1.);
    assert_eq!(drain(queue), [(SCRIPT, 101)]);
    release(queue);
    assert!(world.unsupported_calls()?.is_empty());
    Ok(())
}

/// Gives the host a visual state and says whether its model draws.
fn visual_host() {
    use oh_world::native_objects::appearance::Appearance;
    active(|reader| {
        let shown = Appearance::from_catalog(true, true);
        reader.world.restore_appearance(HOST, shown);
    });
}

fn hidden() -> bool {
    reader::object_hidden_flags(HOST) & 1 != 0
}

fn play_hiding(object: u64) {
    let mut key = [0; 16];
    key[4..8].copy_from_slice(&4u32.to_le_bytes());
    key[8..].copy_from_slice(&HIDING.to_le_bytes());
    component_queries::playback::play_animation(object, 1, key, 1., false);
}

#[test]
fn a_clip_hides_and_shows_its_object_without_a_state_machine() -> Result<()> {
    world!(world);
    acquire_on_host();
    visual_host();
    active(|reader| {
        // An ordinary object, not one of the interface.
        let object = component_queries::SavedComponents::created_object(true);
        reader.components.insert(HOST, object);
    });
    assert!(!hidden());
    play_hiding(HOST);
    assert!(hidden(), "the event at the start of the clip");
    play(0.125);
    assert!(hidden());
    play(0.125);
    assert!(!hidden());
    play(0.125);
    assert!(hidden());
    // These events do not outlive a stop, so the object stays hidden.
    component_queries::stop_all_animation(HOST);
    assert!(hidden());
    play_hiding(HOST);
    play(60.);
    assert!(!hidden(), "the event at the end of the clip");
    assert!(world.unsupported_calls()?.is_empty());
    Ok(())
}

#[test]
fn a_hidden_sim_lets_go_of_the_effects_that_end_by_themselves() -> Result<()> {
    use oh_world::native_objects::{appearance::Appearance, NativeParent, NativeTransform};
    world!(world);
    acquire_on_host();
    active(|reader| {
        let mut host = reader
            .world
            .get(reader.world.handle_for_guid(HOST).unwrap())
            .unwrap()
            .clone();
        host.spatial.slots = true;
        host.destination_frame = Some(Default::default());
        host.transform = Some(NativeTransform {
            position: [0.; 3],
            rotation: [0., 0., 0., 1.],
            parent: None,
        });
        reader.world = NativeObjects::from_saved([host])?;
        let shown = Appearance::from_catalog(true, true);
        reader.world.restore_appearance(HOST, shown);
        let sim = component_queries::SavedComponents::created_sim(clip(1), true);
        reader.components.insert(HOST, sim);
        Ok::<_, anyhow::Error>(())
    })?;
    let [kept, freed] = [false, true].map(|ends| {
        let effect = reader::swarm::create(Some("fixture".into()));
        reader::swarm::set_auto_destroy(effect, ends);
        active(|reader| {
            let hand = NativeParent {
                guid: HOST,
                slot_hash: 0x8401_0000,
                flags: [0; 2],
            };
            let frame = [[1., 0., 0., 0.], [0., 1., 0., 0.], [0., 0., 1., 0.]];
            let attached = reader.world.attach_to_slot(effect, hand, frame, false);
            assert!(attached.is_some());
        });
        effect
    });
    play_hiding(HOST);
    assert!(hidden());
    let attached = active(|reader| {
        reader
            .world
            .children(HOST)
            .map(|c| c.guid)
            .collect::<Vec<_>>()
    });
    assert_eq!(attached, [kept]);
    assert_eq!(reader::object_is_valid(freed), 1);
    assert!(world.unsupported_calls()?.is_empty());
    Ok(())
}

#[test]
fn an_object_of_the_interface_hides_only_its_model() -> Result<()> {
    world!(world);
    acquire_on_host();
    visual_host();
    let drawn = || {
        active(|reader| {
            reader.world.advance_material_blends(0.);
            !reader.world.model_draw_state(HOST).unwrap().hidden
        })
    };
    play_hiding(HOST);
    assert!(!hidden());
    assert!(!drawn());
    play(60.);
    assert!(!hidden());
    assert!(drawn());
    assert!(world.unsupported_calls()?.is_empty());
    Ok(())
}

#[test]
fn script_events_see_the_visibility_events_before_them() -> Result<()> {
    use crate::saved_sacs::{Listener, TrackChange};
    static SEEN: Mutex<Vec<(u32, bool)>> = Mutex::new(Vec::new());
    world!(world);
    let (handle, queue) = listening(|[_, _, id]| SEEN.lock().unwrap().push((id, hidden())));
    visual_host();
    active(|reader| {
        let mut object = component_queries::SavedComponents::created_object(true);
        let change = TrackChange::Play {
            object: HOST,
            priority: 1,
            clip: Tgi {
                instance: HIDING,
                ..clip(1)
            },
            speed: 1.,
            turn: crate::saved_sacs::Turn::UnlessYielding,
            ticket: Arc::default(),
        };
        assert!(object.apply_sacs(change, Listener::Live(handle)).is_ok());
        reader.components.insert(HOST, object);
    });
    play(60.);
    assert_eq!(
        *SEEN.lock().unwrap(),
        [(100, false), (101, true), (102, false)]
    );
    assert!(!hidden());
    drain(queue);
    release(queue);
    assert!(world.unsupported_calls()?.is_empty());
    Ok(())
}

/// The reaper's script waits for event 102 of the victim's graph to turn the
/// victim into a ghost, and reaps the same Sim again without it.
#[test]
#[ignore = "requires the installed JAZZ and animation packages"]
fn installed_death_graph_sends_the_ghost_event_once() -> Result<()> {
    const DEATH: Tgi = Tgi {
        type_id: GRAPH_TYPE,
        group: 0,
        instance: 0xbb78_7c50_667a_9366,
    };
    let _guard = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let world = mount()?;
    close(acquire_on_host());
    let name = oh_formats::audio_tuning::name_hash;
    let victim = name("y");
    for (pose, rise) in [
        ("PoseElectrocution", "ElectrocutionToFloat"),
        ("PoseStarvation", "StarvationToFloat"),
        ("PoseFreeze", "FreezeToFloat"),
    ] {
        let bytes = crate::object_factory::saved_or_catalog(DEATH)?.expect("death graph");
        let graph = parse_graph_definitions(&bytes)?;
        let handle = acquire_driver_with(HOST, DEATH, -2, |_| Ok(Some(Arc::new(graph))));
        assert_eq!(handle >> 24, u32::from(DRIVER_TAG));
        with_driver(handle, |driver| driver.set_actor(victim, HOST));
        let queue = connect(|_| ());
        with_driver(handle, |driver| driver.attach_queue(retain(queue)));
        // Persistent, so that a second event would show.
        listen(handle, SCRIPT, 0, PERSISTENT);
        sacs::enter_sacs_state(handle, victim, name("Enter"));
        let mut heard = Vec::new();
        for (state, seconds) in [(pose, 20.), (rise, 20.), ("GhostFloating", 5.)] {
            let code = sacs::request_state(handle, victim, name(state), LEAVE, 0, 0, 0);
            assert_eq!(code, 0, "{state}");
            let mut left = seconds;
            while left > 0. {
                sacs::update_sacs();
                play(1. / 30.);
                left -= 1. / 30.;
            }
            heard.push(drain(queue));
            println!("{state}: {:?}", heard.last());
        }
        let ghost = heard
            .iter()
            .flatten()
            .filter(|&&event| event == (SCRIPT, 102));
        assert_eq!(ghost.count(), 1, "{pose}");
        close(handle);
        release(queue);
    }
    assert!(world.unsupported_calls()?.is_empty());
    Ok(())
}

/// A Sim who reads in a chair puts the book away on event 100 of the last
/// state. Only the clip of the book has it, so the book needs Animation.
#[test]
#[ignore = "requires the installed catalog, JAZZ and animation packages"]
fn installed_book_tells_a_seated_reader_to_put_it_away() -> Result<()> {
    use oh_formats::{objd, types};
    const READ: Tgi = Tgi {
        type_id: GRAPH_TYPE,
        group: 0,
        instance: 0x67ba_5a19_c785_1a6a,
    };
    const BOOK: Tgi = Tgi {
        type_id: types::OBJD,
        group: 0,
        instance: 0x3a6,
    };
    let _guard = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let world = mount()?;
    close(acquire_on_host());
    let read = |key| crate::object_factory::saved_or_catalog(key)?.context("not installed");
    let link = objd::model_link(&read(BOOK)?)?.context("no OBJK")?;
    let (model, _, animation) =
        crate::object_factory::catalog_parts(&read(link)?, false, false, None)?;
    let book = reader::stage_catalog_object(BOOK, model, animation)?.guid;

    let graph = Arc::new(parse_graph_definitions(&read(READ)?)?);
    let handle = acquire_driver_with(HOST, READ, -2, |_| Ok(Some(graph)));
    let name = oh_formats::audio_tuning::name_hash;
    let queue = connect(|_| ());
    with_driver(handle, |driver| {
        driver.set_actor(name("x"), HOST);
        driver.set_actor(name("book"), book);
        for parameter in ["isSitting", "inInventory"] {
            driver.set_param(name(parameter), name("yes"));
        }
        driver.attach_queue(retain(queue));
    });
    sacs::enter_sacs_state(handle, name("x"), name("Enter"));
    let mut heard = Vec::new();
    for state in ["ReadBook", "Exit"] {
        listen(handle, SCRIPT, 100, PERSISTENT);
        let target = name(state);
        assert_eq!(
            sacs::request_state(handle, name("x"), target, 0x40, 0, 0, 0),
            0
        );
        for _ in 0..300 {
            sacs::update_sacs();
            play(1. / 30.);
        }
        heard.push(drain(queue));
    }
    assert_eq!(heard, [vec![], vec![(SCRIPT, 100)]]);
    release(queue);
    assert!(world.unsupported_calls()?.is_empty());
    Ok(())
}
