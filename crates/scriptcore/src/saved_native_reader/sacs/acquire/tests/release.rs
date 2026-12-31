//! Closing a driver's handle ends only the script's hold on it.

use super::props::{end_clips as next_frame, resources};
use super::*;
use crate::saved_native_reader::{self as reader, component_queries, sacs};
use oh_formats::save_native::sacs::{Action, ClipSource, State};

pub(super) const LEAVE: u32 = 0x40;
pub(super) const WAIT_BRIDGE: u32 = 0x20;
pub(super) const SOURCE: u32 = 22;
pub(super) const CUP: u32 = 23;
/// A state without a clip.
pub(super) const IDLE: u32 = 6;
/// A state that plays on a role the graph does not declare.
pub(super) const BROKEN: u32 = 7;

/// One clip per state, as `resources` mounts them.
pub(super) fn clip(state: u32) -> Tgi {
    Tgi {
        type_id: oh_formats::types::CLIP,
        group: 4,
        instance: [73, 76, 77][state as usize - 1],
    }
}

/// `Enter` (1) creates a prop and plays, `Loop` (2) and `Exit` (3) play.
pub(super) fn graph_with_exit() -> Arc<GraphDefinitions> {
    let mut graph = graph();
    let definitions = Arc::get_mut(&mut graph).unwrap();
    definitions.actors.insert(CUP);
    let play = |actor, state| Action::Animate {
        ik: Default::default(),
        actor: Some(actor),
        clip: Some(ClipSource::Key(clip(state))),
        mask: None,
        flags: 0,
        priority: 0,
        blend: [0; 2],
        speed: 1f32.to_bits(),
        links: vec![],
    };
    let prop = Action::Prop {
        actor: Some(CUP),
        parameter: None,
        resource: super::props::PROP,
        links: vec![2],
    };
    let state = |nodes: Vec<(u32, Action)>, successors| State {
        flags: 2,
        overlay: 6,
        successors,
        roots: nodes.first().map(|&(id, _)| id).into_iter().collect(),
        nodes: nodes.into_iter().collect(),
    };
    definitions.transitions = [
        (1, state(vec![(1, prop), (2, play(SOURCE, 1))], vec![2])),
        (2, state(vec![(2, play(SOURCE, 2))], vec![3, BROKEN])),
        (3, state(vec![(2, play(SOURCE, 3))], vec![])),
        (IDLE, state(vec![], vec![2])),
        (BROKEN, state(vec![(2, play(99, 3))], vec![])),
    ]
    .into();
    definitions.states = definitions.transitions.keys().copied().collect();
    graph
}

pub(super) fn acquire_on_host() -> u32 {
    acquire_graph_on_host(graph_with_exit())
}

pub(super) fn acquire_graph_on_host(graph: Arc<GraphDefinitions>) -> u32 {
    let handle = acquire_driver_with(HOST, key(2), -2, |_| Ok(Some(graph)));
    assert_eq!(handle >> 24, u32::from(DRIVER_TAG));
    // Several clients drive this host, which has no rig for `SetActor`.
    with_driver(handle, |driver| driver.set_actor(SOURCE, HOST));
    let mut readers = READERS.lock().unwrap();
    let components = &mut readers.active.as_mut().unwrap().components;
    components.entry(HOST).or_insert_with(|| {
        let mut host = component_queries::SavedComponents::created_object(true);
        host.apply_animation_options(true, false);
        host
    });
    handle
}

pub(super) fn active<R>(read: impl FnOnce(&mut Reader) -> R) -> R {
    read(READERS.lock().unwrap().active.as_mut().unwrap())
}

pub(super) fn driver_lives(handle: u32) -> bool {
    active(|reader| {
        reader.runtime_drivers.contains_key(&handle) || reader.object_handles.contains_key(&handle)
    })
}

pub(super) fn playing() -> u64 {
    clip_on(HOST)
}

pub(super) fn clip_on(object: u64) -> u64 {
    active(|reader| {
        let samples = reader.components[&object].samples().unwrap_or_default();
        samples.first().map_or(0, |sample| sample.clip_instance)
    })
}

pub(super) fn prop() -> u64 {
    active(|reader| {
        assert_eq!(reader.dynamic.len(), 1);
        *reader.dynamic.keys().next().unwrap()
    })
}

