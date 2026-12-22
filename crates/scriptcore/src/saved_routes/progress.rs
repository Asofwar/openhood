use super::SavedRoute;
use crate::{
    route_event_bridge::Event,
    route_plan::{PathProgress, Unsupported},
    route_search::planner::path::{route_length, RoutingPath},
};
use std::sync::Arc;

/// The indices describe adjacent segment groups, with UINT_MAX at either end.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Notice {
    Obstructed,
    Segment(u32, u32),
    Travel([f32; 3]),
    Stopped(u32),
    Destination,
    /// A script event of the clip that moves the follower.
    Animation(u32),
}

impl SavedRoute {
    pub(super) fn path_progress_mut(
        &mut self,
        paths: &Arc<[RoutingPath]>,
        index: usize,
    ) -> Option<&mut PathProgress> {
        // A handler may replace the path list while a body still owns it.
        if !Arc::ptr_eq(paths, &self.plan.subpaths) || index >= paths.len() {
            return None;
        }
        if self.plan.progress.len() <= index {
            self.plan
                .progress
                .resize(index + 1, PathProgress::default());
        }
        self.plan.progress.get_mut(index)
    }

    pub(crate) fn publish_segment(
        &mut self,
        paths: &Arc<[RoutingPath]>,
        index: usize,
        segment: u32,
    ) {
        if let Some(progress) = self.path_progress_mut(paths, index) {
            if segment == u32::MAX {
                progress.announced = true;
            } else {
                progress.completed_segment = Some(segment);
            }
        }
    }

    pub(crate) fn last_completed_segment(&self) -> u32 {
        if let Some(index) = self.plan.current_index() {
            self.plan
                .progress
                .get(index)
                .and_then(|p| p.completed_segment)
                .unwrap_or(u32::MAX)
        } else {
            0
        }
    }

    pub(crate) fn distance_remaining(&self) -> f32 {
        f32::from_bits(self.route.routing_words[2])
    }

    /// Publish the counters and activity before invoking a script. A callback
    /// may immediately query this route or replace the path with a new plan.
    pub(crate) fn notification(
        &mut self,
        follower: u64,
        notice: Notice,
        position: [f32; 3],
    ) -> Result<Event, Unsupported> {
        let (kind, data, direction) = match notice {
            // Obstruction reports do not update the distance meter,
            // consume a segment, or stop the current body.
            Notice::Obstructed => {
                return Ok(Event {
                    follower,
                    kind: 18,
                    position,
                    direction: [0.; 3],
                    travelled: self.travelled,
                    remaining: self.distance_remaining(),
                    data: [0; 2],
                    ..Event::default()
                })
            }
            Notice::Segment(from, to) => (15, [from, to], [0.; 3]),
            Notice::Stopped(reason) => (3, [reason, 0], [0.; 3]),
            Notice::Destination => (5, [0; 2], [0.; 3]),
            Notice::Animation(id) => (19, [id, 0], [0.; 3]),
            Notice::Travel(direction) => (4, [0; 2], direction),
        };
        let plan = &mut self.plan;
        let remaining = if let Some(index) = plan.current_index() {
            (route_length(&plan.subpaths) - plan.subpaths[index].event_distance(position)?).max(0.)
        } else {
            0.
        };
        if let Some(previous) = self.reported_position {
            let [x, y, z] = std::array::from_fn(|i| position[i] - previous[i]);
            self.travelled += (z * z + y * y + x * x).sqrt();
        }
        self.reported_position = Some(position);
        self.route.routing_words[2] = remaining.to_bits();
        if matches!(notice, Notice::Stopped(_) | Notice::Destination) {
            plan.active = false;
        }
        Ok(Event {
            follower,
            kind,
            position,
            direction,
            travelled: self.travelled,
            remaining,
            data,
            ..Event::default()
        })
    }
}

#[cfg(test)]
mod tests;
