use super::*;
use crate::route_search::{planner::job::PlanParams, world_lot::tests::lot_package};

const PARAMS: PlanParams = PlanParams {
    path_type: 2,
    follower: 64,
    water: [0.0; 3],
    pedestrian: true,
    option_1000: false,
};

fn call() -> PlanCall<'static> {
    PlanCall {
        params: &PARAMS,
        starts: &[],
        goals: &[],
        goal: PlanPoint::default(),
        weight: 0.3,
        flags: 0x200,
        mode: 3,
    }
}

fn vertex(point: [u8; 2], usage: u16) -> Node {
    Node {
        point,
        usage,
        tile: [0, 0],
        edges: Vec::new(),
    }
}

struct World {
    cells: [([f32; 2], u8); 3],
    lot: LotView,
    graph: Graph,
    status: u32,
    length: usize,
}

impl World {
    fn new() -> Self {
        Self {
            cells: [([-2.0, 1.0], 0), ([1.0, 1.0], 1), ([4.0, 1.0], 1)],
            lot: LotView::read(&lot_package(0.0, [0, 0]), 0x77).unwrap(),
            graph: Graph {
                dimensions: [1, 1],
                nodes: vec![vertex([0, 8], 21), vertex([16, 8], 21)],
            },
            status: 0,
            length: 3,
        }
    }
}

impl LotEntryWorld for World {
    fn entry_cell(&self, cell: u32) -> Result<([f32; 2], u8), Unsupported> {
        self.cells.get(cell as usize).copied().ok_or(Unsupported)
    }

    fn entry_lot(&self, [x, z]: [f32; 2]) -> Result<Option<&LotView>, Unsupported> {
        Ok(self
            .lot
            .contains(self.lot.local([x, 0.0, z]))
            .then_some(&self.lot))
    }

    fn entry_graph(&self) -> Result<&Graph, Unsupported> {
        Ok(&self.graph)
    }

    fn entry_keys(&self, lot: u64, path_type: u32) -> Result<Vec<Waypoint>, Unsupported> {
        assert_eq!((lot, path_type), (self.lot.id, PARAMS.path_type));
        // A lot can name a vertex that its tile does not have.
        Ok((0..=self.graph.nodes.len() as u16)
            .map(|i| [0, i])
            .collect())
    }

    fn entry_plan(
        &self,
        lot: u64,
        inner: &PlanCall<'_>,
        output: PlanOutput,
    ) -> Result<PlanAnswer<PathPlan>, Unsupported> {
        let [start] = inner.starts else {
            panic!("expected one start")
        };
        let [goal] = inner.goals else {
            panic!("expected one goal")
        };
        assert_eq!(lot, self.lot.id);
        assert_eq!(inner.params, &PARAMS);
        assert_eq!(
            (inner.flags, inner.mode, inner.weight),
            (call().flags, call().mode, 1.0)
        );
        let level = i32::from(self.lot.special);
        assert_eq!(
            *start,
            StartRecord {
                x: start.x,
                z: 1.0,
                level,
                ..StartRecord::default()
            }
        );
        assert_eq!(
            *goal,
            GoalRecord {
                x: goal.x,
                z: 1.0,
                level,
                weight: 1.0,
                ..GoalRecord::default()
            }
        );
        assert_eq!(
            inner.goal,
            PlanPoint {
                x: goal.x,
                z: goal.z,
                level
            }
        );
        let nodes = [start.x, 1.0, goal.x]
            .into_iter()
            .enumerate()
            .take(self.length)
            .map(|(i, x)| PlanNode {
                position: [x, 7.0, 1.0],
                kind: 3,
                object: 90 + i as u64,
                data: 40 + i as u32,
                ..PlanNode::default()
            })
            .collect();
        Ok(PlanAnswer {
            status: self.status,
            plan: Some(PathPlan { nodes }),
            obstacles: matches!(output, PlanOutput::Obstacles).then(|| {
                vec![PathObstacle {
                    object: lot,
                    ..PathObstacle::default()
                }]
            }),
        })
    }
}

#[test]
fn waypoint_uses_a_local_vertex_index_and_does_not_spill_into_the_next_tile() {
    let graph = Graph {
        dimensions: [4, 2],
        nodes: vec![
            vertex([0, 0], 21),
            Node {
                tile: [3, 0],
                ..vertex([1, 1], 21)
            },
            Node {
                tile: [1, 1],
                ..vertex([2, 2], 21)
            },
            Node {
                tile: [1, 1],
                ..vertex([10, 15], 21)
            },
        ],
    };
    assert_eq!(
        waypoint_xz(waypoint(&graph, [5, 1]).unwrap()),
        [33.25, 33.875]
    );
    for key in [[0, 1], [2, 0], [3, 1], [5, 2], [8, 0]] {
        assert!(waypoint(&graph, key).is_err());
    }
}

