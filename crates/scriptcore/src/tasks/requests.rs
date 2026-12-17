//! A waiter belongs to the script task that registered it. Release its
//! permit between messages and never retain a borrowed callback on a worker.
use super::{oh_task_current, oh_task_yield_pass};
use crate::{
    sim_builder, sim_models,
    windows::scene::{deliver_result, deliver_void},
};
use std::ffi::c_void;

pub(crate) fn report_pass() -> bool {
    super::analyze_yield();
    let _snapshot = super::control::capture_native(std::ptr::null_mut());
    oh_task_yield_pass() == 1
}

pub(crate) fn startup(callback: *mut c_void) {
    super::analyze_yield();
    let caller = oh_task_current();
    let completed = {
        let _snapshot = super::control::capture_native(callback);
        if caller != 0 {
            crate::boot_events::startup_yield();
        }
        oh_task_yield_pass() == 1
    };
    if completed {
        deliver_void(callback, caller, "GameUtils_StartupYield");
    }
}

fn wait_service(mut yield_pass: impl FnMut() -> bool, mut pending: impl FnMut() -> bool) -> bool {
    // Registration and completion are dispatched as separate messages.
    if !yield_pass() {
        return false;
    }
    while pending() {
        if !yield_pass() {
            return false;
        }
    }
    yield_pass()
}

pub(crate) fn download(id: u64, callback: *mut c_void) {
    let caller = oh_task_current();
    if crate::online::share::pending(id) {
        super::analyze_yield();
        let _snapshot = super::control::capture_native(callback);
        if !wait_service(
            || oh_task_yield_pass() == 1,
            || crate::online::share::pending(id),
        ) {
            return;
        }
    }
    deliver_void(callback, caller, "OnlineFeaturesHost_WaitForDownload");
}

pub(crate) fn service(callback: *mut c_void, textures: bool) {
    super::analyze_yield();
    let caller = oh_task_current();
    let snapshot = super::control::capture_native(callback);
    let complete = wait_service(
        || oh_task_yield_pass() == 1,
        || {
            let builder = sim_builder::model::service_pending(textures);
            builder
                || crate::resources::tcc::pending()
                || (!textures && sim_models::swap::service_pending())
        },
    );
    drop(snapshot);
    if complete {
        deliver_void(
            callback,
            caller,
            if textures {
                "GameUtils_WaitForTextureCompositor"
            } else {
                "GameUtils_WaitForSimService"
            },
        );
    }
}

fn finish(callback: *mut c_void, caller: u64, status: i8, entry: &'static str) {
    match status {
        0 | 1 => deliver_result(callback, caller, status == 1, entry),
        -1 => {} // cancelled, no further entry to Mono
        _ => crate::saved_native_reader::record_unimplemented(entry),
    }
}

pub(crate) fn scene(mask: u32, callback: *mut c_void) {
    let caller = oh_task_current();
    let status = {
        let _snapshot = super::control::capture_native(callback);
        super::oh_task_wait_scene_readiness(mask)
    };
    finish(callback, caller, status, "GameUtils_WaitForSceneReadiness");
}

pub(crate) fn detail(callback: *mut c_void, lot: u64, flags: u32) {
    let caller = oh_task_current();
    let status = {
        let _snapshot = super::control::capture_native(callback);
        super::oh_task_wait_detailed_lots(lot, flags)
    };
    finish(callback, caller, status, "World_WaitForDetailedLots");
}

/// The managed adapter can supply the calendar sample directly. For calls
/// arriving through the original ABI use the same tick as the world ambience.
pub(crate) fn frame(callback: *mut c_void) {
    let caller = oh_task_current();
    let lot = crate::save_handles::household_lot();
    let snapshot = super::control::capture_native(callback);
    let status = match i64::try_from(super::oh_task_now()) {
        Ok(now) => {
            super::oh_task_wait_timed_saved_frame(lot, crate::ambient_world::seconds_of_day(now))
        }
        Err(_) => super::oh_task_wait_saved_frame(lot),
    };
    drop(snapshot);
    finish(callback, caller, status, "GameUtils_WaitForFrameEvaluation");
}

#[cfg(test)]
mod tests {
    use super::wait_service;
    #[test]
    fn service_completion_is_posted_and_cancellation_suppresses_it() {
        let mut passes = 0;
        let mut state = [true, true, false].into_iter();
        assert!(wait_service(
            || {
                passes += 1;
                true
            },
            || state.next().unwrap()
        ));
        assert_eq!(passes, 4);
        let mut permits = [true, false].into_iter();
        assert!(!wait_service(|| permits.next().unwrap(), || false));
        assert!(!wait_service(
            || false,
            || panic!("cancelled before registration")
        ));
    }
}
