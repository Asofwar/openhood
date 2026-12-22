//! Scheduler checks for TaskControl. The managed thunk owns all object roots,
//! boxed frames and typed field operations. No GC reference lives in Rust.

use super::{oh_task_current, tasks, valid_id, yielding, PARKED_SLEEP};
use oh_scripthost::scheduler::Suspension;
use std::collections::BTreeSet;
use std::ffi::c_void;
use std::ptr::null_mut;
use std::sync::{Mutex, OnceLock};

type Pointer = *mut c_void;
type Dispatch = extern "system" fn(u32, u64, Pointer, Pointer, i32, u32) -> Pointer;
static DISPATCH: OnceLock<Dispatch> = OnceLock::new();
pub(super) static NATIVE_WAITS: Mutex<BTreeSet<u64>> = Mutex::new(BTreeSet::new());

#[repr(u32)]
enum Operation {
    Get = 1,
    Methods,
    Set,
    GetValue,
    SetValue,
    Resolve,
    Link,
    Checksum,
    Capture,
    Resume,
    ChecksumHandle,
    CapturedCalls,
}

/// Install the rooted managed callback before starting any script workers.
#[no_mangle]
pub extern "system" fn oh_task_set_control(callback: Option<Dispatch>) -> i32 {
    match callback {
        Some(callback) if DISPATCH.set(callback).is_ok() => 1,
        _ => -1,
    }
}

fn invoke(operation: Operation, id: u64, a: Pointer, b: Pointer) -> Pointer {
    DISPATCH.get().map_or(null_mut(), |callback| {
        callback(operation as u32, id, a, b, 0, 0)
    })
}

/// Script calls that kept their frame for a save since the last question.
pub(crate) fn captured_calls() -> u64 {
    invoke(Operation::CapturedCalls, 0, null_mut(), null_mut()) as usize as u64
}

pub(super) struct Snapshot {
    id: u64,
    native: bool,
}

impl Drop for Snapshot {
    fn drop(&mut self) {
        if self.native {
            NATIVE_WAITS
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .remove(&self.id);
        }
        invoke(Operation::Resume, self.id, null_mut(), null_mut());
    }
}

/// Called on the yielding thread outside its worker borrow and the scheduler lock.
pub(super) fn capture() -> Option<Snapshot> {
    let id = oh_task_current();
    if !valid_id(id) || invoke(Operation::Capture, id, null_mut(), null_mut()).is_null() {
        return None;
    }
    Some(Snapshot { id, native: false })
}

/// A native wait can span several polling passes. Borrow the incoming callback
/// only while Mono turns it back into a rooted delegate on the calling thread.
pub(super) fn capture_native(callback: Pointer) -> Option<Snapshot> {
    let dispatch = DISPATCH.get()?;
    let id = oh_task_current();
    if !valid_id(id) || !NATIVE_WAITS.lock().ok()?.insert(id) {
        return None;
    }
    if dispatch(Operation::Capture as u32, id, callback, null_mut(), 0, 1).is_null() {
        NATIVE_WAITS.lock().ok()?.remove(&id);
        return None;
    }
    Some(Snapshot { id, native: true })
}

pub(super) fn in_native_wait(id: u64) -> bool {
    NATIVE_WAITS.lock().is_ok_and(|waits| waits.contains(&id))
}

/// The `mSleepTicks` of a suspended script. A script waits for a wake only
/// after a sleep of at least [`PARKED_SLEEP`], and its context keeps that value.
/// The save code refuses -2, an engine wait without a native call to save.
fn saved_ticks(state: Suspension) -> i32 {
    match state {
        Suspension::Ready | Suspension::External => -1,
        Suspension::Sleeping(ticks) => i32::try_from(ticks).unwrap_or(i32::MAX),
        Suspension::Waiting => PARKED_SLEEP as i32,
    }
}

pub(crate) fn get(id: u64, methods_only: i32, context: Pointer) -> i32 {
    let (Some(dispatch), Ok(state)) = (DISPATCH.get(), tasks().runtime.suspension(id)) else {
        return 0;
    };
    if context.is_null() || id == oh_task_current() {
        return 0;
    }
    // The managed adapter initializes the output to the empty context. An
    // absent stack is a successful query, unlike an invalid self-inspection.
    let Some(state) = state else {
        return 1;
    };
    let ticks = saved_ticks(state);
    let handle = if in_native_wait(id) {
        let handle = yielding::external();
        if handle == 0 {
            return 0;
        }
        handle
    } else {
        0
    };
    let op = if methods_only != 0 {
        Operation::Methods
    } else {
        Operation::Get
    };
    let success = !dispatch(op as u32, id, context, null_mut(), ticks, handle).is_null();
    if !success && handle != 0 {
        yielding::release(handle);
    }
    i32::from(success)
}

pub(crate) fn set(id: u64, context: Pointer) -> i32 {
    if context.is_null()
        || !valid_id(id)
        || id == oh_task_current()
        || !matches!(
            tasks().runtime.suspension(id),
            Ok(Some(Suspension::Waiting))
        )
    {
        return 0;
    }
    i32::from(!invoke(Operation::Set, id, context, null_mut()).is_null())
}

fn field(id: u64, operation: Operation, target: Pointer, input: Pointer) -> Pointer {
    if target.is_null()
        || !valid_id(id)
        || id == oh_task_current()
        || !matches!(tasks().runtime.suspension(id), Ok(Some(_)))
    {
        return null_mut();
    }
    invoke(operation, id, target, input)
}

pub(crate) fn get_value(id: u64, slot: Pointer) -> Pointer {
    field(id, Operation::GetValue, slot, null_mut())
}

pub(crate) fn set_value(id: u64, slot: Pointer, value: Pointer) {
    field(id, Operation::SetValue, slot, value);
}

pub(crate) fn resolve(id: u64, slot: Pointer) -> i32 {
    i32::from(!field(id, Operation::Resolve, slot, null_mut()).is_null())
}

pub(crate) fn link(id: u64, slot: Pointer, source: Pointer) {
    if !source.is_null() {
        field(id, Operation::Link, slot, source);
    }
}

pub(crate) fn checksum(method: Pointer, output: Pointer) -> i32 {
    checksum_for(Operation::Checksum, method, output)
}

/// The original symbol receives RuntimeMethodHandle.Value. Never dereference it
/// or use it as a function pointer. The managed bridge resolves its identity.
pub(crate) fn checksum_handle(method: Pointer, output: Pointer) -> i32 {
    checksum_for(Operation::ChecksumHandle, method, output)
}

fn checksum_for(operation: Operation, method: Pointer, output: Pointer) -> i32 {
    if method.is_null() || output.is_null() {
        return 0;
    }
    i32::from(!invoke(operation, 0, method, output).is_null())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `Sleep(uint.MaxValue)` is stored as the longest sleep the adapter
    /// accepts, so the script is saved and goes on waiting for its wake.
    #[test]
    fn a_script_that_waits_for_a_wake_can_be_saved() {
        assert_eq!(saved_ticks(Suspension::Waiting), -1001);
        assert_eq!(saved_ticks(Suspension::Sleeping(7)), 7);
        assert_eq!(saved_ticks(Suspension::Ready), -1);
    }
}
