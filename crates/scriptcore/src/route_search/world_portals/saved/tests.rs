use super::*;
use crate::route_search::{
    geometry::tests::Fixture, planner::connectivity::PortalLink, world::SavedSearchWorld,
    world_lot::tests::lot_package, world_portals::LotPortals,
};
use oh_world::native_objects::NativeObjects;
use std::sync::Arc;

fn exterior(class: i8) -> LotPortals {
    let mut fixture = Fixture::default();
    let surface = fixture.shape(3, 1, class, 1.0, 0);
    fixture.leaf(8, &[(surface, u64::MAX)]);
    let mut lot = fixture.lot();
    let path = lot.connectivity_mut();
    path.lot_id = 0x77;
    path.tunnels_built = true;
    path.resize_areas(5);
    let area = &mut path.areas[4];
    for index in 0..2 {
        let p = Arc::new(PortalObject {
            id: index + 1,
            owner: 120 + index,
            flags: 2,
            sides: [4, u16::MAX],
            waypoint: 0xa0c0_0004 + index as u32,
            ends: [NodePoint {
                x: 0.5 + index as f32,
                z: 0.5,
                level: -1,
            }; 2],
            ..PortalObject::default()
        });
        area.portals.push(Some(Arc::clone(&p)));
        path.portal_list.push(p);
        area.links.push(vec![PortalLink {
            portal: 1 - index as u16,
            weight: 1.0,
        }]);
    }
    area.components.push(0);
    area.connected = true;
    lot
}

#[test]
fn shared_exits_keep_waypoint_order_and_reject_a_closed_end() {
    let objs = NativeObjects::from_saved([]).unwrap();
    let package = lot_package(0.0, [0, 0]);
    let mut world =
        SavedSearchWorld::new(&objs, &package, [0x77], None, &|_, _| Some(0.0)).unwrap();
    for (class, expected) in [(1, 0), (8, u16::MAX)] {
        world.portals = Arc::from([(0x77, exterior(class))]);
        let map = world.lot_portals(0x77, None).unwrap();
        assert!(matches!(map.prepared(4), Ok(Cow::Borrowed(_))));
        assert_eq!(map.connectivity_nodes(), 5);
        assert_eq!(map.node_portals(4), Ok(vec![0]));
        assert_eq!(map.edge_keys(), Ok(vec![[4, 768], [5, 768]]));
        assert_eq!(map.exit_root(1), Ok(expected));
        assert_eq!(map.exit_root(257), Ok(expected));
        assert_eq!(map.exit_root(2), Ok(u16::MAX));
        assert_eq!(
            map.reached_exits(
                Some(&job::PlanParams::default()),
                PlanPoint {
                    x: 9.,
                    z: 9.,
                    level: 8
                },
                true
            ),
            Ok(vec![0])
        );
    }
}

#[test]
fn a_closed_nearest_member_can_leave_an_open_exit_unreachable() {
    let objs = NativeObjects::from_saved([]).unwrap();
    let package = lot_package(0.0, [0, 0]);
    let mut world =
        SavedSearchWorld::new(&objs, &package, [0x77], None, &|_, _| Some(0.0)).unwrap();
    let mut f = Fixture::default();
    let floor = f.shape(7, 10, 0, 1.0, 0);
    let obstacle = f.shape(6, 21, 10, 1.0, 0);
    f.leaf(0, &[(floor, u64::MAX), (obstacle, 1 << 10)]);
    let mut lot = f.lot();
    let path = lot.connectivity_mut();
    path.lot_id = 0x77;
    path.shared_area = 3;
    path.tunnels_built = true;
    path.resize_areas(5);
    let area = &mut path.areas[3];
    area.connected = true;
    area.components = vec![0, 2];
    let link = |portal| {
        vec![PortalLink {
            portal,
            weight: 1.0,
        }]
    };
    area.links = vec![link(1), link(0), vec![]];
    // The second component leads to an absent floor, without a locked door.
    let at = |x, z| NodePoint { x, z, level: -1 };
    for (id, p) in [(1, at(0.1, 0.5)), (2, at(1.1, 0.5)), (3, at(0.5, 2.5))] {
        let exit = id != 3;
        let portal = Arc::new(PortalObject {
            id,
            owner: 120 + id,
            flags: if exit { 2 } else { 0 },
            sides: [3, if exit { u16::MAX } else { 4 }],
            ends: [p, NodePoint { level: 0, ..p }],
            permissions: u64::MAX,
            ..PortalObject::default()
        });
        area.portals.push(Some(Arc::clone(&portal)));
        path.portal_list.push(portal);
    }
    let upstairs = &mut path.areas[4];
    upstairs.connected = true;
    upstairs.components.push(0);
    upstairs
        .portals
        .push(Some(Arc::clone(&path.portal_list[2])));
    upstairs.links.push(vec![]);
    world.portals = Arc::from([(0x77, lot)]);
    let map = world.lot_portals(0x77, None).unwrap();
    let params = job::PlanParams::default();
    assert_eq!(map.exit_root(0), Ok(0));
    assert_eq!(map.exit_root(1), Ok(u16::MAX));
    assert_eq!(map.exit_root(2), Ok(u16::MAX));
    // The points share a cell. Only their nearest member of root 0 differs.
    let point = |x| PlanPoint {
        x,
        z: 0.5,
        level: -1,
    };
    for strict in [false, true] {
        assert_eq!(
            map.reached_exits(Some(&params), point(0.3), strict),
            Ok(vec![0])
        );
        assert_eq!(
            map.reached_exits(Some(&params), point(0.9), strict),
            Ok(vec![2])
        );
    }
}

