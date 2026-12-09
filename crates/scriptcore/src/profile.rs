//! Optional process-local profiling for the generated DLL.

#[cfg(feature = "tracy")]
use tracy_client::{Client, Span};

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

/// Measures work across a native boundary while a capture is active.
#[cfg(feature = "tracy")]
pub(crate) fn native_call(name: &'static str) -> Option<Span> {
    if !Client::is_connected() {
        return None;
    }
    Client::running().map(|client| client.span_alloc(Some(name), name, "openhood/native", 0, 0))
}
