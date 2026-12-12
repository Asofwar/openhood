use std::sync::Arc;

use oh_formats::save_native::route::{Route, RouteGoal};

#[cfg(native_stubs)]
use crate::saved_world_routing::SavedWorldRouting;
#[cfg(native_stubs)]
use oh_world::native_objects::NativeObjects;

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
    #[cfg(native_stubs)]
    path: Vec<[f32; 3]>,
}

impl SavedRoute {
    pub(crate) fn from_payloads(route: Route, goal: Option<Arc<RouteGoal>>) -> Self {
        Self {
            route,
            goal,
            forbidden_portals: Vec::new(),
            meta_type: 0,
            #[cfg(native_stubs)]
            path: Vec::new(),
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

    #[cfg(any(native_stubs, test))]
    fn allows_pedestrian_planning(&self) -> bool {
        // The primary RouteOption.DisablePlanningAsPedestrian flag also
        // applies to car routes created with BeginAsCar and EndAsCar.
        !self.get_option(0x20, false)
    }

    #[cfg(native_stubs)]
    pub(super) fn replan(
        &mut self,
        objects: &NativeObjects,
        world: Option<&SavedWorldRouting>,
    ) -> Option<[u8; 72]> {
        self.path.clear();
        // The walk planner does not model portals the route must avoid.
        if !self.allows_pedestrian_planning() || !self.forbidden_portals.is_empty() {
            return None;
        }
        let guid = self.route.object_fields[0];
        let object = objects.get(objects.handle_for_guid(guid)?)?;
        let transform = object.transform?;
        if transform.parent.is_some()
            || object.group_origin != [0.; 3]
            || object.group_heading != 0.
        {
            return None;
        }
        let goal = self.goal.as_deref()?;
        let plan = world?.plan_walk(transform.position, goal)?;
        let destination = *plan.path.last()?;
        let result = replan_success(
            destination,
            plan.tag,
            plan.distance,
            [plan.sample_count, plan.accepted_count, plan.rejected_count],
        );
        self.path = plan.path;
        use std::io::{self, Write};
        let _ = writeln!(
            io::stdout().lock(),
            "BOOT_STAGE\tPublished saved pedestrian path ({} points, {:.2} m)",
            self.path.len(),
            plan.distance,
        );
        Some(result)
    }

    #[cfg(native_stubs)]
    pub(super) fn path_start(&self, path_index: u32) -> [f32; 3] {
        if path_index == 0 {
            self.path.first().copied().unwrap_or_default()
        } else {
            [0.; 3]
        }
    }
}

/// Returns the stock RoutePlanResult for an unavailable route planner.
#[cfg(any(native_stubs, test))]
pub(crate) fn replan_unavailable() -> [u8; 72] {
    let mut result = [0; 72];
    result[..4].copy_from_slice(&2u32.to_le_bytes());
    result
}

#[cfg(any(native_stubs, test))]
fn replan_success(
    destination: [f32; 3],
    tag: u32,
    distance: f32,
    [generated, accepted, rejected]: [u32; 3],
) -> [u8; 72] {
    let mut result = [0; 72];
    for (offset, field) in [
        (0, 1),
        (8, tag),
        (16, destination[0].to_bits()),
        (20, destination[1].to_bits()),
        (24, destination[2].to_bits()),
        (28, distance.to_bits()),
        (56, generated),
        (60, accepted),
        (64, rejected),
    ] {
        result[offset..offset + 4].copy_from_slice(&field.to_le_bytes());
    }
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
    fn writes_success_tag_destination_and_distance_into_the_native_result() {
        let result = replan_success([1., 2., 3.], 4, 9., [5, 3, 2]);
        let field = |offset| u32::from_le_bytes(result[offset..offset + 4].try_into().unwrap());
        assert_eq!(field(0), 1);
        assert_eq!(field(8), 4);
        assert_eq!(
            [field(16), field(20), field(24)].map(f32::from_bits),
            [1., 2., 3.]
        );
        assert_eq!(f32::from_bits(field(28)), 9.);
        assert_eq!(field(56), 5);
        assert_eq!(field(60), 3);
        assert_eq!(field(64), 2);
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
    fn car_route_options_prohibit_pedestrian_replanning() {
        let mut route = fixture(None);
        assert!(route.allows_pedestrian_planning());
        assert!(route.set_option(0x2000F0, true, false));
        assert!(!route.allows_pedestrian_planning());
        assert!(route.set_option(0x20, false, false));
        assert!(route.set_option(0x20, true, true));
        assert!(route.allows_pedestrian_planning());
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
