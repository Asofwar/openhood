use super::*;
use crate::route_search::world_lot::tests::lot_package;
use oh_world::native_objects::NativeObjects;

#[derive(Default)]
struct World {
    minimum: f32,
    incline: f32,
    restricted: Option<f32>,
    missing: Option<f32>,
}

impl StrollerWorld for World {
    fn stroller_restricted(&self, node: &PlanNode) -> Result<bool, Unsupported> {
        let x = Some(node.position[0]);
        (x != self.missing)
            .then_some(x == self.restricted)
            .ok_or(Unsupported)
    }

    fn stroller_height(&self, node: &PlanNode) -> Result<f32, Unsupported> {
        (Some(node.position[0]) != self.missing)
            .then_some(node.height)
            .ok_or(Unsupported)
    }

    fn stroller_limits(&self) -> Result<(f32, f32), Unsupported> {
        Ok((self.minimum, self.incline))
    }
}

fn node(x: f32) -> PlanNode {
    PlanNode {
        position: [x, 0., 0.],
        height: 0.,
        ..PlanNode::default()
    }
}

fn goal() -> GoalRecord {
    GoalRecord {
        facing: [1., 0.],
        ..GoalRecord::default()
    }
}

fn blocked(nodes: &[PlanNode]) -> Vec<usize> {
    nodes
        .iter()
        .enumerate()
        .filter_map(|(i, n)| (n.flags & 0x40 != 0).then_some(i))
        .collect()
}

#[test]
fn prep_selects_kinds_by_data_and_also_checks_the_goal_room() {
    let mut nodes: Vec<_> = [(1, 0), (2, 7), (4, 9), (4, 1), (1, 1), (3, 0), (7, 0)]
        .into_iter()
        .enumerate()
        .map(|(i, (kind, data))| PlanNode {
            kind,
            data,
            ..node(i as f32)
        })
        .collect();
    nodes[1].flags = 0x200;
    let world = World {
        missing: Some(1.),
        restricted: Some(6.),
        ..World::default()
    };
    assert_eq!(prepare(&world, &mut nodes, &goal()), Ok(true));
    assert_eq!(blocked(&nodes), [0, 1, 2, 4, 6]);
    assert_eq!(nodes[1].flags, 0x240);
}

#[test]
fn room_and_height_queries_use_the_saved_world() {
    let objects = NativeObjects::from_saved([]).unwrap();
    let package = lot_package(0., [7, 0]);
    let mut world =
        SavedSearchWorld::new(&objects, &package, [0x77], None, &|_, _| Some(4.)).unwrap();
    let mut point = node(0.5);
    point.position[2] = 0.25;
    assert_eq!(world.stroller_restricted(&point), Ok(true));
    point.position[0] += 1.;
    assert_eq!(world.stroller_restricted(&point), Ok(false));
    point.level = -1;
    assert_eq!(world.stroller_restricted(&point), Ok(true));
    point.position[0] = -1.;
    assert_eq!(world.stroller_restricted(&point), Ok(false));

    world.candidate.sources.ponds = Some(&[]);
    world.candidate.sources.bridge_layer = Some(true);
    world.candidate.sources.bridges =
        Some(&|_, _| Ok(Some([[2., 6., 10.], [10., 9., 10.], [18., 6., 10.]])));
    let mut bridge = node(10.);
    bridge.position[2] = 10.;
    assert_eq!(world.stroller_height(&bridge), Ok(9.));
    for water in [0x200, 0x400, 0x600] {
        bridge.flags = water;
        assert_eq!(world.stroller_height(&bridge), Ok(4.));
    }
}

#[test]
fn short_reversals_need_more_than_ten_steps_before_densification() {
    for half in [5, 6] {
        let mut nodes: Vec<_> = (0..=half)
            .chain((0..half).rev())
            .map(|x| node(x as f32 * 0.125))
            .collect();
        nodes.push(node(-0.125));
        // Neutral facing isolates the group limit from the final turn at the goal.
        prepare(&World::default(), &mut nodes, &GoalRecord::default()).unwrap();
        let expected = if half == 6 {
            (1..12).collect()
        } else {
            Vec::new()
        };
        assert_eq!(blocked(&nodes), expected);
    }
}

#[test]
fn goal_facing_marks_the_boundary_only_on_the_second_pass() {
    let mut nodes = vec![node(0.), node(0.25), node(0.5), node(0.75)];
    let reverse = GoalRecord {
        facing: [-1., 0.],
        ..goal()
    };
    let mut prepared = nodes.clone();
    prepare(&World::default(), &mut prepared, &reverse).unwrap();
    assert_eq!(blocked(&prepared), [1, 2]);
    finish(&World::default(), &mut nodes, 0x4000, &reverse).unwrap();
    assert_eq!(blocked(&nodes), [1, 2, 3]);
}

#[test]
fn begin_as_stroller_suppresses_the_initial_turn_check() {
    let mut nodes = vec![node(0.), node(0.25), node(0.25), node(0.5)];
    nodes[2].position[2] = 0.25;
    let mut begun = nodes.clone();
    finish(&World::default(), &mut begun, 0x6000, &goal()).unwrap();
    assert!(blocked(&begun).is_empty());
    finish(&World::default(), &mut nodes, 0x4000, &goal()).unwrap();
    assert_eq!(blocked(&nodes), [1, 2]);
}

