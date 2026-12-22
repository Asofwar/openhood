use oh_formats::save_native::route::{Destination, Filter as RouteFilter};

use super::*;
use crate::route_search::mock::{Footprint, Mock};

fn radial(center: [f32; 3], min_radius: f32) -> Destination {
    Destination {
        tag: 0,
        weight: 1.0,
        score_function_weights: vec![0.0; 7],
        shape: DestinationShape::Radial {
            cone_vector: [0.0, 0.0, 1.0],
            center_point: center,
            target_id: 0,
            facing_preference: 0,
            cone_angle_radians: 6.0,
            min_radius,
            max_radius: min_radius + 1.0,
            preferred_radius: -1.0,
            preferred_spacing: 1.0,
            vertical_raycast_offset: 0.0,
        },
    }
}

fn slots() -> Destination {
    Destination {
        tag: 0,
        weight: 1.0,
        score_function_weights: vec![0.0; 7],
        shape: DestinationShape::SlotArray {
            object_fields: [0; 2],
            slot_type: 0,
            flag: false,
            slots: Vec::new(),
        },
    }
}

fn goal(destinations: Vec<Destination>, lot: u64, owner: u64) -> RouteGoal {
    RouteGoal {
        destination_version: 4,
        destinations,
        trailing_word: 2,
        trailing_objects: [lot, owner],
        trailing_values: Vec::new(),
    }
}

fn point(x: f32, level: i32) -> RoutePoint {
    RoutePoint::at([x, 0.0, 0.0], level)
}

#[test]
fn goal_flags_follow_the_destination_list() {
    let start = point(0.0, 0);
    let near = goal(vec![radial([1.0, 0.0, 0.0], 1.0)], 0, 0);
    assert_eq!(
        goal_flags(&near, &start),
        GoalFlags {
            no_slot_array: true,
            start_within_radius: true
        }
    );
    let far = goal(vec![radial([1.5, 0.0, 0.0], 1.0)], 0, 0);
    assert!(!goal_flags(&far, &start).start_within_radius);
    let two = goal(
        vec![radial([1.0, 0.0, 0.0], 1.0), radial([1.0, 0.0, 0.0], 1.0)],
        0,
        0,
    );
    assert!(!goal_flags(&two, &start).start_within_radius);
    let slotted = goal(vec![slots(), radial([1.0, 0.0, 0.0], 1.0)], 0, 0);
    assert_eq!(goal_flags(&slotted, &start), GoalFlags::default());
}

/// Runs the filter with these options over the candidates.
struct Run {
    goal: RouteGoal,
    options: [u64; 2],
    blocked_by_people: bool,
    flags: GoalFlags,
    start: RoutePoint,
}

impl Default for Run {
    fn default() -> Self {
        Self {
            goal: goal(Vec::new(), 0, 0),
            options: [0, 0],
            blocked_by_people: false,
            flags: GoalFlags {
                no_slot_array: true,
                start_within_radius: false,
            },
            start: point(0.0, 0),
        }
    }
}

impl Run {
    fn with(options: u64) -> Self {
        Self {
            options: [options, 0],
            ..Self::default()
        }
    }

    fn filter(&self, world: &Mock, candidates: &[RoutePoint]) -> FilteredGoals {
        let route_filter = RouteFilter {
            leading_objects: [0; 3],
            leading_lists: [Vec::new(), Vec::new()],
            trailing_object: 0,
            trailing_list: Vec::new(),
        };
        let request = SearchRequest {
            follower: 1,
            starts: &[],
            goal: &self.goal,
            path_type: 0,
            options: self.options,
            blocked_by_people: self.blocked_by_people,
            filter: &route_filter,
            forbidden_portals: &[],
        };
        filter_goals(
            world,
            &request,
            self.flags,
            &self.start,
            candidates,
            GoalLocation::from_goal(&self.goal),
        )
        .unwrap()
    }

    /// X of the accepted and the rejected candidates.
    fn sort(&self, world: &Mock, candidates: &[RoutePoint]) -> (Vec<f32>, Vec<f32>) {
        let out = self.filter(world, candidates);
        let xs = |points: &[RoutePoint]| points.iter().map(|point| point.position[0]).collect();
        (xs(&out.accepted), xs(&out.rejected))
    }
}

