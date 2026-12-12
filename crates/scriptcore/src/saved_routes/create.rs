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

    #[cfg(test)]
    pub(crate) fn script_goal(&self) -> Option<&RouteGoal> {
        self.goal.as_deref()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::route_plan::PlanState;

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
