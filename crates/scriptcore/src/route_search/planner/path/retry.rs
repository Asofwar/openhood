//! Dispatch the retries of a routing job and join paths across obstacles.

use super::*;

type Answer = PlanAnswer<PathPlan>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Pass {
    Plan,
    Obstacles,
    Both,
}

impl Pass {
    pub(super) fn wants_plan(self) -> bool {
        self != Self::Obstacles
    }

    pub(super) fn wants_obstacles(self) -> bool {
        self != Self::Plan
    }

    pub(super) fn output(self) -> PlanOutput {
        if self.wants_obstacles() {
            PlanOutput::Obstacles
        } else {
            PlanOutput::Plan
        }
    }
}

impl Grid<'_> {
    pub(crate) fn cell(&self, point: [f32; 2]) -> u32 {
        self.cells.cell(point)
    }

    pub(crate) fn record(&self, cell: u32) -> [u8; 2] {
        [self.cells.region(cell), self.cells.flags(cell)]
    }

    fn contains(&self, [x, z]: [f32; 2]) -> bool {
        let [min_x, min_z, max_x, max_z] = self.bounds;
        x >= min_x && z >= min_z && x < max_x && z < max_z
    }

    fn first_region(&self, mut start: StartRecord) -> Option<StartRecord> {
        let mut sign = -4.0;
        for distance in 1..=9 {
            for [dx, dz] in [[sign, 0.0], [0.0, -sign]] {
                for _ in 0..distance {
                    start.x += dx;
                    start.z += dz;
                    let point = [start.x, start.z];
                    if self.contains(point) && self.record(self.cell(point))[0] != 0 {
                        return Some(start);
                    }
                }
            }
            sign = -sign;
        }
        None
    }
}

fn water_start(
    world: &impl PathWorld,
    start: StartRecord,
) -> Result<Option<StartRecord>, Unsupported> {
    let Some(grid) = world.grid()? else {
        return Ok(None);
    };
    if grid.record(grid.cell([start.x, start.z]))[0] != 0 {
        return Ok(None);
    }
    let at = PlanPoint {
        x: start.x,
        z: start.z,
        level: 0,
    };
    let height = world.height(at, Height::OffLevel)?;
    if world.sea_level() >= height || world.water_at(at)? {
        Ok(grid.first_region(start))
    } else {
        Ok(None)
    }
}

fn obstacle(
    world: &impl PathWorld,
    obstacles: &[PathObstacle],
) -> Result<Option<PlanPoint>, Unsupported> {
    for item in obstacles {
        if item.kind == 20 {
            continue;
        }
        let point = PlanPoint {
            x: item.x,
            z: item.z,
            level: item.level,
        };
        if matches!(item.kind, 12 | 13 | 23) {
            if let Some(lot) = world.lot(point)? {
                if world.water_wall(lot.id, point)? {
                    continue;
                }
            }
        }
        return Ok(Some(point));
    }
    Ok(None)
}

fn start_at(point: PlanPoint) -> StartRecord {
    StartRecord {
        x: point.x,
        z: point.z,
        level: point.level,
        ..StartRecord::default()
    }
}

fn distance(dx: f32, dz: f32) -> f32 {
    (dz * dz + dx * dx).sqrt()
}

