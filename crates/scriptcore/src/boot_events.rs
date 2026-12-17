//! Notifications from the managed startup sequence to the headless host.

use std::sync::atomic::{AtomicU8, Ordering};

const STARTUP_COMPLETE: u8 = 1;
const ENTER_NOT_IN_WORLD: u8 = 2;
const STARTUP_YIELD: u8 = 4;
static REQUESTED: AtomicU8 = AtomicU8::new(0);

/// A loader continuation requested another pass before the clock advances.
pub(crate) fn startup_yield() {
    REQUESTED.fetch_or(STARTUP_YIELD, Ordering::Release);
}

pub(crate) fn startup_complete() {
    REQUESTED.fetch_or(STARTUP_COMPLETE, Ordering::Release);
}

pub(crate) fn transition_to_not_in_world() {
    REQUESTED.fetch_or(ENTER_NOT_IN_WORLD, Ordering::Release);
}

/// Returns and clears the pending bootstrap notifications between worker passes.
#[no_mangle]
pub extern "system" fn oh_boot_take_events() -> u8 {
    #[cfg(feature = "tracy")]
    let _profile = crate::profile::native_call("oh-scriptcore::oh_boot_take_events");
    REQUESTED.swap(0, Ordering::AcqRel)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notifications_are_delivered_once_and_combined() {
        startup_yield();
        startup_yield();
        assert_eq!(oh_boot_take_events(), 4);
        startup_yield();
        transition_to_not_in_world();
        startup_complete();
        assert_eq!(oh_boot_take_events(), 7);
        assert_eq!(oh_boot_take_events(), 0);
    }
}
