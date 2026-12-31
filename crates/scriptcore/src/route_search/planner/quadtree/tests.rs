use super::{
    plain::{flood, neighbors, search},
    *,
};

struct Floor {
    bounds: [f32; 3],
    cells: Vec<Cell>,
}

impl CellWorld for Floor {
    fn cell(
        &self,
        point: NodePoint,
        cache: &PortalCheckCache,
    ) -> Result<Option<Cell>, Unsupported> {
        self.tree_cell(point, cache)
    }

    fn root(&self, level: i32) -> Option<[f32; 3]> {
        (level == self.cells.first()?.level).then_some(self.bounds)
    }

    fn tree_cell(
        &self,
        point: NodePoint,
        _: &PortalCheckCache,
    ) -> Result<Option<Cell>, Unsupported> {
        Ok(self.cells.iter().copied().find(|cell| {
            let half = cell.size * 0.5;
            cell.level == point.level
                && (cell.x - half..cell.x + half).contains(&point.x)
                && (cell.z - half..cell.z + half).contains(&point.z)
        }))
    }
}

fn square(x: f32, z: f32, size: f32) -> Cell {
    Cell {
        x,
        z,
        size,
        level: 1,
        cost: 1.0,
        ..Cell::default()
    }
}

#[test]
fn follows_fine_leaves_in_descending_order_and_omits_corner_contacts() {
    let center = square(1.0, 1.0, 2.0);
    let mut floor = Floor {
        bounds: [-2.0, -2.0, 8.0],
        cells: vec![center],
    };
    for z in -1..=2 {
        for x in -1..=2 {
            if !(0..2).contains(&x) || !(0..2).contains(&z) {
                floor
                    .cells
                    .push(square(x as f32 + 0.5, z as f32 + 0.5, 1.0));
            }
        }
    }
    let mut out = vec![center];
    neighbors(&floor, &PortalCheckCache::default(), center, &mut out).unwrap();
    let centers: Vec<_> = out.iter().map(|c| (c.x, c.z)).collect();
    assert_eq!(
        centers,
        [
            (1.5, -0.5),
            (0.5, -0.5),
            (2.5, 1.5),
            (2.5, 0.5),
            (1.5, 2.5),
            (0.5, 2.5),
            (-0.5, 1.5),
            (-0.5, 0.5),
        ]
    );
}

#[test]
fn mirrors_across_the_root_and_visits_a_larger_neighbor_once_per_side() {
    let small = square(-1.5, -1.5, 1.0);
    let right = square(1.0, -1.0, 2.0);
    let bottom = square(-1.0, 1.0, 2.0);
    let near_x = square(-0.5, -1.5, 1.0);
    let near_z = square(-1.5, -0.5, 1.0);
    let floor = Floor {
        bounds: [-2.0, -2.0, 4.0],
        cells: vec![small, right, bottom, near_x, near_z],
    };
    let mut out = Vec::new();
    neighbors(&floor, &PortalCheckCache::default(), small, &mut out).unwrap();
    assert_eq!(out, [bottom, near_x, near_z, right]);
    let root = square(0.0, 0.0, 4.0);
    neighbors(&floor, &PortalCheckCache::default(), root, &mut out).unwrap();
    assert!(out.is_empty());
}

#[test]
fn opposite_sides_in_a_two_by_two_tree_revisit_the_same_neighbor() {
    let a = square(0.5, 0.5, 1.0);
    let b = square(1.5, 0.5, 1.0);
    let c = square(0.5, 1.5, 1.0);
    let d = square(1.5, 1.5, 1.0);
    let floor = Floor {
        bounds: [0.0, 0.0, 2.0],
        cells: vec![a, b, c, d],
    };
    let mut out = Vec::new();
    neighbors(&floor, &PortalCheckCache::default(), d, &mut out).unwrap();
    assert_eq!(out, [b, c, b, c]);
}

