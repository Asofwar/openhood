use super::super::{
    job::{GoalRecord, PlanParams, StartRecord},
    portal_state::{LOCKED, UNLOCKED},
    quadtree::CellStart,
};
use super::*;

mod passages;
use std::{cell::RefCell, collections::BTreeSet, sync::Arc};

/// Step, start and goal X, and the two areas of a failed attempt.
type Failed = (FailedStep, f32, f32, [u16; 2]);

#[derive(Default)]
struct Map {
    searches: RefCell<Vec<(NodePoint, NodePoint, u32)>>,
    block: bool,
    locked: bool,
    no_start: bool,
    wet: bool,
    fail_before: usize,
    failed: RefCell<Vec<Failed>>,
}

fn point(x: f32) -> NodePoint {
    NodePoint {
        x,
        z: 2.0,
        level: 0,
    }
}

fn goal(x: f32) -> GoalRecord {
    GoalRecord {
        x,
        z: 2.0,
        index: 24,
        weight: 1.0,
        ..GoalRecord::default()
    }
}

fn call(goals: &[GoalRecord]) -> PlanCall<'_> {
    PlanCall {
        params: &PlanParams {
            path_type: 0x100,
            follower: 41,
            water: [0.0; 3],
            pedestrian: true,
            option_1000: false,
        },
        starts: &[StartRecord {
            x: 1.0,
            z: 2.0,
            level: 0,
            facing: [0.0; 2],
            height: -999.0,
            reserved: 0.0,
            index: 52,
        }],
        goal: PlanPoint {
            x: goals.first().map_or(0.0, |g| g.x),
            z: 2.0,
            level: 0,
        },
        weight: 1.0,
        goals,
        flags: 0x40,
        mode: 0,
    }
}

fn lot() -> LotConnectivity {
    let mut lot = LotConnectivity {
        lot_id: 7,
        tunnels_built: true,
        ..LotConnectivity::default()
    };
    lot.resize_areas(4);
    for id in 1..=2 {
        let x = 2.0 * id as f32;
        let portal = Arc::new(PortalObject {
            id,
            owner: 100 + id,
            sides: [id as u16, id as u16 + 1],
            cost: x,
            extra: 77,
            tag: 17,
            ends: [point(x), point(x + 1.0)],
            ..PortalObject::default()
        });
        for &area in &portal.sides {
            lot.areas[usize::from(area)]
                .portals
                .push(Some(Arc::clone(&portal)));
            lot.areas[usize::from(area)].links.push(Vec::new());
        }
        lot.portal_list.push(portal);
    }
    lot
}

impl ConnectivityWorld for Map {
    fn build_tunnels(&self, _: &mut LotConnectivity) -> Result<bool, Unsupported> {
        panic!("links should refresh without rebuilding the lot")
    }
    fn reset_cell_search(&self, _: bool) {}
    fn connected(
        &self,
        _: &mut PortalCheckCache,
        _: u64,
        _: &PortalGoal,
        goals: &[PortalGoal],
    ) -> Result<Option<BTreeSet<u32>>, Unsupported> {
        Ok(Some(goals.iter().map(|p| p.index).collect()))
    }
}

impl ComponentWorld for Map {
    fn configure(&self, _: &mut PortalCheckCache) {}
    fn area(&self, p: NodePoint) -> Result<u16, Unsupported> {
        Ok(if p.x < 2.5 {
            1
        } else if p.x < 4.5 {
            2
        } else {
            3
        })
    }
    fn cell_class(&self, _: &PortalCheckCache, _: NodePoint) -> Result<Option<i8>, Unsupported> {
        Ok(Some(0))
    }
    fn has_tree(&self, _: i32) -> bool {
        true
    }
    fn query_state(
        &self,
        _: &mut PortalCheckCache,
        _: &PortalObject,
        _: bool,
    ) -> Result<u32, Unsupported> {
        Ok(if self.locked { LOCKED } else { UNLOCKED })
    }
    fn saved_class(&self, _: u64, _: i32) -> Result<Option<i8>, Unsupported> {
        Ok(None)
    }
    fn search_cells(
        &self,
        cache: &PortalCheckCache,
        starts: &[CellStart],
        focus: NodePoint,
        _: f32,
        goals: &[PortalGoal],
        cells: Option<&mut Vec<Cell>>,
    ) -> Result<Option<(usize, Vec<PlanNode>)>, Unsupported> {
        let from = starts[0].point;
        let target = goals.iter().position(|g| g.point == focus).unwrap_or(0);
        let to = goals[target].point;
        assert_eq!(cache.params.unwrap().router, 41);
        self.searches.borrow_mut().push((from, focus, cache.flags));
        if self.searches.borrow().len() <= self.fail_before {
            return Ok(None);
        }
        let node = |p: NodePoint, kind| PlanNode {
            position: [p.x, -100.0, p.z],
            level: p.level as i16,
            kind,
            ..PlanNode::default()
        };
        let mut nodes = vec![node(from, 6)];
        if let Some(cells) = cells {
            let cell = Cell {
                x: from.x,
                z: from.z,
                size: 1.0,
                ..Cell::default()
            };
            cells.extend([cell, cell]);
            nodes.extend([node(from, 0), node(to, 0)]);
        }
        nodes.push(node(to, 7));
        Ok(Some((target, nodes)))
    }
}

