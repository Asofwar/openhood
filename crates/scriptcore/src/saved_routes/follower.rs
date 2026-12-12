use super::SavedRoute;

impl SavedRoute {
    /// The route and its search filter share the new GUID. An existing goal
    /// keeps the participant it captured when its list was created.
    pub(crate) fn set_follower(&mut self, guid: u64) {
        self.route.object_fields[0] = guid;
        self.route.filter.leading_objects[2] = guid;
    }
}

#[cfg(test)]
mod tests {
    use crate::saved_routes::tests::fixture;

    #[test]
    fn replacing_or_clearing_the_follower_preserves_the_path_and_other_filters() {
        let mut route = fixture(None);
        route.route.object_fields = [7, 41];
        route.plan.active = true;
        route.plan.path_type = 0x2140;
        route.plan.following = Some(0);
        let plan = route.plan.clone();
        for guid in [0x8877_6655_4433_2211, u64::MAX, 0] {
            route.set_follower(guid);
            assert_eq!(route.route.object_fields, [guid, 41]);
            assert_eq!(route.route.filter.leading_objects, [0x10, 0x80, guid]);
            assert_eq!(route.route.filter.leading_lists, [vec![11], vec![7]]);
            assert_eq!(route.plan, plan);
            assert!(route.goal.is_none());
        }
    }

    #[cfg(native_stubs)]
    #[test]
    fn only_a_new_goal_captures_the_replacement_follower() {
        let mut route = super::SavedRoute::create(21, 0);
        route.set_follower(42);
        let goal = route.goal_for_edit(7).clone();
        assert_eq!(goal.trailing_objects, [0, 42]);
        route.set_follower(63);
        assert_eq!(route.follower(), 63);
        assert_eq!(route.filter_copy().follower, 63);
        assert!(std::sync::Arc::ptr_eq(route.goal.as_ref().unwrap(), &goal));
        assert_eq!(goal.trailing_objects, [0, 42]);
    }
}
