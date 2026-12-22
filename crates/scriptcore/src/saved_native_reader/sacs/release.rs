//! The end of a driver whose handle a script has closed.
//!
//! A handle is only the script's hold on the driver. The SACS component of
//! the host keeps its own, updates the driver until it is idle and then
//! drops it. A script that requests an exit and forgets its client relies on
//! that: the exit still plays, and a driver bridged to it still gets its
//! answer.

use super::super::SavedPayload;
use super::{driver, schedule, Reader};
#[cfg(native_stubs)]
use super::{Frame, Origin, READERS};

/// Whether a component still lists the driver behind `handle`.
fn hosted(reader: &Reader, handle: u32) -> bool {
    #[cfg(native_stubs)]
    if let Some(ordinal) = reader.object_handles.get(&handle) {
        return i32::try_from(*ordinal).is_ok_and(|ordinal| {
            let mut lists = reader.sacs_drivers.values();
            lists.any(|drivers| drivers.contains(&ordinal))
        });
    }
    reader.runtime_driver_hosts.contains_key(&handle)
}

pub(in crate::saved_native_reader) fn close(reader: &mut Reader, handle: u32) {
    if reader.closed_drivers.contains(&handle) || driver(reader, handle).is_none() {
        return;
    }
    // Several handles can name one restored driver; the last one counts.
    let shared = reader.object_handles.get(&handle).is_some_and(|ordinal| {
        reader.object_handles.iter().any(|(other, slot)| {
            slot == ordinal && *other != handle && !reader.closed_drivers.contains(other)
        })
    });
    if shared {
        reader.object_handles.remove(&handle);
        return;
    }
    if hosted(reader, handle) {
        if let Some(driver) = driver(reader, handle) {
            driver.resume_restored();
            if driver.needs_update() {
                schedule(reader, handle);
            }
        }
        reader.closed_drivers.insert(handle);
        retire_idle(reader);
    } else {
        retire(reader, handle);
    }
}

/// `SACS_StopAllAnimationImpl`: resets every driver the object's SACS
/// component lists, closes their handles, empties the list and then stops
/// all tracks of the object. A client that still holds one of the drivers
/// has to acquire it again.
///
/// `-9` without the object and `-8` without an Animation component are the
/// original's answers and refuse nothing.
#[cfg(native_stubs)]
pub(crate) fn stop_all_animation(guid: u64) -> i32 {
    const ENTRY: &str = "SACS_StopAllAnimationImpl";
    let mut frame = Frame::default();
    let code = {
        let Ok(mut readers) = READERS.lock() else {
            return -9;
        };
        let Some(reader) = readers.active.as_mut() else {
            return -9;
        };
        if reader.world.handle_for_guid(guid).is_none() {
            return -9;
        }
        let drivers = reset_drivers(reader, guid, &mut frame);
        let known = reader.components.get_mut(&guid);
        let (code, check) = match known.map(|components| components.animation_mut()) {
            Some(Some(tracks)) => {
                tracks.stop_all();
                frame.changed.insert(guid);
                (0, "ok")
            }
            Some(None) => (-8, "no_animation"),
            None => (-8, "no_components"),
        };
        if check == "no_components" {
            let origin = Origin::detached("stop_all", 0, None);
            let detail = format_args!("object={guid:016X} drivers={drivers} check={check}");
            super::refuse(reader, ENTRY, &origin, detail);
        } else if super::query_trace() {
            eprintln!("SACS_STOP_ALL object={guid:016X} drivers={drivers} check={check}");
        }
        code
    };
    super::deliver(frame);
    code
}

/// Resets the drivers of the object, released ones included, and drops them.
#[cfg(native_stubs)]
fn reset_drivers(reader: &mut Reader, guid: u64, frame: &mut Frame) -> usize {
    /// The state name that resets a driver.
    const RESET: u32 = 0x6629_5bc8;
    let saved = reader.sacs_drivers.get(&guid).cloned().unwrap_or_default();
    let mut count = 0;
    for ordinal in saved.into_iter().filter_map(|n| usize::try_from(n).ok()) {
        if let Some(Some(SavedPayload::Driver(driver))) = reader.payloads.get_mut(ordinal) {
            driver.request(0, RESET, 0, frame);
            let origin = Origin::detached("stop_all", 0, Some(driver.graph_key()));
            super::commit(reader, frame, &origin);
            count += 1;
        }
    }
    let mut handles: Vec<_> = reader
        .runtime_driver_hosts
        .iter()
        .filter_map(|(&handle, &host)| (host == guid).then_some(handle))
        .collect();
    handles.sort_unstable();
    for handle in handles {
        let origin = Origin::new(reader, "stop_all", handle);
        if let Some(driver) = driver(reader, handle) {
            driver.request(0, RESET, 0, frame);
            super::commit(reader, frame, &origin);
            count += 1;
        }
    }
    super::super::release_sacs_drivers(reader, guid);
    count
}

/// Drops the closed drivers that have nothing left to do. Runs after every
/// frame's updates, when bridges are answered and refused targets are known.
pub(super) fn retire_idle(reader: &mut Reader) {
    for handle in Vec::from_iter(reader.closed_drivers.iter().copied()) {
        let Some(driver) = driver(reader, handle) else {
            reader.closed_drivers.remove(&handle);
            continue;
        };
        if !driver.is_idle() {
            continue;
        }
        driver.settle();
        let kept = driver.props_in_use();
        unschedule(reader, handle);
        if !kept {
            retire(reader, handle);
        }
    }
}

fn unschedule(reader: &mut Reader, handle: u32) {
    reader
        .pending_sacs_entries
        .retain(|&queued| queued != handle);
}

fn retire(reader: &mut Reader, handle: u32) {
    reader.closed_drivers.remove(&handle);
    unschedule(reader, handle);
    let retired = driver(reader, handle)
        .map(|driver| (driver.graph_key(), driver.take_props().collect::<Vec<_>>()));
    reader.runtime_drivers.remove(&handle);
    reader.runtime_driver_hosts.remove(&handle);
    // The payload of a restored driver stays: its slot belongs to the save.
    if let Some(slot) = reader.object_handles.remove(&handle) {
        debug_assert!(matches!(
            reader.payloads.get(slot),
            Some(Some(SavedPayload::Driver(_)))
        ));
    }
    #[cfg(native_stubs)]
    if let Some((graph, props)) = retired {
        let origin = super::Origin::detached("release_driver", handle, Some(graph));
        super::props::retire(reader, props, &origin);
    }
    #[cfg(not(native_stubs))]
    drop(retired);
}