fn request_for<'a>(goal: &'a RouteGoal, filter: &'a RouteFilter) -> SearchRequest<'a> {
    SearchRequest {
        follower: 1,
        starts: &[],
        goal,
        path_type: 0,
        options: [0, 0],
        blocked_by_people: false,
        filter,
        forbidden_portals: &[],
    }
}

#[test]
fn connectivity_searches_from_the_node_with_fewer_portals() {
    let goal = goal(Vec::new(), 0, 0);
    let route_filter = RouteFilter {
        leading_objects: [0; 3],
        leading_lists: [Vec::new(), Vec::new()],
        trailing_object: 0,
        trailing_list: Vec::new(),
    };
    let request = request_for(&goal, &route_filter);
    let mut world = Mock {
        nodes: None,
        ..Mock::default()
    };
    // No graph, or nodes out of range.
    assert_eq!(connectivity(&world, &request, 1, 0, 1), Ok(0));
    world.nodes = Some(4);
    assert_eq!(connectivity(&world, &request, 1, 0, 4), Ok(0));
    assert_eq!(connectivity(&world, &request, 1, 2, 2), Ok(1));
    // A node without portals connects nowhere.
    assert_eq!(connectivity(&world, &request, 1, 1, 2), Ok(0));

    world.portals = Box::new(|_, node| if node == 1 { vec![9, 7, 8] } else { vec![3] });
    world.search = Box::new(|_, _| -1);
    assert_eq!(connectivity(&world, &request, 1, 1, 2), Ok(-1));
    assert_eq!(
        world.searches.borrow().as_slice(),
        [(1, 2 << 16 | 3, vec![1 << 16 | 7, 1 << 16 | 8, 1 << 16 | 9])]
    );
    world.search = Box::new(|_, _| 0);
    assert_eq!(connectivity(&world, &request, 1, 2, 1), Ok(0));
    world.search = Box::new(|_, _| 2);
    assert_eq!(connectivity(&world, &request, 1, 1, 2), Ok(1));

    // The larger side searches portal by portal until one connects.
    world.portals = Box::new(|_, node| if node == 1 { vec![5, 6] } else { vec![1, 2] });
    world.search = Box::new(|from, _| match from & 0xFFFF {
        5 => -1,
        _ => 1,
    });
    world.searches.borrow_mut().clear();
    assert_eq!(connectivity(&world, &request, 1, 1, 2), Ok(1));
    assert_eq!(world.searches.borrow().len(), 2);
}

#[test]
fn the_goal_lot_and_the_land_code_restrict_goals() {
    let run = Run {
        goal: goal(Vec::new(), 11, 0),
        ..Run::default()
    };
    let world = Mock {
        lot: Box::new(|x, _| (x < 5.0).then_some(1)),
        lot_by_id: Box::new(|id| (id == 11).then_some(1)),
        ..Mock::default()
    };
    assert_eq!(
        run.sort(&world, &[point(1.0, 0), point(6.0, 0)]),
        (vec![1.0], vec![6.0])
    );

    let land = Run {
        options: [0, secondary::DISABLE_PLANNING_ON_LAND],
        ..Run::default()
    };
    let world = Mock {
        land: Box::new(|x| u8::from(x > 5.0)),
        ..Mock::default()
    };
    assert_eq!(
        land.sort(&world, &[point(1.0, 0), point(6.0, 0)]),
        (vec![1.0], vec![6.0])
    );
}

#[test]
fn the_start_point_skips_the_local_tests() {
    let run = Run {
        blocked_by_people: true,
        ..Run::default()
    };
    let world = Mock {
        people: Box::new(|_| true),
        ..Mock::default()
    };
    // 0.05² + 0.05² is within 0.01; another level is not the start point.
    let mut beside = RoutePoint::at([0.05, 0.0, 0.05], 0);
    assert_eq!(
        run.sort(&world, &[beside, point(1.0, 0)]),
        (vec![0.05], vec![1.0])
    );
    beside.level = 1;
    assert_eq!(run.sort(&world, &[beside]), (vec![], vec![0.05]));
}

