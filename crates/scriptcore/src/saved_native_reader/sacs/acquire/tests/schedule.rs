//! A driver stays in the update list after a call took its work away. The
//! frame then has nothing to do for it, which is no refusal.

use super::props::{end_clips as next_frame, resources};
use super::release::*;
use super::*;
use crate::saved_event_queues::{create, release, retain};
use crate::saved_native_reader::{self as reader, sacs};
use oh_formats::save_native::sacs::PlayNode;

const RESET: u32 = 0x6629_5bc8;
const WAIT: u32 = LEAVE | WAIT_BRIDGE;

fn request(handle: u32, state: u32, flags: u32) -> i32 {
    sacs::request_state(handle, SOURCE, state, flags, 0, 0, 0)
}

/// Answers the driver that waits on `handle`: the source already stands in
/// the requested state, so nothing plays and nothing is displaced.
fn answer(handle: u32) {
    let source = acquire_on_host();
    sacs::enter_sacs_state(source, SOURCE, IDLE);
    sacs::update_sacs();
    let code = sacs::request_state(source, SOURCE, IDLE, LEAVE, 0, handle, SOURCE);
    assert_eq!(code, 0);
    close(source);
}

/// A driver whose entry into state 2 waits for the frame without a pass
/// through the graph.
fn enter_at_the_next_frame() -> u32 {
    let mut graph = graph_with_exit();
    let node = PlayNode {
        clip: clip(2),
        actor: Some(SOURCE),
        flags: 0,
    };
    Arc::get_mut(&mut graph)
        .unwrap()
        .play_states
        .insert(2, vec![node]);
    // Declares the host's Animation component as the other fixture does.
    close(acquire_on_host());
    let handle = acquire_driver_with(HOST, key(3), -2, |_| Ok(Some(graph)));
    with_driver(handle, |driver| driver.set_actor(SOURCE, HOST));
    sacs::enter_sacs_state(handle, SOURCE, 2);
    let queued = with_driver(handle, |driver| driver.pending_entry());
    assert_eq!(queued, Some(Some(SOURCE)));
    handle
}

#[test]
fn a_bridge_wait_requested_during_a_clip_leaves_the_frame_nothing_to_do() -> Result<()> {
    world!(world);
    let handle = acquire_on_host();
    sacs::enter_sacs_state(handle, SOURCE, 2);
    sacs::update_sacs();
    assert_eq!(playing(), clip(2).instance);
    assert_eq!(request(handle, 3, WAIT), 0);
    for _ in 0..3 {
        sacs::update_sacs();
        assert_eq!(playing(), clip(2).instance);
    }
    assert!(world.unsupported_calls()?.is_empty());
    // The wait replaced the wait for the clip: the answer alone moves on.
    answer(handle);
    sacs::update_sacs();
    assert_eq!(playing(), clip(3).instance);
    assert!(world.unsupported_calls()?.is_empty());
    Ok(())
}

#[test]
fn a_reset_during_a_clip_answers_its_bridges_and_leaves_nothing_to_do() -> Result<()> {
    world!(world);
    let source = acquire_on_host();
    let target = acquire_on_host();
    sacs::enter_sacs_state(target, SOURCE, IDLE);
    sacs::update_sacs();
    sacs::enter_sacs_state(source, SOURCE, 1);
    sacs::update_sacs();
    assert_eq!(request(target, 2, WAIT), 0);
    let code = sacs::request_state(source, SOURCE, 3, LEAVE, 0, target, SOURCE);
    assert_eq!(code, 0);
    assert_eq!(request(source, RESET, 0), 0);
    sacs::update_sacs();
    assert_eq!(playing(), clip(2).instance);
    assert!(world.unsupported_calls()?.is_empty());
    Ok(())
}

/// A source that stands still and owes an answer to a driver that waits.
/// Returns both, the waiting one last.
fn owed_answer(graph: Arc<GraphDefinitions>) -> (u32, u32) {
    let target = acquire_on_host();
    sacs::enter_sacs_state(target, SOURCE, IDLE);
    sacs::update_sacs();
    assert_eq!(request(target, 2, WAIT), 0);
    let source = acquire_driver_with(HOST, key(3), -2, |_| Ok(Some(graph)));
    with_driver(source, |driver| {
        driver.set_actor(SOURCE, HOST);
        let mut frame = sacs::Frame::default();
        assert!(driver.enter(SOURCE, IDLE, &mut frame).is_ok());
    });
    let code = sacs::request_state(source, SOURCE, 3, WAIT, 0, target, SOURCE);
    assert_eq!(code, 0);
    sacs::update_sacs();
    assert_eq!(playing(), 0);
    (source, target)
}