macro_rules! world {
    ($world:ident) => {
        let _guard = TEST_WORLD
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let $world = mount()?;
        let _resources = resources()?;
    };
}
pub(super) use world;

pub(super) fn close(handle: u32) {
    release_object(handle, u32::from(DRIVER_TAG));
}

#[test]
fn a_released_driver_finishes_its_transitions_and_keeps_the_prop_until_the_last_clip() -> Result<()>
{
    world!(world);
    let handle = acquire_on_host();
    sacs::enter_sacs_state(handle, SOURCE, 1);
    sacs::update_sacs();
    let cup = prop();
    assert_eq!(sacs::request_state(handle, SOURCE, 3, LEAVE, 0, 0, 0), 0);
    close(handle);
    // The script is done with the handle.
    assert!(with_driver(handle, |_| ()).is_none());
    assert_eq!(sacs::request_state(handle, SOURCE, 2, LEAVE, 0, 0, 0), -2);
    sacs::enter_sacs_state(handle, SOURCE, IDLE);
    reader::set_driver_actor(handle, SOURCE, 0);
    assert_eq!(sacs::pause(handle, SOURCE, true), 0);
    close(handle);
    // The driver is not: both remaining states play, prop in hand.
    for state in [1, 2, 3] {
        assert_eq!(playing(), clip(state).instance);
        assert_eq!(reader::object_is_valid(cup), 1, "state {state}");
        next_frame();
    }
    assert_eq!(reader::object_is_valid(cup), 0);
    assert!(!driver_lives(handle));
    assert!(!reader::has_pending_sacs());
    assert_eq!(reader::object_is_valid(HOST), 1);
    assert!(world.unsupported_calls()?.is_empty());
    Ok(())
}

#[test]
fn an_idle_driver_without_props_goes_with_its_handle() -> Result<()> {
    world!(world);
    let handle = acquire_on_host();
    sacs::enter_sacs_state(handle, SOURCE, 2);
    sacs::update_sacs();
    // The arrival took the destination; the clip needs no driver.
    close(handle);
    let fresh = acquire_on_host();
    close(fresh);
    sacs::update_sacs();
    assert!(!driver_lives(handle));
    assert_eq!(playing(), clip(2).instance);
    assert!(!driver_lives(fresh));
    assert!(world.unsupported_calls()?.is_empty());
    Ok(())
}

#[test]
fn a_released_source_still_answers_the_driver_that_waits_on_its_bridge() -> Result<()> {
    world!(world);
    let source = acquire_on_host();
    let target = acquire_on_host();
    sacs::enter_sacs_state(source, SOURCE, 1);
    sacs::update_sacs();
    let cup = prop();
    // The next client waits for the old one to leave before it moves on.
    sacs::enter_sacs_state(target, SOURCE, IDLE);
    sacs::update_sacs();
    let wait = LEAVE | WAIT_BRIDGE;
    assert_eq!(sacs::request_state(target, SOURCE, 2, wait, 0, 0, 0), 0);
    assert_eq!(
        sacs::request_state(source, SOURCE, 3, LEAVE, 0, target, SOURCE),
        0
    );
    close(source);
    let mut played = Vec::new();
    for _ in 0..4 {
        played.push(playing());
        next_frame();
    }
    assert_eq!(played, [73, 76, 77, 76]);
    assert!(!driver_lives(source));
    assert_eq!(reader::object_is_valid(cup), 0);
    assert!(driver_lives(target));
    assert!(world.unsupported_calls()?.is_empty());
    Ok(())
}

#[test]
fn a_bridge_to_a_driver_that_is_gone_does_not_spoil_the_save() -> Result<()> {
    use crate::native_writer::{create, destroy, save_object};
    world!(world);
    let source = acquire_on_host();
    let target = acquire_on_host();
    sacs::enter_sacs_state(source, SOURCE, 1);
    sacs::update_sacs();
    assert_eq!(
        sacs::request_state(source, SOURCE, 3, LEAVE, 0, target, SOURCE),
        0
    );
    close(target);
    let writer = create();
    // The target may have left by the time of the save or be about to.
    assert_eq!(save_object(writer, target), -1);
    assert_eq!(save_object(writer, source), 0);
    active(sacs::release::retire_idle);
    assert!(!driver_lives(target));
    assert_eq!(save_object(writer, target), -1);
    assert_eq!(save_object(writer, source), 0);
    close(source);
    // A closed handle names nothing for the script, in a save as well.
    assert!(driver_lives(source));
    assert_eq!(save_object(writer, source), -1);
    destroy(writer);
    assert!(world.unsupported_calls()?.is_empty());
    Ok(())
}

