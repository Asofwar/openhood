//! Settings that scripts give the route manager and the debug overlay
//! during world start-up. TS3W keeps them in native state that only its
//! route planner and renderer read; OpenHood keeps the same values.

#![cfg_attr(not(native_stubs), allow(dead_code))]

use std::sync::Mutex;

/// Minimum route lengths for car and boat travel in the route manager.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct TravelDistances {
    /// `+0x968`, copied to `+0x8C` of the car planner at `+0x960`.
    pub(crate) car: Option<f32>,
    /// `+0x96C`.
    pub(crate) boat: Option<f32>,
}

/// Debug overlay switches and the visibility flag at `+0x26F` in the view.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct DebugInfo {
    /// The overlay starts in mode 2.
    pub(crate) mode: u32,
    /// The overlay toggle starts at 1.
    pub(crate) toggle: u32,
    pub(crate) shown: Option<bool>,
}

impl DebugInfo {
    const fn new() -> Self {
        Self {
            mode: 2,
            toggle: 1,
            shown: None,
        }
    }

    /// `GameUtils_ToggleDebugInfo` records the requested visibility and updates the overlay.
    fn toggle(&mut self, on: bool) {
        // Mode 1 ignores requests to switch off, but the view still records them.
        if self.mode != 1 || on {
            self.mode = if on { 2 } else { 0 };
            if on {
                self.toggle = u32::from(self.toggle != 1);
            }
        }
        self.shown = Some(on);
    }
}

static DISTANCES: Mutex<TravelDistances> = Mutex::new(TravelDistances {
    car: None,
    boat: None,
});
static DEBUG_INFO: Mutex<DebugInfo> = Mutex::new(DebugInfo::new());

/// `RouteManager_SetMinimumDistanceForCarTravel` sets the car travel threshold.
pub(crate) fn set_minimum_car_distance(distance: f32) {
    if let Ok(mut distances) = DISTANCES.lock() {
        distances.car = Some(distance);
    }
}

/// `RouteManager_SetMinimumDistanceForBoatTravel` sets the boat travel threshold.
pub(crate) fn set_minimum_boat_distance(distance: f32) {
    if let Ok(mut distances) = DISTANCES.lock() {
        distances.boat = Some(distance);
    }
}

/// Current travel thresholds set by the route manager's scripts.
pub(crate) fn distances() -> TravelDistances {
    DISTANCES.lock().map(|d| *d).unwrap_or_default()
}

pub(crate) fn toggle_debug_info(on: bool) {
    if let Ok(mut info) = DEBUG_INFO.lock() {
        info.toggle(on);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debug_info_switches_as_ts3w_does() {
        let mut info = DebugInfo::new();
        info.toggle(true);
        assert_eq!((info.mode, info.toggle, info.shown), (2, 0, Some(true)));
        info.toggle(true);
        assert_eq!((info.mode, info.toggle), (2, 1));
        info.toggle(false);
        assert_eq!((info.mode, info.toggle, info.shown), (0, 1, Some(false)));
        // Mode 1 keeps itself when asked to switch off.
        info.mode = 1;
        info.toggle(false);
        assert_eq!((info.mode, info.toggle), (1, 1));
    }

    #[test]
    fn travel_distances_keep_the_last_value() {
        set_minimum_car_distance(30.0);
        set_minimum_boat_distance(12.5);
        set_minimum_car_distance(40.0);
        let distances = distances();
        assert_eq!(distances.car, Some(40.0));
        assert_eq!(distances.boat, Some(12.5));
    }
}
