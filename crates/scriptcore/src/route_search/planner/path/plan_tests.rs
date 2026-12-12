use super::{
    connect::tests::{answer, lots},
    endpoints::tests::request,
    test_world::{network, World},
    *,
};

#[test]
fn public_planner_links_local_paths_through_world_vertices() {
    let mut world = lots();
    world.enabled = true;
    world.grid = Some(WorldGrid::default());
    world
        .legs
        .borrow_mut()
        .extend([answer(&[1., 4.]), answer(&[10., 13.]), answer(&[11., 13.])]);
    let start = StartRecord {
        x: 1.,
        index: 53,
        ..Default::default()
    };
    let goal = GoalRecord {
        x: 13.,
        index: 72,
        weight: 2.,
        ..Default::default()
    };
    let call = PlanCall {
        flags: 0x0100_0000,
        ..request(&start, std::slice::from_ref(&goal))
    };
    let (mut a, mut b) = (0, 0);
    let result = plan_path(&world, &call, &mut a, &mut b, PlanOutput::Plan).unwrap();
    assert_eq!(result.status, 0);
    let nodes = result.plan.unwrap().nodes;
    assert_eq!(
        nodes
            .iter()
            .map(|n| (n.kind, n.position[0]))
            .collect::<Vec<_>>(),
        [(0, 1.), (9, 4.), (0, 4.), (0, 11.), (8, 11.), (0, 13.)]
    );
    assert_eq!(*world.analyzed.borrow(), [(call.flags, call.mode)]);
    assert_eq!(*world.processed.borrow(), [(53, 72, true)]);
    assert_eq!((a, b), (0, 0));
}

#[test]
fn a_world_rejection_survives_a_successful_graph_search() {
    let mut world = network(&[([8, 0], 0x44, &[(1, 3)]), ([24, 0], 4, &[])]);
    world.enabled = true;
    world.grid = Some(WorldGrid::default());
    world.keys = vec![([-30., 0.], [0, 0]), ([-10., 0.], [0, 1])];
    world.reject_processed = true;
    let start = StartRecord {
        x: -30.,
        ..Default::default()
    };
    let goal = GoalRecord {
        x: -10.,
        ..Default::default()
    };
    let call = request(&start, std::slice::from_ref(&goal));
    let result = plan_path(&world, &call, &mut 0, &mut 0, PlanOutput::Plan).unwrap();
    assert_eq!(result.status, 7);
    assert_eq!(world.analyzed.borrow().len(), 1);
    assert_eq!(world.processed.borrow().len(), 1);
}

#[test]
fn direct_routes_report_the_selected_indices_without_street_processing() {
    let world = World {
        world_clear: true,
        enabled: true,
        ..Default::default()
    };
    let start = StartRecord {
        x: -2.,
        index: 45,
        ..Default::default()
    };
    let goals = [-12., -3.].map(|x| GoalRecord {
        x,
        index: 9,
        ..Default::default()
    });
    let call = PlanCall {
        goal: goal_point(goals[1]),
        ..request(&start, &goals)
    };
    let (mut a, mut b) = (1, 0);
    let result = plan_path(&world, &call, &mut a, &mut b, PlanOutput::Plan).unwrap();
    assert_eq!(result.status, 0);
    assert_eq!((a, b), (0, 1));
    assert_eq!(result.plan.unwrap().nodes.len(), 2);
    assert!(world.analyzed.borrow().is_empty());
}

#[test]
fn obstacle_pass_returns_the_first_world_refusal_without_a_partial_plan() {
    let mut world = network(&[([0, 0], 4, &[]), ([16, 0], 4, &[])]);
    world.keys = vec![([-40., 0.], [0, 0]), ([-5., 0.], [0, 1])];
    world.enabled = true;
    world.forbidden = vec![[-2., 0.]];
    let start = StartRecord {
        x: -40.,
        ..Default::default()
    };
    let goal = GoalRecord {
        x: -5.,
        ..Default::default()
    };
    let call = PlanCall {
        flags: 0x1f,
        ..request(&start, std::slice::from_ref(&goal))
    };
    let answer = plan_path(&world, &call, &mut 0, &mut 0, PlanOutput::Obstacles).unwrap();
    assert_eq!(answer.status, 5);
    assert!(answer.plan.is_none());
    assert_eq!(answer.obstacles.unwrap()[0].kind, 8);
}
