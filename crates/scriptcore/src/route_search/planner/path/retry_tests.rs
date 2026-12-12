use super::retry::{run, Pass};
use super::test_world::World;
use super::*;

const STARTS: [StartRecord; 2] = [
    StartRecord {
        x: 9.0,
        z: 9.0,
        level: 2,
        facing: [2.0, 3.0],
        height: -999.0,
        reserved: 0.0,
        index: 7,
    },
    StartRecord {
        x: 6.0,
        z: 8.0,
        level: 1,
        facing: [0.0, 1.0],
        height: -999.0,
        reserved: 0.0,
        index: 8,
    },
];
const PARAMS: PlanParams = PlanParams {
    path_type: 0,
    follower: 0,
    water: [0.0; 3],
    pedestrian: true,
    option_1000: false,
};

fn goal(x: f32, weight: f32) -> GoalRecord {
    GoalRecord {
        x,
        z: 9.0,
        level: 0,
        weight,
        ..GoalRecord::default()
    }
}

fn request(goals: &[GoalRecord]) -> PlanCall<'_> {
    PlanCall {
        params: &PARAMS,
        starts: &STARTS,
        goal: PlanPoint {
            x: goals[0].x,
            z: 9.0,
            level: 0,
        },
        weight: goals[0].weight,
        goals,
        flags: 0x40,
        mode: 5,
    }
}

fn status(code: u32) -> PlanAnswer<PathPlan> {
    PlanAnswer {
        status: code,
        plan: None,
        obstacles: None,
    }
}

fn water() -> World {
    let mut cells = vec![[0; 2]; 25];
    cells[6][0] = 2;
    cells[18][0] = 3;
    World {
        grid: Some(WorldGrid {
            width: 5,
            height: 5,
            cells,
            ..WorldGrid::default()
        }),
        bounds: [0.0, 0.0, 20.0, 20.0],
        surface: 1.0,
        sea: 0.5,
        pond: true,
        ..World::default()
    }
}

#[test]
fn retry_order_keeps_added_flags_but_restores_the_start_records() {
    let world = water();
    let goals = [goal(3.0, 1.0), goal(5.0, 2.0)];
    let call = request(&goals);
    let mut queries = Vec::new();
    let answer = run(&world, call, PlanOutput::Plan, |query, pass, _| {
        queries.push((
            query.flags,
            query.starts.to_vec(),
            query.goal.x,
            query.weight,
            pass,
        ));
        Ok(status([6, 4, 5, 3][queries.len() - 1]))
    })
    .unwrap();
    assert_eq!(answer.status, 3);
    assert_eq!(queries.len(), 4);
    assert_eq!(queries[0], (0x40, STARTS.to_vec(), 3.0, 1.0, Pass::Plan));
    assert_eq!(queries[1].0, 0x800040);
    assert_eq!(queries[2].0, 0x11800040);
    assert_eq!(
        queries[2].1,
        [StartRecord {
            x: 13.0,
            z: 13.0,
            ..STARTS[0]
        }]
    );
    assert_eq!(
        queries[3],
        (0x11800040, STARTS.to_vec(), 5.0, 2.0, Pass::Plan)
    );
    let at_sea = PlanPoint {
        x: 9.0,
        z: 9.0,
        level: 0,
    };
    assert_eq!(*world.heights.borrow(), [(at_sea, Height::OffLevel)]);
    assert_eq!(*world.waters.borrow(), [at_sea]);
}

#[test]
fn houseboat_refusal_and_data_errors_stop_before_recovery() {
    let world = water();
    let goals = [goal(3.0, 1.0)];
    let mut call = request(&goals);
    call.flags |= 0x400;
    let answer = run(&world, call, PlanOutput::Plan, |_, _, _| Ok(status(8))).unwrap();
    assert_eq!(answer.status, 8);
    assert_eq!(
        run(&world, call, PlanOutput::Plan, |_, _, _| Err(Unsupported)).unwrap_err(),
        Unsupported
    );
    assert!(world.heights.borrow().is_empty());
}

#[test]
fn water_recovery_requires_water_and_a_region_within_bounds() {
    let goals = [goal(3.0, 1.0)];
    for (pond, sea, bounds, tries) in [
        (false, 0.0, [0.0, 0.0, 20.0, 20.0], 1),
        (false, 1.0, [0.0, 0.0, 20.0, 20.0], 2),
        (true, 0.0, [0.0, 0.0, 4.0, 4.0], 1),
    ] {
        let world = World {
            pond,
            sea,
            bounds,
            ..water()
        };
        let mut attempts = 0;
        run(
            &world,
            request(&goals),
            PlanOutput::Obstacles,
            |_, pass, _| {
                assert_eq!(pass, Pass::Obstacles);
                attempts += 1;
                Ok(status(4))
            },
        )
        .unwrap();
        assert_eq!(attempts, tries);
        assert_eq!(world.waters.borrow().len(), usize::from(sea < 1.0));
    }
}

