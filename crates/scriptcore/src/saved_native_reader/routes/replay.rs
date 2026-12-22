//! Repeat plans of a live route trace offline on the save they started from.

use super::*;
use crate::route_search::planner::job::{
    GoalRecord, JobWorld, PlanCall, PlanOutput, PlanParams, PlanPoint, StartRecord,
};

/// One traced plan: `plan_start`, `plan_goal`, `plan_flags` and `plan_mode`.
#[derive(Clone, Copy, Debug)]
pub(crate) struct TracedPlan {
    pub(crate) start: PlanPoint,
    pub(crate) goal: PlanPoint,
    pub(crate) flags: u32,
    pub(crate) mode: u32,
}

/// What a repeated plan answered.
pub(crate) struct Replayed {
    /// The planner's status, or the stage of a refusal.
    pub(crate) status: Result<u32, &'static str>,
    pub(crate) lots: [Option<u64>; 2],
    pub(crate) trace: String,
    /// World points of the plan with their levels and portal owners.
    pub(crate) nodes: Vec<([f32; 3], i16, u64)>,
}

/// Plan with the options and path type of an adult Sim. A portal lock
/// question is answered with its initial state.
pub(crate) fn replay(plans: &[TracedPlan], mut each: impl FnMut(usize, Replayed)) {
    let package = crate::save_resource_scope::active_package()
        .ok()
        .flatten()
        .expect("mounted package");
    let readers = super::super::READERS.lock().expect("reader lock");
    let reader = readers.active.as_ref().expect("mounted reader");
    for (index, plan) in plans.iter().enumerate() {
        let calls = PortalCalls::new(1);
        let ground = |x, z| ground_height(reader, &package, x, z);
        let filter = RouteFilter {
            options: [0x1000_0008_20A1_4510, 2],
            ..RouteFilter::default()
        };
        let mut world = SavedSearchWorld::from_routing(
            reader,
            &package,
            &reader.routes.cache,
            &ground,
            WorldSources::default(),
            filter,
            Some(&calls),
        )
        .expect("search world");
        world.plan_trace = Some(RefCell::default());
        let params = PlanParams {
            path_type: 0x2110,
            pedestrian: true,
            water: [1.389, 0.595, 0.888],
            ..PlanParams::default()
        };
        let call = PlanCall {
            params: &params,
            starts: &[StartRecord {
                x: plan.start.x,
                z: plan.start.z,
                level: plan.start.level,
                height: -999.0,
                ..StartRecord::default()
            }],
            goal: plan.goal,
            weight: 1.0,
            goals: &[GoalRecord {
                x: plan.goal.x,
                z: plan.goal.z,
                level: plan.goal.level,
                weight: 1.0,
                ..GoalRecord::default()
            }],
            flags: plan.flags,
            mode: plan.mode,
        };
        let lots = [plan.start, plan.goal]
            .map(|p| world.lot_containing(p.x, p.z).ok().flatten().map(|l| l.id));
        let answer = world.plan_path(&call, &mut 0, &mut 0, PlanOutput::Plan);
        let stage = world.last_stage();
        let status = answer.as_ref().map(|a| a.status).map_err(|_| stage);
        let nodes = answer
            .ok()
            .and_then(|a| a.plan)
            .map_or_else(Vec::new, |plan| {
                plan.nodes
                    .iter()
                    .map(|n| (n.position, n.level, n.object))
                    .collect()
            });
        each(
            index,
            Replayed {
                status,
                lots,
                trace: world
                    .plan_trace
                    .map(RefCell::into_inner)
                    .unwrap_or_default(),
                nodes,
            },
        );
    }
}