#[test]
fn levels_below_the_ground_and_pools() {
    let mut world = Mock {
        lot: Box::new(|x, _| (x < 5.0).then_some(1)),
        on_grid: Box::new(|_, _| false),
        ..Mock::default()
    };
    let run = Run::default();
    // Off the lots, or off the grid without the level above.
    assert_eq!(
        run.sort(&world, &[point(6.0, -1), point(1.0, -1)]),
        (vec![], vec![6.0, 1.0])
    );
    // The level above links the goal to the ground node of the start.
    world.above = Box::new(|_, _| true);
    world.portals = Box::new(|_, _| vec![1]);
    world.search = Box::new(|_, _| 1);
    assert_eq!(run.sort(&world, &[point(1.0, -1)]), (vec![1.0], vec![]));

    world.pool = Box::new(|_, _| true);
    assert_eq!(run.sort(&world, &[point(1.0, 0)]), (vec![], vec![1.0]));
    for options in [
        primary::ALLOW_GOALS_TO_LEAVE_POOLS,
        primary::PASS_THROUGH_WALLS,
        primary::ENABLE_POND_PLANNING,
    ] {
        assert_eq!(
            Run::with(options).sort(&world, &[point(1.0, 0)]),
            (vec![1.0], vec![])
        );
    }
    world.special = Box::new(|_| true);
    assert_eq!(run.sort(&world, &[point(1.0, 0)]), (vec![1.0], vec![]));
}

#[test]
fn a_search_without_goals_names_what_refused_them() {
    let mut run = Run {
        goal: goal(vec![radial([1.0, 0.0, 0.0], 1.0)], 11, 0),
        blocked_by_people: true,
        ..Run::default()
    };
    run.goal.trailing_values = vec![f32::from_bits(3), f32::from_bits(u32::MAX)];
    let DestinationShape::Radial { target_id, .. } = &mut run.goal.destinations[0].shape else {
        unreachable!()
    };
    *target_id = 0xA5;
    let world = Mock {
        lot_by_id: Box::new(|id| (id == 11).then_some(1)),
        people: Box::new(|_| true),
        ..two_lots()
    };
    // Room 0 of the lot, twice another lot, no lot, and an occupied room 3.
    let goals = [2.0, 6.0, 7.0, 11.0, -2.0].map(|x| point(x, 0));
    run.sort(&world, &goals);
    assert_eq!(
        world.trace.take(),
        " filter_start=0,0,0 filter_goals=5 filter_limit=0000000000000001/3+-1 \
         filter_target=00000000000000A5 \
         filter_refused=room:0,goals:1,at:2,0,0 \
         filter_refused=lot:0000000000000002,goals:2,at:6,0,0 \
         filter_refused=lot:none,goals:1,at:11,0,0 \
         filter_refused=people,goals:1,at:-2,0,0"
    );
    // One accepted goal leaves nothing to explain.
    run.blocked_by_people = false;
    run.sort(&world, &goals);
    assert_eq!(world.trace.take(), "");
    // A followed Sim adds a room with every step: the first eight and a total.
    run.blocked_by_people = true;
    run.goal.trailing_values = (3..12).map(f32::from_bits).collect();
    run.sort(&world, &goals[..1]);
    let trace = world.trace.take();
    assert!(
        trace.contains(" filter_limit=0000000000000001/3+4+5+6+7+8+9+10,of:9 "),
        "{trace}"
    );
    // The graph nodes of the first unconnected rooms, locked or not.
    for (answer, name) in [(0, "disconnected"), (-1, "locked")] {
        let world = Mock {
            search: Box::new(move |_, _| answer),
            ..two_lots()
        };
        Run::default().sort(&world, &[point(6.0, 0)]);
        assert_eq!(
            world.trace.take(),
            format!(
                " filter_start=0,0,0 filter_goals=1 filter_limit=none \
                 filter_refused={name}:0000000000000001,from:13,to:4,goals:1,at:6,0,0"
            )
        );
    }
}

