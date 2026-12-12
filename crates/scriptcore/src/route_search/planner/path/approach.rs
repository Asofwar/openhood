//! Choose the local, direct or world path for an individual search attempt.

use super::{retry::Pass, *};

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(super) struct Selection {
    pub(super) start: usize,
    pub(super) goal: usize,
}

#[derive(Debug, Clone, Copy, Default)]
pub(super) struct Endpoints {
    pub(super) points: [PlanPoint; 2],
    pub(super) lots: [Option<Lot>; 2],
    pub(super) heights: [f32; 2],
    pub(super) retry: bool,
}

pub(super) enum Attempt {
    Done(PlanAnswer<PathPlan>),
    World(Endpoints),
}

pub(super) fn refused(status: u32) -> PlanAnswer<PathPlan> {
    PlanAnswer {
        status,
        plan: None,
        obstacles: None,
    }
}

pub(super) fn match_goal(goals: &[GoalRecord], at: PlanPoint, previous: usize) -> usize {
    const NEAR: f32 = 1.0 / 65536.0;
    let matches =
        |goal: &GoalRecord| (goal.x - at.x).abs() <= NEAR && (goal.z - at.z).abs() <= NEAR;
    if goals.get(previous).is_some_and(matches) {
        return previous;
    }
    goals.iter().position(matches).unwrap_or(usize::MAX)
}

impl Selection {
    pub(super) fn postprocess(
        self,
        world: &impl PathWorld,
        call: &PlanCall<'_>,
        plan: &mut PathPlan,
        adjust: bool,
    ) -> Result<bool, Unsupported> {
        world.postprocess(
            plan,
            call.starts.get(self.start).ok_or(Unsupported)?,
            call.goals.get(self.goal).ok_or(Unsupported)?,
            call.flags,
            adjust,
            call.params,
        )
    }
}

fn local(
    world: &impl PathWorld,
    call: &PlanCall<'_>,
    pass: Pass,
    selected: &mut Selection,
    lot: Lot,
    endpoints: Endpoints,
) -> Result<Attempt, Unsupported> {
    let PortalPlan {
        mut answer,
        start_index,
        goal_index,
        used_portals,
    } = world.portal_path(lot.id, call, pass.output())?;
    if answer.status == 5 && used_portals {
        return Ok(Attempt::World(Endpoints {
            retry: true,
            ..endpoints
        }));
    }
    if answer.status == 0 {
        let mut target = call.goal;
        if let Some(&chosen) = call
            .goals
            .get(goal_index)
            .filter(|_| goal_index != selected.goal)
        {
            target = goal_point(chosen);
            selected.goal = goal_index;
            world.height(target, Height::OffLevel)?;
        }
        selected.start = start_index;
        selected.goal = match_goal(call.goals, target, selected.goal);
        if pass.wants_plan() {
            if let Some(plan) = &mut answer.plan {
                let adjust = !lot.special || call.goals[0].level != 0;
                selected.postprocess(world, call, plan, adjust)?;
            }
        }
    }
    if !pass.wants_plan() {
        answer.plan = None;
    }
    if !pass.wants_obstacles() {
        answer.obstacles = None;
    }
    Ok(Attempt::Done(answer))
}

fn height(world: &impl PathWorld, at: PlanPoint, lot: Option<Lot>) -> Result<f32, Unsupported> {
    let ground = at.level == 0 && lot.is_some_and(|l| l.special);
    world.height(
        at,
        if ground {
            Height::Ground
        } else {
            Height::Surface
        },
    )
}