#[test]
fn a_gap_in_the_tree_is_reported_to_the_caller() {
    let center = square(1.0, 1.0, 2.0);
    let floor = Floor {
        bounds: [0.0, 0.0, 4.0],
        cells: vec![center],
    };
    let mut out = Vec::new();
    assert!(neighbors(&floor, &PortalCheckCache::default(), center, &mut out).is_err());
}

#[test]
fn a_relocated_start_projects_to_its_cell_and_pays_for_the_gap() {
    let cell = Cell {
        cost: 2.0,
        ..square(1.0, 1.0, 2.0)
    };
    let step = cost::enter([-3.0, 6.0], cell);
    assert_eq!(step.point, [0.0, 2.0]);
    assert_eq!(step.cost, 10.0);
    assert_eq!(cost::enter([1.0, 0.25], cell).cost, 0.0);
}

#[test]
fn a_crossing_splits_the_step_between_cells_and_charges_the_class_penalty_once() {
    let source = square(-1.0, 1.0, 2.0);
    let target = Cell {
        class: 13,
        cost: 3.0,
        ..square(1.0, 1.0, 2.0)
    };
    let cross =
        |source, flags| cost::cross([-0.99, 0.5], source, target, [2.0, 0.5], flags).unwrap();
    let step = cross(source, 0);
    assert_eq!(step.point, [0.01, 0.5]);
    assert_eq!(step.cost, f64::from(1.02_f32));
    assert_eq!(cross(source, 0x20).cost, f64::from(51.02_f32));
    assert_eq!(
        cross(
            Cell {
                class: 13,
                ..source
            },
            0x20
        )
        .cost,
        step.cost
    );
}

#[test]
fn crossing_aims_at_the_focus_with_margins_on_both_sides() {
    let source = square(1.0, -1.0, 2.0);
    let target = square(1.5, 0.5, 1.0);
    let enter = |focus| {
        cost::cross([1.0, -0.99], source, target, focus, 0)
            .unwrap()
            .point
    };
    assert_eq!(enter([2.0, 1.01]), [1.5, 0.01]);
    assert_eq!(enter([10.0, 1.01]), [1.99, 0.01]);
    assert_eq!(enter([-1.0, 1.01]), [1.01, 0.01]);
    // The focus is behind the boundary. Use its lateral coordinate directly.
    assert_eq!(enter([1.75, -2.0]), [1.75, 0.01]);
}

#[test]
fn tunnel_locks_are_directional_and_a_closed_cost_blocks_both_directions() {
    let left = square(-1.0, 1.0, 2.0);
    let right = Cell {
        lock: true,
        ..square(1.0, 1.0, 2.0)
    };
    let pass = |a: Cell, b: Cell| cost::cross([a.x, a.z], a, b, [b.x, b.z], 0).is_some();
    assert!(!pass(left, right));
    assert!(pass(right, left));
    assert!(pass(
        Cell {
            tunnel: true,
            ..left
        },
        right
    ));
    let closed = Cell {
        cost: f32::MAX,
        ..left
    };
    assert!(!pass(right, closed));
    assert!(!pass(closed, left));
}

fn point(x: f32, z: f32) -> NodePoint {
    NodePoint { x, z, level: 1 }
}

fn start(point: NodePoint) -> CellStart {
    CellStart {
        point,
        probe: point,
    }
}

fn goal(point: NodePoint, size: f32) -> PortalGoal {
    PortalGoal {
        point,
        index: 99,
        size,
        ..PortalGoal::default()
    }
}

fn corridor() -> Floor {
    let cells = (0..16)
        .map(|index| {
            let mut cell = square((index % 4) as f32 + 0.5, (index / 4) as f32 + 0.5, 1.0);
            if !matches!(index, 5 | 6 | 15) {
                cell.class = 9;
                cell.cost = f32::MAX;
            }
            cell
        })
        .collect();
    Floor {
        bounds: [0.0, 0.0, 4.0],
        cells,
    }
}