impl WalkWorld for Map {
    fn trace_failed(&self, step: FailedStep, from: NodePoint, to: NodePoint, areas: [u16; 2]) {
        self.failed.borrow_mut().push((step, from.x, to.x, areas));
    }
    fn bounds(&self) -> Result<Bounds, Unsupported> {
        Ok(Bounds {
            size: [8.0, 8.0],
            margin: 1.5,
        })
    }
    fn cost_key(&self) -> u64 {
        0
    }
    fn wet(&self, p: NodePoint) -> Result<bool, Unsupported> {
        Ok(self.wet && p.x < 1.5)
    }
    fn floor_present(&self, p: NodePoint) -> Result<bool, Unsupported> {
        Ok(p.level == 1)
    }
    fn start_open(&self, _: &PortalCheckCache, _: NodePoint) -> Result<bool, Unsupported> {
        Ok(!self.no_start)
    }
    fn segment_blocked(
        &self,
        _: &PortalCheckCache,
        from: NodePoint,
        to: NodePoint,
    ) -> Result<bool, Unsupported> {
        assert_eq!(from.x - to.x, 0.125);
        Ok(self.block)
    }
    fn obstacles(
        &self,
        _: &PortalCheckCache,
        _: Cell,
        p: NodePoint,
        out: &mut Vec<PathObstacle>,
    ) -> Result<(), Unsupported> {
        for other in [7, 9] {
            out.push(PathObstacle {
                kind: 4,
                object: 12,
                other,
                x: p.x,
                z: p.z,
                level: p.level,
            });
        }
        Ok(())
    }
}

#[test]
fn empty_inputs_precede_a_missing_lot() {
    let mut q = call(&[]);
    q.starts = &[];
    assert_eq!(WalkResult::unavailable(&q).answer.status, 3);
    let goals = [goal(1.5)];
    q.goals = &goals;
    assert_eq!(WalkResult::unavailable(&q).answer.status, 2);
    assert_eq!(WalkResult::unavailable(&call(&goals)).answer.status, 1);
}

#[test]
fn single_goal_faces_the_requested_direction_on_a_rotated_lot() {
    for block in [true, false] {
        let mut lot = lot();
        lot.matrices[0] = [
            [0., 0., -1., 0.],
            [0., 1., 0., 0.],
            [1., 0., 0., 0.],
            [-10., 0., 12., 1.],
        ];
        lot.matrices[1] = [
            [0., 0., 1., 0.],
            [0., 1., 0., 0.],
            [-1., 0., 0., 0.],
            [12., 0., 10., 1.],
        ];
        let starts = [StartRecord {
            x: 10.,
            z: 11.,
            ..StartRecord::default()
        }];
        let goals = [GoalRecord {
            x: 10.,
            z: 12.,
            facing: [0., 1.],
            ..goal(0.)
        }];
        let q = PlanCall {
            starts: &starts,
            goal: PlanPoint {
                x: 10.,
                z: 12.,
                level: 0,
            },
            ..call(&goals)
        };
        let map = Map {
            block,
            wet: true,
            ..Map::default()
        };
        let result = walk(&map, &mut lot, &q, PlanOutput::Plan).unwrap();
        assert_eq!(
            (result.start_index, result.goal_index, result.used_portals),
            (0, 0, false)
        );
        assert_eq!(result.answer.status, 0);
        assert!(result.answer.obstacles.is_none());
        let nodes = result.answer.plan.unwrap().nodes;
        assert_eq!(nodes.len(), if block { 2 } else { 3 });
        assert_eq!(nodes[0].position, [10., -100., 11.]);
        assert_eq!(nodes[0].flags, 4);
        assert_eq!(nodes.last().unwrap().position, [10., -100., 12.]);
        assert_eq!(nodes.last().unwrap().kind, 7);
        if !block {
            assert_eq!(nodes[1].position, [10., -100., 11.875]);
            assert_eq!(nodes[1].kind, 0);
        }
        assert_eq!(
            map.searches.borrow()[0],
            (point(1.), point(2.), 0x0201_0040)
        );
    }
}

