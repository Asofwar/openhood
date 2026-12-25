//! The end of a driver whose handle a script has closed.
//!
//! A handle is only the script's hold on the driver. The SACS component of
//! the host keeps its own, updates the driver until it is idle and then
//! drops it. A script that requests an exit and forgets its client relies on
//! that: the exit still plays, and a driver bridged to it still gets its
//! answer.

#[cfg(native_stubs)]
use super::super::component_queries::playback::find_clip;
use super::super::SavedPayload;
use super::{driver, schedule, Reader};
#[cfg(native_stubs)]
use super::{Frame, Listener, Origin, READERS};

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

/// The handle to update a saved driver by: one a script holds, else one it
/// has closed. A driver that only its host still lists gets a closed handle
/// of its own and is dropped when it is idle. None when nobody holds it.
#[cfg(native_stubs)]
pub(super) fn saved_driver_handle(
    reader: &mut Reader,
    last_object_slot: &mut u32,
    ordinal: usize,
) -> Option<u32> {
    let named = reader
        .object_handles
        .iter()
        .filter_map(|(&handle, &slot)| (slot == ordinal).then_some(handle))
        .min_by_key(|handle| (reader.closed_drivers.contains(handle), *handle));
    if named.is_some() {
        return named;
    }
    let listed = i32::try_from(ordinal).ok()?;
    if !reader
        .sacs_drivers
        .values()
        .any(|list| list.contains(&listed))
    {
        return None;
    }
    let slot = last_object_slot
        .checked_add(1)
        .filter(|slot| *slot <= super::super::READER_SLOT_MASK)?;
    *last_object_slot = slot;
    let handle = (u32::from(super::super::DRIVER_TAG) << 24) | slot;
    reader.object_handles.insert(handle, ordinal);
    reader.closed_drivers.insert(handle);
    Some(handle)
}

/// Sets one driver of the save in motion together with its clips.
fn resume(reader: &mut Reader, ordinal: usize) {
    let Some(Some(SavedPayload::Driver(driver))) = reader.payloads.get_mut(ordinal) else {
        return;
    };
    #[cfg(native_stubs)]
    driver.resume_restored(&mut |clip| find_clip(&mut reader.components, ordinal, clip));
    #[cfg(not(native_stubs))]
    driver.resume_restored(&mut |_| None);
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
        if let Some(&ordinal) = reader.object_handles.get(&handle) {
            resume(reader, ordinal);
        }
        if let Some(driver) = driver(reader, handle) {
            if driver.is_idle() {
                driver.settle();
            }
            if driver.needs_update() {
                schedule(reader, handle);
            }
        }
        // The next update drops it. Events of this frame may still need its
        // roles or those of another closed driver.
        reader.closed_drivers.insert(handle);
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
        let (code, check) = match reader.components.get_mut(&guid) {
            Some(components) => match components.animation_mut() {
                Some(tracks) => {
                    tracks.stop_all();
                    frame.changed.insert(guid);
                    (0, "ok")
                }
                None => (-8, components.missing_animation()),
            },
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

/// Whether the component still lists a restored driver. Its ordinal stays in
/// `sacs_drivers` after it has left, and it may never have had a handle.
#[cfg(native_stubs)]
fn lists_restored(reader: &mut Reader, ordinal: usize) -> bool {
    let open = reader
        .object_handles
        .iter()
        .any(|(handle, &slot)| slot == ordinal && !reader.closed_drivers.contains(handle));
    resume(reader, ordinal);
    let Some(Some(SavedPayload::Driver(driver))) = reader.payloads.get_mut(ordinal) else {
        return false;
    };
    open || !driver.is_idle()
}

/// Resets the drivers the component of the object lists and drops them. A
/// released driver is listed while it has work to do. One that only waits
/// for the end of its props has left; `retire_idle` finishes it.
#[cfg(native_stubs)]
fn reset_drivers(reader: &mut Reader, guid: u64, frame: &mut Frame) -> usize {
    /// The state name that resets a driver.
    const RESET: u32 = 0x6629_5bc8;
    let saved = reader.sacs_drivers.get(&guid).cloned().unwrap_or_default();
    let mut count = 0;
    let mut dropped = Vec::new();
    for index in saved {
        let Ok(ordinal) = usize::try_from(index) else {
            continue;
        };
        let listed = lists_restored(reader, ordinal);
        // A closed handle outlives the list only while a prop is in use.
        if listed || !reader.object_handles.values().any(|&slot| slot == ordinal) {
            dropped.push(index);
        }
        if !listed {
            continue;
        }
        if let Some(Some(SavedPayload::Driver(driver))) = reader.payloads.get_mut(ordinal) {
            driver.request(0, RESET, 0, frame);
            driver.stop_clips(frame);
            let origin = Origin::detached("stop_all", 0, Some(driver.graph_key()));
            super::commit(reader, frame, &origin);
            super::settle_clip_events(reader, frame, |_, _| true);
            count += 1;
        }
    }
    let mut handles: Vec<_> = reader
        .runtime_driver_hosts
        .iter()
        .filter_map(|(&handle, &host)| (host == guid).then_some(handle))
        .collect();
    handles.sort_unstable();
    let mut left = Vec::new();
    for handle in handles {
        if reader.closed_drivers.contains(&handle)
            && driver(reader, handle).is_some_and(|driver| driver.is_idle())
        {
            left.push(handle);
            continue;
        }
        let origin = Origin::new(reader, "stop_all", handle);
        if let Some(driver) = driver(reader, handle) {
            driver.request(0, RESET, 0, frame);
            driver.stop_clips(frame);
            super::commit(reader, frame, &origin);
            super::settle_clip_events(reader, frame, |_, _| true);
            count += 1;
        }
    }
    reader.sacs_drivers.insert(guid, dropped);
    for handle in &left {
        reader.runtime_driver_hosts.remove(handle);
    }
    super::super::release_sacs_drivers(reader, guid);
    // The host still ends these if it is destroyed before their clips.
    reader
        .runtime_driver_hosts
        .extend(left.into_iter().map(|handle| (handle, guid)));
    count
}

/// Whether `retire_idle` is about to end the work of this driver.
#[cfg(native_stubs)]
pub(super) fn retires(reader: &mut Reader, listener: Listener) -> bool {
    let handle = match listener {
        Listener::Live(handle) => Some(handle),
        Listener::Gait => None,
        Listener::Saved(ordinal) => {
            let mut handles = reader.object_handles.iter();
            handles.find_map(|(&handle, &slot)| (slot == ordinal).then_some(handle))
        }
    };
    handle.is_some_and(|handle| {
        reader.closed_drivers.contains(&handle)
            && driver(reader, handle).is_some_and(|driver| driver.is_idle())
    })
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
        let kept = driver.roles_in_use();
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
