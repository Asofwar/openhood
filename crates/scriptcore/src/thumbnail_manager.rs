//! ScriptCore keeps both delegates alive for the lifetime of its thumbnail service.
//! Replace the two slots together. Clearing a slot does not destroy the manager.

use std::sync::Mutex;

#[cfg(native_stubs)]
#[allow(unsafe_code)]
pub(crate) mod portraits;
#[cfg(native_stubs)]
#[allow(unsafe_code)]
pub(crate) mod preparation;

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
