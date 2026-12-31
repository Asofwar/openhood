//! The script handle, queue entry and currently animated joints have
//! different lifetimes. Invoke managed callbacks only after unlocking READERS.

mod ground;
mod motion;
#[cfg(test)]
pub(crate) mod pass_speed;
mod phase;
mod pose_rates;
mod queue;
mod rates;
#[cfg(test)]
mod tests;

use std::ffi::c_void;
use std::sync::OnceLock;

use super::{
    display_pose, look_target, record_unimplemented, record_unimplemented_in, Reader, Readers,
    READERS, READER_SLOT_MASK,
};
use phase::{Event, Phase, Task};
pub(super) use queue::Queue;
use rates::Rates;

type Register = extern "system" fn(u32, *mut c_void) -> i32;
type Notify = extern "system" fn(u32, i32) -> i32;
static CALLBACKS: OnceLock<(Register, Notify)> = OnceLock::new();

#[allow(unsafe_code)]
#[no_mangle]
pub extern "system" fn oh_animation_enable_look_at(
    register: Option<Register>,
    notify: Option<Notify>,
) -> i32 {
    let (Some(register), Some(notify)) = (register, notify) else {
        return 0;
    };
    i32::from(CALLBACKS.set((register, notify)).is_ok())
}

fn register(id: u32, handler: *mut c_void) {
    // Consumed by the managed bridge while Mono still owns the argument.
    if !CALLBACKS
        .get()
        .is_some_and(|(bind, _)| bind(id, handler) == 1)
    {
        record_unimplemented("LookAt_SetEventHandlerImpl");
    }
}

pub(crate) fn set_handler(id: u32, handler: *mut c_void) {
    let mut changed = false;
    write(id, true, |task| {
        task.handler = !handler.is_null();
        changed = true;
    });
    if changed {
        register(id, handler);
    }
}

pub(crate) fn destroy(id: u32) {
    if READERS
        .lock()
        .ok()
        .and_then(|mut r| r.active.as_mut().map(|r| r.look_at.destroy(id)))
        == Some(true)
    {
        register(id, core::ptr::null_mut());
    }
}

pub(crate) fn read<T>(id: u32, default: T, read: impl FnOnce(&Task) -> T) -> T {
    let Ok(readers) = READERS.lock() else {
        return default;
    };
    readers
        .active
        .as_ref()
        .and_then(|r| r.look_at.public(id))
        .map_or(default, read)
}

pub(crate) fn write(id: u32, locked: bool, write: impl FnOnce(&mut Task)) {
    let Ok(mut readers) = READERS.lock() else {
        return;
    };
    if let Some(reader) = readers.active.as_mut() {
        reader.look_at.write(id, locked, write);
    }
}

pub(crate) fn create(owner: u64, priority: i32, joints: i32) -> u32 {
    let Ok(mut readers) = READERS.lock() else {
        return 0;
    };
    let Readers {
        active,
        last_object_slot,
        ..
    } = &mut *readers;
    let Some(reader) = active.as_mut() else {
        return 0;
    };
    if reader.world.handle_for_guid(owner).is_none()
        || !reader
            .components
            .get(&owner)
            .is_some_and(|c| c.has_animation_component())
    {
        return 0;
    }
    if priority < 0 || !reader.animation_rigs.contains_key(&owner) {
        return u32::MAX;
    }
    let Some(slot) = last_object_slot
        .checked_add(1)
        .filter(|s| *s <= READER_SLOT_MASK)
    else {
        return u32::MAX;
    };
    let Ok(rates) = Rates::installed() else {
        record_unimplemented_in(reader, "LookAt_CreateLookAtTaskImpl");
        return u32::MAX;
    };
    let id = 0x4600_0000 | slot;
    *last_object_slot = slot;
    reader
        .look_at
        .insert(id, Task::new(owner, priority, joints as u32, rates));
    id
}

pub(crate) fn enable(id: u32) -> i8 {
    let Ok(mut readers) = READERS.lock() else {
        return 0;
    };
    let Some(reader) = readers.active.as_mut() else {
        return 0;
    };
    let Some(task) = reader.look_at.public(id) else {
        return 0;
    };
    if task.enabled {
        return 1;
    }
    if !reader.animation_rigs.contains_key(&task.owner)
        || !reader
            .components
            .get(&task.owner)
            .is_some_and(|c| c.has_animation_component())
    {
        return 0;
    }
    i8::from(reader.look_at.enable(id))
}

pub(crate) fn set_target(id: u32, guid: u64) {
    let Ok(mut readers) = READERS.lock() else {
        return;
    };
    let Some(reader) = readers.active.as_mut() else {
        return;
    };
    // The script import resolves the owner before forwarding the setter.
    // A failed lookup leaves the previous target in place.
    if let Some(handle) = reader.world.handle_for_guid(guid) {
        reader
            .look_at
            .write(id, true, |task| task.target.object = Some(handle));
    }
}

fn object(reader: &Reader, task: &Task) -> u64 {
    task.target
        .object
        .and_then(|handle| reader.world.get(handle))
        .map_or(0, |state| state.guid)
}

pub(crate) fn target(id: u32) -> u64 {
    let Ok(readers) = READERS.lock() else {
        return 0;
    };
    let Some(reader) = readers.active.as_ref() else {
        return 0;
    };
    reader
        .look_at
        .public(id)
        .map_or(0, |task| object(reader, task))
}

