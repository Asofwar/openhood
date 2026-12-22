use super::*;
use crate::saved_native_reader::{self as reader, sacs};
use oh_formats::save_native::sacs::State;
use std::collections::BTreeMap;

const ACTOR: u32 = 22;
const START: u32 = 1;
const ISLAND: u32 = 2;
const GROUP: u32 = 0x4220_7261;

/// A script that asks for a state no path leads to sleeps without any event.
#[test]
fn a_script_left_asleep_by_a_resting_driver_is_named_once() -> Result<()> {
    let _guard = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let world = mount()?;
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

    let mut waits = BTreeMap::new();
    let mut observe = |now| {
        let mut readers = READERS.lock().unwrap();
        sacs::long_wait::observe(readers.active.as_mut().unwrap(), &mut waits, now)
    };
    // The driver rests, but nobody waits for it.
    assert!(observe(0).is_empty() && observe(5000).is_empty());

    let filters = [
        (3, 0, 0),
        (5, ACTOR, 0),
        (5, GROUP, 0),
        (8, ISLAND, 1),
        (9, 0, 1),
    ];
    with_driver(handle, |driver| {
        for (subtype, id, one_shot) in filters {
            driver.update_event_filter(0, subtype, id, 1 - one_shot);
        }
    });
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
    with_driver(handle, |driver| {
        for (subtype, id, one_shot) in filters {
            driver.update_event_filter(0, subtype, id, 3 - one_shot);
        }
    });
    assert!(observe(9001).is_empty());
    assert!(waits.is_empty());
    assert!(world.unsupported_calls()?.is_empty());
    Ok(())
}