/// Joins two areas by a door that no path type may use.
fn add_door(path: &mut LotConnectivity, sides: [u16; 2], ends: [NodePoint; 2], cost: f32) {
    let door = Arc::new(PortalObject {
        id: 9,
        owner: 129,
        sides,
        ends,
        cost,
        ..PortalObject::default()
    });
    path.resize_areas(sides.map(usize::from).into_iter().max().unwrap() + 1);
    for area in sides {
        let area = &mut path.areas[usize::from(area)];
        area.connected = true;
        area.components.push(0);
        area.portals.push(Some(Arc::clone(&door)));
        area.links.push(vec![]);
    }
    path.portal_list.push(door);
}

/// Closed cells part a room from the outside, and only a door leads through
/// them. A plan takes the door, the walk does not.
#[test]
fn a_walk_without_a_plan_does_not_pass_a_door_in_a_wall() {
    // Without questions the door is open.
    assert!(plan_through_a_door(None));
}

/// The script's answer about the door decides whether the plan succeeds.
#[test]
fn a_door_that_the_script_locks_ends_the_only_plan() {
    use crate::route_search::planner::portal_state::{LOCKED, UNLOCKED};
    assert!(plan_through_a_door(Some(UNLOCKED)));
    assert!(!plan_through_a_door(Some(LOCKED)));
}

/// Whether a plan leads out of the room when the script gives `answer`.
fn plan_through_a_door(answer: Option<u32>) -> bool {
    use crate::route_search::{planner::portal_walk::walk, world_callbacks::PortalCalls};
    let mut door = crate::route_search::world::tests::object(129, [0.6, 0.0, 0.25], Some(0));
    door.group = 0x77;
    let objs = NativeObjects::from_saved([door]).unwrap();
    let package = lot_package(0.0, [1, 1]);
    // The answer to the only question, which the first pass meets.
    let mut calls = PortalCalls::new(1);
    let mut asked = 0;
    loop {
        let mut world =
            SavedSearchWorld::new(&objs, &package, [0x77], None, &|_, _| Some(0.0)).unwrap();
        let grids = &mut Arc::make_mut(&mut world.candidate.lots)[0];
        grids.rooms[2] = grids.rooms[0].clone();
        let mut f = Fixture::on_floor(0);
        let floor = f.shape(7, 10, 0, 1.0, 0);
        let wall = f.shape(6, 21, 10, 1.0, 0);
        // The eight one-metre cells around x and z from 0 to 1. A wall from edge
        // to edge is no bar: the search passes from a root edge to the opposite one.
        f.leaf(0, &[(floor, u64::MAX), (wall, 0x07_0507)]);
        let mut lot = f.lot();
        let path = lot.connectivity_mut();
        path.lot_id = 0x77;
        path.shared_area = 4;
        path.tunnels_built = true;
        path.lock_callbacks = answer.is_some();
        let at = |x| PlanPoint {
            x,
            z: 0.25,
            level: 0,
        };
        let [room, outside] = [0.5, 2.5].map(|x| {
            let point = path.local(at(x));
            world.grids(0x77).unwrap().portal_area(point).unwrap()
        });
        assert_eq!((room, outside), (17, 4));
        let ends = [path.local(at(0.6)), path.local(at(2.25))];
        add_door(path, [room, outside], ends, 1.0);
        world.callbacks = Some(&calls);
        world.portals = Arc::from([(0x77, lot)]);
        let map = world.lot_portals(0x77, Some(0x100)).unwrap();
        let call = job::PlanCall {
            params: &job::PlanParams {
                path_type: 0x100,
                ..job::PlanParams::default()
            },
            starts: &[job::StartRecord {
                x: 0.5,
                z: 0.25,
                ..job::StartRecord::default()
            }],
            goals: &[job::GoalRecord {
                x: 2.5,
                z: 0.25,
                weight: 1.0,
                ..job::GoalRecord::default()
            }],
            goal: at(2.5),
            weight: 1.0,
            flags: 0,
            mode: 0,
        };
        let mut path = (*map.lot.connectivity).clone();
        let plan = walk(&map, &mut path, &call, job::PlanOutput::Plan).unwrap();
        let planned = plan.answer.status == 0;
        assert!(plan.used_portals);
        assert_eq!(map.walkable(at(0.5), at(0.6)), Ok(true));
        assert_eq!(map.walkable(at(0.5), at(2.5)), Ok(false));
        if calls.finished() {
            assert_eq!(asked > 0, answer.is_some());
            return planned;
        }
        asked += calls
            .answer(
                |query| {
                    assert_eq!(query.owner, 129);
                    answer.ok_or(Unsupported)
                },
                || true,
            )
            .asked;
        assert!(asked < 20);
    }
}