#[test]
fn the_supporting_cell_survives_even_when_it_coincides_with_the_start() {
    let floor = Floor {
        bounds: [0.0, 0.0, 2.0],
        cells: vec![Cell {
            cost: 2.0,
            ..square(1.0, 1.0, 2.0)
        }],
    };
    let origin = point(0.25, 0.25);
    let end = point(1.25, 0.25);
    let cache = PortalCheckCache::default();
    let (index, path) = search(
        &floor,
        &cache,
        &[start(origin)],
        end,
        1.0,
        &[goal(end, 1.0)],
        None,
    )
    .unwrap()
    .unwrap();
    assert_eq!(index, 0);
    let node = |x, cost, kind| PlanNode {
        position: [x, -100.0, 0.25],
        level: 1,
        cost,
        kind,
        ..PlanNode::default()
    };
    assert_eq!(
        path,
        [node(0.25, 0.0, 6), node(0.25, 0.0, 0), node(1.25, 2.0, 7)]
    );
}

#[test]
fn output_levels_round_trip_through_the_signed_four_bit_floor_slot() {
    let mut cell = square(1.0, 1.0, 2.0);
    cell.level = 12;
    let floor = Floor {
        bounds: [0.0, 0.0, 2.0],
        cells: vec![cell],
    };
    let cache = PortalCheckCache::default();
    let end = NodePoint {
        level: 12,
        ..point(1.0, 1.0)
    };
    let (_, path) = search(
        &floor,
        &cache,
        &[start(end)],
        end,
        1.0,
        &[goal(end, 1.0)],
        None,
    )
    .unwrap()
    .unwrap();
    assert_eq!(
        path.iter().map(|node| node.level).collect::<Vec<_>>(),
        [-4; 3]
    );
}

#[test]
fn a_probe_keeps_the_origin_and_skipped_goals_do_not_renumber_later_ones() {
    let floor = corridor();
    let cache = PortalCheckCache::default();
    let start = CellStart {
        point: point(-0.5, 1.5),
        probe: point(1.5, 1.5),
    };
    let end = point(2.75, 1.5);
    let goals = [goal(point(0.5, 0.5), 5.0), goal(end, 2.0)];
    let mut cells = vec![floor.cells[0]];
    let (index, path) = search(&floor, &cache, &[start], end, 2.0, &goals, Some(&mut cells))
        .unwrap()
        .unwrap();
    assert_eq!(index, 1);
    assert_eq!(
        path.iter()
            .map(|n| (n.position[0], n.cost))
            .collect::<Vec<_>>(),
        [(-0.5, 0.0), (1.0, 1.5), (2.01, 2.51), (2.75, 3.25)]
    );
    assert_eq!(cells, [floor.cells[5], floor.cells[6]]);
    assert!(search(
        &floor,
        &cache,
        &[start],
        end,
        2.0,
        &goals[..1],
        Some(&mut cells)
    )
    .unwrap()
    .is_none());
    assert!(cells.is_empty());
}

#[test]
fn the_first_weight_match_stops_the_search_otherwise_the_best_weight_wins() {
    let floor = corridor();
    let cache = PortalCheckCache::default();
    let origin = point(1.5, 1.5);
    let near = point(1.75, 1.5);
    let far = point(2.75, 1.5);
    let goals = [goal(near, 1.0), goal(far, 4.0)];
    let selected = |weight| {
        search(&floor, &cache, &[start(origin)], near, weight, &goals, None)
            .unwrap()
            .unwrap()
            .0
    };
    assert_eq!(selected(1.0 + 1.0 / 65536.0), 0);
    assert_eq!(selected(1.0 + 2.0 / 65536.0), 1);
    assert_eq!(selected(4.0), 1);
}

#[test]
fn tied_goal_nodes_leave_the_queue_in_reverse_attachment_order() {
    let cache = PortalCheckCache::default();
    let end = point(1.75, 1.5);
    let goals = [goal(end, 1.0); 2];
    let (index, _) = search(
        &corridor(),
        &cache,
        &[start(point(1.25, 1.5))],
        end,
        4.0,
        &goals,
        None,
    )
    .unwrap()
    .unwrap();
    assert_eq!(index, 1);
}