#[test]
fn a_released_driver_that_never_goes_idle_leaves_with_its_host() -> Result<()> {
    world!(world);
    let handle = acquire_on_host();
    sacs::enter_sacs_state(handle, SOURCE, 1);
    sacs::update_sacs();
    let cup = prop();
    next_frame();
    // Nobody answers this bridge.
    let wait = LEAVE | WAIT_BRIDGE;
    assert_eq!(sacs::request_state(handle, SOURCE, 3, wait, 0, 0, 0), 0);
    close(handle);
    for _ in 0..5 {
        next_frame();
    }
    assert!(driver_lives(handle));
    assert_eq!(reader::object_is_valid(cup), 1);
    active(|reader| reader::release_sacs_drivers(reader, HOST));
    assert!(!driver_lives(handle));
    assert_eq!(reader::object_is_valid(cup), 0);
    assert!(active(|reader| reader.closed_drivers.is_empty()));
    assert!(world.unsupported_calls()?.is_empty());
    Ok(())
}

#[test]
fn a_released_driver_whose_transition_is_refused_does_not_stay() -> Result<()> {
    world!(world);
    let handle = acquire_on_host();
    sacs::enter_sacs_state(handle, SOURCE, 2);
    sacs::update_sacs();
    assert_eq!(
        sacs::request_state(handle, SOURCE, BROKEN, LEAVE, 0, 0, 0),
        0
    );
    close(handle);
    assert!(driver_lives(handle));
    next_frame();
    assert!(!driver_lives(handle));
    assert_eq!(
        world.unsupported_calls()?.get("SACS_RequestStateImpl"),
        Some(&1)
    );
    Ok(())
}

/// A driver on `HOST` saved on the way from state 1 to state 3.
pub(super) fn saved_on_the_way(flags: u32) -> Result<SavedDriver> {
    use oh_formats::save_native::sacs::{Actor, Track};
    let actor = Actor {
        name: SOURCE,
        version: 0,
        object: HOST,
        extra_options: vec![],
        extension: None,
        states: [1, 1, 0, 2, 1, 3],
        flags,
        control: 0,
        queued_states: vec![],
        operations: vec![],
        track: Track {
            flags: [0; 2],
            options: vec![],
            layers: vec![],
            counter: 0,
        },
    };
    SavedDriver::new(
        Driver {
            graph: key(2),
            priority: Some(-2),
            header_reserved: 0,
            extra_options: vec![],
            actors: vec![actor],
            selected_actor: 0,
            parameter_flags: [0; 2],
            parameters: vec![],
            text_parameters: vec![],
        },
        graph_with_exit(),
    )
}

#[test]
fn a_role_an_older_build_saved_in_its_bridge_wait_goes_on_once_loaded() -> Result<()> {
    world!(world);
    let saved = saved_on_the_way(LEAVE | 0x20)?;
    close(acquire_on_host());
    active(|reader| {
        reader.payloads[0] = Some(SavedPayload::Driver(Box::new(saved)));
        reader.sacs_drivers.insert(HOST, vec![0]);
    });
    reader::load_object(world.handle(), 0);
    sacs::update_sacs();
    assert_eq!(playing(), clip(2).instance);
    Ok(())
}

/// Puts `drivers` in place of the saved objects. The host lists them all.
pub(super) fn restore(drivers: Vec<SavedDriver>) {
    close(acquire_on_host());
    active(|reader| {
        reader
            .sacs_drivers
            .insert(HOST, (0..).take(drivers.len()).collect());
        reader.saved_payload_count = drivers.len();
        reader.payloads = drivers
            .into_iter()
            .map(|driver| Some(SavedPayload::Driver(Box::new(driver))))
            .collect();
    });
}

#[test]
fn a_load_schedules_a_restored_driver_that_nobody_asks_for_anything() -> Result<()> {
    world!(world);
    restore(vec![saved_on_the_way(LEAVE)?]);
    let [first, second] = [0; 2].map(|n| reader::load_object(world.handle(), n));
    assert!(!reader::has_pending_sacs());
    sacs::resume_saved_sacs();
    // One update for the driver, however many handles name it.
    assert_eq!(sacs::update_sacs(), 1);
    assert_eq!(playing(), clip(2).instance);
    next_frame();
    assert_eq!(playing(), clip(3).instance);
    next_frame();
    assert!(!reader::has_pending_sacs());
    // The load is over: a later frame starts nothing again.
    sacs::resume_saved_sacs();
    assert!(!reader::has_pending_sacs());
    assert!(driver_lives(first) && driver_lives(second));
    Ok(())
}

