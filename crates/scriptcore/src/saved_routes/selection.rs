//! Select and consume paths while a running controller keeps its own snapshot.

use super::SavedRoute;
use crate::{route_plan::Unsupported, route_search::planner::path::RoutingPath};
use std::sync::Arc;

#[cfg(test)]
mod tests;

impl SavedRoute {
    pub(crate) fn is_loop(&self) -> bool {
        self.plan.loop_start.is_some()
    }

    pub(crate) fn set_loop_start(&mut self, start: i32) {
        self.plan.loop_start = usize::try_from(start)
            .ok()
            .filter(|&i| i < self.plan.subpaths.len());
    }

    pub(crate) fn reset_current_path(&mut self) {
        self.plan.following = (!self.plan.subpaths.is_empty()).then_some(0);
    }

    pub(crate) fn pop_path(&mut self) {
        let plan = &mut self.plan;
        let len = plan.subpaths.len();
        if len == 0 {
            return;
        }
        if plan.loop_start == Some(0) {
            // Once the prefix has been consumed, the list stays intact.
            // Following the back edge resets the selected path's progress.
            if let Some(current) = plan.current_index() {
                let next = (current + 1) % len;
                plan.following = Some(next);
                if let Some(saved) = plan.progress.get_mut(next) {
                    *saved = Default::default();
                }
            }
            return;
        }
        plan.subpaths = Arc::from(&plan.subpaths[1..]);
        if !plan.progress.is_empty() {
            plan.progress.remove(0);
        }
        plan.loop_start = plan.loop_start.map(|start| start - 1);
        plan.following = plan
            .following
            .map(|i| i.saturating_sub(1))
            .filter(|&i| i < len - 1);
    }

    pub(crate) fn publish_distance(
        &mut self,
        paths: &Arc<[RoutingPath]>,
        index: usize,
        distance: f32,
        cursor: crate::route_search::planner::path::advance::Cursor,
    ) {
        if let Some(progress) = self.path_progress_mut(paths, index) {
            progress.distance = distance;
            progress.cursor = cursor;
        }
    }

    fn path_remaining(&self, index: u32) -> Result<f32, Unsupported> {
        let index = index as usize;
        let Some(path) = self.plan.subpaths.get(index) else {
            return Ok(0.);
        };
        let rear = if self.get_option(1 << 45, false) {
            crate::resources::steering_dimensions(self.plan.path_type & 0xcf7f)
                .map_err(|_| Unsupported)?
                .map_or(0., |dimensions| dimensions[1])
        } else {
            0.
        };
        let projected = self.plan.progress.get(index).map_or(0., |p| p.distance);
        Ok((path.length - projected - rear).max(0.))
    }
}

pub(crate) fn path_remaining(handle: u32, index: u32) -> f32 {
    use crate::saved_native_reader::{record_unimplemented, with_route};
    match with_route(handle, |route| route.path_remaining(index)) {
        Some(Ok(value)) => value,
        None => 0.,
        Some(Err(Unsupported)) => {
            record_unimplemented("Route_GetPathDistanceRemaining");
            0.
        }
    }
}