#[test]
fn a_direct_entry_answers_the_bridges_of_its_role() -> Result<()> {
    world!(world);
    let (source, _) = owed_answer(graph_with_exit());
    sacs::enter_sacs_state(source, SOURCE, IDLE);
    sacs::update_sacs();
    assert_eq!(playing(), clip(2).instance);
    assert!(world.unsupported_calls()?.is_empty());
    Ok(())
}

#[test]
fn an_entry_that_could_wait_for_the_frame_answers_too() -> Result<()> {
    world!(world);
    let mut graph = graph_with_exit();
    let definitions = Arc::get_mut(&mut graph).unwrap();
    definitions.play_states.insert(IDLE, vec![]);
    let (source, _) = owed_answer(graph);
    sacs::enter_sacs_state(source, SOURCE, IDLE);
    sacs::update_sacs();
    assert_eq!(playing(), clip(2).instance);
    assert!(world.unsupported_calls()?.is_empty());
    Ok(())
}

#[test]
fn clearing_a_role_answers_its_bridges_and_ends_its_work() -> Result<()> {
    world!(world);
    let (source, _) = owed_answer(graph_with_exit());
    reader::set_driver_actor(source, SOURCE, 0);
    sacs::update_sacs();
    assert_eq!(playing(), clip(2).instance);
    // The role stands nowhere, so there is nothing to leave.
    assert_eq!(request(source, 3, LEAVE), -1);
    assert!(world.unsupported_calls()?.is_empty());
    Ok(())
}

#[test]
fn clearing_a_role_drops_its_queued_entry() -> Result<()> {
    world!(world);
    let handle = enter_at_the_next_frame();
    reader::set_driver_actor(handle, SOURCE, 0);
    sacs::update_sacs();
    assert_eq!(request(handle, 3, LEAVE), -1);
    assert_eq!(playing(), 0);
    assert!(world.unsupported_calls()?.is_empty());
    Ok(())
}

#[test]
fn a_role_with_another_live_object_finishes_its_transition() -> Result<()> {
    world!(world);
    // The first driver leaves a second live object in the world.
    let other = acquire_on_host();
    sacs::enter_sacs_state(other, SOURCE, 1);
    sacs::update_sacs();
    let cup = prop();
    let handle = acquire_on_host();
    sacs::enter_sacs_state(handle, SOURCE, 2);
    sacs::update_sacs();
    assert_eq!(request(handle, 3, LEAVE), 0);
    // The cup has no rig, which the native call would refuse.
    with_driver(handle, |driver| driver.set_actor(SOURCE, cup));
    next_frame();
    assert_eq!(clip_on(cup), clip(3).instance);
    assert!(world.unsupported_calls()?.is_empty());
    Ok(())
}

/// A role that plays state 2 on a second object, then gets the host for it
/// with a request for state 3 under way. Returns that object last.
fn replaced_object_with_a_clip() -> (u32, u64) {
    let other = acquire_on_host();
    sacs::enter_sacs_state(other, SOURCE, 1);
    sacs::update_sacs();
    let cup = prop();
    let handle = acquire_on_host();
    with_driver(handle, |driver| driver.set_actor(SOURCE, cup));
    sacs::enter_sacs_state(handle, SOURCE, 2);
    sacs::update_sacs();
    assert_eq!(clip_on(cup), clip(2).instance);
    assert_eq!(request(handle, 3, LEAVE), 0);
    with_driver(handle, |driver| driver.set_actor(SOURCE, HOST));
    sacs::update_sacs();
    // The clip on the old object still holds the role.
    assert_eq!(playing(), clip(1).instance);
    (handle, cup)
}

#[test]
fn a_role_goes_on_when_its_replaced_object_is_destroyed() -> Result<()> {
    world!(world);
    let (_, cup) = replaced_object_with_a_clip();
    assert!(reader::destroy_dynamic(cup).is_some());
    sacs::update_sacs();
    assert_eq!(playing(), clip(3).instance);
    assert!(world.unsupported_calls()?.is_empty());
    Ok(())
}