#[test]
fn two_doors_produce_an_ordered_trace_and_independent_obstacles() {
    let map = Map::default();
    let mut lot = lot();
    let result = walk(&map, &mut lot, &call(&[goal(6.)]), PlanOutput::Obstacles).unwrap();
    assert_eq!(result.answer.status, 0);
    assert!(result.used_portals);
    let nodes = result.answer.plan.unwrap().nodes;
    assert_eq!(
        nodes.iter().map(|n| n.kind).collect::<Vec<_>>(),
        [6, 0, 0, 2, 3, 0, 0, 2, 3, 0, 0, 7]
    );
    for (i, id, cost) in [(3, 101, 2.), (7, 102, 4.)] {
        for n in &nodes[i..=i + 1] {
            assert_eq!((n.object, n.extra, n.tag, n.flags), (id, 77, 17, 0));
        }
        assert_eq!((nodes[i].cost, nodes[i + 1].cost), (0., cost));
    }
    let obstacles = result.answer.obstacles.unwrap();
    assert_eq!(
        obstacles.iter().map(|v| v.x).collect::<Vec<_>>(),
        [1., 1., 3., 3., 5., 5.]
    );
    assert!(map.searches.borrow().iter().all(|v| v.2 == 0x1004f));
}

#[test]
fn blocked_door_does_not_publish_a_partial_path() {
    let map = Map {
        locked: true,
        ..Map::default()
    };
    let result = walk(&map, &mut lot(), &call(&[goal(6.)]), PlanOutput::Plan).unwrap();
    assert_eq!(result.answer.status, 5);
    assert!(result.used_portals);
    assert!(result.answer.plan.is_none());
    assert!(map.searches.borrow().is_empty());
}

#[test]
fn a_failed_attempt_names_its_step() {
    let failed = |map: Map, x: f32| {
        let result = walk(&map, &mut lot(), &call(&[goal(x)]), PlanOutput::Plan).unwrap();
        assert_eq!(result.answer.status, 5);
        map.failed.into_inner()
    };
    let locked = Map {
        locked: true,
        ..Map::default()
    };
    assert_eq!(failed(locked, 6.), [(FailedStep::Portals, 1., 6., [1, 3])]);
    let closed = || Map {
        fail_before: usize::MAX,
        ..Map::default()
    };
    let leg = FailedStep::Leg {
        crossing: 0,
        owner: 101,
    };
    assert_eq!(failed(closed(), 6.), [(leg, 1., 2., [1, 3])]);
    assert_eq!(leg.to_string(), "leg:0:0000000000000065");
    assert_eq!(failed(closed(), 1.5), [(FailedStep::Area, 1., 1.5, [1, 1])]);
}

#[test]
fn retry_changes_the_focus_but_keeps_the_original_goal_ordinal() {
    let map = Map {
        fail_before: 1,
        ..Map::default()
    };
    let result = walk(
        &map,
        &mut lot(),
        &call(&[goal(1.5), goal(2.)]),
        PlanOutput::Plan,
    )
    .unwrap();
    assert_eq!(result.answer.status, 0);
    assert_eq!(result.goal_index, 1);
    assert_eq!(map.searches.borrow().len(), 2);
}

#[test]
fn a_closed_start_descends_to_the_first_available_floor() {
    let map = Map {
        no_start: true,
        ..Map::default()
    };
    let goals = [goal(1.5)];
    let starts = [StartRecord {
        level: 3,
        ..call(&goals).starts[0]
    }];
    let q = PlanCall {
        starts: &starts,
        ..call(&goals)
    };
    let result = walk(&map, &mut lot(), &q, PlanOutput::Plan).unwrap();
    assert_eq!(result.answer.status, 0);
    assert_eq!(map.searches.borrow()[0].0.level, 1);
}
