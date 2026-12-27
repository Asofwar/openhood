use std::sync::Arc;

use oh_formats::save_native::route::{Route, RouteGoal};

use crate::route_plan::{self, PlanState};
#[cfg(native_stubs)]
use crate::route_plan::{FollowerPose, ReplanRoute, RouteSearch, Unsupported};

#[cfg(native_stubs)]
mod create;
mod follower;
#[cfg(native_stubs)]
pub(crate) mod lists;
#[cfg(native_stubs)]
pub(crate) mod paths;
#[cfg(native_stubs)]
pub(crate) mod progress;
#[cfg(native_stubs)]
pub(crate) mod selection;

#[cfg(any(native_stubs, test))]
fn remove_first(items: &mut Vec<u64>, id: u64) {
    if let Some(index) = items.iter().position(|&item| item == id) {
        items.remove(index);
    }
}

#[cfg(native_stubs)]
pub(crate) fn ignored_objects(handle: u32, end_turn: bool) -> *mut core::ffi::c_void {
    export_ignored(handle, end_turn, crate::slots::allocate_words)
}

#[cfg(native_stubs)]
pub(crate) fn native_ignored_objects(handle: u32, end_turn: bool) -> *mut core::ffi::c_void {
    export_ignored(handle, end_turn, crate::native::safearray::allocate_pairs)
}

#[cfg(native_stubs)]
fn export_ignored(
    handle: u32,
    end_turn: bool,
    allocate: impl FnOnce(&[u32]) -> anyhow::Result<*mut core::ffi::c_void>,
) -> *mut core::ffi::c_void {
    let Some(words) =
        crate::saved_native_reader::with_route(handle, |route| route.ignored_words(end_turn))
    else {
        return core::ptr::null_mut();
    };
    allocate(&words).unwrap_or_else(|_| {
        crate::saved_native_reader::record_unimplemented(if end_turn {
            "Route_GetObjectsToIgnoreForRouteEndTurn"
        } else {
            "Route_GetObjectsToIgnoreForRoute"
        });
        core::ptr::null_mut()
    })
}

/// A route registered by the loader or created by scripts. Its destination
/// retains the same goal after the native save reader drops its reference.
pub(crate) struct SavedRoute {
    route: Route,
    goal: Option<Arc<RouteGoal>>,
    /// Filter list `+0x68` of portals the route may not pass. The filter
    /// serializer does not write it, so a loaded route starts
    /// with it empty.
    forbidden_portals: Vec<u64>,
    /// Last result supplied by the route action. It is separate from the plan status.
    action_result: u32,
    /// `+0x1F0`, zero from every route constructor and not saved.
    meta_type: u32,
    /// Subpaths, path type, active flag and replan counter of the frame.
    plan: PlanState,
    /// Style, age, gender and species from the most recent start or update.
    #[cfg(native_stubs)]
    animation_spec: [u8; 16],
    #[cfg(native_stubs)]
    pub(crate) group: oh_world::native_objects::vehicle::RouteGroup,
    #[cfg(native_stubs)]
    reported_position: Option<[f32; 3]>,
    #[cfg(native_stubs)]
    travelled: f32,
}

/// All route fields a replan may write. The managed portal event must
/// never observe the partial result of the pass that requested it.
#[cfg(native_stubs)]
#[derive(Clone)]
pub(crate) struct PlanSnapshot {
    plan: PlanState,
    words: [u32; 3],
    second: u64,
}

impl SavedRoute {
    #[cfg(native_stubs)]
    pub(crate) fn persisted(&self) -> (&Route, Option<&Arc<RouteGoal>>) {
        (&self.route, self.goal.as_ref())
    }

