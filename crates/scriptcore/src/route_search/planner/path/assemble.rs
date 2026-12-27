//! Stitch local paths to the ordered world chain, retaining boundary tags.

use super::super::lot_entry::waypoint_xz;
use super::{
    endpoints::{xz, Route},
    links::{kind, vertex},
    surface::SurfaceRun,
    *,
};

#[derive(Clone, Copy)]
struct Stop {
    key: Waypoint,
    point: [f32; 2],
    usage: u16,
}

impl Stop {
    fn read(world: &impl PathWorld, key: Waypoint, origin: [f32; 2]) -> Result<Self, Unsupported> {
        if key[0] == u16::MAX {
            return Ok(Self {
                key,
                point: [0.; 2],
                usage: 20,
            });
        }
        let node = vertex(world, key)?;
        let usage = kind(node);
        let [x, z] = waypoint_xz(node);
        let mut point = [origin[0] + x, origin[1] + z];
        if matches!(usage, 2 | 21) {
            if let Some(lot) = waypoint_lot(world, key)? {
                if let Some(at) = world.exit_point(lot.id, key, true)? {
                    point = at
                }
            }
        }
        Ok(Self { key, point, usage })
    }

    fn lot(self, world: &impl PathWorld) -> Result<Option<Lot>, Unsupported> {
        world.lot(PlanPoint {
            x: self.point[0],
            z: self.point[1],
            level: 0,
        })
    }

    fn node(self, world: &impl PathWorld) -> Result<PlanNode, Unsupported> {
        let mut node = PlanNode {
            position: [self.point[0], -100., self.point[1]],
            data: u32::from(self.usage),
            ..Default::default()
        };
        match self.usage {
            5 | 8 | 13 => {
                node.kind = 1;
                node.tag = 0x3b83;
            }
            11 => {
                node.kind = 1;
                node.tag = 0x347c;
            }
            6 | 7 | 9 => node.kind = 10,
            21 if self.lot(world)?.is_some_and(|lot| lot.special) => node.level = 1,
            _ => (),
        }
        Ok(node)
    }

    fn shore(self, grid: &WorldGrid, region: u8, deep: bool) -> u32 {
        let key = u32::from(self.key[0]) << 16 | u32::from(self.key[1]);
        grid.link(key, region, deep, false, self.usage == 21)
    }
}

fn mark(node: &mut PlanNode, kind: u32, lot: Option<Lot>) {
    node.kind = kind;
    if lot.is_some_and(|l| l.special) {
        node.data = 20
    }
}

