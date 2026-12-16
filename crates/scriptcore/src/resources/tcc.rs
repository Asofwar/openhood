//! The SimOutfit handle is borrowed only while making a snapshot. Texture
//! construction runs in queue order on the owner of the GPU resources.
use std::{ffi::c_void, sync::RwLock};

use crate::{
    saved_native_reader::record_unimplemented,
    sim_frame::{CasTexturesV1, SimKeyV1, TCC_BUILD, TCC_GENERATE, TCC_PENDING},
    tasks,
    windows::scene::{deliver_result, deliver_void},
};

static PRODUCER: RwLock<Option<CasTexturesV1>> = RwLock::new(None);

#[no_mangle]
pub extern "system" fn oh_set_cas_textures_v1(producer: Option<CasTexturesV1>) -> i32 {
    let Ok(mut active) = PRODUCER.write() else {
        return 0;
    };
    if producer.is_some() && active.is_some() {
        return 0;
    }
    *active = producer;
    1
}

fn submit(operation: u32, key: SimKeyV1, bytes: &[u8]) -> Option<bool> {
    let guard = PRODUCER.read().ok()?;
    let produce = (*guard)?;
    // SAFETY: The registration stays active and the byte slice remains
    // immutable for this synchronous call, including its initial copy.
    match unsafe { produce(operation, key, bytes.as_ptr(), bytes.len()) } {
        0 => Some(false),
        1 => Some(true),
        _ => None,
    }
}

pub(crate) fn pending() -> bool {
    submit(TCC_PENDING, SimKeyV1::default(), &[]) == Some(true)
}

pub(crate) fn build(handle: u32) {
    let Some((key, bytes, edits)) = super::with_sim_outfit(handle, |entry| {
        Some((
            entry.source.as_ref()?.0,
            entry.bytes.clone(),
            entry.edits.clone(),
        ))
    })
    .flatten() else {
        return;
    };
    let snapshot;
    let bytes = if edits.is_empty() {
        bytes.as_ref()
    } else {
        let Ok(updated) = edits.snapshot(&bytes) else {
            return record_unimplemented("CASUtils_BuildSimForTCCImpl");
        };
        snapshot = updated;
        snapshot.as_slice()
    };
    if submit(TCC_BUILD, key.into(), bytes) != Some(true) {
        record_unimplemented("CASUtils_BuildSimForTCCImpl");
    }
}

pub(crate) fn generate(callback: *mut c_void) {
    const ENTRY: &str = "CASUtils_GenerateLowResTexturesFromTCCImpl";
    let caller = tasks::oh_task_current();
    let generate = || submit(TCC_GENERATE, SimKeyV1::default(), &[]);
    let result = if caller == 0 {
        generate()
    } else {
        let Some(result) = tasks::external(generate) else {
            return;
        };
        result
    };
    match result {
        Some(ready) => deliver_result(callback, caller, ready, ENTRY),
        None => deliver_void(callback, caller, ENTRY),
    }
}
