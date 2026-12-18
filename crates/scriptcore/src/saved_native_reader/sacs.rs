//! Schedule driver mutations while the world is borrowed. Run script
//! delegates only after releasing it, including for synchronous notifications.

use super::{live_driver, record_unimplemented, Reader, READERS, SACS_ENTER_STATE};
use crate::route_search::scoring::NativeRandom;
#[cfg(native_stubs)]
use crate::saved_sacs::TrackChange;
use crate::saved_sacs::{Bridge, Frame, SavedDriver};

#[cfg(any(native_stubs, test))]
pub(crate) mod acquire;
#[cfg(native_stubs)]
pub(crate) mod cas_reset;
#[cfg(native_stubs)]
#[allow(unsafe_code)]
pub(crate) mod clips;
#[cfg_attr(native_stubs, allow(unsafe_code))]
pub(crate) mod composite;
#[cfg(native_stubs)]
pub(super) mod props;
#[cfg(native_stubs)]
pub(crate) mod strings;

const REQUEST: &str = "SACS_RequestStateImpl";

/// Read once: track changes are committed every frame.
#[cfg(native_stubs)]
pub(crate) fn query_trace() -> bool {
    static TRACE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *TRACE.get_or_init(|| std::env::var_os("OPENHOOD_QUERY_TRACE").is_some())
}
const ENSURE_ANIMATION: u32 = 0x200;

pub(crate) fn default_priority(handle: u32) -> u32 {
    super::with_driver(handle, |driver| driver.default_priority()).unwrap_or((-3_i32) as u32)
}

#[cfg(native_stubs)]
pub(crate) fn set_text(handle: u32, name: u32, value: Option<Vec<u16>>) {
    if super::with_driver(handle, |driver| {
        driver.set_param_text(name, value.as_deref())
    })
    .is_some_and(|result| result.is_err())
    {
        record_unimplemented("SACS_SetParamStringImpl");
    }
}

#[cfg(native_stubs)]
pub(crate) fn can_pause(handle: u32, actor: u32) -> i8 {
    i8::from(super::with_driver(handle, |d| d.can_pause(actor)).unwrap_or(false))
}

#[cfg(native_stubs)]
pub(crate) fn pause(handle: u32, actor: u32, pause: bool) -> i8 {
    let Ok(mut readers) = READERS.lock() else {
        return 0;
    };
    let Some(reader) = readers.active.as_mut() else {
        return 0;
    };
    let Some(d) = driver(reader, handle) else {
        return 0;
    };
    let accepted = d.set_paused(actor, pause);
    if !pause && (d.needs_update() || d.pending_entry().is_some() && !d.entry_suspended()) {
        schedule(reader, handle);
    }
    i8::from(accepted)
}

pub(super) fn random_stream() -> NativeRandom {
    #[cfg(native_stubs)]
    let seed = crate::random::configured_seed().unwrap_or_else(crate::random::clock_seed);
    #[cfg(not(native_stubs))]
    let seed = 1;
    NativeRandom::new(seed)
}

fn unsupported(reader: &mut Reader, entry: &'static str) {
    let count = reader.unimplemented.entry(entry).or_default();
    *count = count.saturating_add(1);
}

fn schedule(reader: &mut Reader, handle: u32) {
    if !reader.pending_sacs_entries.contains(&handle) {
        reader.pending_sacs_entries.push(handle);
    }
}

fn commit(reader: &mut Reader, frame: &mut Frame) {
    #[cfg(native_stubs)]
    props::retire(reader, frame.retired_props.drain(..));
    for bridge in frame.release.drain(..) {
        let (handle, actor) = match bridge {
            Bridge::Live(handle, actor) => (handle, actor),
            Bridge::Saved(ordinal, actor) => {
                let Some((&handle, _)) = reader
                    .object_handles
                    .iter()
                    .find(|(_, value)| **value == ordinal)
                else {
                    continue;
                };
                (handle, actor)
            }
        };
        if driver(reader, handle).is_some_and(|driver| driver.resume_bridge(actor)) {
            schedule(reader, handle);
        }
    }
    #[cfg(native_stubs)]
    for change in frame.changes.drain(..) {
        let object = match change {
            TrackChange::StopAll { object }
            | TrackChange::Stop { object, .. }
            | TrackChange::Play { object, .. } => object,
        };
        frame.changed.insert(object);
        let trace = query_trace().then(|| format!("{change:?}"));
        let applied = match reader.components.get_mut(&object) {
            Some(components) => components.apply_sacs(change),
            None => Err("no_components"),
        };
        if let Err(check) = applied {
            if reader.world.handle_for_guid(object).is_some() {
                // A created object without Animation never gets here: its
                // Play node is skipped. The line names the refusing check.
                if let Some(change) = trace {
                    let known = reader.components.contains_key(&object);
                    eprintln!(
                        "SACS_FAIL entry={REQUEST} object={object:016X} components={known} \
                         check={check} change={change}"
                    );
                }
                unsupported(reader, REQUEST);
            }
        }
    }
}