#[test]
fn a_load_schedules_a_restored_driver_that_only_its_host_holds() -> Result<()> {
    world!(_world);
    restore(vec![saved_on_the_way(LEAVE)?]);
    sacs::resume_saved_sacs();
    sacs::update_sacs();
    assert_eq!(playing(), clip(2).instance);
    next_frame();
    assert_eq!(playing(), clip(3).instance);
    // Then it is dropped like a driver whose handle a script has closed.
    next_frame();
    active(|reader| {
        assert!(reader.object_handles.is_empty());
        assert!(reader.closed_drivers.is_empty());
    });
    Ok(())
}

#[test]
fn a_restored_bridge_wait_ends_with_the_answer_of_its_restored_source() -> Result<()> {
    use oh_formats::save_native::sacs::DriverOperation;
    world!(_world);
    let edited = |edit: &dyn Fn(&mut Driver)| -> Result<SavedDriver> {
        let mut saved = saved_on_the_way(LEAVE)?.persisted(|_| None).unwrap();
        edit(&mut saved);
        SavedDriver::new(saved, graph_with_exit())
    };
    let waiting = edited(&|saved| {
        saved.actors[0].flags = LEAVE | WAIT_BRIDGE;
        saved.actors[0].control = 5;
    })?;
    let source = edited(&|saved| {
        saved.actors[0].operations = vec![DriverOperation {
            state: 3,
            value: SOURCE,
            driver: 0,
        }];
    })?;
    restore(vec![waiting, source]);
    let current = |ordinal: usize| {
        active(|reader| {
            let Some(Some(SavedPayload::Driver(driver))) = reader.payloads.get(ordinal) else {
                unreachable!()
            };
            driver.persisted(|_| Some(0)).unwrap().actors[0].states[0]
        })
    };
    sacs::resume_saved_sacs();
    sacs::update_sacs();
    // The source is on its way, the other one stands and waits.
    assert_eq!((current(0), current(1)), (1, 2));
    next_frame();
    assert_eq!((current(0), current(1)), (1, 3));
    next_frame();
    assert_eq!(current(0), 2);
    Ok(())
}

#[test]
fn a_restored_driver_goes_on_after_its_last_handle_is_closed() -> Result<()> {
    world!(world);
    let saved = saved_on_the_way(LEAVE)?;
    close(acquire_on_host());
    active(|reader| {
        reader.payloads[0] = Some(SavedPayload::Driver(Box::new(saved)));
        reader.sacs_drivers.insert(HOST, vec![0]);
    });
    let [first, second] = [0; 2].map(|n| reader::load_object(world.handle(), n));
    close(first);
    assert!(!driver_lives(first));
    assert!(with_driver(second, |_| ()).is_some());
    close(second);
    assert!(with_driver(second, |_| ()).is_none());
    sacs::update_sacs();
    assert_eq!(playing(), clip(2).instance);
    next_frame();
    assert_eq!(playing(), clip(3).instance);
    assert!(!driver_lives(second));
    Ok(())
}

