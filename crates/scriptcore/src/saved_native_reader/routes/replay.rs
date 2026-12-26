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
        saved_native_reader::tool_edit::{change_history, try_build, Gesture},
        scene_pick::kind,
    };
    const EMPTY: oh_dbpf::Tgi = oh_dbpf::Tgi {
        type_id: 0,
        group: 0,
        instance: 0,
    };
    let (undo, redo) = (|| change_history(false), || change_history(true));
    let saved = passages(lot, stair.owner);
    // Above the lower floor and well below the upper one.
    let height = crate::saved_native_reader::object_position(stair.owner)[1] + 1.;
    let build = |gesture: Gesture| match try_build(&gesture) {
        Ok(done) => done,
        Err(error) => panic!("{stair:?}: {error:#}"),
    };
    let world = |[x, z]: [f32; 2]| {
        let readers = super::super::READERS.lock().unwrap();
        let routing = readers.active.as_ref().unwrap().routing.as_ref().unwrap();
        let plot = routing.lots.iter().find(|plot| plot.id() == lot).unwrap();
        let [x, _, z] = plot.local_to_world([x, 0., z]);
        [x, height, z]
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
        from: kind::FLOOR,
        eye: [0.; 3],
        turn: stair.orientation as i32,
        dimensions: None,
        stairs: (saved.len() as u32, false),
        single_sector: false,
    };
    // The passages end beside the flight, so its middle is picked.
    let (from, to) = (stair.from, stair.to);
    let middle = world([(from.x + to.x) / 2., (from.z + to.z) / 2.]);
    let demolish = || build(gesture(12, middle, middle));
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

/// Compares the passages that every saved door gets with its saved ones.
/// Returns the number of doors and passages and what differs.
pub(crate) fn compare_saved_doors() -> (usize, usize, Vec<String>) {
    let mut readers = super::super::READERS.lock().unwrap();
    let reader = readers.active.as_mut().unwrap();
    let doors = door_portals::saved_doors(reader);
    let (mut count, mut differing) = (0, Vec::new());
    for &(lot, owner) in &doors {
        let made = door_portals::passages_of(reader, owner, lot).expect("known door");
        let routing = reader.routing.as_ref().unwrap();
        let mut saved: Vec<_> = routing.portals_for_owner(lot, owner).copied().collect();
        count += saved.len();
        let mut extra = Vec::new();
        for passage in &made {
            match saved
                .iter()
                .position(|p| slot_portals::matches_pair(p, &passage.pair))
            {
                Some(index) => drop(saved.remove(index)),
                None => extra.push(passage.pair),
            }
        }
        if !extra.is_empty() || !saved.is_empty() {
            differing.push(format!(
                "{lot:016X} {owner:016X} made {extra:?} saved {saved:?}"
            ));
        }
    }
    (doors.len(), count, differing)
}

/// What a plan through a door found: with the door, without it, and with a
/// new one of the same kind in its place.
pub(crate) struct DoorPlans {
    pub(crate) through: [bool; 3],
    pub(crate) found: [bool; 3],
    /// The door stood above the ground floor.
    pub(crate) upstairs: bool,
    /// A storey higher its passages led over that storey.
    pub(crate) raised: bool,
}