/// One door, closed to the path type of the plan, leads from the room of the
/// point to the exits. The original's shore search has no plan parameters.
#[test]
fn a_search_without_a_plan_passes_a_locked_door_but_walks_through_none() {
    let objs = NativeObjects::from_saved([]).unwrap();
    let package = lot_package(0.0, [0, 0]);
    let mut world =
        SavedSearchWorld::new(&objs, &package, [0x77], None, &|_, _| Some(0.0)).unwrap();
    let at = |x| PlanPoint {
        x,
        z: 0.5,
        level: -1,
    };
    let room = exterior(1).connectivity.local(at(0.5));
    let room = world.grids(0x77).unwrap().portal_area(room).unwrap();
    let outside = room + 1;
    let plan = job::PlanParams {
        path_type: 0x105,
        ..job::PlanParams::default()
    };
    // A price of 1e6 closes the door for every search.
    for (cost, reached) in [(1.0, vec![0]), (1e6, vec![])] {
        let mut lot = exterior(1);
        let path = lot.connectivity_mut();
        path.shared_area = outside;
        path.areas.clear();
        let ends = [path.local(at(1.5)); 2];
        add_door(path, [room, outside], ends, cost);
        // A second component, or no search is needed.
        path.areas[usize::from(outside)].components.push(1);
        world.portals = Arc::from([(0x77, lot)]);
        let map = world.lot_portals(0x77, None).unwrap();
        assert_eq!(map.reached_exits(Some(&plan), at(0.5), true), Ok(vec![]));
        assert_eq!(map.reached_exits(None, at(0.5), true), Ok(reached));
    }

    world.portals = Arc::from([(0x77, exterior(1))]);
    let map = world.lot_portals(0x77, None).unwrap();
    assert_eq!(map.walkable(at(0.5), at(1.5)), Ok(true));
    world.portals = Arc::from([(0x77, exterior(8))]);
    let map = world.lot_portals(0x77, None).unwrap();
    assert_eq!(map.walkable(at(0.5), at(1.5)), Ok(false));
}

#[test]
fn rechecks_stale_components_without_changing_the_saved_table() {
    let objs = NativeObjects::from_saved([]).unwrap();
    let package = lot_package(0.0, [0, 0]);
    let mut world =
        SavedSearchWorld::new(&objs, &package, [0x77], None, &|_, _| Some(0.0)).unwrap();
    let mut lot = exterior(1);
    lot.connectivity_mut().areas[4].connected = false;
    lot.connectivity_mut().areas[4].components.clear();
    lot.connectivity_mut().main_entrance = 1;
    world.portals = Arc::from([(0x77, lot)]);
    let map = world.lot_portals(0x77, None).unwrap();
    assert_eq!(map.node_portals(4), Ok(vec![0]));
    let prepared = map.prepared(4).unwrap();
    assert!(matches!(prepared, Cow::Owned(_)));
    assert!(prepared.area_current(4));
    assert_eq!(prepared.main_entrance, 1);
    assert_eq!(prepared.connectivity.areas[4].components, [0]);
    assert!(prepared.geometry.is_some());
    assert!(!map.lot.area_current(4));
    assert!(map.lot.connectivity.areas[4].components.is_empty());
}