pub(super) fn deliver(frame: Frame) {
    #[cfg(native_stubs)]
    for guid in frame.changed {
        if !super::component_queries::playback::dispatch_finished(guid) {
            record_unimplemented("Animation_SetPMAAnimationFinishedCallback");
        }
    }
    for event in frame.events {
        if !event.dispatch() {
            record_unimplemented("EventQueue_OnNativeEvent");
        }
    }
}

fn driver(reader: &mut Reader, handle: u32) -> Option<&mut SavedDriver> {
    live_driver(
        &mut reader.runtime_drivers,
        &reader.object_handles,
        &mut reader.payloads,
        handle,
    )
}

pub(crate) fn enter_sacs_state(handle: u32, actor: u32, state: u32) {
    let mut frame = Frame::default();
    {
        let Ok(mut readers) = READERS.lock() else {
            return;
        };
        let Some(reader) = readers.active.as_mut() else {
            return;
        };
        let world = &reader.world;
        // A newly created model has no restored pose. Its entry has to drive
        // the Animation controller through the graph's Play nodes.
        #[cfg(native_stubs)]
        let animated_model = reader
            .runtime_driver_hosts
            .get(&handle)
            .filter(|guid| reader.dynamic.contains_key(guid))
            .and_then(|guid| reader.components.get(guid))
            .is_some_and(|c| !c.is_sim() && c.has_animation_component());
        #[cfg(not(native_stubs))]
        let animated_model = false;
        let Some(driver) = live_driver(
            &mut reader.runtime_drivers,
            &reader.object_handles,
            &mut reader.payloads,
            handle,
        ) else {
            return;
        };
        if !animated_model
            && !driver.needs_update()
            && driver
                .queue_initial_enter(actor, state, |guid| world.handle_for_guid(guid).is_some())
                .is_some()
        {
            schedule(reader, handle);
        } else if driver.enter(actor, state, &mut frame) {
            if driver.needs_update() {
                schedule(reader, handle);
            }
            #[cfg(native_stubs)]
            props::retire(reader, frame.retired_props.drain(..));
        } else {
            unsupported(reader, SACS_ENTER_STATE);
        }
    }
    deliver(frame);
}

pub(crate) fn request_state(
    handle: u32,
    actor: u32,
    state: u32,
    flags: u32,
    _timeout: u32,
    bridge: u32,
    bridge_actor: u32,
) -> i32 {
    let mut frame = Frame::default();
    let result = {
        let Ok(mut readers) = READERS.lock() else {
            return -2;
        };
        let Some(reader) = readers.active.as_mut() else {
            return -2;
        };
        // Managed code applies timeout checks to heartbeat events. Only a
        // resolved bridge creates a state-arrival callback at this boundary.
        if bridge_actor != 0 && driver(reader, bridge).is_some() {
            frame.bridge = Some((bridge, bridge_actor));
        }
        let Some(item) = driver(reader, handle) else {
            return -2;
        };
        let result = item.request(actor, state, flags, &mut frame);
        #[cfg(native_stubs)]
        if query_trace() && item.silent_wait(result, actor, state, flags, &frame) {
            let graph = item.definition().0;
            eprintln!(
                "SACS_SILENT_WAIT graph={:08X}:{:08X}:{:016X} actor={actor:08X} state={state:08X} flags={flags:08X}",
                graph.type_id, graph.group, graph.instance
            );
        }
        let scheduled = item.needs_update();
        if scheduled && flags & ENSURE_ANIMATION != 0 {
            advance_now(reader, handle, &mut frame);
        } else if scheduled {
            schedule(reader, handle);
        }
        commit(reader, &mut frame);
        result
    };
    deliver(frame);
    result
}

