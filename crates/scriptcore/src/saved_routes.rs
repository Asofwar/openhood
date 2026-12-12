use std::sync::Arc;

use oh_formats::save_native::route::{Route, RouteGoal};

use crate::route_plan::{self, PlanState};
#[cfg(native_stubs)]
use crate::route_plan::{FollowerPose, ReplanRoute, RouteSearch, Unsupported};

/// A route registered from a saved world. Its destination retains the same goal
/// after the native save reader drops its reference.
pub(crate) struct SavedRoute {
    route: Route,
    goal: Option<Arc<RouteGoal>>,
    /// Filter list `+0x68` of portals the route may not pass. The filter
    /// serializer (`0x81C9F0`) does not write it, so a loaded route starts
    /// with it empty.
    forbidden_portals: Vec<u64>,
    /// `+0x1F0`, zero from every route constructor and not saved.
    meta_type: u32,
    /// Subpaths, path type, active flag and replan counter of the frame.
    plan: PlanState,
}

impl SavedRoute {
    pub(crate) fn from_payloads(route: Route, goal: Option<Arc<RouteGoal>>) -> Self {
        Self {
            route,
            goal,
            forbidden_portals: Vec::new(),
            meta_type: 0,
            plan: PlanState::default(),
        }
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

    #[cfg(any(native_stubs, test))]
    pub(super) fn set_lock_keys(&mut self, keys: &[u64]) {
        let [lock_keys, _] = &mut self.route.filter.leading_lists;
        lock_keys.clear();
        lock_keys.extend_from_slice(keys);
    }

    #[cfg(any(native_stubs, test))]
    /// `Route_ClearObjectToIgnoreForRoute` (`0x754490`) empties the filter's
    /// list of owners ignored along the route.
    pub(super) fn clear_ignored_objects(&mut self) {
        self.route.filter.leading_lists[1].clear();
    }

    #[cfg(any(native_stubs, test))]
    /// `Route_AddObjectToIgnoreForRoute` (`0x762980`) appends an owner that
    /// the list does not hold yet.
    pub(super) fn add_ignored_object(&mut self, owner: u64) {
        let ignored = &mut self.route.filter.leading_lists[1];
        if !ignored.contains(&owner) {
            ignored.push(owner);
        }
    }

    #[cfg(any(native_stubs, test))]
    /// `Route_ClearForbiddenPortalList` (`0x750ED0`) empties the list.
    pub(super) fn clear_forbidden_portals(&mut self) {
        self.forbidden_portals.clear();
    }

    #[cfg(any(native_stubs, test))]
    /// `Route_AddObjectToForbiddenPortalList` (`0x762B20`) appends a portal
    /// that the list does not hold yet.
    pub(super) fn forbid_portal(&mut self, portal: u64) {
        if !self.forbidden_portals.contains(&portal) {
            self.forbidden_portals.push(portal);
        }
    }

    #[cfg(any(native_stubs, test))]
    /// `Route_GetRouteMetaType` (`0x74D0E0`) reads `+0x1F0`.
    pub(crate) fn meta_type(&self) -> u32 {
        self.meta_type
    }

    #[cfg(any(native_stubs, test))]
    /// `Route_SetRouteMetaType` (`0x74D120`) writes `+0x1F0`.
    pub(crate) fn set_meta_type(&mut self, meta_type: u32) {
        self.meta_type = meta_type;
    }

    #[cfg(native_stubs)]
    /// Follower GUID, route `+0x40`.
    pub(crate) fn follower(&self) -> u64 {
        self.route.object_fields[0]
    }

    #[cfg(native_stubs)]
    fn replan_route(&mut self) -> ReplanRoute<'_> {
        let [follower, second_object] = &mut self.route.object_fields;
        ReplanRoute {
            state: &mut self.plan,
            follower: *follower,
            second_object,
            route_words: &mut self.route.routing_words,
            goal: self.goal.as_deref(),
            filter: &self.route.filter,
            forbidden_portals: &self.forbidden_portals,
        }
    }