#[test]
fn no_geometry_is_an_error_even_when_the_portal_list_was_read() {
    let objs = NativeObjects::from_saved([]).unwrap();
    let package = lot_package(0.0, [0, 0]);
    let mut world =
        SavedSearchWorld::new(&objs, &package, [0x77], None, &|_, _| Some(0.0)).unwrap();
    let mut lot = exterior(1);
    lot.geometry = None;
    world.portals = Arc::from([(0x77, lot)]);
    let map = world.lot_portals(0x77, None).unwrap();
    assert_eq!(map.exit_root(1), Err(Unsupported));
    assert_eq!(map.node_portals(4), Ok(vec![0]));
}

#[test]
fn a_saved_floor_can_produce_a_complete_local_path() {
    use crate::route_search::planner::portal_walk::walk;
    let objs = NativeObjects::from_saved([]).unwrap();
    let package = lot_package(0.0, [0, 0]);
    let mut world =
        SavedSearchWorld::new(&objs, &package, [0x77], None, &|_, _| Some(0.0)).unwrap();
    world.portals = Arc::from([(0x77, exterior(1))]);
    let map = world.lot_portals(0x77, Some(0x100)).unwrap();
    let mut lot = (*map.lot.connectivity).clone();
    let starts = [job::StartRecord {
        x: 0.5,
        z: 0.5,
        level: -1,
        ..job::StartRecord::default()
    }];
    let goals = [job::GoalRecord {
        x: 1.5,
        z: 0.5,
        level: -1,
        weight: 1.0,
        ..job::GoalRecord::default()
    }];
    let q = job::PlanCall {
        params: &job::PlanParams {
            path_type: 0x100,
            ..job::PlanParams::default()
        },
        starts: &starts,
        goals: &goals,
        goal: PlanPoint {
            x: 1.5,
            z: 0.5,
            level: -1,
        },
        weight: 1.0,
        flags: 0,
        mode: 0,
    };
    let answer = walk(&map, &mut lot, &q, job::PlanOutput::Obstacles)
        .unwrap()
        .answer;
    assert_eq!(answer.status, 0);
    let path = answer.plan.unwrap().nodes;
    assert_eq!(path.first().unwrap().position, [0.5, -100., 0.5]);
    assert_eq!(path.last().unwrap().position, [1.5, -100., 0.5]);
    assert!(answer.obstacles.unwrap().is_empty());
}

#[test]
fn rebuilding_an_empty_outer_area_drops_the_saved_entrance() {
    let objs = NativeObjects::from_saved([]).unwrap();
    let package = lot_package(0.0, [0, 0]);
    let mut world =
        SavedSearchWorld::new(&objs, &package, [0x77], None, &|_, _| Some(0.0)).unwrap();
    let grids = &mut Arc::make_mut(&mut world.candidate.lots)[0];
    grids.rooms[2] = grids.rooms[0].clone();
    let mut lot = exterior(1);
    lot.connectivity_mut().portal_list.clear();
    lot.connectivity_mut().tunnels_built = false;
    lot.connectivity_mut().areas[4].connected = false;
    lot.connectivity_mut().main_entrance = 1;
    world.portals = Arc::from([(0x77, lot)]);
    let map = world.lot_portals(0x77, None).unwrap();
    let mut next = (*map.lot.connectivity).clone();
    assert_eq!(map.rebuild(&mut next), Ok(true));
    assert_eq!((next.main_entrance, next.edge_count), (-1, 0));
    assert_eq!(next.areas.len(), 17);
}