#[test]
fn slope_uses_both_surface_samples_and_ignores_tiny_horizontal_steps() {
    let world = World {
        incline: 0.5,
        ..World::default()
    };
    let mut nodes: Vec<_> = [(0., 0.), (1., 0.5), (2., -0.5), (2.00005, 7.), (3., 7.)]
        .into_iter()
        .map(|(x, height)| PlanNode { height, ..node(x) })
        .collect();
    finish(&world, &mut nodes, 0x6000, &goal()).unwrap();
    assert_eq!(blocked(&nodes), [1]);
}

#[test]
fn minimum_length_excludes_the_closing_edge_and_keeps_equality() {
    for (minimum, reject) in [(3.9, false), (4., false), (4.1, true)] {
        let world = World {
            minimum,
            ..World::default()
        };
        let mut nodes = vec![node(0.), node(2.), node(4.), node(8.)];
        nodes[3].kind = 7;
        finish(&world, &mut nodes, 0x6000, &goal()).unwrap();
        assert_eq!(
            blocked(&nodes),
            if reject { vec![0, 1, 2, 3] } else { vec![] }
        );
    }
}

#[test]
fn leaving_a_portal_keeps_a_walking_copy_at_the_stroller_boundary() {
    let mut nodes = vec![node(0.), node(4.), node(5.), node(6.), node(8.)];
    nodes[1].kind = 3;
    nodes[1].flags = 0x48;
    nodes[2].flags = 0x49;
    nodes[3].kind = 10;
    nodes[3].flags = 0x20;
    nodes[3].object = 238;
    let marker = nodes[3];
    finish(&World::default(), &mut nodes, 0x6000, &goal()).unwrap();
    assert_eq!(nodes.len(), 6);
    assert_eq!(
        nodes[3],
        PlanNode {
            flags: 0x49,
            ..marker
        }
    );
    assert_eq!(nodes[4], marker);
}

#[test]
fn walking_tail_uses_three_dimensions_and_carries_the_next_kind_at_an_exit() {
    let mut nodes = vec![node(0.), node(3.)];
    nodes[0].kind = 3;
    nodes[0].object = 23;
    nodes[1].kind = 7;
    nodes[1].position[1] = 4.;
    finish(&World::default(), &mut nodes, 0x2000, &goal()).unwrap();
    assert_eq!(nodes.len(), 3);
    assert_eq!(
        nodes[1],
        PlanNode {
            position: [2.25, 3., 0.],
            flags: 0x40,
            kind: 7,
            ..nodes[0]
        }
    );
    assert_eq!(blocked(&nodes), [1]);
}

#[test]
fn walking_tail_stops_at_an_exit_and_accumulates_a_whole_threshold_step() {
    let mut nodes = vec![node(0.), node(2.), node(3.25)];
    let mut exit = nodes.clone();
    exit[1].kind = 3;
    let before = exit.clone();
    finish(&World::default(), &mut exit, 0x2000, &goal()).unwrap();
    assert_eq!(exit, before);
    finish(&World::default(), &mut nodes, 0x2000, &goal()).unwrap();
    assert_eq!(nodes.len(), 4);
    assert_eq!(nodes[1].position, nodes[2].position);
    assert_eq!(blocked(&nodes), [1, 2]);
}

#[test]
fn a_repeated_point_retains_the_previous_tangent_or_starts_at_zero() {
    let mut repeated = vec![node(0.), node(0.25), node(0.25), node(0.5)];
    finish(&World::default(), &mut repeated, 0x4000, &goal()).unwrap();
    assert!(blocked(&repeated).is_empty());
    let mut initial = vec![node(0.), node(0.), node(0.25), node(0.5)];
    finish(&World::default(), &mut initial, 0x4000, &goal()).unwrap();
    assert_eq!(blocked(&initial), [1, 2]);
}

#[test]
fn equal_length_carries_the_anchor_and_sum_across_a_boundary() {
    let mut nodes = vec![node(0.), node(2.), node(3.), node(4.), node(5.)];
    nodes[2].kind = 7;
    nodes[4].kind = 7;
    check_lengths(&mut nodes, 2.);
    assert!(blocked(&nodes).is_empty());
}

#[test]
fn an_isolated_goal_still_checks_the_room_and_an_empty_plan_is_invalid() {
    let world = World {
        restricted: Some(1.),
        ..World::default()
    };
    let mut nodes = vec![node(1.)];
    assert_eq!(prepare(&world, &mut nodes, &goal()), Ok(true));
    assert_eq!(finish(&world, &mut nodes, 0, &goal()), Ok(true));
    assert_eq!(blocked(&nodes), [0]);
    nodes.clear();
    assert_eq!(prepare(&world, &mut nodes, &goal()), Err(Unsupported));
    assert_eq!(finish(&world, &mut nodes, 0, &goal()), Err(Unsupported));
}

#[test]
fn missing_world_data_is_not_a_successful_short_circuit() {
    let world = World {
        missing: Some(1.),
        ..World::default()
    };
    let mut nodes = vec![node(0.), node(1.)];
    assert_eq!(prepare(&world, &mut nodes, &goal()), Err(Unsupported));
    assert_eq!(
        finish(&world, &mut nodes, 0x6000, &goal()),
        Err(Unsupported)
    );
}
