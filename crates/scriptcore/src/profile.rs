//! Optional process-local profiling for the generated DLL.

#[cfg(feature = "tracy")]
use tracy_client::{Client, Span};

#[cfg(feature = "tracy")]
thread_local! {
    static WORKLOAD: std::cell::RefCell<Option<Span>> = const { std::cell::RefCell::new(None) };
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
            drop(span.take());
        } else if span.is_none() {
            *span = native_call("oh-scriptcore::profile_workload");
        }
    });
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