#[test]
fn stopping_an_object_resets_its_drivers_and_closes_their_handles() -> Result<()> {
    world!(world);
    let handles = [0; 2].map(|_| acquire_on_host());
    sacs::enter_sacs_state(handles[0], SOURCE, 1);
    sacs::update_sacs();
    let cup = prop();
    assert_ne!(playing(), 0);
    // A client of another object waits for the first driver to leave.
    let waiter = acquire_on_host();
    active(|reader| reader.runtime_driver_hosts.insert(waiter, HOST + 1));
    sacs::enter_sacs_state(waiter, SOURCE, IDLE);
    sacs::update_sacs();
    let wait = LEAVE | WAIT_BRIDGE;
    assert_eq!(sacs::request_state(waiter, SOURCE, 2, wait, 0, 0, 0), 0);
    assert_eq!(
        sacs::request_state(handles[0], SOURCE, 3, LEAVE, 0, waiter, SOURCE),
        0
    );
    // A released driver is still on the list of the object.
    close(handles[0]);
    assert!(driver_lives(handles[0]));

    assert_eq!(reader::stop_all_animation(HOST), 0);
    assert_eq!(playing(), 0);
    assert_eq!(reader::object_is_valid(cup), 0);
    for handle in handles {
        assert!(!driver_lives(handle));
        assert_eq!(sacs::request_state(handle, SOURCE, 2, LEAVE, 0, 0, 0), -2);
        close(handle);
    }
    assert!(active(|reader| reader.closed_drivers.is_empty()));
    // The reset has answered the bridge, and the other object's driver stays.
    sacs::update_sacs();
    assert_eq!(playing(), clip(2).instance);
    // Nothing is left to stop but the tracks; a new driver can be had.
    close(waiter);
    assert_eq!(reader::stop_all_animation(HOST), 0);
    let fresh = acquire_on_host();
    sacs::enter_sacs_state(fresh, SOURCE, 2);
    sacs::update_sacs();
    assert_eq!(playing(), clip(2).instance);
    assert!(world.unsupported_calls()?.is_empty());
    Ok(())
}

#[test]
fn stopping_an_object_ends_a_restored_driver_too() -> Result<()> {
    world!(world);
    let saved = saved_on_the_way(LEAVE)?;
    close(acquire_on_host());
    active(|reader| {
        reader.payloads[0] = Some(SavedPayload::Driver(Box::new(saved)));
        reader.sacs_drivers.insert(HOST, vec![-1, 0]);
    });
    let handle = reader::load_object(world.handle(), 0);
    assert_eq!(reader::stop_all_animation(HOST), 0);
    assert!(!driver_lives(handle));
    assert!(active(|reader| reader.sacs_drivers.is_empty()));
    sacs::update_sacs();
    assert_eq!(playing(), 0);
    assert!(world.unsupported_calls()?.is_empty());
    Ok(())
}

#[test]
fn stopping_an_object_without_animation_still_ends_its_drivers() -> Result<()> {
    world!(world);
    // Neither code is a refusal: the managed caller only reads success.
    assert_eq!(reader::stop_all_animation(0), -9);
    let handle = acquire_on_host();
    active(|reader| {
        let bare = component_queries::SavedComponents::created_object(false);
        reader.components.insert(HOST, bare);
    });
    assert_eq!(reader::stop_all_animation(HOST), -8);
    assert!(!driver_lives(handle));
    assert!(world.unsupported_calls()?.is_empty());
    // Only an object whose components are not known is one.
    active(|reader| reader.components.remove(&HOST));
    assert_eq!(reader::stop_all_animation(HOST), -8);
    assert_eq!(
        world.unsupported_calls()?.get("SACS_StopAllAnimationImpl"),
        Some(&1)
    );
    Ok(())
}

/// Puts the only actor of the graph on the second object, which gets an
/// Animation component of its own.
fn move_source(handle: u32) {
    active(|reader| {
        let components = &mut reader.components;
        components.entry(HOST + 1).or_insert_with(|| {
            let mut other = component_queries::SavedComponents::created_object(true);
            other.apply_animation_options(true, false);
            other
        });
    });
    with_driver(handle, |driver| driver.set_actor(SOURCE, HOST + 1));
}

/// A driver of the second object itself, playing the loop there.
fn play_on_other() -> u32 {
    let handle = acquire_on_host();
    move_source(handle);
    active(|reader| reader.runtime_driver_hosts.insert(handle, HOST + 1));
    sacs::enter_sacs_state(handle, SOURCE, 2);
    sacs::update_sacs();
    assert_eq!(clip_on(HOST + 1), clip(2).instance);
    handle
}

#[test]
fn stopping_an_object_spares_the_former_actors_of_a_finished_restored_driver() -> Result<()> {
    world!(world);
    let saved = saved_on_the_way(LEAVE)?;
    close(acquire_on_host());
    active(|reader| {
        reader.payloads[0] = Some(SavedPayload::Driver(Box::new(saved)));
        reader.sacs_drivers.insert(HOST, vec![0]);
    });
    let old = reader::load_object(world.handle(), 0);
    move_source(old);
    close(old);
    sacs::update_sacs();
    next_frame();
    assert!(!driver_lives(old));
    next_frame();

    let other = play_on_other();
    assert_eq!(reader::stop_all_animation(HOST), 0);
    assert_eq!(clip_on(HOST + 1), clip(2).instance);
    assert!(driver_lives(other));
    assert!(active(|reader| reader.sacs_drivers.is_empty()));
    assert!(world.unsupported_calls()?.is_empty());
    Ok(())
}