    pub(crate) fn from_payloads(route: Route, goal: Option<Arc<RouteGoal>>) -> Self {
        Self {
            route,
            goal,
            forbidden_portals: Vec::new(),
            action_result: 0,
            meta_type: 0,
            plan: PlanState::default(),
            #[cfg(native_stubs)]
            animation_spec: [0; 16],
            #[cfg(native_stubs)]
            group: Default::default(),
            #[cfg(native_stubs)]
            reported_position: None,
            #[cfg(native_stubs)]
            travelled: 0.,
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
    /// `Route_ClearObjectToIgnoreForRoute` empties the filter's
    /// list of owners ignored along the route.
    pub(super) fn clear_ignored_objects(&mut self) {
        self.route.filter.leading_lists[1].clear();
    }

    #[cfg(any(native_stubs, test))]
    /// `Route_AddObjectToIgnoreForRoute` appends an owner that
    /// the list does not hold yet.
    pub(super) fn add_ignored_object(&mut self, owner: u64) {
        let ignored = &mut self.route.filter.leading_lists[1];
        if !ignored.contains(&owner) {
            ignored.push(owner);
        }
    }

    #[cfg(any(native_stubs, test))]
    pub(super) fn add_end_turn_ignore(&mut self, owner: u64) {
        let list = &mut self.route.filter.trailing_list;
        if !list.contains(&owner) {
            list.push(owner);
        }
    }

    #[cfg(any(native_stubs, test))]
    pub(super) fn clear_end_turn_ignore(&mut self) {
        self.route.filter.trailing_list.clear();
    }

    /// The object the route leads to and the objects that must not block its
    /// final turn: those ignored on the way, then those ignored by the turn.
    #[cfg(native_stubs)]
    pub(crate) fn turn_exclusions(&self) -> (u64, [Vec<u64>; 2]) {
        let filter = &self.route.filter;
        let goal = self.goal.as_deref();
        let target = goal.and_then(crate::route_search::goal_adjustment::target);
        (
            target.unwrap_or(0),
            [
                filter.leading_lists[1].clone(),
                filter.trailing_list.clone(),
            ],
        )
    }

    #[cfg(any(native_stubs, test))]
    pub(super) fn remove_ignored_object(&mut self, owner: u64, end_turn: bool) {
        let filter = &mut self.route.filter;
        let items = if end_turn {
            &mut filter.trailing_list
        } else {
            &mut filter.leading_lists[1]
        };
        remove_first(items, owner);
    }

    #[cfg(any(native_stubs, test))]
    fn ignored_words(&self, end_turn: bool) -> Vec<u32> {
        let filter = &self.route.filter;
        let list = if end_turn {
            &filter.trailing_list
        } else {
            &filter.leading_lists[1]
        };
        list.iter()
            .flat_map(|&id| [id as u32, (id >> 32) as u32])
            .collect()
    }

    #[cfg(any(native_stubs, test))]
    pub(super) fn allow_portal(&mut self, portal: u64) {
        remove_first(&mut self.forbidden_portals, portal);
    }

    #[cfg(any(native_stubs, test))]
    pub(super) fn set_preferred_portal(&mut self, portal: u64) {
        self.route.filter.trailing_object = portal;
    }

    #[cfg(any(native_stubs, test))]
    /// `Route_ClearForbiddenPortalList` empties the list.
    pub(super) fn clear_forbidden_portals(&mut self) {
        self.forbidden_portals.clear();
    }

    #[cfg(any(native_stubs, test))]
    /// `Route_AddObjectToForbiddenPortalList` appends a portal
    /// that the list does not hold yet.
    pub(super) fn forbid_portal(&mut self, portal: u64) {
        if !self.forbidden_portals.contains(&portal) {
            self.forbidden_portals.push(portal);
        }
    }

    #[cfg(any(native_stubs, test))]
    /// `Route_GetRouteMetaType` reads `+0x1F0`.
    pub(crate) fn meta_type(&self) -> u32 {
        self.meta_type
    }

    #[cfg(any(native_stubs, test))]
    /// `Route_SetRouteMetaType` writes `+0x1F0`.
    pub(crate) fn set_meta_type(&mut self, meta_type: u32) {
        self.meta_type = meta_type;
    }

    /// Follower GUID, route `+0x40`.
    pub(crate) fn follower(&self) -> u64 {
        self.route.object_fields[0]
    }

    #[cfg(native_stubs)]
    pub(crate) fn plan_state(&self) -> &PlanState {
        &self.plan
    }

    /// Routing words and the second object, which a plan may also write.
    #[cfg(all(test, native_stubs))]
    pub(crate) fn snapshot_words(&self) -> ([u32; 3], u64) {
        (self.route.routing_words, self.route.object_fields[1])
    }

    #[cfg(native_stubs)]
    pub(crate) fn obstruction_exclusions(&self) -> [u64; 2] {
        self.route.object_fields
    }

    #[cfg(native_stubs)]
    pub(super) fn filter_copy(&self) -> crate::route_search::world::RouteFilter {
        crate::route_search::world::RouteFilter::new(&self.route.filter, &self.forbidden_portals)
    }

    #[cfg(native_stubs)]
    pub(super) fn goal_ordinal(&self) -> Option<usize> {
        self.route.goal_ordinal
    }

    #[cfg(native_stubs)]
    pub(super) fn write_search_inputs(&self, out: &mut dyn std::io::Write) -> std::io::Result<()> {
        use oh_formats::save_native::route::DestinationShape;
        let [primary, secondary, _] = self.route.filter.leading_objects;
        let effective = crate::route_search::options::RouteOptions { primary, secondary }
            .path_type(self.plan.path_type);
        write!(out, "options={primary:016X},{secondary:016X} path_type={:08X} effective_type={effective:08X} destinations=", self.plan.path_type)?;
        if let Some(goal) = &self.goal {
            for (index, destination) in goal.destinations.iter().enumerate() {
                if index != 0 {
                    write!(out, ",")?;
                }
                match &destination.shape {
                    DestinationShape::Point { .. } => write!(out, "point")?,
                    DestinationShape::Lot { lot_id } => write!(out, "lot:{lot_id:016X}")?,
                    DestinationShape::Radial {
                        target_id,
                        cone_angle_radians,
                        ..
                    } => {
                        write!(out, "radial:{target_id:016X}:{cone_angle_radians}")?;
                    }
                    DestinationShape::SlotArray {
                        object_fields,
                        slots,
                        ..
                    } => {
                        write!(out, "slots:{:016X}", object_fields[1])?;
                        for (hash, _) in slots {
                            write!(out, ":{hash:08X}")?;
                        }
                    }
                }
                write!(out, "/{}", destination.score_function_weights.len())?;
            }
        }
        write!(out, " ")
    }

    #[cfg(native_stubs)]
    pub(super) fn snapshot(&self) -> PlanSnapshot {
        PlanSnapshot {
            plan: self.plan.clone(),
            words: self.route.routing_words,
            second: self.route.object_fields[1],
        }
    }

    #[cfg(native_stubs)]
    pub(super) fn restore(&mut self, snapshot: PlanSnapshot) {
        self.plan = snapshot.plan;
        self.route.routing_words = snapshot.words;
        self.route.object_fields[1] = snapshot.second;
    }

    /// A diagnostic replan borrows the immutable inputs and owns all fields
    /// the frame can write. The registered route is never replaced.
    #[cfg(native_stubs)]
    pub(super) fn probe(
        &self,
        follower: Result<Option<FollowerPose>, Unsupported>,
        search: &mut dyn RouteSearch,
    ) -> Result<[u8; 72], Unsupported> {
        let mut snapshot = self.snapshot();
        ReplanRoute {
            state: &mut snapshot.plan,
            follower: self.follower(),
            second_object: &mut snapshot.second,
            route_words: &mut snapshot.words,
            goal: self.goal.as_deref(),
            filter: &self.route.filter,
            forbidden_portals: &self.forbidden_portals,
        }
        .replan(follower, search)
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

    /// Plan from a point whose height has already been resolved by the world.
    #[cfg(native_stubs)]
    pub(crate) fn plan_from_point(
        &mut self,
        position: [f32; 3],
        follower: Result<Option<FollowerPose>, Unsupported>,
        search: &mut dyn RouteSearch,
    ) -> Result<[u8; 72], Unsupported> {
        self.replan_route()
            .plan_from_point(position, follower, search)
    }

    /// Plan from the follower without counting a replan.
    #[cfg(native_stubs)]
    pub(crate) fn plan(
        &mut self,
        follower: Result<Option<FollowerPose>, Unsupported>,
        search: &mut dyn RouteSearch,
    ) -> Result<[u8; 72], Unsupported> {
        self.replan_route().plan(follower, search)
    }

    #[cfg(native_stubs)]
    /// `Route_Replan` starts a new search from the follower's pose.
    pub(crate) fn replan(
        &mut self,
        follower: Result<Option<FollowerPose>, Unsupported>,
        search: &mut dyn RouteSearch,
    ) -> Result<[u8; 72], Unsupported> {
        self.replan_route().replan(follower, search)
    }

    #[cfg(native_stubs)]
    /// `Route_ReplanFromPosition` starts a new search from an explicit world point.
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
    /// `Route_GetDestPoint` follows consecutive nonempty subpaths to their last point.
    pub(crate) fn dest_point(&self) -> Option<[f32; 3]> {
        self.plan.dest_point()
    }

    #[cfg(native_stubs)]
    /// `Route_StopFollowingRoute` requests a stop in the specified mode.
    pub(crate) fn stop_following(
        &mut self,
        request: Option<&mut route_plan::StopRequest>,
        stop_mode: i32,
    ) -> bool {
        self.plan.stop_following(request, stop_mode)
    }

    #[cfg(native_stubs)]
    pub(crate) fn is_active(&self) -> bool {
        self.plan.active
    }

    /// Counts subpaths regardless of which one a controller is following.
    pub(crate) fn num_paths(&self) -> u32 {
        self.plan.subpaths.len() as u32
    }

    pub(crate) fn is_loop(&self) -> bool {
        self.plan.loop_start.is_some()
    }

    pub(crate) fn set_loop_start(&mut self, start: i32) {
        self.plan.loop_start = usize::try_from(start)
            .ok()
            .filter(|&i| i < self.plan.subpaths.len());
    }

    /// Record the managed action result on this route. Scripts report it
    /// once a route's actions have finished; `OPENHOOD_ROUTE_TRACE` prints it
    /// with the follower, the meta type and the subpaths left unconsumed.
    pub(crate) fn set_action_result(&mut self, result: u32) {
        self.action_result = result;
        if std::env::var_os("OPENHOOD_ROUTE_TRACE").is_some() {
            use std::io::Write;
            let _ = writeln!(
                std::io::stderr(),
                "ROUTE_RESULT follower={:016X} meta={} result={result:08X} paths={}",
                self.follower(),
                self.meta_type,
                self.plan.subpaths.len()
            );
        }
    }

    /// The animation argument is recorded even when there is no path to start.
    #[cfg(native_stubs)]
    pub(crate) fn set_animation_spec(&mut self, spec: [u8; 16]) {
        self.animation_spec = spec;
    }

    #[cfg(native_stubs)]
    pub(crate) fn prepare_start(&mut self, spec: [u8; 16]) -> (&mut PlanState, u64) {
        self.set_animation_spec(spec);
        (&mut self.plan, self.route.filter.leading_objects[0])
    }

    #[cfg(native_stubs)]
    pub(super) fn path_start(&self, path_index: u32) -> [f32; 3] {
        self.plan
            .subpaths
            .get(path_index as usize)
            .and_then(|path| path.start_point())
            .unwrap_or_default()
    }
}

/// Returns the stock RoutePlanResult for an unavailable route planner.
#[cfg(any(native_stubs, test))]
pub(crate) fn replan_unavailable() -> [u8; 72] {
    route_plan::result_with_status(route_plan::status::FAILED)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::route_search::planner::path::RoutingPath;
    use oh_formats::save_native::route::Filter;

    #[cfg(native_stubs)]
    pub(crate) fn assign_follower(route: &mut SavedRoute, guid: u64) {
        route.set_follower(guid);
    }

    pub(crate) fn fixture(goal: Option<Arc<RouteGoal>>) -> SavedRoute {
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
    fn removing_one_ignored_owner_preserves_order_duplicates_and_other_lists() {
        let mut route = fixture(None);
        route.route.filter.leading_lists[1] = vec![5, 4, 5, 2];
        route.remove_ignored_object(5, false);
        route.remove_ignored_object(999, false);
        assert_eq!(route.ignored_words(false), [4, 0, 5, 0, 2, 0]);
        for id in [23, 0, 0xdead_beef_1234_5678, 0] {
            route.add_end_turn_ignore(id);
        }
        assert_eq!(
            route.ignored_words(true),
            [23, 0, 0, 0, 0x1234_5678, 0xdead_beef]
        );
        route.remove_ignored_object(23, true);
        assert_eq!(route.ignored_words(true), [0, 0, 0x1234_5678, 0xdead_beef]);
        route.clear_end_turn_ignore();
        assert!(route.ignored_words(true).is_empty());
        assert_eq!(route.route.filter.leading_lists[1], [4, 5, 2]);
        route.forbid_portal(23);
        route.forbid_portal(0);
        route.set_preferred_portal(23);
        route.allow_portal(23);
        assert_eq!(route.forbidden_portals, [0]);
        assert_eq!(route.route.filter.trailing_object, 23);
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
    fn loop_indices_count_all_subpaths_independently_of_following() {
        let mut route = fixture(None);
        assert_eq!(route.num_paths(), 0);
        route.set_loop_start(0);
        assert!(!route.is_loop());
        route.plan.subpaths = Arc::from([
            RoutingPath::from_points(&[[1.0; 3]]),
            RoutingPath::default(),
            RoutingPath::from_points(&[[2.0; 3]]),
        ]);
        route.plan.following = Some(2);
        route.plan.active = true;
        assert_eq!(route.num_paths(), 3);
        for start in [-1, 0, 1, 2, 3, i32::MAX, i32::MIN] {
            route.set_loop_start(start);
            assert_eq!(route.is_loop(), (0..3).contains(&start));
            assert_eq!(route.plan.following, Some(2));
        }
    }

    #[test]
    fn action_result_is_per_route_and_retains_all_bits() {
        let mut route = fixture(None);
        assert_eq!(route.action_result, 0);
        route.set_meta_type(31);
        route.set_action_result(u32::MAX);
        assert_eq!(route.action_result, u32::MAX);
        assert_eq!(fixture(None).action_result, 0);
        route.set_action_result(0);
        assert_eq!(route.action_result, 0);
        assert_eq!(route.meta_type(), 31);
    }

    #[test]
    fn a_loaded_route_has_no_plan_and_no_destination_point() {
        let route = fixture(None);
        assert_eq!(route.plan, PlanState::default());
        assert_eq!(route.plan.dest_point(), None);
        assert_eq!(route.plan.path_type, 0);
        assert!(!route.plan.active);
    }

    #[cfg(native_stubs)]
    #[test]
    fn path_indices_refer_to_each_subpath() {
        let mut route = fixture(None);
        route.plan.subpaths = Arc::from([
            RoutingPath::from_points(&[[1.0; 3], [2.0; 3]]),
            RoutingPath::from_points(&[[3.0; 3], [4.0; 3]]),
        ]);
        assert_eq!(route.path_start(0), [1.0; 3]);
        assert_eq!(route.path_start(1), [3.0; 3]);
        assert_eq!(route.path_start(2), [0.0; 3]);
        assert_eq!(route.dest_point(), Some([4.0; 3]));
    }

    #[cfg(native_stubs)]
    #[test]
    fn the_job_filter_does_not_reorder_saved_lists() {
        let mut route = fixture(None);
        route.set_lock_keys(&[5, 0, 3, 0, 3]);
        route.forbid_portal(17);
        route.forbid_portal(8);
        let copy = route.filter_copy();
        assert_eq!(copy.options, [0x10, 0x80]);
        assert_eq!(copy.lock_keys, [0, 3, 5]);
        assert_eq!(copy.ignored, [7]);
        assert_eq!(copy.forbidden_portals, [8, 17]);
        assert_eq!(route.route.filter.leading_lists[0], [5, 0, 3, 0, 3]);
        assert_eq!(route.forbidden_portals, [17, 8]);
    }

    #[cfg(native_stubs)]
    #[test]
    fn diagnostics_cannot_reset_a_registered_route() {
        use crate::route_search::{
            scoring::NativeRandom, world::SavedSearchWorld, world_lot::tests::lot_package,
            TsRouteSearch,
        };
        let package = lot_package(0.0, [0, 0]);
        let objects = oh_world::native_objects::NativeObjects::from_saved([]).unwrap();
        let world = SavedSearchWorld::new(&objects, &package, [], None, &|_, _| Some(0.0)).unwrap();
        let mut route = fixture(None);
        route.plan.subpaths = Arc::from([RoutingPath::from_points(&[[1.0; 3], [2.0; 3]])]);
        route.route.routing_words = [1, 2, 3];
        route.route.object_fields[1] = 7;
        let mut search = TsRouteSearch {
            world: &world,
            random: &mut NativeRandom::new(1),
        };
        let follower = FollowerPose {
            position: [1.0; 3],
            forward: [0.0; 3],
        };
        assert_eq!(
            route.probe(Ok(Some(follower)), &mut search).unwrap(),
            replan_unavailable()
        );
        assert_eq!(route.dest_point(), Some([2.0; 3]));
        assert_eq!(route.plan.replan_count, 0);
        assert_eq!(route.route.routing_words, [1, 2, 3]);
        assert_eq!(route.route.object_fields[1], 7);
    }

    #[cfg(native_stubs)]
    #[test]
    fn a_blocked_slot_reports_the_blocker_without_starting_a_path() {
        use crate::route_search::{
            goal_point::test_world::GoalWorld, scoring::NativeRandom, TsRouteSearch,
        };
        use oh_formats::save_native::route::{Destination, DestinationShape};
        let blocker = 0x1234_5678_0000_0006;
        let rotation = [0.0, 0.0, 0.0, 1.0];
        let world = GoalWorld {
            objects: vec![
                (5, rotation, [3.0, 0.0, 3.0, 0.0]),
                (blocker, rotation, [8.0, 1.0, 6.0, 0.0]),
            ],
            slots: vec![(1, [[0.0; 4]; 4])],
            blocked: vec![(1, blocker)],
            ..GoalWorld::default()
        };
        let goal = RouteGoal {
            destination_version: 4,
            destinations: vec![Destination {
                tag: 2,
                weight: 1.0,
                score_function_weights: vec![],
                shape: DestinationShape::SlotArray {
                    object_fields: [0, 5],
                    slot_type: 0,
                    flag: false,
                    slots: vec![(1, 1.0)],
                },
            }],
            trailing_word: 0,
            trailing_objects: [0; 2],
            trailing_values: Vec::new(),
        };
        let mut route = fixture(Some(Arc::new(goal)));
        let mut search = TsRouteSearch {
            world: &world,
            random: &mut NativeRandom::new(1),
        };
        let bytes = route
            .replan_from_position([1.0; 3], Ok(None), &mut search)
            .unwrap();
        assert_eq!(bytes[0..4], 16u32.to_le_bytes());
        assert_eq!(bytes[32..40], blocker.to_le_bytes());
        assert_eq!(bytes[40..44], 3u32.to_le_bytes());
        assert_eq!(bytes[44..48], 8.0f32.to_le_bytes());
        assert_eq!(bytes[48..52], 1.0f32.to_le_bytes());
        assert_eq!(bytes[52..56], 6.0f32.to_le_bytes());
        assert_eq!(bytes[56..68], [0; 12]);
        assert_eq!(route.dest_point(), None);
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
