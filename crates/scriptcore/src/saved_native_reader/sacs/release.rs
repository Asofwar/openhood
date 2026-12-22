//! The end of a driver whose handle a script has closed.
//!
//! A handle is only the script's hold on the driver. The SACS component of
//! the host keeps its own, updates the driver until it is idle and then
//! drops it. A script that requests an exit and forgets its client relies on
//! that: the exit still plays, and a driver bridged to it still gets its
//! answer.

use super::super::SavedPayload;
use super::{driver, schedule, Reader};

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