pub(super) fn attempt(
    world: &impl PathWorld,
    call: &PlanCall<'_>,
    pass: Pass,
    selected: &mut Selection,
) -> Result<Attempt, Unsupported> {
    if call.goals.is_empty() {
        return Ok(Attempt::Done(refused(3)));
    }
    let Some(&first) = call.starts.first() else {
        return Ok(Attempt::Done(refused(2)));
    };
    let (start, goal) = (start_point(first), call.goal);
    let lots = [world.lot(start)?, world.lot(goal)?];
    let heights = [
        height(world, start, lots[0])?,
        height(world, goal, lots[1])?,
    ];
    let endpoints = Endpoints {
        points: [start, goal],
        lots,
        heights,
        retry: false,
    };
    if lots[0] != lots[1] && lots.iter().flatten().any(|lot| lot.houseboat) {
        return Ok(Attempt::Done(refused(8)));
    }
    if !world.world_enabled() {
        selected.start = 0;
        selected.goal = match_goal(call.goals, goal, selected.goal);
        return Ok(Attempt::Done(refused(1)));
    }
    if let Some(lot) = lots[0].filter(|&l| Some(l) == lots[1]) {
        return local(world, call, pass, selected, lot, endpoints);
    }

    let (dx, dz) = (goal.x - start.x, goal.z - start.z);
    if dx * dx + dz * dz < 178.756_9
        && call.flags & 0xc100_0280 == 0
        && call.mode & 5 != 0
        && clear_ray(world, start, goal, call.params)?
    {
        selected.start = 0;
        selected.goal = match_goal(call.goals, goal, selected.goal);
        let mut plan = None;
        if pass.wants_plan() {
            let mut direct = PathPlan::default();
            // This fast path only fills world coordinates and endpoint kinds.
            direct.append_straight(
                PlanPoint { level: 0, ..start },
                heights[0],
                PlanPoint { level: 0, ..goal },
                heights[1],
            );
            selected.postprocess(world, call, &mut direct, true)?;
            for lot in lots.into_iter().flatten() {
                world.internal_passages(lot.id, call.params, &mut direct)?;
            }
            plan = Some(direct);
        }
        return Ok(Attempt::Done(PlanAnswer {
            status: 0,
            plan,
            obstacles: None,
        }));
    }
    Ok(Attempt::World(endpoints))
}

#[cfg(test)]
mod tests {
    use super::super::test_world::World;
    use super::*;