fn recover(
    world: &impl PathWorld,
    call: PlanCall<'_>,
    first: StartRecord,
    search: &mut impl FnMut(PlanCall<'_>, Pass, bool) -> Result<Answer, Unsupported>,
) -> Result<Answer, Unsupported> {
    let mut obstacles = search(call, Pass::Both, true)?.obstacles;
    let mut plan = PathPlan::default();
    let mut at = start_point(first);
    let goal = call.goal;
    for step in 0..3 {
        let Some(hit) = obstacle(world, obstacles.as_deref().unwrap_or_default())? else {
            break;
        };
        let (dx, dz) = (goal.x - at.x, goal.z - at.z);
        let length = distance(dx, dz);
        if length <= f32::EPSILON {
            break;
        }

        let (back_x, back_z) = (at.x - hit.x, at.z - hit.z);
        let before = distance(back_x, back_z);
        if before > 0.5 {
            let offset = 1.0 / (2.0 * before);
            let target = GoalRecord {
                x: hit.x + offset * back_x,
                z: hit.z + offset * back_z,
                level: hit.level,
                weight: 1.0,
                ..GoalRecord::default()
            };
            let short = PlanCall {
                starts: &[start_at(at)],
                goal: goal_point(target),
                weight: target.weight,
                goals: &[target],
                ..call
            };
            let result = search(short, Pass::Plan, false)?;
            if result.status == 0 {
                plan.nodes.extend(result.plan.ok_or(Unsupported)?.nodes);
                at = short.goal;
            }
        }

        // Use the direction from before the partial path, even when it bent.
        let scale = 1.0 / length;
        at.x += scale * dx;
        at.z += scale * dz;
        let floors = at.level.wrapping_sub(goal.level).wrapping_abs();
        if floors as f32 * 3.0 > distance(at.x - goal.x, at.z - goal.z) {
            at.level += if at.level > goal.level { -1 } else { 1 };
        }
        if step < 2 {
            let next = PlanCall {
                starts: &[start_at(at)],
                ..call
            };
            let result = search(next, Pass::Both, true)?;
            if result.status == 0 {
                plan.nodes.extend(result.plan.ok_or(Unsupported)?.nodes);
                return Ok(Answer {
                    status: 0,
                    plan: Some(plan),
                    obstacles: None,
                });
            }
            obstacles = result.obstacles;
        }
    }
    plan.append_straight(
        at,
        world.height(at, Height::Surface)?,
        goal,
        world.height(goal, Height::Surface)?,
    );
    Ok(Answer {
        status: 0,
        plan: Some(plan),
        obstacles: None,
    })
}

/// The last argument of the callback distinguishes partial paths with private
/// endpoints from attempts that can replace the job's selected indices.
pub(super) fn run(
    world: &impl PathWorld,
    mut call: PlanCall<'_>,
    output: PlanOutput,
    mut search: impl FnMut(PlanCall<'_>, Pass, bool) -> Result<Answer, Unsupported>,
) -> Result<Answer, Unsupported> {
    let pass = match output {
        PlanOutput::Plan => Pass::Plan,
        PlanOutput::Obstacles => Pass::Obstacles,
    };
    let mut result = search(call, pass, true)?;
    if result.status == 8 {
        return Ok(result);
    }
    if result.status == 6 {
        call.flags |= 0x80_0000;
        result = search(call, pass, true)?;
    }

    if let Some(&start) = call.starts.first().filter(|_| result.status != 0) {
        if let Some(moved) = water_start(world, start)? {
            call.flags |= 0x1100_0000;
            result = search(
                PlanCall {
                    starts: &[moved],
                    ..call
                },
                pass,
                true,
            )?;
        }
        if result.status != 0 && call.flags & 0x400 != 0 && pass.wants_plan() {
            return recover(world, call, start, &mut search);
        }
    }
    if result.status != 5 || call.goals.len() < 2 {
        return Ok(result);
    }

    let mut retry = |target: GoalRecord| {
        search(
            PlanCall {
                goal: goal_point(target),
                weight: target.weight,
                ..call
            },
            pass,
            true,
        )
    };
    if let &[first, second] = call.goals {
        return retry(if call.goal == goal_point(first) {
            second
        } else {
            first
        });
    }
    let lot = |at| world.lot(at).map(|value| value.map(|lot| lot.id));
    let mut visited = BTreeSet::from([lot(call.goal)?]);
    for &target in call.goals {
        if visited.insert(lot(goal_point(target))?) {
            result = retry(target)?;
            if result.status == 0 {
                return Ok(result);
            }
        }
    }
    result.status = 5;
    Ok(result)
}