    #[cfg(native_stubs)]
    /// `Route_Replan` (`0x765490`).
    pub(crate) fn replan(
        &mut self,
        follower: Result<Option<FollowerPose>, Unsupported>,
        search: &mut dyn RouteSearch,
    ) -> Result<[u8; 72], Unsupported> {
        self.replan_route().replan(follower, search)
    }

    #[cfg(native_stubs)]
    /// `Route_ReplanFromPosition` (`0x765550`).
    pub(crate) fn replan_from_position(
        &mut self,
        position: [f32; 3],
        follower: Result<Option<FollowerPose>, Unsupported>,
        search: &mut dyn RouteSearch,
    ) -> Result<[u8; 72], Unsupported> {
        self.replan_route()
            .replan_from_position(position, follower, search)
    }

    #[cfg(native_stubs)]
    /// `Route_GetDestPoint` (`0x7532D0`).
    pub(crate) fn dest_point(&self) -> Option<[f32; 3]> {
        self.plan.dest_point()
    }

    #[cfg(native_stubs)]
    /// `Route_StopFollowingRoute` (`0x753230`).
    pub(crate) fn stop_following(&mut self, stop_mode: i32) -> bool {
        self.plan.stop_following(stop_mode)
    }

    #[cfg(native_stubs)]
    pub(super) fn path_start(&self, path_index: u32) -> [f32; 3] {
        if path_index == 0 {
            self.plan
                .subpaths
                .first()
                .and_then(|path| path.first())
                .copied()
                .unwrap_or_default()
        } else {
            [0.; 3]
        }
    }
}

/// Returns the stock RoutePlanResult for an unavailable route planner.
#[cfg(any(native_stubs, test))]
pub(crate) fn replan_unavailable() -> [u8; 72] {
    route_plan::result_with_status(route_plan::status::FAILED)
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
                    leading_lists: [vec![11], vec![7]],
                    trailing_object: 0,
                    trailing_list: vec![23],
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
    fn replacing_route_keys_preserves_order_and_other_filters() {
        let mut route = fixture(None);
        let keys = [u64::MAX, 0, 27, 27];
        route.set_lock_keys(&keys);
        assert_eq!(route.route.filter.leading_lists[0], keys);
        route.set_lock_keys(&[]);
        assert!(route.route.filter.leading_lists[0].is_empty());
        assert_eq!(route.route.filter.leading_objects[2], 0x100);
        assert_eq!(route.route.filter.leading_lists[1], [7]);
        assert_eq!(route.route.filter.trailing_list, [23]);
    }

    #[test]
    fn ignored_owners_are_cleared_and_added_once_in_order() {
        let mut route = fixture(None);
        route.route.filter.leading_lists[1] = vec![5, 6];
        route.set_lock_keys(&[9]);
        route.clear_ignored_objects();
        assert!(route.route.filter.leading_lists[1].is_empty());
        for owner in [7, 3, 7] {
            route.add_ignored_object(owner);
        }
        assert_eq!(route.route.filter.leading_lists, [vec![9], vec![7, 3]]);
        assert_eq!(route.route.filter.trailing_list, [23]);
    }

    #[test]
    fn forbidden_portals_start_empty_and_are_added_once() {
        let mut route = fixture(None);
        assert!(route.forbidden_portals.is_empty());
        for portal in [11, 4, 11] {
            route.forbid_portal(portal);
        }
        assert_eq!(route.forbidden_portals, [11, 4]);
        assert_eq!(route.route.filter.leading_lists[1], [7]);
        route.clear_forbidden_portals();
        assert!(route.forbidden_portals.is_empty());
    }

    #[test]
    fn a_loaded_route_has_no_plan_and_no_destination_point() {
        let route = fixture(None);
        assert_eq!(route.plan, PlanState::default());
        assert_eq!(route.plan.dest_point(), None);
        assert_eq!(route.plan.path_type, 0);
        assert!(!route.plan.active);
    }

    #[test]
    fn the_meta_type_starts_at_zero_and_keeps_the_last_value() {
        let mut route = fixture(None);
        assert_eq!(route.meta_type(), 0);
        route.set_meta_type(3);
        assert_eq!(route.meta_type(), 3);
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
        assert!(route.goal.is_some());
        assert!(retained.upgrade().is_some());
        drop(route);
        assert!(retained.upgrade().is_none());
    }
}