    fn request<'a>(
        params: &'a PlanParams,
        starts: &'a [StartRecord],
        goals: &'a [GoalRecord],
    ) -> PlanCall<'a> {
        PlanCall {
            params,
            starts,
            goals,
            goal: goal_point(goals[0]),
            weight: 1.0,
            flags: 0,
            mode: 1,
        }
    }

    fn world() -> World {
        World {
            enabled: true,
            world_clear: true,
            ..World::default()
        }
    }

    fn portal(status: u32, used_portals: bool) -> PortalPlan {
        PortalPlan {
            answer: PlanAnswer {
                status,
                plan: Some(PathPlan::default()),
                obstacles: Some(vec![PathObstacle::default()]),
            },
            start_index: 0,
            goal_index: 1,
            used_portals,
        }
    }

    #[test]
    fn goal_matching_prefers_the_recorded_index_then_the_first_nearby_goal() {
        let mut goals = [GoalRecord::default(); 3];
        goals[1].level = 2;
        goals[2].x = 1.0 / 65536.0;
        let xz = PlanPoint::default();
        for (prior, expected) in [(1, 1), (2, 2), (3, 0), (usize::MAX, 0)] {
            assert_eq!(match_goal(&goals, xz, prior), expected);
        }
        goals[2].x += f32::EPSILON;
        assert_eq!(match_goal(&goals, xz, 2), 0);
        assert_eq!(match_goal(&[], xz, 2), usize::MAX);
    }

    #[test]
    fn direct_search_samples_the_original_floors_then_visits_both_lots() {
        let world = world();
        let params = PlanParams::default();
        let starts = [StartRecord {
            x: 9.0,
            level: -1,
            index: 4,
            ..StartRecord::default()
        }];
        let goals = [GoalRecord {
            x: 11.0,
            level: 2,
            index: 6,
            ..GoalRecord::default()
        }];
        let mut selected = Selection { start: 9, goal: 0 };
        let answer = attempt(
            &world,
            &request(&params, &starts, &goals),
            Pass::Plan,
            &mut selected,
        )
        .unwrap();
        let Attempt::Done(result) = answer else {
            panic!("expected a direct path")
        };
        let plan = result.plan.unwrap();
        assert_eq!(result.status, 0);
        assert_eq!(plan.nodes[0].position, [9.0, -2.0, 0.0]);
        assert_eq!(plan.nodes[1].position, [11.0, 7.0, 0.0]);
        assert_eq!((plan.nodes[0].level, plan.nodes[1].level), (0, 0));
        assert_eq!(selected, Selection { start: 0, goal: 0 });
        assert_eq!(*world.processed.borrow(), [(4, 6, true)]);
        assert_eq!(*world.passages.borrow(), [1, 2]);
    }

    #[test]
    fn the_obstacle_query_does_not_build_the_direct_path() {
        let world = world();
        let params = PlanParams::default();
        let starts = [StartRecord {
            x: -2.0,
            ..StartRecord::default()
        }];
        let goals = [GoalRecord::default()];
        let query = request(&params, &starts, &goals);
        let mut selected = Selection::default();
        let Attempt::Done(result) =
            attempt(&world, &query, Pass::Obstacles, &mut selected).unwrap()
        else {
            panic!("direct path available")
        };
        assert_eq!(result.status, 0);
        assert!(
            result.plan.is_none()
                && world.processed.borrow().is_empty()
                && world.passages.borrow().is_empty()
        );
    }

    #[test]
    fn direct_search_requires_both_permission_and_clearance() {
        let params = PlanParams::default();
        let goals = [GoalRecord::default()];
        for (distance, flags, mode, clear, tests) in [
            (13.371, 0, 1, true, 0),
            (2.0, 0x80, 1, true, 0),
            (2.0, 0, 2, true, 0),
            (2.0, 0, 1, false, 1),
        ] {
            let world = World {
                world_clear: clear,
                ..world()
            };
            let starts = [StartRecord {
                x: -distance,
                ..StartRecord::default()
            }];
            let call = PlanCall {
                flags,
                mode,
                ..request(&params, &starts, &goals)
            };
            let answer = attempt(&world, &call, Pass::Plan, &mut Selection::default()).unwrap();
            assert!(matches!(answer, Attempt::World(_)));
            assert_eq!(world.outside.borrow().len(), tests);
        }
    }

    #[test]
    fn a_portal_search_can_change_the_goal_and_skip_ground_adjustment() {
        let world = World {
            special: true,
            portal: Some(portal(0, true)).into(),
            ..world()
        };
        let params = PlanParams::default();
        let starts = [StartRecord::default()];
        let goals = [
            GoalRecord {
                x: 3.0,
                ..GoalRecord::default()
            },
            GoalRecord {
                x: 4.0,
                level: 1,
                index: 7,
                ..GoalRecord::default()
            },
        ];
        let mut selected = Selection::default();
        let result = attempt(
            &world,
            &request(&params, &starts, &goals),
            Pass::Plan,
            &mut selected,
        )
        .unwrap();
        assert!(matches!(
            result,
            Attempt::Done(PlanAnswer { status: 0, .. })
        ));
        assert_eq!(selected.goal, 1);
        assert_eq!(*world.processed.borrow(), [(0, 7, false)]);
        assert!(world.passages.borrow().is_empty());
        assert_eq!(
            world
                .heights
                .borrow()
                .iter()
                .map(|&(_, kind)| kind)
                .collect::<Vec<_>>(),
            [Height::Ground, Height::Ground, Height::OffLevel]
        );
    }

    #[test]
    fn failure_five_only_uses_the_world_after_portal_search() {
        let params = PlanParams::default();
        let starts = [StartRecord::default()];
        let goals = [GoalRecord {
            x: 2.0,
            ..GoalRecord::default()
        }];
        for (status, portals, go_world) in [(5, true, true), (5, false, false), (4, true, false)] {
            let world = World {
                portal: Some(portal(status, portals)).into(),
                ..world()
            };
            let result = attempt(
                &world,
                &request(&params, &starts, &goals),
                Pass::Plan,
                &mut Selection::default(),
            )
            .unwrap();
            match result {
                Attempt::World(points) => assert!(go_world && points.retry),
                Attempt::Done(answer) => assert!(!go_world && answer.status == status),
            }
            assert!(world.outside.borrow().is_empty());
        }
    }

    #[test]
    fn a_houseboat_on_only_one_side_rules_out_a_shortcut() {
        let world = World {
            houseboat: true,
            ..world()
        };
        let params = PlanParams::default();
        let starts = [StartRecord {
            x: -1.0,
            ..StartRecord::default()
        }];
        let goals = [GoalRecord::default()];
        let answer = attempt(
            &world,
            &request(&params, &starts, &goals),
            Pass::Plan,
            &mut Selection::default(),
        )
        .unwrap();
        assert!(matches!(
            answer,
            Attempt::Done(PlanAnswer { status: 8, .. })
        ));
        assert!(world.outside.borrow().is_empty());
    }
}
