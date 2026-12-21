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

#[test]
fn replacing_a_scheduled_role_leaves_the_frame_nothing_to_do() -> Result<()> {
    world!(world);
    let handle = acquire_on_host();
    sacs::enter_sacs_state(handle, SOURCE, 2);
    sacs::update_sacs();
    reader::set_driver_actor(handle, SOURCE, 0);
    sacs::update_sacs();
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