#[test]
fn world_nodes_prefer_the_first_endpoint_and_test_both_components() {
    let mut world = World::new();
    world.cells[1].1 = 2;
    let mut plan = PathPlan::default();
    let ends = [[3.0, 4.0], [5.0, 6.0]];
    assert_eq!(
        append(&world, &call(), &[], ends, &mut plan, None, None),
        Ok(true)
    );
    assert_eq!(
        append(&world, &call(), &[1], ends, &mut plan, None, None),
        Ok(true)
    );
    let ends = [[-f32::EPSILON, 4.0], [5.0, f32::EPSILON]];
    assert_eq!(
        append(&world, &call(), &[0, 1, 2], ends, &mut plan, None, None),
        Ok(true)
    );
    assert_eq!(plan.nodes.len(), 4);
    for (node, [x, z]) in plan
        .nodes
        .iter()
        .zip([[3.0, 4.0], [-2.0, 1.0], [1.0, 1.0], [4.0, 1.0]])
    {
        assert_eq!(
            *node,
            PlanNode {
                position: [x, -100.0, z],
                data: 20,
                ..PlanNode::default()
            }
        );
    }
}

#[test]
fn direction_can_outweigh_distance_and_equal_cost_keeps_the_first_portal() {
    let mut world = World::new();
    world.graph.nodes = vec![
        vertex([8, 8], 21),   // No direction from the origin of the run.
        vertex([8, 9], 21),   // Near, but perpendicular to the run.
        vertex([24, 12], 21), // The two forward portals are symmetric.
        vertex([24, 4], 21),
    ];
    let pick = |world: &World| {
        boundary(
            world,
            world.lot.id,
            PARAMS.path_type,
            [1.0, 1.0],
            [5.0, 1.0],
        )
    };
    assert_eq!(pick(&world), Ok(Some([3.0, 1.5])));
    world.graph.nodes.swap(2, 3);
    assert_eq!(pick(&world), Ok(Some([3.0, 0.5])));
}

#[test]
fn runs_are_replaced_by_the_inset_portal_walk_in_both_directions() {
    let world = World::new();
    let mut plan = PathPlan::default();
    let mut lots = vec![1];
    let result = append(
        &world,
        &call(),
        &[0, 1, 2, 1, 0],
        [[0.0; 2]; 2],
        &mut plan,
        Some(&mut lots),
        None,
    );
    assert_eq!(result, Ok(true));
    assert_eq!(lots, [1, 0x77, 0x77]);
    assert_eq!(
        plan.nodes.iter().map(|n| n.kind).collect::<Vec<_>>(),
        [0, 8, 3, 9, 0, 8, 3, 9, 0]
    );
    assert_eq!(
        plan.nodes.iter().map(|n| n.position[0]).collect::<Vec<_>>(),
        [-2.0, 0.05, 1.0, 1.95, 4.0, 1.95, 1.0, 0.05, -2.0]
    );
    assert_eq!(
        (plan.nodes[1].data, plan.nodes[2].data, plan.nodes[3].data),
        (40, 41, 42)
    );
    assert_eq!((plan.nodes[1].object, plan.nodes[3].object), (90, 92));
}

#[test]
fn final_cell_uses_goal_for_membership_but_its_center_for_direction() {
    let mut world = World::new();
    world.lot.special = true;
    let mut plan = PathPlan::default();
    let ends = [[0.0; 2], [1.5, 1.0]];
    assert_eq!(
        append(&world, &call(), &[0, 1, 2], ends, &mut plan, None, None),
        Ok(true)
    );
    assert_eq!(
        plan.nodes
            .iter()
            .map(|n| (n.kind, n.data))
            .collect::<Vec<_>>(),
        [(0, 20), (8, 20), (3, 41), (9, 20)]
    );
}

#[test]
fn no_usable_vertex_fails_but_identical_entry_and_exit_skip_the_walk() {
    let mut world = World::new();
    world.graph.nodes[0].usage = 0x95;
    world.graph.nodes[1].usage = 0x16;
    let mut plan = PathPlan::default();
    let ends = [[0.0; 2]; 2];
    assert_eq!(
        append(&world, &call(), &[0, 1, 2], ends, &mut plan, None, None),
        Ok(false)
    );
    assert_eq!(plan.nodes.len(), 1);
    world.graph.nodes[1].usage = 0x75;
    world.status = 5;
    assert_eq!(
        append(&world, &call(), &[0, 1, 2], ends, &mut plan, None, None),
        Ok(true)
    );
    assert_eq!(plan.nodes.len(), 3);
}

#[test]
fn failed_and_short_walks_keep_obstacles_but_no_partial_lot_nodes() {
    let mut world = World::new();
    for (status, length) in [(5, 3), (0, 1), (0, 0)] {
        world.status = status;
        world.length = length;
        let mut plan = PathPlan::default();
        let mut lots = Vec::new();
        let mut obstacles = vec![PathObstacle::default()];
        assert_eq!(
            append(
                &world,
                &call(),
                &[0, 1, 2],
                [[0.0; 2]; 2],
                &mut plan,
                Some(&mut lots),
                Some(&mut obstacles)
            ),
            Ok(false)
        );
        assert_eq!(plan.nodes.len(), 1);
        assert_eq!(lots, [0x77]);
        assert_eq!(obstacles.len(), 2);
        assert_eq!(obstacles[1].object, 0x77);
    }
}

#[test]
fn undefined_directions_and_missing_cells_do_not_invent_a_point() {
    let world = World::new();
    for cells in [&[1][..], &[3]] {
        assert_eq!(
            append(
                &world,
                &call(),
                cells,
                [[0.0; 2]; 2],
                &mut PathPlan::default(),
                None,
                None
            ),
            Err(Unsupported)
        );
    }
}