/// Takes every `step`-th saved door out, puts a new one there, moves, turns
/// and sells that, and brings the saved door back.
pub(crate) fn replace_doors(step: usize) -> Vec<DoorPlans> {
    use crate::saved_native_reader::{
        motion, object_position,
        rooms::{entrance::set_front_door, front_door},
        set_object_position, tool_edit, READERS,
    };
    let doors = {
        let readers = READERS.lock().unwrap();
        door_portals::saved_doors(readers.active.as_ref().unwrap())
    };
    let mut plans = Vec::new();
    let doors: Vec<_> = doors.into_iter().step_by(step).collect();
    for (index, &(lot, door)) in doors.iter().enumerate() {
        let saved = passages(lot, door);
        let [start, goal] = saved[0].1;
        let plan = [TracedPlan {
            start,
            goal,
            flags: 0x0100_8000,
            mode: 3,
        }];
        let walk = |owner: u64| {
            let mut answer = None;
            replay(&plan, |_, done| {
                let through = done.nodes.iter().any(|node| node.2 == owner);
                answer = Some((through, done.status == Ok(0)));
            });
            answer.unwrap()
        };
        let with_saved = walk(door);
        let suspended = tool_edit::suspend(door);
        assert!(passages(lot, door).is_empty(), "{door:016X}");
        let without = walk(door);

        let (copy, pose) = new_door_like(door);
        let [x, y, z] = pose.position;
        let place = || {
            set_object_position(copy, pose.position);
            let mut readers = READERS.lock().unwrap();
            let reader = readers.active.as_mut().unwrap();
            motion::place_pose(reader, copy, pose).expect("pose");
        };
        place();
        assert_same(&passages(lot, copy), &saved);
        let with_new = walk(copy);
        let chosen = front_door(lot, 1);
        assert!(set_front_door(lot, copy, 1), "{door:016X}");
        assert_eq!(front_door(lot, 1), copy);
        // One tile aside: the old place has no passage left.
        set_object_position(copy, [x + 1., y, z]);
        let moved = passages(lot, copy);
        assert_eq!(moved.len(), saved.len(), "{door:016X}");
        for ((_, moved), (_, saved)) in moved.iter().zip(&saved) {
            for (moved, saved) in moved.iter().zip(saved) {
                assert!((moved.x - saved.x - 1.).abs() < 0.01, "{door:016X}");
                assert!((moved.z - saved.z).abs() < 0.01, "{door:016X}");
            }
        }
        place();
        assert_same(&passages(lot, copy), &saved);
        set_object_position(copy, [x, y + 3., z]);
        let higher = passages(lot, copy);
        assert_eq!(higher.len(), saved.len(), "{door:016X}");
        let mut levels = higher.iter().zip(&saved);
        let raised = levels.all(|(higher, saved)| higher.1[0].level == saved.1[0].level + 1);
        // To the next sampled door on another lot, and back.
        let next = doors.iter().cycle().skip(index + 1).find(|d| d.0 != lot);
        let &(other, there) = next.expect("a door on another lot");
        set_object_position(copy, object_position(there));
        assert!(passages(lot, copy).is_empty(), "{door:016X}");
        assert_eq!(passages(other, copy).len(), saved.len(), "{door:016X}");
        place();
        assert!(passages(other, copy).is_empty(), "{door:016X}");
        assert_same(&passages(lot, copy), &saved);
        let sold = tool_edit::suspend(copy);
        assert!(passages(lot, copy).is_empty(), "{door:016X}");
        assert_eq!(front_door(lot, 1), 0);
        assert!(!set_front_door(lot, copy, 1));
        tool_edit::restore_suspended(sold);
        assert_same(&passages(lot, copy), &saved);
        let _ = tool_edit::suspend(copy);
        tool_edit::restore_suspended(suspended);
        assert_same(&passages(lot, door), &saved);
        assert_eq!(walk(door), with_saved, "{door:016X}");
        assert!(set_front_door(lot, chosen, 1));
        plans.push(DoorPlans {
            through: [with_saved.0, without.0, with_new.0],
            found: [with_saved.1, without.1, with_new.1],
            upstairs: start.level > 0,
            raised,
        });
    }
    plans
}

/// Moves a door of the lot with the most passages to and fro. Returns the
/// number of these passages, the times of the moves and that of reading the
/// tables after each, in milliseconds.
pub(crate) fn time_door_moves() -> (usize, Vec<f64>, Vec<f64>) {
    use crate::saved_native_reader::{object_position, set_object_position, READERS};
    let (count, lot, door) = {
        let readers = READERS.lock().unwrap();
        let reader = readers.active.as_ref().unwrap();
        let routing = reader.routing.as_ref().unwrap();
        let count = |lot| routing.portal_count(lot);
        let doors = door_portals::saved_doors(reader).into_iter();
        let largest = doors.max_by_key(|&(lot, _)| count(lot));
        let (lot, door) = largest.unwrap();
        (count(lot), lot, door)
    };
    let [x, y, z] = object_position(door);
    let (mut moves, mut tables) = (Vec::new(), Vec::new());
    for turn in 0..10 {
        let start = std::time::Instant::now();
        set_object_position(door, [x + f32::from(turn % 2 == 0), y, z]);
        moves.push(start.elapsed().as_secs_f64() * 1e3);
        let start = std::time::Instant::now();
        assert!(!passages(lot, door).is_empty());
        tables.push(start.elapsed().as_secs_f64() * 1e3);
    }
    (count, moves, tables)
}