#[test]
fn multiple_goals_are_retried_once_per_lot_including_open_space() {
    let goals = [
        goal(1.0, 1.0),
        goal(3.0, 2.0),
        goal(-2.0, 3.0),
        goal(-5.0, 4.0),
        goal(14.0, 5.0),
        goal(21.0, 6.0),
    ];
    let mut seen = Vec::new();
    let result = run(
        &World::default(),
        request(&goals),
        PlanOutput::Obstacles,
        |query, pass, _| {
            assert_eq!(query.goals, goals);
            assert_eq!(pass, Pass::Obstacles);
            seen.push(query.weight);
            Ok(status(if seen.len() == 1 { 5 } else { 4 }))
        },
    )
    .unwrap();
    assert_eq!(result.status, 5);
    assert_eq!(seen, [1.0, 3.0, 5.0, 6.0]);
}

#[test]
fn two_goals_compare_levels_and_keep_the_successful_plan() {
    let goals = [goal(3.0, 1.0), goal(3.0, 2.0)];
    let mut call = request(&goals);
    call.goal.level = 1;
    let mut requests = 0;
    let result = run(&World::default(), call, PlanOutput::Plan, |query, _, _| {
        requests += 1;
        assert_eq!(query.weight, 1.0);
        Ok(status(if query.goal.level == 1 { 5 } else { 0 }))
    })
    .unwrap();
    assert_eq!(result.status, 0);
    assert_eq!(requests, 2);
}

fn obstruction(x: f32, kind: u32) -> PathObstacle {
    PathObstacle {
        x,
        z: 9.0,
        kind,
        level: 1,
        ..PathObstacle::default()
    }
}

fn found(x: f32) -> PlanAnswer<PathPlan> {
    PlanAnswer {
        status: 0,
        plan: Some(PathPlan {
            nodes: vec![PlanNode {
                position: [x, 0.0, 9.0],
                ..PlanNode::default()
            }],
        }),
        obstacles: None,
    }
}

#[test]
fn obstacle_recovery_skips_water_walls_and_joins_partial_plans() {
    let world = World {
        pool_x: Some(10.0),
        ..World::default()
    };
    let goals = [goal(14.0, 2.0)];
    let mut call = request(&goals);
    call.flags |= 0x400;
    let mut tries = 0;
    let result = run(&world, call, PlanOutput::Plan, |q, pass, update| {
        tries += 1;
        match tries {
            1 => Ok(status(5)),
            2 => {
                assert_eq!(pass, Pass::Both);
                assert!(update);
                Ok(PlanAnswer {
                    obstacles: Some(vec![
                        obstruction(9.0, 20),
                        obstruction(10.0, 12),
                        obstruction(12.0, 2),
                    ]),
                    ..status(4)
                })
            }
            3 => {
                assert_eq!(pass, Pass::Plan);
                assert!(!update);
                assert_eq!(
                    q.starts,
                    [StartRecord {
                        x: 9.0,
                        z: 9.0,
                        level: 2,
                        ..StartRecord::default()
                    }]
                );
                assert_eq!(
                    q.goals,
                    [GoalRecord {
                        level: 1,
                        ..goal(11.5, 1.0)
                    }]
                );
                Ok(found(11.5))
            }
            4 => {
                assert_eq!(pass, Pass::Both);
                assert!(update);
                assert_eq!(
                    q.starts,
                    [StartRecord {
                        x: 12.5,
                        z: 9.0,
                        level: 0,
                        ..StartRecord::default()
                    }]
                );
                assert_eq!(q.goals, goals);
                Ok(found(14.0))
            }
            _ => panic!("unexpected retry"),
        }
    })
    .unwrap();
    assert_eq!(result.status, 0);
    let plan = result.plan.unwrap();
    assert_eq!(
        plan.nodes.iter().map(|n| n.position[0]).collect::<Vec<_>>(),
        [11.5, 14.0]
    );
    assert!(world.heights.borrow().is_empty());
}

#[test]
fn the_third_step_closes_with_a_surface_segment() {
    let world = World::default();
    let goals = [goal(16.0, 2.0)];
    let mut call = request(&goals);
    call.flags |= 0x400;
    let mut tries = 0;
    let result = run(&world, call, PlanOutput::Plan, |q, _, _| {
        tries += 1;
        Ok(PlanAnswer {
            obstacles: Some(vec![obstruction(q.starts[0].x + 0.5, 2)]),
            ..status(1)
        })
    })
    .unwrap();
    assert_eq!(tries, 4);
    let plan = result.plan.unwrap();
    assert_eq!(plan.nodes.len(), 2);
    assert_eq!(plan.nodes[0].position, [12.0, 4.0, 9.0]);
    assert_eq!(plan.nodes[1].position, [16.0, 1.0, 9.0]);
    assert_eq!(plan.nodes[0].kind, 6);
    assert_eq!(plan.nodes[1].kind, 7);
}

#[test]
fn obstacle_pass_never_turns_a_failure_into_a_straight_path() {
    let goals = [goal(10.0, 1.0)];
    let mut call = request(&goals);
    call.flags |= 0x400;
    let answer = run(
        &World::default(),
        call,
        PlanOutput::Obstacles,
        |_, pass, _| {
            assert_eq!(pass, Pass::Obstacles);
            Ok(PlanAnswer {
                obstacles: Some(vec![obstruction(9.5, 2)]),
                ..status(1)
            })
        },
    )
    .unwrap();
    assert_eq!(answer.status, 1);
    assert_eq!(answer.obstacles.unwrap().len(), 1);
}