/// Two lots: 1 on `x < 5` (rooms 3 below x 1, else 0), 2 on `5 <= x < 10`.
fn two_lots() -> Mock {
    Mock {
        lot: Box::new(|x, _| {
            if x < 5.0 {
                Some(1)
            } else if x < 10.0 {
                Some(2)
            } else {
                None
            }
        }),
        room: Box::new(|lot, point| u16::from(lot == 1 && point.position[0] < 1.0) * 3),
        nodes: Some(32),
        portals: Box::new(|_, _| vec![1]),
        ..Mock::default()
    }
}

#[test]
fn rooms_connect_through_the_lot_portals() {
    let mut world = two_lots();
    world.search = Box::new(|_, _| 1);
    let run = Run::default();
    // The start (room 3 of lot 1) leaves its lot through the level node
    // 4; the goal room 0 on lot 2 is the level node itself.
    let out = run.sort(&world, &[point(6.0, 0), point(7.0, 0)]);
    assert_eq!(out, (vec![6.0, 7.0], vec![]));
    // One search, cached for the second goal.
    assert_eq!(
        world.searches.borrow().as_slice(),
        [(1, 0x13 << 16 | 1, vec![4 << 16 | 1])]
    );

    // A locked portal rejects and marks the goal.
    world.search = Box::new(|_, _| -1);
    world.searches.borrow_mut().clear();
    let out = run.filter(&world, &[point(6.0, 0), point(2.0, 0)]);
    assert!(out.accepted.is_empty());
    assert_eq!(
        out.rejected
            .iter()
            .map(|point| (point.position[0], point.reason))
            .collect::<Vec<_>>(),
        [(6.0, 1), (2.0, 1)]
    );
    // The same lot: from room 3 to room 0 of lot 1.
    assert_eq!(
        world.searches.borrow()[1],
        (1, 0x13 << 16 | 1, vec![4 << 16 | 1])
    );

    // A start where the follower cannot begin accepts unconnected goals.
    world.start_routable = false;
    let out = run.filter(&world, &[point(6.0, 0)]);
    assert_eq!((out.accepted.len(), out.accepted[0].reason), (1, 1));

    // Ghosts skip the connectivity test.
    world.start_routable = true;
    assert_eq!(
        Run::with(primary::ROUTE_AS_GHOST).sort(&world, &[point(6.0, 0)]),
        (vec![6.0], vec![])
    );
    // Without any lot there is nothing to connect.
    assert_eq!(run.sort(&world, &[]), (vec![], vec![]));
    let off = Run {
        start: point(20.0, 0),
        ..Run::default()
    };
    assert_eq!(off.sort(&world, &[point(30.0, 0)]), (vec![30.0], vec![]));
}