#[test]
fn a_role_goes_on_when_the_clip_on_its_replaced_object_is_evicted() -> Result<()> {
    world!(world);
    let (_, cup) = replaced_object_with_a_clip();
    let next = acquire_on_host();
    with_driver(next, |driver| driver.set_actor(SOURCE, cup));
    sacs::enter_sacs_state(next, SOURCE, 2);
    sacs::update_sacs();
    sacs::update_sacs();
    assert_eq!(clip_on(cup), clip(2).instance);
    assert_eq!(playing(), clip(3).instance);
    assert!(world.unsupported_calls()?.is_empty());
    Ok(())
}

#[test]
fn a_bridge_wait_queued_behind_an_entry_ends_with_the_clip() -> Result<()> {
    world!(world);
    let handle = enter_at_the_next_frame();
    assert_eq!(request(handle, 3, WAIT), 0);
    sacs::update_sacs();
    assert_eq!(playing(), clip(2).instance);
    // Nobody answers. The clip took the place of the wait.
    next_frame();
    assert_eq!(playing(), clip(3).instance);
    assert!(world.unsupported_calls()?.is_empty());
    Ok(())
}

#[test]
fn a_queued_entry_goes_through_the_graph_once_a_filter_can_see_it() -> Result<()> {
    world!(world);
    let handle = enter_at_the_next_frame();
    let queue = create(std::ptr::null_mut());
    with_driver(handle, |driver| {
        driver.attach_queue(retain(queue));
        driver.update_event_filter(0, 0, 0, 1);
    });
    release(queue);
    sacs::update_sacs();
    assert_eq!(playing(), clip(2).instance);
    assert_eq!(request(handle, 3, LEAVE), 0);
    next_frame();
    assert_eq!(playing(), clip(3).instance);
    assert!(world.unsupported_calls()?.is_empty());
    Ok(())
}

#[test]
fn a_queued_entry_whose_object_is_gone_still_enters_its_state() -> Result<()> {
    world!(world);
    let handle = enter_at_the_next_frame();
    with_driver(handle, |driver| driver.set_actor(SOURCE, 0xdead));
    sacs::update_sacs();
    assert_eq!(request(handle, 3, LEAVE), 0);
    sacs::update_sacs();
    assert!(world.unsupported_calls()?.is_empty());
    Ok(())
}

#[test]
fn a_request_behind_a_queued_entry_keeps_both() -> Result<()> {
    world!(world);
    let handle = enter_at_the_next_frame();
    assert_eq!(request(handle, 3, WAIT), 0);
    sacs::update_sacs();
    assert_eq!(playing(), clip(2).instance);
    answer(handle);
    next_frame();
    assert_eq!(playing(), clip(3).instance);
    // No stale entry is left to hold the released driver.
    close(handle);
    sacs::update_sacs();
    assert!(!driver_lives(handle));
    assert!(world.unsupported_calls()?.is_empty());
    Ok(())
}

#[test]
fn a_reset_drops_a_queued_entry() -> Result<()> {
    world!(world);
    let handle = enter_at_the_next_frame();
    assert_eq!(request(handle, RESET, 0), 0);
    sacs::update_sacs();
    assert_eq!(request(handle, 3, LEAVE), -1);
    assert!(world.unsupported_calls()?.is_empty());
    Ok(())
}

#[test]
fn a_second_role_does_not_replace_a_queued_entry() -> Result<()> {
    world!(world);
    let handle = enter_at_the_next_frame();
    with_driver(handle, |driver| driver.set_actor(CUP, HOST));
    sacs::enter_sacs_state(handle, CUP, 2);
    sacs::update_sacs();
    for role in [SOURCE, CUP] {
        let code = sacs::request_state(handle, role, 3, LEAVE, 0, 0, 0);
        assert_eq!(code, 0, "role {role}");
    }
    assert!(world.unsupported_calls()?.is_empty());
    Ok(())
}

#[test]
fn a_refused_role_does_not_take_the_others_off_the_schedule() -> Result<()> {
    world!(world);
    let handle = acquire_on_host();
    with_driver(handle, |driver| driver.set_actor(CUP, HOST));
    sacs::enter_sacs_state(handle, SOURCE, 2);
    sacs::enter_sacs_state(handle, CUP, IDLE);
    next_frame();
    assert_eq!(request(handle, BROKEN, LEAVE), 0);
    let code = sacs::request_state(handle, CUP, 3, LEAVE, 0, 0, 0);
    assert_eq!(code, 0);
    next_frame();
    assert_eq!(
        world.unsupported_calls()?.get("SACS_RequestStateImpl"),
        Some(&1)
    );
    assert!(reader::has_pending_sacs());
    Ok(())
}
