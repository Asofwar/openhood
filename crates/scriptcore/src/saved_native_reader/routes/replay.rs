//! Repeat plans of a live route trace offline on the save they started from.

use super::*;
use crate::route_search::planner::{
    job::{GoalRecord, JobWorld, PlanCall, PlanOutput, PlanParams, PlanPoint, StartRecord},
    quadtree::CellWorld,
};

/// One traced plan: `plan_start`, `plan_goal`, `plan_flags` and `plan_mode`.
#[derive(Clone, Copy, Debug)]
pub(crate) struct TracedPlan {
    pub(crate) start: PlanPoint,
    pub(crate) goal: PlanPoint,
    pub(crate) flags: u32,
    pub(crate) mode: u32,
}

/// Class of a goal's cell and the category, owner and lot of each shape that
/// closes it.
type GoalCell = (i8, Vec<(u32, u64, u64)>);

/// What a repeated plan answered.
pub(crate) struct Replayed {
    /// The planner's status, or the stage of a refusal.
    pub(crate) status: Result<u32, &'static str>,
    pub(crate) lots: [Option<u64>; 2],
    pub(crate) trace: String,
    pub(crate) goal_cell: Option<GoalCell>,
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
        let goal_cell = lots[1]
            .and_then(|id| world.lot_portals(id, None))
            .and_then(|map| {
                let geometry = map.lot.geometry.as_ref()?;
                let cache = map.plan_cache(&params);
                let point = map.lot.connectivity.local(plan.goal);
                let cell = geometry.cell(point, &cache).ok()??;
                Some((cell.class, geometry.obstacles(cell, &cache).ok()?))
            });
        each(
            index,
            Replayed {
                status,
                lots,
                goal_cell,
                trace: world
                    .plan_trace
                    .map(RefCell::into_inner)
                    .unwrap_or_default(),
                nodes,
            },
        );
    }
}

/// Answers of `RouteManager_RoutingBlockerCheck2d` by code, with refusals
/// last, for a grid of short segments on every level of every lot, and how
/// many Sims on lots stop a segment that passes them and free it when ignored.
pub(crate) fn blocker_answers() -> ([usize; 10], usize) {
    const PEOPLE: u64 = 4;
    let readers = super::super::READERS.lock().expect("reader lock");
    let reader = readers.active.as_ref().expect("mounted reader");
    let routing = reader.routing.as_ref().expect("routing");
    let mut codes = [0; 10];
    let mut stopped = 0;
    let filter = RouteFilter {
        options: [PEOPLE, 0],
        ..RouteFilter::default()
    };
    super::obstruction::query_world(reader, filter, |world| {
        for lot in &routing.lots {
            let [_, _, width, depth] = lot.local_bounds();
            let floors: Vec<i32> = world
                .lot_portals(lot.id(), None)
                .and_then(|map| map.lot.geometry.as_ref())
                .map_or_else(Vec::new, |g| g.levels().map(|level| level.floor).collect());
            for floor in floors {
                for cell in 0..64 {
                    let at = [cell % 8, cell / 8].map(|n| (n as f32 + 0.5) / 8.0);
                    let [x, _, z] = lot.local_to_world([at[0] * width, 0.0, at[1] * depth]);
                    for end in [[x + 0.45, z], [x, z + 2.0]] {
                        let segment = [[x, z], end];
                        let code = world.segment_blocker(segment, floor, [0; 2], 0x2110);
                        codes[code.map_or(9, |code| code as usize)] += 1;
                        if routing.blocker_clear(segment, floor, [0; 2]) {
                            assert!(
                                matches!(code, Ok(0 | 1 | 8)),
                                "{code:?} {segment:?} {floor}"
                            );
                            codes[2] += 1;
                        }
                    }
                }
            }
        }
        for object in reader
            .world
            .iter()
            .filter(|o| o.spatial.sim && o.spatial.query_visible && o.spatial.steering_kind == 1)
        {
            let Some(pose) = object.transform.filter(|pose| pose.parent.is_none()) else {
                continue;
            };
            let [x, y, z] = pose.position;
            let Ok(Some(lot)) = world.lot_containing(x, z) else {
                continue;
            };
            let level = lot.point_level([x, y, z])?;
            // The Sim stands on the second of the five samples.
            let segment = [[x - 0.2, z], [x + 0.6, z]];
            let ask = |ignored| world.segment_blocker(segment, level, ignored, 0x2110);
            stopped += usize::from(ask([0; 2]) == Ok(1) && ask([0, object.guid]) == Ok(0));
        }
        Ok(())
    })
    .expect("search world");
    (codes, stopped)
}
