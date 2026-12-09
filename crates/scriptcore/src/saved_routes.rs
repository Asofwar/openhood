use std::sync::Arc;

use oh_formats::save_native::route::{Route, RouteGoal};

/// A route registered from a saved world. Its destination retains the same goal
/// after the native save reader drops its reference.
pub(crate) struct SavedRoute {
    route: Route,
    _goal: Option<Arc<RouteGoal>>,
}

impl SavedRoute {
    pub(crate) fn from_payloads(route: Route, goal: Option<Arc<RouteGoal>>) -> Self {
        Self { route, _goal: goal }
    }

    pub(crate) fn get_option(&self, mask: i64, secondary: bool) -> bool {
        self.route.filter.leading_objects[usize::from(secondary)] & mask as u64 != 0
    }

    pub(crate) fn set_option(&mut self, mask: i64, enabled: bool, secondary: bool) -> bool {
        let limit = if secondary {
            0x1000
        } else {
            0x4000_0000_0000_0000
        };
        if mask < limit {
            let bank = &mut self.route.filter.leading_objects[usize::from(secondary)];
            if enabled {
                *bank |= mask as u64;
            } else {
                *bank &= !(mask as u64);
            }
        }
        // The stock import acknowledges an existing route even when the bank
        // rejects the mask.
        true
    }
}

/// Returns the stock RoutePlanResult for an unavailable route planner.
#[cfg(any(native_stubs, test))]
pub(crate) fn replan_unavailable() -> [u8; 72] {
    let mut result = [0; 72];
    result[..4].copy_from_slice(&2u32.to_le_bytes());
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use oh_formats::save_native::route::Filter;

    fn fixture(goal: Option<Arc<RouteGoal>>) -> SavedRoute {
        let goal_ordinal = goal.as_ref().map(|_| 17);
        SavedRoute::from_payloads(
            Route {
                initial_arrays: [Vec::new(), Vec::new()],
                object_fields: [0; 2],
                following_array: Vec::new(),
                routing_words: [0; 3],
                filter_words: [0; 4],
                filter: Filter {
                    leading_objects: [0x10, 0x80, 0x100],
                    leading_lists: [Vec::new(), Vec::new()],
                    trailing_object: 0,
                    trailing_list: Vec::new(),
                },
                flags: u32::from(goal.is_some()),
                matrix: None,
                goal_ordinal,
                positions: Vec::new(),
                position_objects: Vec::new(),
                position_flag: None,
                final_word: 0,
            },
            goal,
        )
    }

    #[test]
    fn reports_the_stock_failure_when_replanning_is_unavailable() {
        let result = replan_unavailable();
        assert_eq!(u32::from_le_bytes(*result.first_chunk().unwrap()), 2);
        assert!(result[4..].iter().all(|&byte| byte == 0));
    }

    #[test]
    fn saved_options_read_and_mutate_distinct_banks() {
        let mut route = fixture(None);
        assert!(route.get_option(0x30, false));
        assert!(!route.get_option(0x10, true));
        assert!(route.get_option(0x80, true));
        assert!(route.set_option(0x10, false, false));
        assert!(route.set_option(0x20, true, true));
        assert!(!route.get_option(0x10, false));
        assert!(route.get_option(0x20, true));
        assert!(!route.get_option(0x20, false));
    }

    #[test]
    fn out_of_range_mask_leaves_the_bank_unchanged() {
        let mut route = fixture(None);
        assert!(route.set_option(0x1010, false, true));
        assert!(route.set_option(0x4000_0000_0000_0010, false, false));
        assert!(route.get_option(0x10, false));
        assert!(route.get_option(0x80, true));
        assert!(!route.get_option(0x4000_0000_0000_0000, false));
        assert!(route.set_option(i64::MIN, true, false));
        assert!(route.get_option(i64::MIN, false));
    }

    #[test]
    fn keeps_goal_alive_until_route_removal() {
        let goal = Arc::new(RouteGoal {
            destination_version: 4,
            destinations: Vec::new(),
            trailing_word: 0,
            trailing_objects: [0; 2],
            trailing_values: Vec::new(),
        });
        let retained = Arc::downgrade(&goal);
        let route = fixture(Some(goal));
        assert!(retained.upgrade().is_some());
        drop(route);
        assert!(retained.upgrade().is_none());
    }
}
