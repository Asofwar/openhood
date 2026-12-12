//! Diagnostic pedestrian walk behind [`RouteSearch`] until the TS3W search
//! replaces it. It answers only the cases the walk planner models and reports
//! everything else as [`Unsupported`].

use super::{
    GoalCandidate, GoalSearch, PathPlan, RejectedCandidate, RouteSearch, SearchRequest, Unsupported,
};
use crate::saved_world_routing::SavedWorldRouting;

/// Primary `DisablePlanningAsPedestrian`; also set on car routes.
const DISABLE_PEDESTRIAN: u64 = 0x20;

pub(crate) struct WalkSearch<'a> {
    routing: Option<&'a SavedWorldRouting>,
    path: Vec<[f32; 3]>,
    distance: f32,
}

impl<'a> WalkSearch<'a> {
    pub(crate) fn new(routing: Option<&'a SavedWorldRouting>) -> Self {
        Self {
            routing,
            path: Vec::new(),
            distance: 0.0,
        }
    }
}

impl RouteSearch for WalkSearch<'_> {
    fn start_level(&mut self, _: Option<u64>, _: [f32; 3]) -> Result<i32, Unsupported> {
        // The walk planner samples terrain only and ignores levels.
        Ok(0)
    }

    fn find_goals(&mut self, request: &SearchRequest<'_>) -> Result<GoalSearch, Unsupported> {
        // The walk planner does not model portals the route must avoid.
        if request.options[0] & DISABLE_PEDESTRIAN != 0 || !request.forbidden_portals.is_empty() {
            return Err(Unsupported);
        }
        let [start] = request.starts else {
            return Err(Unsupported);
        };
        let plan = self
            .routing
            .ok_or(Unsupported)?
            .plan_walk(start.position, request.goal)
            .ok_or(Unsupported)?;
        let candidate = GoalCandidate {
            position: *plan.path.last().ok_or(Unsupported)?,
            direction: [0.0; 3],
            weight: 1.0,
            level: 0,
            slot_hash: 0,
            tag: plan.tag,
        };
        self.path = plan.path;
        self.distance = plan.distance;
        // The walk reports counts only; the chosen endpoint stands for every
        // accepted candidate.
        Ok(GoalSearch::Found {
            generated: plan.sample_count,
            accepted: vec![candidate; plan.accepted_count.max(1) as usize],
            rejected: vec![RejectedCandidate::default(); plan.rejected_count as usize],
            alternate_start: false,
        })
    }

    fn plan_path(
        &mut self,
        _: &SearchRequest<'_>,
        _: &[GoalCandidate],
    ) -> Result<PathPlan, Unsupported> {
        use std::io::{self, Write};
        let _ = writeln!(
            io::stdout().lock(),
            "BOOT_STAGE\tPublished saved pedestrian path ({} points, {:.2} m)",
            self.path.len(),
            self.distance,
        );
        Ok(PathPlan {
            planned: true,
            start_index: 0,
            candidate_index: 0,
            subpaths: vec![std::mem::take(&mut self.path)],
            length: self.distance,
            failure: None,
        })
    }
}
