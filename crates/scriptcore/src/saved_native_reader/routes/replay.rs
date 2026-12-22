//! Repeat plans of a live route trace offline on the save they started from.

use super::*;
use crate::route_search::planner::{
    job::{GoalRecord, JobWorld, PlanCall, PlanOutput, PlanParams, PlanPoint, StartRecord},
    path::{PathPlan, PathWorld, RoutingPath},
    portal_search::NodePoint,
    postprocess::smooth_connections,
    quadtree::CellWorld,
    RoutingJob,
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
    /// The movement intervals of the plan after their connections were
    /// smoothed, as when a script follows the route.
    pub(crate) smoothed: Result<Vec<RoutingPath>, Unsupported>,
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
        let mut made = answer.ok().and_then(|a| a.plan);
        let smoothed = made
            .as_mut()
            .map_or(Ok(Vec::new()), |plan| smoothed(&world, &params, plan));
        let nodes = made.map_or_else(Vec::new, |plan| {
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
                smoothed,
            },
        );
    }
}

/// Splits a plan into movement intervals and smooths their connections.
fn smoothed(
    world: &SavedSearchWorld<'_>,
    params: &PlanParams,
    plan: &mut PathPlan,
) -> Result<Vec<RoutingPath>, Unsupported> {
    let job = RoutingJob {
        starts: &[],
        goals: &[],
        path_type: params.path_type,
        options: [0x1000_0008_20A1_4510, 2],
        follower: 0,
    };
    let records = world.split_subpaths(&job, params, plan)?;
    let mut paths = Vec::new();
    let mut previous = world.first_node(plan);
    for record in &records {
        let mut path = RoutingPath::default();
        if !world.fill_subpath(&job, plan, previous, record, 0, &mut path)? {
            return Err(Unsupported);
        }
        previous = record.end;
        paths.push(path);
    }
    if let Some(path) = paths.last_mut() {
        world.close_route(path)?;
    }
    smooth_connections(world, &mut paths, params)?;
    Ok(paths)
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

/// Reconcile every engine-made helper of the save as its script does once it
/// is placed by hand. Counts the helpers with passages by kind: left as saved,
/// changed and refused.
pub(crate) fn reconcile_helpers() -> std::collections::BTreeMap<String, [usize; 3]> {
    let mut readers = super::super::READERS.lock().expect("reader lock");
    let reader = readers.active.as_mut().expect("mounted reader");
    let objects = reader.world.iter();
    let helpers: Vec<_> = objects
        .filter_map(|o| Some((o.group, o.guid, slot_portals::Kind::of_helper(o.catalog)?)))
        .collect();
    let mut counts = std::collections::BTreeMap::new();
    for (lot, owner, kind) in helpers {
        let passages = |reader: &Reader| -> Vec<_> {
            let routing = reader.routing.as_ref().expect("routing");
            routing.portals_for_owner(lot, owner).copied().collect()
        };
        let saved = passages(reader);
        if saved.is_empty() {
            continue;
        }
        let place = match slot_portals::reconcile(reader, owner, 0) {
            Ok(false) => 0,
            Ok(true) => 1,
            Err(_) => 2,
        };
        if place != 0 {
            println!(
                "{kind:?} {owner:016X} on {lot:016X}: {} passages, now {}",
                saved.len(),
                passages(reader).len()
            );
        }
        counts.entry(format!("{kind:?}")).or_insert([0; 3])[place] += 1;
    }
    counts
}

/// How many lines along the lanes of saved stairs, on the level of their lower
/// end, are clear and closed for a route that may pass movable obstacles.
pub(crate) fn lines_over_stairs() -> [usize; 2] {
    let ends = stair_ends();
    let readers = super::super::READERS.lock().expect("reader lock");
    let reader = readers.active.as_ref().expect("mounted reader");
    let params = PlanParams {
        path_type: 0x2110,
        pedestrian: true,
        ..PlanParams::default()
    };
    let mut counts = [0; 2];
    super::obstruction::query_world(reader, RouteFilter::default(), |world| {
        for lane in ends.chunks_exact(2) {
            let [([id, _], from, _), (_, to, _)] = [lane[0], lane[1]];
            let lot = world.lot(id).ok_or(Unsupported)?;
            let level = from.level.min(to.level);
            let [from, to] = [from, to].map(|end| {
                let [x, z] = lot.world_xz([end.x, end.z]);
                PlanPoint { x, z, level }
            });
            let clear = world.lot_ray(id, from, to, &params, true)?;
            counts[usize::from(!clear)] += 1;
        }
        Ok(())
    })
    .expect("search world");
    counts
}

/// Every end of a stair passage with its lot, its owner and the class of the
/// grid cell it lies in, in the order of the lot tables.
pub(crate) fn stair_ends() -> Vec<([u64; 2], NodePoint, Option<i8>)> {
    let readers = super::super::READERS.lock().expect("reader lock");
    let reader = readers.active.as_ref().expect("mounted reader");
    let routing = reader.routing.as_ref().expect("routing");
    let params = PlanParams {
        path_type: 0x2110,
        pedestrian: true,
        ..PlanParams::default()
    };
    let mut ends = Vec::new();
    super::obstruction::query_world(reader, RouteFilter::default(), |world| {
        for lot in &routing.lots {
            let Some(map) = world.lot_portals(lot.id(), None) else {
                continue;
            };
            let cache = map.plan_cache(&params);
            for portal in &map.lot.connectivity.portal_list {
                let owner = reader.world.handle_for_guid(portal.owner);
                let catalog = owner.and_then(|handle| reader.world.get(handle)?.catalog);
                if slot_portals::Kind::of_helper(catalog) != Some(slot_portals::Kind::Stairs) {
                    continue;
                }
                for end in portal.ends {
                    let geometry = map.lot.geometry.as_ref().ok_or(Unsupported)?;
                    let class = geometry.cell(end, &cache)?.map(|cell| cell.class);
                    ends.push(([lot.id(), portal.owner], end, class));
                }
            }
        }
        Ok(())
    })
    .expect("search world");
    ends
}

/// Take a saved flight away, put it back, build a copy of it under another
/// owner and take that away too. The planner must see the saved passages
/// again after each return and none in between. Returns whether a plan
/// climbed the flight, before and after.
pub(crate) fn rebuild_flight(lot: u64, stair: oh_formats::lot::ModularStairPlacement) -> [bool; 2] {
    let foot_and_head = passages(lot, stair.owner)[0].1;
    let climb = |plans: &[TracedPlan]| {
        let mut path = None;
        replay(plans, |_, done| path = Some((done.status, done.nodes)));
        path.unwrap()
    };
    let plan = [TracedPlan {
        start: foot_and_head[0],
        goal: foot_and_head[1],
        flags: 0x0100_8000,
        mode: 3,
    }];
    let saved = passages(lot, stair.owner);
    let before = climb(&plan);
    let edit = |stair, present| {
        let mut readers = super::super::READERS.lock().unwrap();
        let reader = readers.active.as_mut().unwrap();
        slot_portals::edit_flight(reader, lot, stair, present, true).expect("known flight");
    };
    edit(stair, false);
    assert!(passages(lot, stair.owner).is_empty(), "{stair:?}");
    edit(stair, true);
    assert_same(&passages(lot, stair.owner), &saved);
    let after = climb(&plan);
    assert_eq!(after.0, before.0, "{stair:?}");
    let climbed = [&before, &after].map(|(_, nodes)| nodes.iter().any(|n| n.2 == stair.owner));

    edit(stair, false);
    let copy = oh_formats::lot::ModularStairPlacement { owner: 77, ..stair };
    for _ in 0..2 {
        edit(copy, true);
        assert_same(&passages(lot, copy.owner), &saved);
        edit(copy, false);
        assert!(passages(lot, copy.owner).is_empty(), "{stair:?}");
    }
    edit(stair, true);
    assert_same(&passages(lot, stair.owner), &saved);
    climbed
}

/// Demolish a saved flight and build the same one with the build tool, each
/// with undo and redo, then demolish the saved one while it is hidden.
/// `style` is the product of the flight.
pub(crate) fn flight_through_the_tool(
    lot: u64,
    stair: oh_formats::lot::ModularStairPlacement,
    style: oh_dbpf::Tgi,
) {
    use crate::{
        saved_native_reader::tool_edit::{build, change_history, Gesture},
        scene_pick::kind,
    };
    const EMPTY: oh_dbpf::Tgi = oh_dbpf::Tgi {
        type_id: 0,
        group: 0,
        instance: 0,
    };
    let (undo, redo) = (|| change_history(false), || change_history(true));
    let saved = passages(lot, stair.owner);
    let foot = saved[0].1[0];
    let height = crate::saved_native_reader::object_position(stair.owner)[1];
    let world = |[x, z]: [f32; 2]| {
        let readers = super::super::READERS.lock().unwrap();
        let routing = readers.active.as_ref().unwrap().routing.as_ref().unwrap();
        let plot = routing.lots.iter().find(|plot| plot.id() == lot).unwrap();
        plot.local_to_world([x, height, z])
    };
    let gesture = |tool, start, end| Gesture {
        tool,
        keys: [style, EMPTY, EMPTY],
        xml: None,
        mode: 0,
        modifiers: 0,
        start,
        end,
        target: kind::OBJECT,
        turn: stair.orientation as i32,
        dimensions: None,
        stairs: (saved.len() as u32, false),
        single_sector: false,
    };
    let on_foot = [foot.x, height, foot.z];
    let demolish = || build(gesture(12, on_foot, on_foot));
    let owners = || {
        let readers = super::super::READERS.lock().unwrap();
        let routing = readers.active.as_ref().unwrap().routing.as_ref().unwrap();
        routing.flight_owners(lot)
    };
    let before = owners();

    assert!(demolish(), "{stair:?}");
    assert!(passages(lot, stair.owner).is_empty());
    undo();
    assert_same(&passages(lot, stair.owner), &saved);
    redo();
    assert!(passages(lot, stair.owner).is_empty());

    let corner = world([stair.from.x, stair.from.z]);
    assert!(build(gesture(16, corner, corner)), "{stair:?}");
    let made = owners().into_iter().find(|owner| !before.contains(owner));
    let made = made.expect("a new flight");
    assert_same(&passages(lot, made), &saved);
    undo();
    assert!(passages(lot, made).is_empty());
    redo();
    assert_same(&passages(lot, made), &saved);
    assert!(demolish(), "{stair:?}");
    assert!(passages(lot, made).is_empty());
    undo();
    assert_same(&passages(lot, made), &saved);
    // The new flight again and the first demolition.
    undo();
    undo();
    assert!(passages(lot, made).is_empty());
    assert_same(&passages(lot, stair.owner), &saved);

    // Scripts take the passages of a hidden flight away.
    let mut readers = super::super::READERS.lock().unwrap();
    let reader = readers.active.as_mut().unwrap();
    assert!(reader
        .routing
        .as_mut()
        .unwrap()
        .remove_portals(lot, stair.owner));
    reader.portal_edits.remove(lot, stair.owner);
    drop(readers);
    assert!(demolish(), "{stair:?}");
    for step in [undo as fn(), redo, undo] {
        step();
        assert!(passages(lot, stair.owner).is_empty(), "{stair:?}");
    }
    assert_eq!(owners(), before);
}

type Passage = crate::route_search::planner::portal_cost::PortalObject;

/// The owner's passages in the planner's table, in the order they were made,
/// and the world points of their ends.
fn passages(lot: u64, owner: u64) -> Vec<(Passage, [PlanPoint; 2])> {
    let package = crate::save_resource_scope::active_package()
        .ok()
        .flatten()
        .expect("mounted package");
    let readers = super::super::READERS.lock().expect("reader lock");
    let reader = readers.active.as_ref().expect("mounted reader");
    let ground = |x, z| ground_height(reader, &package, x, z);
    let world = SavedSearchWorld::from_routing(
        reader,
        &package,
        &reader.routes.cache,
        &ground,
        WorldSources::default(),
        RouteFilter::default(),
        None,
    )
    .expect("search world");
    let view = world.lot(lot).expect("lot");
    let table = world.lot_portals(lot, None).expect("portal table");
    // The ground outside.
    let table = table.prepared(4).ok().expect("current portal table");
    let list = table.connectivity.portal_list.iter();
    let mut made: Vec<_> = list.filter(|p| p.owner == owner).collect();
    made.sort_by_key(|p| p.number);
    made.into_iter()
        .map(|p| {
            let ends = p.ends.map(|end| {
                let [x, z] = view.world_xz([end.x, end.z]);
                PlanPoint {
                    x,
                    z,
                    level: end.level,
                }
            });
            (Passage::clone(p), ends)
        })
        .collect()
}

/// Equal but for the owner, the identity and the last digits of the points.
fn assert_same(made: &[(Passage, [PlanPoint; 2])], saved: &[(Passage, [PlanPoint; 2])]) {
    assert_eq!(made.len(), saved.len());
    for ((made, _), (saved, _)) in made.iter().zip(saved) {
        let mut same = made.clone();
        (same.id, same.number, same.owner) = (saved.id, saved.number, saved.owner);
        let near = |a: &mut NodePoint, b: &NodePoint| {
            // The limit within which the original takes them for the same.
            if (a.x - b.x).abs().max((a.z - b.z).abs()) < 0.005 {
                (a.x, a.z) = (b.x, b.z);
            }
        };
        for (a, b) in same.ends.iter_mut().zip(&saved.ends) {
            near(a, b);
        }
        for (a, b) in same.variants.iter_mut().zip(&saved.variants) {
            for (a, b) in a.points.iter_mut().zip(&b.points) {
                near(a, b);
            }
        }
        assert_eq!(&same, saved);
    }
}
