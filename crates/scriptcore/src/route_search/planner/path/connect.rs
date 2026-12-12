//! Reach departure and arrival gates, then join their world vertices.

use super::{
    endpoints::{blocker, xz, Route},
    links::squared,
    *,
};

#[derive(Debug, PartialEq)]
pub(super) enum Connection {
    Failure(u32),
    Direct,
    Chain(Vec<Waypoint>),
}

type Adjust<W> =
    fn(&W, &LotExits, &mut PathPlan, &PlanParams, bool) -> Result<Option<Waypoint>, Unsupported>;

impl Route<'_> {
    pub(super) fn select_goal(
        &mut self,
        world: &impl PathWorld,
        index: usize,
    ) -> Result<(), Unsupported> {
        let Some(&goal) = self.call.goals.get(index) else {
            return Ok(());
        };
        let at = goal_point(goal);
        self.ends.points[1] = at;
        self.ends.heights[1] = world.height(at, Height::OffLevel)?;
        self.selected.goal = index;
        Ok(())
    }

    pub(super) fn record(&mut self, mut answer: PlanAnswer<PathPlan>) -> Result<PathPlan, u32> {
        if let Some(list) = answer
            .obstacles
            .take()
            .filter(|_| self.pass.wants_obstacles())
        {
            self.obstacles.get_or_insert_with(Vec::new).extend(list);
        }
        if answer.status != 0 {
            return Err(answer.status);
        }
        answer.plan.ok_or(5)
    }

    fn local_end(
        &mut self,
        world: &impl PathWorld,
        side: usize,
    ) -> Result<Option<u32>, Unsupported> {
        let lot = self.ends.lots[side].ok_or(Unsupported)?.id;
        let at = self.boundary[side];
        let target = GoalRecord {
            x: at.x,
            z: at.z,
            level: at.level,
            weight: 1.,
            ..Default::default()
        };
        let origin = StartRecord {
            x: at.x,
            z: at.z,
            level: at.level,
            ..Default::default()
        };
        let call = if side == 0 {
            PlanCall {
                goal: at,
                weight: 1.,
                goals: std::slice::from_ref(&target),
                ..self.call
            }
        } else {
            PlanCall {
                starts: std::slice::from_ref(&origin),
                ..self.call
            }
        };
        let local = world.portal_path(lot, &call, self.pass.output())?;
        let plan = match self.record(local.answer) {
            Ok(plan) => plan,
            Err(code) => return Ok(Some(code)),
        };
        if side == 0 {
            self.selected.start = local.start_index;
        } else if self.selected.goal != local.goal_index {
            self.select_goal(world, local.goal_index)?;
        }
        self.parts[side] = Some(plan);
        Ok(None)
    }

    fn select_gate(
        &mut self,
        world: &impl PathWorld,
        side: usize,
        key: Waypoint,
    ) -> Result<bool, Unsupported> {
        let lot = self.ends.lots[side].ok_or(Unsupported)?.id;
        let Some([x, z]) = world.exit_point(lot, key, true)? else {
            return Ok(false);
        };
        self.boundary[side] = PlanPoint {
            x,
            z,
            level: self.exits[side].level,
        };
        self.trip.anchors[side] = key;
        Ok(true)
    }

    pub(super) fn reenter(
        &mut self,
        world: &impl PathWorld,
        side: usize,
        key: Waypoint,
    ) -> Result<Option<u32>, Unsupported> {
        if !self.select_gate(world, side, key)? {
            return Ok(Some(1));
        }
        Ok(self.local_end(world, side)?.map(|_| 6))
    }

    fn correct<W: PathWorld>(
        &mut self,
        world: &W,
        side: usize,
        adjust: Adjust<W>,
    ) -> Result<bool, Unsupported> {
        let part = self.parts[side].as_mut().ok_or(Unsupported)?;
        if let Some(key) = adjust(world, &self.exits[side], part, self.call.params, side == 0)? {
            return self.select_gate(world, side, key);
        }
        Ok(true)
    }

    fn closest(
        &mut self,
        world: &impl PathWorld,
        side: usize,
    ) -> Result<Option<Waypoint>, Unsupported> {
        world.closest_wps(
            &mut self.exits,
            self.points,
            self.call.params,
            self.options,
            self.call.flags,
            side,
        )
    }

    pub(super) fn connect<W: PathWorld>(
        &mut self,
        world: &W,
        adjust: Adjust<W>,
    ) -> Result<Connection, Unsupported> {
        if let Some(code) = self.prepare(world)? {
            return Ok(Connection::Failure(code));
        }
        if self.ends.lots[0].is_some() {
            let Some(key) = self.closest(world, 0)? else {
                return Ok(Connection::Failure(5));
            };
            if !self.select_gate(world, 0, key)? {
                return Ok(Connection::Failure(1));
            }
            if let Some(code) = self.local_end(world, 0)? {
                return Ok(Connection::Failure(code));
            }
            if !self.correct(world, 0, adjust)? {
                return Ok(Connection::Failure(1));
            }
        }
        if self.ends.lots[1].is_some() {
            self.reach_lot(world, adjust)
        } else {
            self.reach_outdoor(world)
        }
    }

    fn missing(
        &mut self,
        world: &impl PathWorld,
        nearest: Option<Waypoint>,
        found: bool,
    ) -> Result<Connection, Unsupported> {
        if self.pass.wants_obstacles() && self.call.flags & 15 != 0 {
            if let Some(hit) = blocker(world, nearest, xz(self.ends.points[1]))? {
                self.obstacles.get_or_insert_with(Vec::new).push(hit);
            }
        }
        Ok(Connection::Failure(if found { 5 } else { 4 }))
    }

    fn reach_lot<W: PathWorld>(
        &mut self,
        world: &W,
        adjust: Adjust<W>,
    ) -> Result<Connection, Unsupported> {
        self.refresh_goal();
        let mut have_start = self.ends.lots[0].is_some();
        let mut nearest = None;
        let mut found = false;
        while !self.exits[1].exits.is_empty() {
            self.goal_flags(world)?;
            let Some(key) = self.closest(world, 1)? else {
                return Ok(Connection::Failure(5));
            };
            found = true;
            if self.select_gate(world, 1, key)? {
                if let Some(code) = self.local_end(world, 1)? {
                    return Ok(Connection::Failure(code));
                }
                if !self.correct(world, 1, adjust)? {
                    return Ok(Connection::Failure(1));
                }
                if !have_start {
                    let Some(start) = self.outside(world, 0, xz(self.ends.points[0]))? else {
                        return Ok(Connection::Failure(5));
                    };
                    self.trip.anchors[0] = start;
                    have_start = true;
                    nearest = Some(start);
                }
                if self.call.flags & 0xc900_8000 == 0 {
                    let [a, b] = self.trip.anchors;
                    let components = world.components()?;
                    if components.get(a)? != components.get(b)? {
                        break;
                    }
                }
                let walk = self.trip.search(world)?;
                if !walk.path.is_empty() {
                    return Ok(Connection::Chain(walk.path));
                }
                nearest = Some(walk.nearest);
            }
            self.exits[1].exits.remove(0);
        }
        self.missing(world, nearest, found)
    }

    fn reach_outdoor(&mut self, world: &impl PathWorld) -> Result<Connection, Unsupported> {
        let start = xz(self.ends.points[0]);
        let mut nearest = None;
        if self.ends.lots[0].is_none() {
            let Some(key) = self.outside(world, 0, start)? else {
                return Ok(Connection::Failure(5));
            };
            self.trip.anchors[0] = key;
            nearest = Some(key);
        }
        let mut seen = BTreeSet::new();
        let multi = self.order.len() > 1;
        for i in 0..self.order.len() {
            let index = self.order[i];
            if multi {
                self.ends.points[1] = goal_point(self.call.goals[index]);
            }
            let target = xz(self.ends.points[1]);
            let Some(key) = self.outside(world, 1, target)? else {
                continue;
            };
            if !seen.insert(key) {
                continue;
            }
            self.trip.anchors[1] = key;
            if multi && self.trip.anchors[0] == key && squared(start, target) < 1. {
                self.select_goal(world, index)?;
                return Ok(Connection::Direct);
            }
            let walk = self.trip.search(world)?;
            if !walk.path.is_empty() {
                if multi {
                    self.select_goal(world, index)?
                }
                return Ok(Connection::Chain(walk.path));
            }
            nearest = Some(walk.nearest);
        }
        self.missing(world, nearest, !seen.is_empty())
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::super::{
        endpoints::tests::*,
        test_world::{network, World},
    };
    use super::*;
    const A: Waypoint = [0, 0];
    const B: Waypoint = [0, 1];
    const C: Waypoint = [0, 2];

    pub(in crate::route_search::planner::path) fn answer(points: &[f32]) -> PortalPlan {
        let mut plan = PathPlan::default();
        for &x in points {
            plan.nodes.push(PlanNode {
                position: [x, 1., 0.],
                ..Default::default()
            })
        }
        PortalPlan {
            answer: PlanAnswer {
                status: 0,
                plan: Some(plan),
                obstacles: None,
            },
            start_index: 0,
            goal_index: 0,
            used_portals: false,
        }
    }

    pub(in crate::route_search::planner::path) fn keep(
        _: &World,
        _: &LotExits,
        _: &mut PathPlan,
        _: &PlanParams,
        _: bool,
    ) -> Result<Option<Waypoint>, Unsupported> {
        Ok(None)
    }

    fn side(keys: &[Waypoint]) -> LotExits {
        LotExits {
            exits: keys
                .iter()
                .map(|&waypoint| LotExit {
                    waypoint,
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        }
    }

    pub(in crate::route_search::planner::path) fn lots() -> World {
        let mut world = network(&[
            ([32, 0], 0x44, &[(2, 3)]),
            ([80, 0], 4, &[]),
            ([88, 0], 4, &[]),
        ]);
        world.gates.insert(1, side(&[A]));
        world.gates.insert(2, side(&[B, C]));
        world.reachable = vec![(point(1.), 0), (point(13.), 0)];
        world
    }

    #[test]
    fn a_failed_search_tries_the_remaining_goal_gates() {
        let world = lots();
        world.legs.borrow_mut().extend([
            answer(&[1., 4.]),
            answer(&[10., 13.]),
            answer(&[11., 13.]),
        ]);
        let start = StartRecord {
            x: 1.,
            ..Default::default()
        };
        let goal = GoalRecord {
            x: 13.,
            weight: 2.,
            ..Default::default()
        };
        let call = PlanCall {
            flags: 0x0100_0000,
            ..request(&start, std::slice::from_ref(&goal))
        };
        let mut r = trip(&world, call);
        assert_eq!(
            r.connect(&world, keep).unwrap(),
            Connection::Chain(vec![A, C])
        );
        assert_eq!(
            *world.requests.borrow(),
            [
                (1, point(1.), point(4.), 1.),
                (2, point(10.), point(13.), 2.),
                (2, point(11.), point(13.), 2.)
            ]
        );
        assert_eq!(r.parts[1].as_ref().unwrap().nodes[0].position[0], 11.);
    }

    #[test]
    fn a_changed_entrance_overrides_the_initial_goal_gate() {
        let world = lots();
        world
            .legs
            .borrow_mut()
            .extend([answer(&[1., 4.]), answer(&[11., 13.])]);
        let start = StartRecord {
            x: 1.,
            ..Default::default()
        };
        let goal = GoalRecord {
            x: 13.,
            weight: 2.,
            ..Default::default()
        };
        let mut r = trip(&world, request(&start, std::slice::from_ref(&goal)));
        assert_eq!(
            r.connect(&world, |_, _, _, _, first| Ok((!first).then_some(C)))
                .unwrap(),
            Connection::Chain(vec![A, C])
        );
        assert_eq!(r.boundary[1], point(11.));
    }

    #[test]
    fn component_mismatch_stops_before_trying_a_different_exit() {
        let world = lots();
        world
            .legs
            .borrow_mut()
            .extend([answer(&[1., 4.]), answer(&[10., 13.])]);
        let start = StartRecord {
            x: 1.,
            ..Default::default()
        };
        let goal = GoalRecord {
            x: 13.,
            ..Default::default()
        };
        let mut r = trip(&world, request(&start, std::slice::from_ref(&goal)));
        assert_eq!(r.connect(&world, keep).unwrap(), Connection::Failure(5));
        assert_eq!(world.requests.borrow().len(), 2);
    }

    #[test]
    fn an_open_path_changes_the_goal_once_per_distinct_key() {
        let mut world = network(&[
            ([8, 0], 0x44, &[(2, 3)]),
            ([16, 0], 4, &[]),
            ([24, 0], 4, &[]),
        ]);
        world.keys = vec![
            ([-40., 0.], A),
            ([-30., 0.], B),
            ([-20., 0.], B),
            ([-10., 0.], C),
        ];
        let start = StartRecord {
            x: -40.,
            ..Default::default()
        };
        let goals = [-30., -20., -10.].map(|x| GoalRecord {
            x,
            ..Default::default()
        });
        let mut r = trip(&world, request(&start, &goals));
        assert_eq!(
            r.connect(&world, keep).unwrap(),
            Connection::Chain(vec![A, C])
        );
        assert_eq!(r.selected.goal, 2);
        assert_eq!(r.ends.points[1], point(-10.));
        assert_eq!(*world.heights.borrow(), [(point(-10.), Height::OffLevel)]);
        assert_eq!(world.visits.borrow().len(), 4);
    }

    #[test]
    fn a_close_shared_vertex_bypasses_graph_expansion_for_ranked_goals() {
        let world = World {
            keys: vec![([-2., 0.], A), ([-1.5, 0.], A)],
            ..Default::default()
        };
        let start = StartRecord {
            x: -2.,
            ..Default::default()
        };
        let goals = [-30., -1.5].map(|x| GoalRecord {
            x,
            ..Default::default()
        });
        let mut r = trip(&world, request(&start, &goals));
        assert_eq!(r.connect(&world, keep).unwrap(), Connection::Direct);
        assert_eq!(r.selected.goal, 1);
    }

    #[test]
    fn an_empty_arrival_reports_the_initial_obstacle_even_without_a_first_tile_vertex() {
        for (columns, tile, count, point) in [
            (4, 3, 1, [0., 0.]),
            (3, 2, 3, [0., 0.375]),
            (2, 1, 1, [0.5, 0.]),
            (2, 1, 2, [0., 1.375]),
        ] {
            let mut world = network(&vec![([8, 16], 4, &[][..]); count]);
            let graph = world.graph.as_mut().unwrap();
            graph.dimensions = [columns, 1];
            for vertex in &mut graph.nodes {
                vertex.tile[0] = tile;
            }
            world.components = Some(Components::new(graph));
            world.forbidden = vec![point];
            let start = StartRecord {
                x: -12.,
                ..Default::default()
            };
            let goal = GoalRecord {
                x: 13.,
                ..Default::default()
            };
            let call = PlanCall {
                flags: 0x1f,
                ..request(&start, std::slice::from_ref(&goal))
            };
            world.reachable = vec![(call.goal, 0)];
            let mut r = trip(&world, call);
            r.pass = retry::Pass::Obstacles;
            assert_eq!(r.connect(&world, keep), Ok(Connection::Failure(4)));
            let obstacle = r.obstacles.unwrap()[0];
            assert_eq!([obstacle.x, obstacle.z], point);
            assert_eq!(obstacle.kind, 8);
            assert!(links::vertex(&world, A).is_err());
        }
    }

    #[test]
    fn unreachable_routes_report_obstacles_only_when_requested() {
        let mut world = network(&[([0, 0], 4, &[]), ([16, 0], 4, &[])]);
        world.keys = vec![([-20., 0.], A), ([-5., 0.], B)];
        world.forbidden = vec![[-2., 0.]];
        let start = StartRecord {
            x: -20.,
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
        let mut r = trip(&world, call);
        r.pass = retry::Pass::Obstacles;
        assert_eq!(r.connect(&world, keep).unwrap(), Connection::Failure(5));
        assert_eq!(r.obstacles.unwrap()[0].x, -2.);
        let mut r = trip(&world, call);
        assert_eq!(r.connect(&world, keep).unwrap(), Connection::Failure(5));
        assert!(r.obstacles.is_none());
    }
}