impl Route<'_> {
    fn boundary_nodes(&mut self, side: usize, plan: &mut PathPlan) {
        if let Some(mut local) = self.parts[side].take().filter(|v| !v.nodes.is_empty()) {
            let i = if side == 0 { local.nodes.len() - 1 } else { 0 };
            mark(
                &mut local.nodes[i],
                if side == 0 { 9 } else { 8 },
                self.ends.lots[side],
            );
            plan.nodes.extend(local.nodes);
            return;
        }
        let point = self.ends.points[side];
        let end = PlanNode {
            position: [point.x, self.ends.heights[side], point.z],
            kind: if side == 0 { 6 } else { 7 },
            data: 16,
            ..Default::default()
        };
        plan.nodes.push(end);
        if side == 0 && self.call.flags & 0x80 != 0 {
            plan.nodes.push(PlanNode {
                kind: 1,
                tag: 0x3b83,
                data: 13,
                ..end
            });
        }
    }

    fn through(
        &mut self,
        world: &impl PathWorld,
        stops: &[Stop],
        i: usize,
        plan: &mut PathPlan,
    ) -> Result<bool, Unsupported> {
        let Some(lot) = stops[i].lot(world)? else {
            return Ok(false);
        };
        let level = i32::from(lot.special);
        let [x, z] = stops[i - 1].point;
        let start = StartRecord {
            x,
            z,
            level,
            ..Default::default()
        };
        let [x, z] = stops[i + 1].point;
        let goal = GoalRecord {
            x,
            z,
            level,
            weight: 1.,
            ..Default::default()
        };
        let request = PlanCall {
            starts: std::slice::from_ref(&start),
            goals: std::slice::from_ref(&goal),
            goal: goal_point(goal),
            weight: 1.,
            ..self.call
        };
        let result = world.portal_path(lot.id, &request, self.pass.output())?;
        let Ok(mut body) = self.record(result.answer) else {
            return Ok(false);
        };
        let len = body.nodes.len();
        if len < 2 {
            return Ok(false);
        }
        mark(&mut body.nodes[0], 8, Some(lot));
        mark(&mut body.nodes[len - 1], 9, Some(lot));
        plan.nodes.extend(body.nodes);
        Ok(true)
    }

    fn region_run(
        &mut self,
        world: &impl PathWorld,
        stops: &[Stop],
        i: usize,
        plan: &mut PathPlan,
    ) -> Result<u32, Unsupported> {
        let grid = world.grid()?.ok_or(Unsupported)?.cells;
        let region = u8::try_from(stops[i].key[1]).map_err(|_| Unsupported)?;
        // The end at a shore keeps its zero point, as in the original.
        let mut run = SurfaceRun {
            points: [[0.; 2]; 2],
            cells: [0; 2],
        };
        if i == 0 {
            run.points[0] = xz(self.ends.points[0]);
            run.cells[0] = grid.cell(run.points[0]);
        } else {
            run.cells[0] = stops[i - 1].shore(grid, region, self.call.flags & 0x8000 != 0);
        }
        if i + 1 == stops.len() {
            run.points[1] = xz(self.ends.points[1]);
            run.cells[1] = grid.cell(run.points[1]);
        } else {
            run.cells[1] = stops[i + 1].shore(grid, region, self.trip.deep());
        }
        if stops.len() != 1 && run.cells[0] == run.cells[1] {
            return Ok(0);
        }
        let mut hits = Vec::new();
        let result = run.append(
            world,
            grid,
            self.call,
            self.trip.prices.trespass,
            plan,
            self.pass.wants_obstacles().then_some(&mut hits),
        )?;
        if !hits.is_empty() {
            self.obstacles.get_or_insert_with(Vec::new).extend(hits);
        }
        Ok(result)
    }

    pub(super) fn assemble(
        &mut self,
        world: &impl PathWorld,
        keys: &[Waypoint],
        plan: &mut PathPlan,
    ) -> Result<u32, Unsupported> {
        let [x, z, _, _] = world.grid()?.ok_or(Unsupported)?.bounds;
        let stops = keys
            .iter()
            .map(|&key| Stop::read(world, key, [x, z]))
            .collect::<Result<Vec<_>, _>>()?;
        self.boundary_nodes(0, plan);
        let mut stops = stops.as_slice();
        let mut i = 0;
        while i < stops.len() {
            let stop = stops[i];
            if stop.usage == 20 {
                let status = self.region_run(world, stops, i, plan)?;
                if status != 0 {
                    return Ok(status);
                }
                i += 1;
                continue;
            }
            if i > 0 && i + 1 < stops.len() && stop.usage == 1 {
                let own = |side: usize| {
                    !self.ends.retry
                        && self.ends.lots[side].is_some()
                        && self.trip.ends[side].key == Some(stop.key)
                };
                if own(0) {
                    if let Some(code) = self.reenter(world, 0, stops[i + 1].key)? {
                        return Ok(code);
                    }
                    stops = &stops[i..];
                    i = 0;
                    plan.nodes.clear();
                    self.boundary_nodes(0, plan);
                } else if own(1) {
                    if let Some(code) = self.reenter(world, 1, stops[i - 1].key)? {
                        return Ok(code);
                    }
                    break;
                } else if !self.through(world, stops, i, plan)? {
                    return Ok(6);
                }
            }
            plan.nodes.push(stop.node(world)?);
            i += 1;
        }
        self.boundary_nodes(1, plan);
        Ok(0)
    }
}

#[cfg(test)]
mod tests {
    use super::super::super::world_grid::Shore;
    use super::super::{
        connect::tests::answer,
        endpoints::tests::{request, trip},
        test_world::network,
    };
    use super::*;
    const A: Waypoint = [0, 0];
    const B: Waypoint = [0, 1];
    const C: Waypoint = [0, 2];
    const SEA: Waypoint = [u16::MAX, 1];

    #[test]
    fn the_street_kind_and_flags_come_from_vertex_usage() {
        for (usage, kind, tag) in [
            (5, 1, 0x3b83),
            (6, 10, 0xb828),
            (7, 10, 0xb828),
            (8, 1, 0x3b83),
            (9, 10, 0xb828),
            (10, 0, 0xb828),
            (11, 1, 0x347c),
            (12, 0, 0xb828),
            (13, 1, 0x3b83),
        ] {
            let node = Stop {
                key: A,
                point: [2., 3.],
                usage,
            }
            .node(&super::super::test_world::World::default())
            .unwrap();
            assert_eq!(
                (node.position, node.kind, node.tag, node.data),
                ([2., -100., 3.], kind, tag, u32::from(usage))
            );
        }
    }