/// Takes every other owner of a passage out and brings it back. Returns how
/// many plans led through its passages before, meanwhile and afterwards.
pub(crate) fn suspend_other_owners(limit: usize) -> [usize; 3] {
    use crate::saved_native_reader::{tool_edit, READERS};
    let owners: Vec<_> = {
        let readers = READERS.lock().unwrap();
        let reader = readers.active.as_ref().unwrap();
        let routing = reader.routing.as_ref().unwrap();
        let other = |&(_, owner): &(u64, u64)| {
            reader.world.handle_for_guid(owner).is_some()
                && !routing.has_stair(owner)
                && !door_portals::owns(reader, owner)
        };
        routing.portal_owners().into_iter().filter(other).collect()
    };
    let step = owners.len().div_ceil(limit).max(1);
    let mut through = [0; 3];
    for (lot, owner) in owners.into_iter().step_by(step) {
        let saved = passages(lot, owner);
        let plans: Vec<_> = saved
            .iter()
            .map(|&(_, [start, goal])| TracedPlan {
                start,
                goal,
                flags: 0x0100_8000,
                mode: 3,
            })
            .collect();
        let walk = |through: &mut usize| {
            let mut walked = Vec::new();
            replay(&plans, |_, done| {
                *through += usize::from(done.nodes.iter().any(|node| node.2 == owner));
                walked.push((done.status, done.nodes));
            });
            walked
        };
        let table = listed(lot, |_| true);
        let before = walk(&mut through[0]);
        let mut sold = tool_edit::suspend(owner);
        walk(&mut through[1]);
        // Undo, redo and undo again.
        for _ in 0..2 {
            assert!(passages(lot, owner).is_empty(), "{owner:016X}");
            tool_edit::restore_suspended(sold);
            assert_eq!(listed(lot, |_| true), table, "{owner:016X}");
            sold = tool_edit::suspend(owner);
        }
        tool_edit::restore_suspended(sold);
        assert_eq!(walk(&mut through[2]), before, "{owner:016X}");
    }
    through
}

/// A created object with the catalog record, slots and footprint of a saved
/// door, and the pose of that door.
fn new_door_like(door: u64) -> (u64, oh_world::native_objects::NativeTransform) {
    use crate::saved_native_reader::{
        add_object_to_managers, footprints, publish_object, stage_catalog_object, CatalogModel,
        DETACHED_POSITION, READERS,
    };
    use oh_world::native_objects::appearance::Appearance;
    let (state, pose, footprint) = {
        let mut readers = READERS.lock().unwrap();
        let reader = readers.active.as_mut().unwrap();
        footprints::load_saved(reader, door);
        let handle = reader.world.handle_for_guid(door).unwrap();
        let pose = reader.world.current_rigid_transform(door).unwrap();
        let state = reader.world.get(handle).unwrap().clone();
        let Some(footprints::ObjectFootprint::Loaded(footprint)) = reader.footprints.get(&door)
        else {
            panic!("no footprint: {door:016X}");
        };
        (state, pose, footprint.clone())
    };
    let model = CatalogModel {
        visual: state.visual,
        slots: Some(state.slot_resource),
        footprint: Some([None; 2]),
        has_transform: true,
        appearance: Appearance::from_catalog(true, true),
        steering: None,
        lighting: None,
    };
    let staged = stage_catalog_object(state.catalog.unwrap(), model, Default::default()).unwrap();
    assert!(publish_object(staged));
    let managed = add_object_to_managers(staged.guid, 0, DETACHED_POSITION, [0., 0., 1.]);
    assert_eq!(managed, 1);
    let mut footprint = footprint;
    footprint.registered = true;
    let mut readers = READERS.lock().unwrap();
    let reader = readers.active.as_mut().unwrap();
    let footprint = footprints::ObjectFootprint::Loaded(footprint);
    reader.footprints.insert(staged.guid, footprint);
    (staged.guid, pose)
}

type Passage = crate::route_search::planner::portal_cost::PortalObject;

/// The owner's passages in the planner's table, in the order they were made,
/// and the world points of their ends.
fn passages(lot: u64, owner: u64) -> Vec<(Passage, [PlanPoint; 2])> {
    let mut made = listed(lot, |passage| passage.owner == owner);
    made.sort_by_key(|(passage, _)| passage.number);
    made
}

/// Passages in the order of the planner's table of the lot.
fn listed(lot: u64, keep: impl Fn(&Passage) -> bool) -> Vec<(Passage, [PlanPoint; 2])> {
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
    let table = table.prepared(4).expect("current portal table");
    let list = table.connectivity.portal_list.iter();
    list.filter(|p| keep(p))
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
        // Only the pass over the saved tables reads it.
        same.door = saved.door;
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