#[test]
fn stopping_an_object_spares_a_driver_that_only_waits_for_its_prop() -> Result<()> {
    world!(world);
    let old = acquire_on_host();
    move_source(old);
    sacs::enter_sacs_state(old, SOURCE, 1);
    sacs::update_sacs();
    let cup = prop();
    close(old);
    assert!(driver_lives(old));

    assert_eq!(reader::stop_all_animation(HOST), 0);
    assert_eq!(clip_on(HOST + 1), clip(1).instance);
    assert_eq!(reader::object_is_valid(cup), 1);
    assert!(driver_lives(old));
    // The end of the clip takes the prop and the driver as usual.
    next_frame();
    assert_eq!(reader::object_is_valid(cup), 0);
    assert!(!driver_lives(old));
    assert!(active(|reader| reader.runtime_driver_hosts.is_empty()));
    assert!(world.unsupported_calls()?.is_empty());
    Ok(())
}

#[test]
fn stopping_an_object_stops_the_clip_on_a_replaced_actor() -> Result<()> {
    world!(world);
    let handle = acquire_on_host();
    move_source(handle);
    sacs::enter_sacs_state(handle, SOURCE, 2);
    sacs::update_sacs();
    assert_eq!(clip_on(HOST + 1), clip(2).instance);
    with_driver(handle, |driver| driver.set_actor(SOURCE, HOST));
    assert_eq!(reader::stop_all_animation(HOST), 0);
    assert_eq!(clip_on(HOST + 1), 0);
    assert!(world.unsupported_calls()?.is_empty());
    Ok(())
}

#[test]
fn a_plain_reset_leaves_the_clip_on_a_replaced_actor_to_the_component() -> Result<()> {
    const RESET: u32 = 0x6629_5bc8;
    world!(world);
    let handle = acquire_on_host();
    move_source(handle);
    sacs::enter_sacs_state(handle, SOURCE, 2);
    sacs::update_sacs();
    with_driver(handle, |driver| driver.set_actor(SOURCE, HOST));
    assert_eq!(sacs::request_state(handle, 0, RESET, 0, 0, 0, 0), 0);
    assert_eq!(clip_on(HOST + 1), clip(2).instance);
    // The driver still knows the clip when its component drops it.
    assert_eq!(reader::stop_all_animation(HOST), 0);
    assert_eq!(clip_on(HOST + 1), 0);
    assert!(world.unsupported_calls()?.is_empty());
    Ok(())
}

#[test]
fn stopping_an_object_stops_the_clip_on_an_actor_taken_out_of_its_role() -> Result<()> {
    world!(world);
    let handle = acquire_on_host();
    move_source(handle);
    sacs::enter_sacs_state(handle, SOURCE, 2);
    sacs::update_sacs();
    with_driver(handle, |driver| driver.set_actor(SOURCE, 0));
    assert_eq!(clip_on(HOST + 1), clip(2).instance);
    assert_eq!(reader::stop_all_animation(HOST), 0);
    assert_eq!(clip_on(HOST + 1), 0);
    assert!(world.unsupported_calls()?.is_empty());
    Ok(())
}

/// A driver with the second object as its actor. Its loop waits behind a
/// protected clip and may leave for a state that plays nothing.
fn acquire_patient() -> u32 {
    close(acquire_on_host());
    let handle = acquire_driver_with(HOST, key(3), -2, |_| {
        let mut graph = graph_with_exit();
        let states = &mut Arc::get_mut(&mut graph).unwrap().transitions;
        let looping = states.get_mut(&2).unwrap();
        looping.successors.push(IDLE);
        for node in looping.nodes.values_mut() {
            if let Action::Animate { flags, .. } = node {
                *flags = 1;
            }
        }
        Ok(Some(graph))
    });
    move_source(handle);
    handle
}

