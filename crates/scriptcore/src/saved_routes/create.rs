//! Initial state and lazy goal ownership of routes requested by scripts.

use std::sync::Arc;

use oh_formats::save_native::route::{Filter, Route, RouteGoal};

use super::SavedRoute;

impl SavedRoute {
    pub(crate) fn create(follower: u64, path_type: u32) -> Self {
        let route = Route {
            initial_arrays: Default::default(),
            object_fields: [0; 2],
            following_array: Vec::new(),
            routing_words: [0; 3],
            filter_words: [0; 4],
            filter: Filter {
                leading_objects: [0; 3],
                leading_lists: Default::default(),
                trailing_object: 0,
                trailing_list: Vec::new(),
            },
            flags: 0,
            matrix: None,
            goal_ordinal: None,
            positions: Vec::new(),
            position_objects: Vec::new(),
            position_flag: None,
            final_word: 0,
        };
        let mut saved = Self::from_payloads(route, None);
        saved.set_follower(follower);
        saved.plan.path_type = path_type;
        saved
    }

    /// Both copy constructors duplicate the goal's destination records. Its
    /// ordinal belongs to this route, even when the source was a restored alias.
    pub(crate) fn duplicate(&self, slot: usize, include_paths: bool) -> Self {
        let src = &self.route;
        let goal = self.goal.as_deref().cloned().map(Arc::new);
        let route = Route {
            initial_arrays: src.initial_arrays.clone(),
            object_fields: src.object_fields,
            following_array: src.following_array.clone(),
            routing_words: if include_paths {
                [0, src.routing_words[1], src.routing_words[2]]
            } else {
                [0; 3]
            },
            filter_words: src.filter_words,
            filter: src.filter.clone(),
            flags: src.flags,
            matrix: if include_paths { src.matrix } else { None },
            goal_ordinal: goal.as_ref().map(|_| slot),
            positions: src.positions.clone(),
            position_objects: src.position_objects.clone(),
            position_flag: src.position_flag,
            final_word: 0,
        };
        let mut copy = Self::from_payloads(route, goal);
        copy.forbidden_portals.clone_from(&self.forbidden_portals);
        copy.plan.path_type = self.plan.path_type;
        copy.plan.loop_start = self.plan.loop_start;
        copy.animation_spec = self.animation_spec;
        copy.group.clone_from(&self.group);
        if include_paths {
            copy.plan.end = self.plan.end;
            // The new paths have independent cursor and follower lifetimes.
            copy.plan.subpaths = Arc::from(self.plan.subpaths.as_ref());
        }
        copy
    }

    pub(crate) fn clear_paths(&mut self) {
        self.plan.subpaths = Arc::default();
        self.plan.following = None;
        self.plan.progress.clear();
        self.plan.shared_paths.clear();
    }

    /// A route slot cannot also be a saved goal. Use it as the lookup key of a
    /// newly allocated list so every plan sees the same live room restrictions.
    pub(crate) fn goal_for_edit(&mut self, slot: usize) -> &mut Arc<RouteGoal> {
        self.goal.get_or_insert_with(|| {
            self.route.goal_ordinal = Some(slot);
            self.route.flags |= 1;
            Arc::new(RouteGoal {
                destination_version: 4,
                destinations: Vec::new(),
                trailing_word: 2,
                trailing_objects: [0, self.route.object_fields[0]],
                trailing_values: Vec::new(),
            })
        })
    }

    pub(crate) fn share_goal(&mut self, goal: &Arc<RouteGoal>) {
        self.goal = Some(Arc::clone(goal));
    }

    pub(crate) fn script_goal(&self) -> Option<&RouteGoal> {
        self.goal.as_deref()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::route_plan::PlanState;

    #[test]
    fn copying_rebuilds_the_path_chain_but_not_the_running_controller() {
        use crate::route_search::planner::path::RoutingPath;
        let mut original = SavedRoute::create(9, 0x100);
        original.route.routing_words = [1, 2, 3];
        original.plan.active = true;
        original.plan.replan_count = 6;
        original.plan.subpaths = Arc::from([RoutingPath::from_points(&[[1.; 3], [2.; 3]])]);
        original.plan.following = Some(0);
        original.set_loop_start(0);
        original.forbid_portal(5);
        let mut full = original.duplicate(10, true);
        let empty = original.duplicate(11, false);
        assert_eq!(full.plan.subpaths, original.plan.subpaths);
        assert!(!Arc::ptr_eq(&full.plan.subpaths, &original.plan.subpaths));
        assert_eq!(full.route.routing_words, [0, 2, 3]);
        assert_eq!(empty.route.routing_words, [0; 3]);
        assert_eq!(empty.num_paths(), 0);
        for route in [&empty, &full] {
            assert!(route.is_loop());
            assert!(!route.plan.active);
            assert_eq!(route.plan.following, None);
            assert_eq!(route.plan.replan_count, 0);
            assert_eq!(route.plan.path_type, 0x100);
            assert_eq!(route.forbidden_portals, [5]);
        }
        full.clear_paths();
        assert_eq!(full.num_paths(), 0);
        assert_eq!(full.route.routing_words, [0, 2, 3]);
        assert_eq!(original.num_paths(), 1);
    }

    #[test]
    fn creation_initializes_the_filter_and_defers_goal_allocation() {
        let mut route = SavedRoute::create(513, 0x2140);
        assert_eq!(route.follower(), 513);
        assert_eq!(
            route.plan,
            PlanState {
                path_type: 0x2140,
                ..PlanState::default()
            }
        );
        assert_eq!(route.route.filter.leading_objects, [0, 0, 513]);
        assert!(route.route.filter.leading_lists.iter().all(Vec::is_empty));
        assert!(route.goal_ordinal().is_none());
        assert!(route.script_goal().is_none());
        assert_eq!(route.route.flags, 0);

        let goal = route.goal_for_edit(42);
        assert_eq!(goal.destination_version, 4);
        assert!(goal.destinations.is_empty());
        assert_eq!(goal.trailing_word, 2);
        assert_eq!(goal.trailing_objects, [0, 513]);
        assert!(goal.trailing_values.is_empty());
        let _ = route.goal_for_edit(19);
        assert_eq!(route.goal_ordinal(), Some(42));
        assert_eq!(route.route.flags, 1);
    }
}