    #[test]
    fn a_transit_lot_inserts_the_actual_local_path_at_its_centre() {
        let mut world = network(&[
            ([8, 0], 2, &[(1, 1)]),
            ([40, 0], 1, &[]),
            ([72, 0], 2, &[(1, 1)]),
        ]);
        world.grid = Some(WorldGrid::default());
        world.special = true;
        world.legs.borrow_mut().push_back(answer(&[1., 8., 9.]));
        let start = StartRecord {
            x: -30.,
            ..Default::default()
        };
        let goal = GoalRecord {
            x: -1.,
            ..Default::default()
        };
        let mut r = trip(&world, request(&start, std::slice::from_ref(&goal)));
        let mut plan = PathPlan::default();
        assert_eq!(r.assemble(&world, &[A, B, C], &mut plan), Ok(0));
        assert_eq!(
            plan.nodes
                .iter()
                .map(|n| (n.kind, n.data))
                .collect::<Vec<_>>(),
            [
                (6, 16),
                (0, 2),
                (8, 20),
                (0, 0),
                (9, 20),
                (0, 1),
                (0, 2),
                (7, 16)
            ]
        );
        let requests = world.requests.borrow();
        assert_eq!((requests[0].1.level, requests[0].2.level), (1, 1));
    }

    #[test]
    fn local_refusal_during_transit_requests_a_different_world_cost() {
        let mut world = network(&[([8, 0], 4, &[]), ([40, 0], 1, &[]), ([72, 0], 4, &[])]);
        world.grid = Some(WorldGrid::default());
        world.legs.borrow_mut().push_back(answer(&[2.]));
        let start = StartRecord {
            x: -30.,
            ..Default::default()
        };
        let goal = GoalRecord {
            x: -1.,
            ..Default::default()
        };
        let mut r = trip(&world, request(&start, std::slice::from_ref(&goal)));
        assert_eq!(
            r.assemble(&world, &[A, B, C], &mut PathPlan::default()),
            Ok(6)
        );
    }

    #[test]
    fn a_rejected_reentry_retries_even_if_the_local_result_is_one() {
        let mut world = network(&[([8, 0], 4, &[]), ([40, 0], 1, &[]), ([72, 0], 2, &[(1, 1)])]);
        world.grid = Some(WorldGrid::default());
        let mut refused = answer(&[]);
        refused.answer.status = 1;
        refused.answer.plan = None;
        world.legs.borrow_mut().push_back(refused);
        let start = StartRecord {
            x: 2.,
            ..Default::default()
        };
        let goal = GoalRecord {
            x: -1.,
            ..Default::default()
        };
        let mut r = trip(&world, request(&start, std::slice::from_ref(&goal)));
        r.trip.ends[0].key = Some(B);
        assert_eq!(
            r.assemble(&world, &[A, B, C], &mut PathPlan::default()),
            Ok(6)
        );
    }

    #[test]
    fn repeated_start_centre_replaces_the_prefix_with_a_new_exit() {
        let mut world = network(&[([8, 0], 4, &[]), ([40, 0], 1, &[]), ([72, 0], 2, &[(1, 1)])]);
        world.grid = Some(WorldGrid::default());
        world.legs.borrow_mut().push_back(answer(&[2., 7., 9.]));
        let start = StartRecord {
            x: 2.,
            ..Default::default()
        };
        let goal = GoalRecord {
            x: -1.,
            ..Default::default()
        };
        let mut r = trip(&world, request(&start, std::slice::from_ref(&goal)));
        r.trip.ends[0].key = Some(B);
        r.parts[0] = answer(&[2., 1.]).answer.plan;
        let mut plan = PathPlan::default();
        assert_eq!(r.assemble(&world, &[A, B, C], &mut plan), Ok(0));
        assert_eq!(
            plan.nodes.iter().map(|n| n.position[0]).collect::<Vec<_>>(),
            [2., 7., 9., 5., 9., -1.]
        );
        assert_eq!(plan.nodes[2].kind, 9);
    }

    #[test]
    fn sea_runs_use_the_correct_side_of_a_pair_of_shores() {
        let mut world = network(&[([8, 0], 19, &[]), ([72, 0], 19, &[])]);
        let mut grid = WorldGrid {
            width: 3,
            height: 2,
            cells: vec![[1, 0]; 6],
            shores: vec![
                Shore {
                    key: 0,
                    region: 1,
                    shallow: 0,
                    deep: 1,
                },
                Shore {
                    key: 1,
                    region: 1,
                    shallow: 2,
                    deep: 1,
                },
            ],
            ..Default::default()
        };
        grid.layers[0] = vec![1; 6];
        world.grid = Some(grid);
        world.append_ok = true;
        let start = StartRecord {
            x: -30.,
            ..Default::default()
        };
        let goal = GoalRecord {
            x: -1.,
            ..Default::default()
        };
        let mut r = trip(&world, request(&start, std::slice::from_ref(&goal)));
        let mut plan = PathPlan::default();
        assert_eq!(r.assemble(&world, &[A, SEA, B], &mut plan), Ok(0));
        let cells = &world.additions.borrow()[0];
        assert_eq!(cells.first(), Some(&0));
        assert_eq!(cells.last(), Some(&2));
        assert_eq!(
            plan.nodes.iter().map(|n| n.data).collect::<Vec<_>>(),
            [16, 19, 19, 16]
        );
    }
}