#[test]
fn moved_tunnel_affects_the_start_and_the_approach_after_subdivision() {
    use crate::route_search::planner::tunnels::{TunnelFootprint, TUNNEL};
    let objs = NativeObjects::from_saved([]).unwrap();
    let package = lot_package(0.0, [0, 0]);
    let mut world =
        SavedSearchWorld::new(&objs, &package, [0x77], None, &|_, _| Some(0.0)).unwrap();
    let mut f = Fixture::default();
    let floor = f.shape(7, 10, 0, 1.0, 0);
    let saved = f.shape(3, 19, 8, 1.0, 0xa00);
    f.leaf(0x00ff_fff8, &[(floor, u64::MAX), (saved, u64::MAX)]);
    let mut lot = f.lot();
    lot.connectivity_mut().lot_id = 0x77;
    lot.connectivity_mut().removed_footprints.push(102);
    lot.connectivity_mut().footprints.push(TunnelFootprint {
        id: 102,
        lot_id: 73,
        kind: TUNNEL,
        level: -1,
        cost: 2.0,
        class: 8,
        polygon: [[0.0, 0.0], [0.04, 0.0], [0.04, 0.04], [0.0, 0.04]],
    });
    world.portals = Arc::from([(0x77, lot)]);
    let map = world.lot_portals(0x77, None).unwrap();
    let cache = map.plan_cache(&job::PlanParams::default());
    let at = |x| NodePoint {
        x,
        z: 0.02,
        level: -1,
    };
    assert_eq!(map.start_open(&cache, at(1.)), Ok(true));
    assert_eq!(map.start_open(&cache, at(0.02)), Ok(false));
    assert_eq!(map.segment_blocked(&cache, at(0.5), at(0.2)), Ok(false));
    assert_eq!(map.segment_blocked(&cache, at(0.5), at(0.01)), Ok(true));
}

#[test]
fn exit_search_uses_the_lot_under_the_point_for_its_room() {
    let objs = NativeObjects::from_saved([]).unwrap();
    let package = lot_package(0.0, [9, 9]);
    let mut world =
        SavedSearchWorld::new(&objs, &package, [0x77], None, &|_, _| Some(0.0)).unwrap();
    let grids = &mut Arc::make_mut(&mut world.candidate.lots)[0];
    grids.rooms[2] = grids.rooms[0].clone();
    let mut lot = exterior(1);
    lot.connectivity_mut().lot_id = 0x88;
    lot.connectivity_mut().areas[4].components.push(1);
    world.portals = Arc::from([(0x88, lot)]);
    let map = world.lot_portals(0x88, None).unwrap();
    let point = PlanPoint {
        x: 0.5,
        z: 0.25,
        level: 0,
    };
    assert_eq!(
        world
            .grids(0x77)
            .unwrap()
            .portal_area(map.lot.connectivity.local(point)),
        Ok(25)
    );
    assert_eq!(
        world.lot_containing(point.x, point.z).unwrap().unwrap().id,
        0x77
    );
    assert_eq!(
        map.reached_exits(Some(&job::PlanParams::default()), point, true),
        Ok(vec![])
    );
}

#[test]
fn route_cache_limits_geometry_and_owner_permissions_to_the_plan() {
    let objs = NativeObjects::from_saved([]).unwrap();
    let package = lot_package(0.0, [0, 0]);
    let mut world =
        SavedSearchWorld::new(&objs, &package, [0x77], None, &|_, _| Some(0.0)).unwrap();
    world.portals = Arc::from([(0x77, exterior(1))]);
    world.filter.options = [8, 3];
    world.filter.ignored = vec![3, 5];
    world.filter.forbidden_portals = vec![120];
    let map = world.lot_portals(0x77, Some(0x4100)).unwrap();
    let mut cache = map.plan_cache(&job::PlanParams {
        path_type: 0x4100,
        follower: 200,
        ..job::PlanParams::default()
    });
    let door = map.lot.portal(4, 0).unwrap();
    assert_eq!(cache.ignored, [3, 5]);
    assert_eq!(cache.options.unwrap().primary, 8);
    assert_eq!(
        map.query_state(&mut cache, door, false),
        Ok(portal_state::LOCKED)
    );
    let mut other = PortalCheckCache::new(None);
    map.configure(&mut other);
    assert_eq!(other.options, None);
    assert_eq!(
        map.query_state(&mut other, door, false),
        Ok(portal_state::UNLOCKED)
    );
}