/// Another owner's clip on the second object, behind a protected one.
fn play_foreign(handle: u32) {
    use crate::saved_sacs::{Listener, TrackChange};
    let priority = with_driver(handle, |driver| driver.default_priority()).unwrap();
    active(|reader| {
        let change = TrackChange::Play {
            object: HOST + 1,
            priority,
            clip: clip(3),
            speed: 1.,
            turn: crate::saved_sacs::Turn::UnlessYielding,
            ticket: Arc::default(),
        };
        let other = reader.components.get_mut(&(HOST + 1)).unwrap();
        assert!(other.apply_sacs(change, Listener::Live(0)).is_ok());
    });
}

fn protect_track(handle: u32) {
    let priority = with_driver(handle, |driver| driver.default_priority()).unwrap();
    component_queries::playback::set_interruptible(HOST + 1, priority, false);
}

#[test]
fn stopping_an_object_spares_a_foreign_clip_queued_behind_its_own() -> Result<()> {
    world!(world);
    let handle = acquire_patient();
    sacs::enter_sacs_state(handle, SOURCE, 2);
    sacs::update_sacs();
    protect_track(handle);
    play_foreign(handle);
    assert_eq!(clip_on(HOST + 1), clip(2).instance);
    with_driver(handle, |driver| driver.set_actor(SOURCE, HOST));
    assert_eq!(reader::stop_all_animation(HOST), 0);
    assert_eq!(clip_on(HOST + 1), clip(3).instance);
    assert!(world.unsupported_calls()?.is_empty());
    Ok(())
}

#[test]
fn stopping_an_object_spares_a_foreign_clip_that_plays_before_its_own() -> Result<()> {
    world!(world);
    let handle = acquire_patient();
    play_foreign(handle);
    protect_track(handle);
    sacs::enter_sacs_state(handle, SOURCE, 2);
    sacs::update_sacs();
    assert_eq!(clip_on(HOST + 1), clip(3).instance);
    with_driver(handle, |driver| driver.set_actor(SOURCE, HOST));
    assert_eq!(reader::stop_all_animation(HOST), 0);
    assert_eq!(clip_on(HOST + 1), clip(3).instance);
    // The driver's own clip has left the queue: only the last pose remains.
    next_frame();
    next_frame();
    assert_eq!(clip_on(HOST + 1), clip(3).instance);
    assert!(world.unsupported_calls()?.is_empty());
    Ok(())
}

#[test]
fn an_interrupting_request_spares_a_foreign_clip_queued_behind_its_own() -> Result<()> {
    const INTERRUPT: u32 = 2;
    world!(world);
    let handle = acquire_patient();
    sacs::enter_sacs_state(handle, SOURCE, 2);
    sacs::update_sacs();
    protect_track(handle);
    play_foreign(handle);
    let flags = LEAVE | INTERRUPT;
    assert_eq!(sacs::request_state(handle, SOURCE, IDLE, flags, 0, 0, 0), 0);
    sacs::update_sacs();
    assert_eq!(clip_on(HOST + 1), clip(3).instance);
    assert!(world.unsupported_calls()?.is_empty());
    Ok(())
}

#[test]
fn a_reset_leaves_a_later_clip_on_a_replaced_actor_alone() -> Result<()> {
    world!(world);
    let handle = acquire_on_host();
    move_source(handle);
    sacs::enter_sacs_state(handle, SOURCE, 1);
    sacs::update_sacs();
    with_driver(handle, |driver| driver.set_actor(SOURCE, HOST));
    next_frame();
    play_on_other();
    assert_eq!(reader::stop_all_animation(HOST), 0);
    assert_eq!(clip_on(HOST + 1), clip(2).instance);
    assert!(world.unsupported_calls()?.is_empty());
    Ok(())
}

#[test]
fn stopping_an_object_stops_the_effects_in_the_roles_of_its_drivers() -> Result<()> {
    use oh_world::native_objects::effect::EffectCommand;
    use reader::swarm;
    world!(world);
    let handle = acquire_on_host();
    let [bound, free] = [0; 2].map(|_| {
        let effect = swarm::create(Some(String::new()));
        let start = EffectCommand::Start {
            transition: 0,
            notify: false,
        };
        assert_eq!(swarm::transition(effect, start), 1);
        assert_eq!(swarm::has_started(effect), 1);
        effect
    });
    with_driver(handle, |driver| driver.set_actor(CUP, bound));
    assert_eq!(reader::stop_all_animation(HOST), 0);
    assert_eq!(swarm::has_started(bound), 0);
    assert_eq!(swarm::has_started(free), 1);
    assert!(world.unsupported_calls()?.is_empty());
    Ok(())
}