#[test]
fn a_flood_collects_reachable_ordinals_including_duplicates() {
    let floor = corridor();
    let cache = PortalCheckCache::default();
    let origin = point(1.5, 1.5);
    let goals = [
        goal(point(0.5, 0.5), 1.0),
        goal(origin, 1.0),
        goal(point(2.5, 1.5), 3.0),
        goal(point(2.5, 1.5), 3.0),
        goal(point(3.5, 3.5), 5.0),
    ];
    let reached = flood(&floor, &cache, &[start(origin)], &goals)
        .unwrap()
        .unwrap();
    assert_eq!(reached, BTreeSet::from([1, 2, 3]));
    assert!(flood(&floor, &cache, &[], &goals).unwrap().is_none());
    assert!(flood(&floor, &cache, &[start(origin)], &goals[..1])
        .unwrap()
        .is_none());
    assert!(search(
        &floor,
        &cache,
        &[start(origin)],
        goals[4].point,
        5.0,
        &goals[4..],
        None,
    )
    .unwrap()
    .is_none());
}

#[test]
fn incomplete_geometry_propagates_out_of_the_search_and_the_flood() {
    let cache = PortalCheckCache::default();
    let mut floor = corridor();
    floor.cells.remove(1);
    let starts = [start(point(1.5, 1.5))];
    let end = point(2.5, 1.5);
    let goals = [goal(end, 1.0)];
    let mut cells = vec![floor.cells[0]];
    assert!(search(&floor, &cache, &starts, end, 1.0, &goals, Some(&mut cells)).is_err());
    assert!(cells.is_empty());
    assert!(flood(&floor, &cache, &starts, &goals).is_err());
}

#[test]
fn repricing_uses_the_old_location_then_moves_the_waypoint_without_reopening() {
    let mut frontier = Frontier::new(Some([10.0, 1.0]));
    let cell = 3;
    let entry = |x, cost| Step {
        point: [x, 1.0],
        cost,
    };
    frontier.visit(Kind::Cell, cell, None, entry(3.0, 5.0));
    frontier.visit(Kind::Cell, cell, None, entry(1.0, 4.0));
    let handle = frontier.open.peek().unwrap();
    assert_eq!(frontier.nodes[handle].point, [1.0, 1.0]);
    assert_eq!(frontier.nodes[handle].estimate, 11.0);
    frontier.open.pop_head();
    frontier.close(handle);
    frontier.visit(Kind::Cell, cell, None, entry(2.0, 1.0));
    assert!(!frontier.open.has_nodes());
    assert_eq!(frontier.nodes[handle].travelled, 4.0);
}

#[test]
fn the_normal_budget_keeps_a_partial_flood_but_the_extended_budget_reaches_the_far_corner() {
    struct Grid;
    impl CellWorld for Grid {
        fn root(&self, _: i32) -> Option<[f32; 3]> {
            Some([0.0, 0.0, 256.0])
        }
        fn cell(&self, p: NodePoint, _: &PortalCheckCache) -> Result<Option<Cell>, Unsupported> {
            Ok(Some(square(p.x.floor() + 0.5, p.z.floor() + 0.5, 1.0)))
        }
        fn tree_cell(
            &self,
            p: NodePoint,
            cache: &PortalCheckCache,
        ) -> Result<Option<Cell>, Unsupported> {
            self.cell(p, cache)
        }
    }
    let mut cache = PortalCheckCache::default();
    let starts = [start(point(0.5, 0.5))];
    let goals = [goal(point(1.5, 0.5), 1.0), goal(point(255.5, 255.5), 1.0)];
    assert_eq!(
        flood(&Grid, &cache, &starts, &goals).unwrap(),
        Some(BTreeSet::from([0]))
    );
    cache.flags = 0x10_0000;
    assert_eq!(
        flood(&Grid, &cache, &starts, &goals).unwrap(),
        Some(BTreeSet::from([0, 1]))
    );
}