#[cfg(native_stubs)]
#[test]
fn the_trace_lists_each_closed_portal_and_cause_once() {
    let objs = NativeObjects::from_saved([]).unwrap();
    let package = lot_package(0.0, [0, 0]);
    let mut world =
        SavedSearchWorld::new(&objs, &package, [0x77], None, &|_, _| Some(0.0)).unwrap();
    world.portals = Arc::from([(0x77, exterior(1))]);
    world.plan_trace = Some(std::cell::RefCell::default());
    let map = world.lot_portals(0x77, None).unwrap();
    let portal = PortalObject {
        owner: 0xAB,
        ..PortalObject::default()
    };
    let at = NodePoint {
        x: 1.5,
        z: 2.0,
        level: 0,
    };
    map.trace_closed(&portal, "entry", Some(at));
    map.trace_closed(&portal, "entry", Some(at));
    map.trace_closed(&portal, "one_way", None);
    assert_eq!(
        world.plan_trace.unwrap().into_inner(),
        " portal_closed=owner:00000000000000AB,cause:entry,lot:0000000000000077,at:1.5,2,0 \
         portal_closed=owner:00000000000000AB,cause:one_way,lot:0000000000000077"
    );
}

#[cfg(native_stubs)]
#[test]
fn the_plan_lists_closed_portals_and_failed_steps_apart_from_the_filter() {
    use crate::route_search::planner::portal_walk::{FailedStep, WalkWorld};
    let objs = NativeObjects::from_saved([]).unwrap();
    let package = lot_package(0.0, [0, 0]);
    let mut world =
        SavedSearchWorld::new(&objs, &package, [0x77], None, &|_, _| Some(0.0)).unwrap();
    world.portals = Arc::from([(0x77, exterior(1))]);
    world.plan_trace = Some(std::cell::RefCell::default());
    let map = world.lot_portals(0x77, None).unwrap();
    let trace = world.plan_trace.as_ref().unwrap();
    let close = || {
        for owner in 1..=5 {
            let portal = PortalObject {
                owner,
                ..PortalObject::default()
            };
            map.trace_closed(&portal, "one_way", None);
        }
    };
    close();
    trace.borrow_mut().push_str(" plan_start=1,2,0");
    close();
    let at = NodePoint {
        x: 1.5,
        z: 2.0,
        level: 1,
    };
    for _ in 0..5 {
        map.trace_failed(FailedStep::Portals, at, at, [4, 5]);
    }
    let trace = trace.borrow();
    let (filter, plan) = trace.split_once(" plan_start=1,2,0").unwrap();
    for part in [filter, plan] {
        assert_eq!(part.matches(" portal_closed=").count(), 4);
        assert!(part.contains("owner:0000000000000001,"));
    }
    assert!(!filter.contains(" plan_failed="));
    assert_eq!(plan.matches(" plan_failed=").count(), 4);
    assert!(plan.ends_with(
        " plan_failed=step:portals,lot:0000000000000077,from:1.5,2,1,to:1.5,2,1,areas:4,5"
    ));
}

/// A door's lock question comes just before its ends are classified, so the
/// refusal of the classification must not be reported as one of the question.
#[cfg(native_stubs)]
#[test]
fn an_unreadable_shape_at_a_door_is_named_instead_of_the_answered_lock_question() {
    use crate::route_search::{planner::portal_state::LOCKED, world_callbacks::PortalCalls};
    let objs = NativeObjects::from_saved([]).unwrap();
    let package = lot_package(0.0, [0, 0]);
    let calls = PortalCalls::new(1);
    let mut world =
        SavedSearchWorld::new(&objs, &package, [0x77], None, &|_, _| Some(0.0)).unwrap();
    let mut lot = exterior(1);
    lot.geometry.as_mut().unwrap().mark_stale(101);
    world.portals = Arc::from([(0x77, lot)]);
    world.plan_trace = Some(std::cell::RefCell::default());
    world.callbacks = Some(&calls);
    let map = world.lot_portals(0x77, Some(0x110)).unwrap();
    world.trace_stage("filter.portal_search");
    assert_eq!(world.portal_locked(0x77, 1, 120, 0, 1, true), Ok(LOCKED));
    assert_eq!(world.last_stage(), "filter.portal_search");

    let end = map.lot.portal(4, 1).unwrap().ends[0];
    let cache = PortalCheckCache::new(None);
    for _ in 0..2 {
        assert_eq!(map.cell_class(&cache, end), Err(Unsupported));
    }
    assert_eq!(world.last_stage(), "filter.portal_search");
    assert_eq!(map.exit_root(0), Err(Unsupported));
    assert_eq!(
        world.plan_trace.as_ref().unwrap().borrow().as_str(),
        " lot_refused=lot:0000000000000077,cause:shape:0000000000000065,at:1.5,0.5,-1 \
         lot_refused=lot:0000000000000077,cause:shape:0000000000000065,at:0.5,0.5,-1"
    );
}

