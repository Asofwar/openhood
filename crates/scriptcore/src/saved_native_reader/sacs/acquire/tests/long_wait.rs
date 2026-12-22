use super::props::resources;
use super::release::*;
use super::*;
use crate::saved_native_reader::{self as reader, sacs};
use oh_formats::save_native::sacs::State;
use std::collections::BTreeMap;

const ACTOR: u32 = 22;
const START: u32 = 1;
const ISLAND: u32 = 2;
const GROUP: u32 = 0x4220_7261;

/// An actor in `START`. No path leads to `ISLAND`.
fn driver_without_a_path() -> u32 {
    let mut graph = graph();
    let definitions = Arc::get_mut(&mut graph).unwrap();
    let state = || State {
        flags: 0x101,
        overlay: 6,
        successors: vec![],
        roots: vec![],
        nodes: Default::default(),
    };
    definitions.transitions = [(START, state()), (ISLAND, state())].into();
    definitions.states = [START, ISLAND].into();
    let handle = acquire_driver_with(HOST, key(2), -2, |_| Ok(Some(graph)));
    reader::set_driver_actor(handle, ACTOR, HOST);
    reader::enter_sacs_state(handle, ACTOR, START);
    assert_eq!(sacs::update_sacs(), 1);
    handle
}

/// The filters of a yielding request. Mode 1 adds them and mode 3 removes them.
fn listen(handle: u32, actor: u32, state: u32, mode: u32) {
    let filters = [
        (3, 0, 0),
        (5, actor, 0),
        (5, GROUP, 0),
        (8, state, 1),
        (9, 0, 1),
    ];
    with_driver(handle, |driver| {
        for (subtype, id, one_shot) in filters {
            driver.update_event_filter(0, subtype, id, mode - one_shot);
        }
    });
}

fn observer() -> impl FnMut(u64) -> Vec<String> {
    let mut waits = BTreeMap::new();
    move |now| {
        let mut readers = READERS.lock().unwrap();
        let reader = readers.active.as_mut().unwrap();
        let lines = sacs::long_wait::observe(reader, &mut waits, now);
        assert!(waits.len() <= 1);
        lines
    }
}

/// A script that asks for a state no path leads to sleeps without any event.
#[test]
fn a_script_left_asleep_by_a_resting_driver_is_named_once() -> Result<()> {
    let _guard = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let world = mount()?;
    let handle = driver_without_a_path();
    let mut observe = observer();
    // The driver rests, but nobody waits for it.
    assert!(observe(0).is_empty() && observe(5000).is_empty());

    listen(handle, ACTOR, ISLAND, 1);
    assert_eq!(sacs::request_state(handle, ACTOR, ISLAND, 0x40, 0, 0, 0), 0);
    sacs::update_sacs();
    assert!(observe(5010).is_empty() && observe(5069).is_empty());
    let lines = observe(5070);
    assert_eq!(lines.len(), 1, "{lines:?}");
    for part in [
        "state=00000002 reason=driver_at_rest time=5070 ticks=60",
        "00000016@FEDCBA9876543210:current=00000001,pending=00000000,target=none",
    ] {
        assert!(lines[0].contains(part), "{}", lines[0]);
    }
    assert!(observe(9000).is_empty());

    // The request returned: the next wait counts from its own start.
    listen(handle, ACTOR, ISLAND, 3);
    assert!(observe(9001).is_empty());
    listen(handle, ACTOR, ISLAND, 1);
    assert!(observe(9002).is_empty() && observe(9061).is_empty());
    assert_eq!(observe(9062).len(), 1);
    assert!(world.unsupported_calls()?.is_empty());
    Ok(())
}

/// A driver that still plays, or that waits for the answer of another one, may
/// take as long as a clip does.
#[test]
fn a_busy_driver_is_named_after_half_a_game_hour_without_progress() -> Result<()> {
    world!(world);
    for flags in [LEAVE, LEAVE | WAIT_BRIDGE] {
        let handle = acquire_on_host();
        sacs::enter_sacs_state(handle, SOURCE, 2);
        sacs::update_sacs();
        assert_eq!(playing(), clip(2).instance);
        listen(handle, SOURCE, 3, 1);
        assert_eq!(sacs::request_state(handle, SOURCE, 3, flags, 0, 0, 0), 0);
        let mut observe = observer();
        assert!(observe(100).is_empty() && observe(1224).is_empty());
        let lines = observe(1225);
        assert_eq!(lines.len(), 1, "{lines:?}");
        let expected = "state=00000003 reason=no_progress time=1225 ticks=1125";
        assert!(lines[0].contains(expected), "{}", lines[0]);
        assert!(observe(9000).is_empty());
        listen(handle, SOURCE, 3, 3);
        assert!(observe(9001).is_empty());
        close(handle);
    }
    assert!(world.unsupported_calls()?.is_empty());
    Ok(())
}