#[test]
fn people_and_footprints_at_the_goal() {
    let run = Run {
        blocked_by_people: true,
        ..Run::default()
    };
    let world = Mock {
        people: Box::new(|point| point.position[0] > 1.5),
        ..Mock::default()
    };
    assert_eq!(
        run.sort(&world, &[point(1.0, 0), point(2.0, 0)]),
        (vec![1.0], vec![2.0])
    );

    let mut world = Mock {
        lot: Box::new(|x, _| (x < 5.0).then_some(1)),
        near: Box::new(|_| Some(vec![0])),
        footprints: vec![Footprint {
            id: 4,
            kind: 2,
            flag: true,
            ..Footprint::default()
        }],
        ..Mock::default()
    };
    let plain = Run::default();
    assert_eq!(plain.sort(&world, &[point(1.0, 0)]), (vec![], vec![1.0]));
    // The goal owner's footprints never block.
    let owned = Run {
        goal: goal(Vec::new(), 0, 4),
        ..Run::default()
    };
    assert_eq!(owned.sort(&world, &[point(1.0, 0)]), (vec![1.0], vec![]));

    // Kind 9 blocks subpath goals when a part contains the goal on a lot.
    world.footprints[0] = Footprint {
        id: 4,
        kind: 9,
        parts: vec![true],
        ..Footprint::default()
    };
    assert_eq!(plain.sort(&world, &[point(1.0, 0)]), (vec![1.0], vec![]));
    let sub = Run::with(bits::CREATE_SUB_PATHS);
    assert_eq!(
        sub.sort(&world, &[point(1.0, 0), point(6.0, 0)]),
        (vec![6.0], vec![1.0])
    );
    // Kind 0x13 only unless portal tunnels are ignored.
    world.footprints[0].kind = 0x13;
    assert_eq!(sub.sort(&world, &[point(1.0, 0)]), (vec![], vec![1.0]));
    let tunnels = Run::with(bits::CREATE_SUB_PATHS | bits::IGNORE_PORTAL_TUNNEL_FOOTPRINTS);
    assert_eq!(tunnels.sort(&world, &[point(1.0, 0)]), (vec![1.0], vec![]));

    // Kind 0x12 blocks subpath goals when the host asks for it.
    world.footprints[0].kind = 0x12;
    assert_eq!(sub.sort(&world, &[point(1.0, 0)]), (vec![1.0], vec![]));
    world.host_flag = true;
    assert_eq!(sub.sort(&world, &[point(1.0, 0)]), (vec![], vec![1.0]));
    let mut slotted = Run::with(bits::CREATE_SUB_PATHS);
    slotted.flags.no_slot_array = false;
    assert_eq!(slotted.sort(&world, &[point(1.0, 0)]), (vec![1.0], vec![]));
    // Without a routing host the footprints are not read.
    world.host = false;
    world.host_flag = false;
    assert_eq!(sub.sort(&world, &[point(1.0, 0)]), (vec![1.0], vec![]));
}

#[test]
fn roads_and_bridges() {
    let world = Mock {
        surface: 4,
        ..Mock::default()
    };
    assert_eq!(
        Run::with(bits::DISALLOW_GOALS_ON_ROADS).sort(&world, &[point(1.0, 0)]),
        (vec![], vec![1.0])
    );
    assert_eq!(
        Run::default().sort(&world, &[point(1.0, 0)]),
        (vec![1.0], vec![])
    );

    let world = Mock {
        bridge: Some(Box::new(|x| x > 5.0)),
        ground: 0.5,
        ..Mock::default()
    };
    let bridges = Run::with(bits::DISALLOW_GOALS_ON_BRIDGES);
    assert_eq!(
        bridges.sort(&world, &[point(1.0, 0), point(6.0, 0)]),
        (vec![1.0], vec![6.0])
    );
    // With water planning a goal below one metre over the ground stays.
    let water = Run::with(bits::DISALLOW_GOALS_ON_BRIDGES | bits::ENABLE_WATER_PLANNING);
    let mut high = point(7.0, 0);
    high.position[1] = 1.5;
    assert_eq!(
        water.sort(&world, &[point(6.0, 0), high]),
        (vec![6.0], vec![7.0])
    );
}

#[test]
fn goals_hidden_from_a_start_inside_the_radius_wait() {
    let mut world = Mock {
        lot: Box::new(|x, _| (x < 5.0).then_some(1)),
        footprints: vec![Footprint {
            flag: true,
            parts: vec![false, false],
            ..Footprint::default()
        }],
        ..Mock::default()
    };
    world.between = Box::new(|_, to| (to.position[0] > 2.0).then(|| vec![0]));
    let mut run = Run::default();
    run.flags.start_within_radius = true;
    // The hidden goal follows the accepted ones in the rejected list.
    assert_eq!(
        run.sort(&world, &[point(3.0, 0), point(1.0, 0)]),
        (vec![1.0], vec![3.0])
    );
    // Alone, it is accepted.
    assert_eq!(run.sort(&world, &[point(3.0, 0)]), (vec![3.0], vec![]));
    // A part containing the start keeps the goal.
    world.footprints[0].parts[1] = true;
    assert_eq!(
        run.sort(&world, &[point(3.0, 0), point(1.0, 0)]),
        (vec![3.0, 1.0], vec![])
    );
    // A start off the lots never waits.
    world.footprints[0].parts[1] = false;
    run.start = point(6.0, 0);
    assert_eq!(
        run.sort(&world, &[point(3.0, 0), point(1.0, 0)]),
        (vec![3.0, 1.0], vec![])
    );
}