fn arc(origin: [f32; 3], forward: [f32; 3], point: [f32; 3]) -> Option<f32> {
    let [x, y, z] = std::array::from_fn(|i| point[i] - origin[i]);
    let length = (x * x + z * z + y * y).sqrt();
    if length == 0. {
        return None;
    }
    // Only a zero distance ends the task. Without a finite one the clamp takes
    // the unordered cosine for its lower end, so the turn is a half circle.
    if !length.is_finite() {
        return Some(std::f32::consts::PI);
    }
    let dot = (x * forward[0] + z * forward[2] + y * forward[1]) / length;
    Some(dot.clamp(-1., 1.).acos())
}

fn angle(reader: &Reader, task: &Task) -> anyhow::Result<Option<f32>> {
    let Some(pose) = display_pose(reader, task.owner)
        .map_err(|_| anyhow::anyhow!("invalid look-at owner transform"))?
    else {
        return Ok(None);
    };
    let point = look_target::resolve(
        reader,
        object(reader, task),
        task.target.slot,
        task.target.offset,
    )?;
    Ok(arc(pose.position, pose.z_axis(), point))
}

/// Failed target angles come back with their owners. The caller decides
/// whether they refuse its own call or only the owner's step.
type Failures = Vec<(u64, String)>;

fn update<T: Default>(
    run: impl FnOnce(&mut Queue, &Reader, &mut dyn FnMut(&Task) -> Option<f32>) -> T,
) -> (T, bool, Failures) {
    let mut ok = true;
    let mut failures = Failures::new();
    let (value, events) = {
        let Ok(mut readers) = READERS.lock() else {
            return (T::default(), false, failures);
        };
        let Some(reader) = readers.active.as_mut() else {
            return (T::default(), true, failures);
        };
        let mut queue = std::mem::take(&mut reader.look_at);
        let value = run(&mut queue, reader, &mut |task| match angle(reader, task) {
            Ok(arc) => arc,
            Err(error) => {
                failures.push((task.owner, format!("look-at target: {error:#}")));
                None
            }
        });
        let events = std::mem::take(&mut queue.events);
        reader.look_at = queue;
        (value, events)
    };
    for (id, event) in events {
        ok &= CALLBACKS
            .get()
            .is_some_and(|(_, deliver)| crate::callback::ran(deliver(id, event as i32)));
    }
    (value, ok, failures)
}

fn refused(ok: bool, failures: Failures) -> bool {
    for (owner, reason) in &failures {
        eprintln!("Look-at for {owner:016X}: {reason}");
    }
    !ok || !failures.is_empty()
}

pub(crate) fn stop(id: u32, immediate: bool) {
    let (_, ok, failures) = update(|queue, _, angle| {
        if queue.public(id).is_some() {
            queue.stop(id, immediate, angle);
        }
    });
    if refused(ok, failures) {
        record_unimplemented("LookAt_StopLookAtTaskImpl");
    }
}

pub(crate) fn flush(owner: u64, priority: i32) -> i32 {
    let (count, ok, failures) = update(|queue, _, angle| queue.flush(owner, priority, angle));
    if refused(ok, failures) {
        record_unimplemented("LookAt_FlushLookAtQueueImpl");
    }
    count
}

/// The script enabled the task whose step could not be evaluated.
const ENABLED_BY: &str = "LookAt_EnableLookAtTaskImpl";

/// A failed owner keeps its animated pose for the step. It is refused once
/// while it stays queued, and the other owners and the dispatch pass go on.
pub(super) fn advance(seconds: f32, unscaled: f32) -> bool {
    advance_with(seconds, unscaled, Queue::animate)
}

fn advance_with(
    seconds: f32,
    unscaled: f32,
    mut animate: impl FnMut(&mut Queue, &Reader, u64, Option<phase::Target>, f32) -> anyhow::Result<()>,
) -> bool {
    let (mut failures, ok, angles) = update(|queue, reader, angle| {
        let mut failures = Failures::new();
        queue.stand(reader);
        for owner in queue.owners() {
            let Some(flags) = reader
                .components
                .get(&owner)
                .and_then(|c| c.animation_flags())
            else {
                queue.forget(owner);
                continue;
            };
            let dt = if flags & super::component_queries::RUNS_IN_REALTIME != 0 {
                unscaled
            } else {
                seconds
            };
            if dt > 0. {
                let request = queue.tick(owner, dt, &mut *angle);
                let target =
                    request.filter(|_| flags & super::component_queries::LOOK_ATS_HIDDEN == 0);
                if let Err(error) = animate(queue, reader, owner, target, dt) {
                    failures.push((owner, format!("{error:#}")));
                }
            }
        }
        failures
    });
    failures.extend(angles);
    if !failures.is_empty() {
        let Ok(mut readers) = READERS.lock() else {
            return false;
        };
        let Some(reader) = readers.active.as_mut() else {
            return ok;
        };
        for (owner, reason) in failures {
            if reader.look_at.refuse(owner) {
                eprintln!("LOOKAT_SKIP owner={owner:016X} entry={ENABLED_BY} reason={reason}");
                record_unimplemented_in(reader, ENABLED_BY);
            }
        }
    }
    ok
}
