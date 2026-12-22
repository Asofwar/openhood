//! Names scripts that wait on a state machine for unusually long.
//!
//! The managed client sleeps inside a yielding request until the driver sends
//! an event. A driver that comes to rest without one leaves the script asleep
//! for good, and no call ever fails. Works under `OPENHOOD_QUERY_TRACE` and
//! changes nothing.

use super::super::{Reader, READERS};
use super::{driver, query_trace};
use crate::saved_sacs::Place;
use std::collections::BTreeMap;
use std::sync::Mutex;

/// Ticks a driver may rest before its script counts as abandoned. The script
/// needs a few frames of its own to take the last event.
const REST: u64 = 60;
/// Ticks one place may last while the driver is still at work: half a game
/// hour, longer than any clip a request waits for.
const STILL: u64 = 1125;

pub(super) struct Wait {
    place: Place,
    resting: bool,
    since: u64,
    reported: bool,
}

/// Waits by reader and driver handle.
static WAITS: Mutex<BTreeMap<(u32, u32), Wait>> = Mutex::new(BTreeMap::new());

pub(crate) fn check(now: u64) {
    if !query_trace() {
        return;
    }
    let Ok(mut readers) = READERS.lock() else {
        return;
    };
    let Some(reader) = readers.active.as_mut() else {
        return;
    };
    let mut waits = WAITS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    for line in observe(reader, &mut waits, now) {
        eprintln!("{line}");
    }
}

pub(super) fn observe(
    reader: &mut Reader,
    waits: &mut BTreeMap<(u32, u32), Wait>,
    now: u64,
) -> Vec<String> {
    let handles: Vec<u32> = reader
        .runtime_drivers
        .keys()
        .chain(reader.object_handles.keys())
        .copied()
        .collect();
    let id = reader.handle;
    let mut lines = Vec::new();
    let mut seen = BTreeMap::new();
    for handle in handles {
        let queued = reader.pending_sacs_entries.contains(&handle);
        let Some(driver) = driver(reader, handle) else {
            continue;
        };
        let Some(place) = driver.waiting_script() else {
            continue;
        };
        // An update nobody has queued never runs.
        let resting = !(driver.needs_update() && queued) && !driver.awaits_bridge();
        let graph = driver.graph_key();
        let mut wait = match waits.remove(&(id, handle)) {
            Some(wait) if wait.place == place && wait.resting == resting => wait,
            _ => Wait {
                place,
                resting,
                since: now,
                reported: false,
            },
        };
        let spent = now.saturating_sub(wait.since);
        if !wait.reported && spent >= if resting { REST } else { STILL } {
            wait.reported = true;
            let state = match wait.place.wanted {
                Some(state) => format!("{state:08X}"),
                None => "?".into(),
            };
            let actors: Vec<String> = wait.place.actors.iter().map(ToString::to_string).collect();
            lines.push(format!(
                "SACS_LONG_WAIT graph={:08X}:{:08X}:{:016X} driver={handle:08X} state={state} reason={} time={now} ticks={spent} actors=[{}]",
                graph.type_id,
                graph.group,
                graph.instance,
                if resting { "driver_at_rest" } else { "no_progress" },
                actors.join(" ")
            ));
        }
        seen.insert((id, handle), wait);
    }
    *waits = seen;
    lines
}
