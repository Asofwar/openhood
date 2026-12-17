//! ScriptCore keeps both delegates alive for the lifetime of its thumbnail service.
//! Replace the two slots together. Clearing a slot does not destroy the manager.

use std::sync::Mutex;

#[cfg(native_stubs)]
pub(crate) mod database;
#[cfg(native_stubs)]
pub(crate) mod generation;
#[cfg(native_stubs)]
#[allow(unsafe_code)]
pub(crate) mod group_portrait;
#[cfg(native_stubs)]
#[allow(unsafe_code)]
mod lot_producer;
#[cfg(native_stubs)]
pub(crate) mod pictures;
#[cfg(native_stubs)]
#[allow(unsafe_code)]
pub(crate) mod portraits;
#[cfg(native_stubs)]
#[allow(unsafe_code)]
pub(crate) mod pregeneration;
#[cfg(native_stubs)]
#[allow(unsafe_code)]
pub(crate) mod preparation;
#[cfg(native_stubs)]
pub(crate) mod preview;
#[cfg(native_stubs)]
pub(crate) mod snapshots;
#[cfg(native_stubs)]
pub(crate) mod statue;

/// Retail 1.67.2 initializes the debug flag to false. The setter consumes
/// its argument without a write and the face report operation always fails.
/// This switch is independent of the normal portrait and SavedSims paths.
#[cfg(native_stubs)]
pub(crate) const RETAIL_FACE_EXPORT: bool = false;

static CALLBACKS: Mutex<Option<[usize; 2]>> = Mutex::new(None);

pub(crate) fn set_callbacks(prepare: usize, pregenerate: usize) {
    *CALLBACKS.lock().unwrap_or_else(|e| e.into_inner()) = Some([prepare, pregenerate]);
}

pub(crate) fn is_active() -> bool {
    CALLBACKS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .is_some()
}

pub(crate) fn shutdown() {
    *CALLBACKS.lock().unwrap_or_else(|e| e.into_inner()) = None;
    #[cfg(native_stubs)]
    {
        preparation::reset();
        pregeneration::reset();
        crate::household_thumbnails::reset();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registers_both_delegates_replaces_null_slots_and_stops_the_manager() {
        let pair = || *CALLBACKS.lock().unwrap_or_else(|e| e.into_inner());
        assert!(!is_active());
        set_callbacks(usize::MAX, 7);
        assert_eq!(pair(), Some([usize::MAX, 7]));
        set_callbacks(0, 9);
        assert_eq!(pair(), Some([0, 9]));
        set_callbacks(0, 0);
        assert!(is_active());
        assert_eq!(pair(), Some([0, 0]));
        shutdown();
        assert!(!is_active());
    }
}
