//! Run a native planning job against a mounted save.

use super::{
    planner::{
        job::{
            self, JobReadiness, JobWorld, PlanAnswer, PlanCall, PlanOutput, PlanParams,
            SubPathRecord,
        },
        path::{self, segments, split, PathPlan, RoutingPath},
        JobResult, PlannerWorld, RoutingJob,
    },
    world::SavedSearchWorld,
    SearchWorld,
};
use crate::route_plan::Unsupported;

impl PlannerWorld for SavedSearchWorld<'_> {
    fn planning_suspended(&self) -> bool {
        // The reader only exposes a mounted live world. No edit session
        // holds planning suspended during a saved route call.
        self.reader.is_none()
    }

    fn refresh_lots(&self) -> Result<(), Unsupported> {
        self.trace_stage("plan.lots");
        // All changes are applied to this request's view at mount time.
        // The reader lock prevents a competing edit during a search.
        let routing = self.mounted_routing()?;
        if self.lots.len() != routing.lots.len() {
            return Err(Unsupported);
        }
        self.world_failure()
    }

    fn run_job(&self, job: &RoutingJob<'_>) -> Result<JobResult, Unsupported> {
        self.trace_stage("plan.job");
        job::run(self, job)
    }

    fn blocker_height(
        &self,
        x: f32,
        z: f32,
        level: i32,
        on_level: bool,
    ) -> Result<f32, Unsupported> {
        self.trace_stage("plan.blocker-height");
        self.route_height_at(x, z, level, true, on_level)
    }
}

impl JobWorld for SavedSearchWorld<'_> {
    type Plan = PathPlan;

    fn readiness(&self) -> Result<JobReadiness, Unsupported> {
        Ok(match (self.reader, self.routing) {
            (None, _) => JobReadiness::NoWorld,
            (_, None) => JobReadiness::NoPlanner,
            (Some(_), Some(_)) => JobReadiness::Ready,
        })
    }

    fn lot_at(&self, x: f32, z: f32) -> Result<Option<u64>, Unsupported> {
        self.trace_stage("plan.lot");
        Ok(self.lot_containing(x, z)?.map(|lot| lot.id))
    }

    fn lot_point_in_pool(&self, lot: u64, position: [f32; 4]) -> Result<bool, Unsupported> {
        self.trace_stage("plan.pool");
        SearchWorld::lot_point_in_pool(self, lot, position)
    }

    fn lot_is_special(&self, lot: u64) -> Result<bool, Unsupported> {
        SearchWorld::lot_is_special(self, lot)
    }

    fn has_routing_grid(&self) -> Result<bool, Unsupported> {
        self.trace_stage("plan.grid");
        // A mounted world has a grid even if it has no water. An empty
        // vector therefore means initialization did not complete.
        if self.mounted_routing()?.grid.cells.is_empty() {
            return Err(Unsupported);
        }
        Ok(true)
    }

    fn routing_grid_contains(&self, x: f32, z: f32) -> Result<bool, Unsupported> {
        Ok(self.mounted_routing()?.grid.contains([x, z]))
    }

    fn surface_height(&self, x: f32, z: f32) -> Result<f64, Unsupported> {
        self.trace_stage("plan.surface");
        self.surface_height_at(x, z, 0, false, true).map(f64::from)
    }

    fn deterministic(&self) -> bool {
        crate::random::deterministic()
    }

    fn timestamp(&self) -> u32 {
        self.callbacks
            .map_or_else(crate::random::clock_seed, |calls| calls.timestamp)
    }

    fn plan_path(
        &self,
        call: &PlanCall<'_>,
        start_index: &mut usize,
        goal_index: &mut usize,
        output: PlanOutput,
    ) -> Result<PlanAnswer<Self::Plan>, Unsupported> {
        if let (Some(trace), Some(start)) = (&self.plan_trace, call.starts.first()) {
            use std::fmt::Write;
            if matches!(output, PlanOutput::Plan) {
                let goal = call.goal;
                let _ = write!(
                    trace.borrow_mut(),
                    " plan_start={},{},{} plan_goal={},{},{} plan_goals={} plan_flags={:08X} plan_mode={}",
                    start.x, start.z, start.level, goal.x, goal.z, goal.level,
                    call.goals.len(), call.flags, call.mode,
                );
            }
        }
        self.trace_stage(match output {
            PlanOutput::Plan => "plan.path",
            PlanOutput::Obstacles => "plan.obstacles",
        });
        let answer = path::plan_path(self, call, start_index, goal_index, output)?;
        self.world_failure()?;
        if let Some(trace) = &self.plan_trace {
            // Failure statuses: 3 or 9+ report 2, 7 and 8 report 16.
            use std::fmt::Write;
            let mut trace = trace.borrow_mut();
            let _ = write!(trace, " path_status={}", answer.status);
            if answer.status == 0 && matches!(output, PlanOutput::Plan) {
                let _ = write!(trace, " plan_goal_index={goal_index}");
            }
            for obstacle in answer.obstacles.iter().flatten().take(3) {
                let _ = write!(
                    trace,
                    " path_obstacle={:X},{:016X},{},{},{}",
                    obstacle.kind, obstacle.object, obstacle.x, obstacle.z, obstacle.level
                );
            }
        }
        Ok(answer)
    }

    fn split_subpaths(
        &self,
        job: &RoutingJob<'_>,
        params: &PlanParams,
        plan: &mut Self::Plan,
    ) -> Result<Vec<SubPathRecord>, Unsupported> {
        self.trace_stage("plan.split");
        split::split_subpaths(self, job, params, plan)
    }

    fn first_node(&self, plan: &Self::Plan) -> usize {
        segments::first_node(self, plan)
    }

    fn node_end(&self, plan: &Self::Plan) -> usize {
        segments::node_end(self, plan)
    }

    fn fill_subpath(
        &self,
        job: &RoutingJob<'_>,
        plan: &Self::Plan,
        previous: usize,
        record: &SubPathRecord,
        goal_index: usize,
        path: &mut RoutingPath,
    ) -> Result<bool, Unsupported> {
        self.trace_stage("plan.subpath");
        segments::fill_subpath(self, job, plan, previous, record, goal_index, path)
    }

    fn close_route(&self, path: &mut RoutingPath) -> Result<(), Unsupported> {
        self.trace_stage("plan.close");
        segments::close_route(self, path)
    }
}
