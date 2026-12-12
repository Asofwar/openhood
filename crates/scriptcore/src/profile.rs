//! Optional process-local profiling for the generated DLL.

#[cfg(feature = "tracy")]
use std::sync::atomic::{AtomicBool, Ordering};

#[cfg(feature = "tracy")]
use tracy_client::{Client, Span};

#[cfg(feature = "tracy")]
static WORKLOAD_ACTIVE: AtomicBool = AtomicBool::new(false);

#[cfg(feature = "tracy")]
thread_local! {
    static WORKLOAD: std::cell::RefCell<Option<Span>> = const { std::cell::RefCell::new(None) };
    static SUBMISSION: std::cell::RefCell<Option<Span>> = const { std::cell::RefCell::new(None) };
}

/// Starts profiling for this process. The isolated host exits with its workers.
#[no_mangle]
pub extern "system" fn oh_profile_start() -> i32 {
    #[cfg(feature = "tracy")]
    {
        let _ = Client::start();
        1
    }
    #[cfg(not(feature = "tracy"))]
    0
}

/// Reports whether a local capture tool has connected.
#[no_mangle]
pub extern "system" fn oh_profile_connected() -> i32 {
    #[cfg(feature = "tracy")]
    return i32::from(Client::is_connected());
    #[cfg(not(feature = "tracy"))]
    0
}

/// Brackets the measured workload on the driver thread after Tracy connects.
#[no_mangle]
pub extern "system" fn oh_profile_workload(active: u8) {
    #[cfg(feature = "tracy")]
    WORKLOAD.with(|slot| {
        let mut span = slot.borrow_mut();
        if active == 0 {
            WORKLOAD_ACTIVE.store(false, Ordering::Release);
            drop(span.take());
        } else if span.is_none() {
            *span = native_call("oh-scriptcore::profile_workload");
            WORKLOAD_ACTIVE.store(span.is_some(), Ordering::Release);
        }
    });
    #[cfg(not(feature = "tracy"))]
    let _ = active;
}

/// Measures CPU submission on the application's render thread using the same
/// Tracy client and clock as the managed frame markers and the native calls.
#[no_mangle]
pub extern "system" fn oh_profile_saved_lot_submission(active: u8) {
    #[cfg(feature = "tracy")]
    SUBMISSION.with(|slot| {
        let mut span = slot.borrow_mut();
        if active == 0 {
            drop(span.take());
        } else if span.is_none() && WORKLOAD_ACTIVE.load(Ordering::Acquire) {
            *span = native_call("oh-scriptcore::saved_lot_submission");
        }
    });
    #[cfg(not(feature = "tracy"))]
    let _ = active;
}

/// Records a Mono root frame boundary on the current thread during the workload.
#[no_mangle]
pub extern "system" fn oh_profile_managed_frame(active: u8) {
    #[cfg(feature = "tracy")]
    {
        if !WORKLOAD_ACTIVE.load(Ordering::Acquire) || !Client::is_connected() {
            return;
        }
        let Some(client) = Client::running() else {
            return;
        };
        // Point markers preserve the trace's stack if a frame never exits.
        let location = match active {
            0 => tracy_client::span_location!("oh-scripthost::managed_frame_leave"),
            1 => tracy_client::span_location!("oh-scripthost::managed_frame_enter"),
            2 => tracy_client::span_location!("oh-scripthost::managed_frame_invalidated"),
            _ => return,
        };
        drop(client.span(location, 0));
    }
    #[cfg(not(feature = "tracy"))]
    let _ = active;
}

/// Measures work across a native boundary while a capture is active.
#[cfg(feature = "tracy")]
pub(crate) fn native_call(name: &'static str) -> Option<Span> {
    if !Client::is_connected() {
        return None;
    }
    Client::running().map(|client| client.span_alloc(Some(name), name, "openhood/native", 0, 0))
}