#[cfg(native_stubs)]
#[test]
fn the_trace_lists_at_most_four_closed_filter_searches() {
    let mut trace = String::new();
    write_filter_closed(
        &mut trace,
        0x77,
        0x13_0001,
        &[0x4_0001, 0x4_0002],
        Some([1.5, 2.0, -3.25]),
    );
    write_filter_closed(&mut trace, 0x78, 0x4_0000, &[], None);
    assert_eq!(
        trace,
        " filter_closed=lot:0000000000000077,from:130001,goals:2,goal:40001,start:1.5,2,-3.25 \
         filter_closed=lot:0000000000000078,from:40000,goals:0"
    );
    for _ in 0..3 {
        write_filter_closed(&mut trace, 0x79, 0, &[], None);
    }
    assert_eq!(trace.matches(" filter_closed=").count(), 4);
}

/// A route repeats a search that found no way. Only the same question with the
/// same filters over the same lots may take the known answer.
#[test]
fn a_repeated_cell_search_runs_once_until_its_question_or_the_lots_change() {
    use crate::route_search::planner::quadtree;

    let objs = NativeObjects::from_saved([]).unwrap();
    let package = lot_package(0.0, [0, 0]);
    let mut f = Fixture::default();
    let floor = f.shape(7, 10, 0, 1.0, 0);
    let wall = f.shape(3, 1, 8, 2.0, 0);
    // Two closed columns part the squares, also over the edge of the floor.
    f.leaf(0, &[(floor, u64::MAX), (wall, 0x8484_8484_8484_8484)]);
    let mut lot = f.lot();
    lot.connectivity_mut().lot_id = 0x77;
    let geometry = lot.geometry.clone().unwrap();
    let mut world =
        SavedSearchWorld::new(&objs, &package, [0x77], None, &|_, _| Some(0.0)).unwrap();
    world.portals = Arc::from([(0x77, lot)]);
    let at = |x, z| NodePoint { x, z, level: -1 };
    let start = [CellStart {
        point: at(-0.5, -0.5),
        probe: at(-0.5, -0.5),
    }];
    let goals = [at(2.5, 0.5), at(-0.5, 0.5)].map(|point| PortalGoal {
        point,
        size: 1.0,
        ..PortalGoal::default()
    });
    let mut closed = PortalCheckCache::new(None);
    let mut open = closed.clone();
    let owner = geometry.raw_info(geometry.entries(-1).unwrap()[1], &closed);
    open.ignored.push(owner.unwrap().owner);
    closed.flags = 0x1_0000;
    open.flags = closed.flags;

    let ask = |cache: &PortalCheckCache, goals: &[PortalGoal], traced: bool| {
        let map = world.lot_portals(0x77, None).unwrap();
        let focus = goals[0].point;
        let (mut kept, mut plain) = (Vec::new(), Vec::new());
        let answer = map.search_cells(
            cache,
            &start,
            focus,
            1.0,
            goals,
            traced.then_some(&mut kept),
        );
        let trace = traced.then_some(&mut plain);
        assert_eq!(
            answer,
            quadtree::plain::search(&geometry, cache, &start, focus, 1.0, goals, trace)
        );
        assert_eq!(kept, plain);
        let runs = world.searches.borrow().len();
        (answer.unwrap().is_some(), runs)
    };
    let across = &goals[..1];
    let first = ask(&closed, across, false);
    assert_eq!(first.1, 1);
    assert_eq!(ask(&closed, across, false), first);
    // Another filter, goal or wish for the cells asks anew, once each.
    for count in [2, 2] {
        assert_eq!(ask(&open, across, false).1, count);
    }
    assert_ne!(ask(&open, across, false).0, first.0);
    for count in [3, 3] {
        assert_eq!(ask(&closed, &goals[1..], false), (true, count));
    }
    for count in [4, 4] {
        assert_eq!(ask(&open, across, true), (true, count));
    }
    // A search of the next pass has its own view and no answers.
    let next = SavedSearchWorld::new(&objs, &package, [0x77], None, &|_, _| Some(0.0)).unwrap();
    assert_eq!(next.searches.borrow().len(), 0);
}