fn advance_now(reader: &mut Reader, handle: u32, frame: &mut Frame) {
    reader
        .pending_sacs_entries
        .retain(|previous| *previous != handle);
    advance_driver(reader, handle, frame);
}

/// Components enumerate their existing drivers in acquisition order.
#[cfg(native_stubs)]
pub(super) fn first_driver(reader: &Reader, guid: u64, key: oh_dbpf::Tgi) -> Option<u32> {
    for &index in reader.sacs_drivers.get(&guid).into_iter().flatten() {
        let Ok(index) = usize::try_from(index) else {
            continue;
        };
        if let Some(Some(super::SavedPayload::Driver(item))) = reader.payloads.get(index) {
            if item.definition().0 == key {
                return reader
                    .object_handles
                    .iter()
                    .find_map(|(&handle, &slot)| (slot == index).then_some(handle));
            }
        }
    }
    // Runtime slots are allocated in order. Priority is not part of the key.
    reader
        .runtime_driver_hosts
        .iter()
        .filter_map(|(&handle, &host)| {
            (host == guid && reader.runtime_drivers.get(&handle)?.definition().0 == key)
                .then_some(handle)
        })
        .min()
}

/// A private head scene requests the first matching graph's already queued
/// pose even on a paused frame. It never enters or requests a state itself.
#[cfg(native_stubs)]
pub(super) fn ensure_animation(reader: &mut Reader, handle: u32) -> Frame {
    let mut frame = Frame::default();
    if reader.pending_sacs_entries.contains(&handle)
        || driver(reader, handle).is_some_and(|item| item.needs_update())
    {
        advance_now(reader, handle, &mut frame);
        commit(reader, &mut frame);
    }
    frame
}

pub(crate) fn update_sacs() -> usize {
    let mut frame = Frame::default();
    let mut applied = 0;
    {
        let Ok(mut readers) = READERS.lock() else {
            return 0;
        };
        let Some(reader) = readers.active.as_mut() else {
            return 0;
        };
        for handle in std::mem::take(&mut reader.pending_sacs_entries) {
            if advance_driver(reader, handle, &mut frame) {
                applied += 1;
            }
            commit(reader, &mut frame);
        }
    }
    deliver(frame);
    applied
}

fn advance_driver(reader: &mut Reader, handle: u32, frame: &mut Frame) -> bool {
    // While this driver is executing, a Prop may add components to the
    // same world. Keep the reader lock and return the driver to its slot
    // before delivering callbacks or advancing another handle.
    if let Some(mut driver) = reader.runtime_drivers.remove(&handle) {
        let ok = run_driver(reader, handle, frame, &mut driver);
        reader.runtime_drivers.insert(handle, driver);
        return ok;
    }
    let Some(&ordinal) = reader.object_handles.get(&handle) else {
        return false;
    };
    let Some(payload @ Some(super::SavedPayload::Driver(_))) = reader.payloads.get_mut(ordinal)
    else {
        return false;
    };
    let Some(super::SavedPayload::Driver(mut driver)) = payload.take() else {
        unreachable!()
    };
    let ok = run_driver(reader, handle, frame, &mut driver);
    reader.payloads[ordinal] = Some(super::SavedPayload::Driver(driver));
    ok
}

fn run_driver(
    reader: &mut Reader,
    handle: u32,
    frame: &mut Frame,
    driver: &mut SavedDriver,
) -> bool {
    let world = &reader.world;
    let live = |guid| world.handle_for_guid(guid).is_some();
    if !driver.needs_update() {
        if driver.entry_suspended() || driver.pending_entry().is_none() && driver.suspended() {
            return true;
        }
        if driver.apply_initial_enter(live) {
            return true;
        }
        unsupported(reader, SACS_ENTER_STATE);
        return false;
    }
    // The manager retries a driver while it asks for another immediate
    // update. Unconsumed work after ten passes goes back on the next frame.
    for _ in 0..10 {
        #[cfg(native_stubs)]
        let ok = driver.advance_in(frame, reader);
        #[cfg(not(native_stubs))]
        let ok = driver.advance(frame, live, || reader.sacs_random.unit());
        if !ok {
            unsupported(reader, REQUEST);
            return false;
        }
        if !driver.ready() {
            break;
        }
    }
    if driver.needs_update() {
        schedule(reader, handle);
    }
    true
}
