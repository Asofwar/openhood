//! Resolve the two sides of a world trip before searching the graph.

use crate::{road_network::quick_sort, route_search::candidate::is_water_path};

use super::super::{lot_entry::waypoint_xz, streets::exit_preferences};
use super::{
    approach::{Endpoints, Selection},
    links::{squared, vertex, Travel},
    retry::Pass,
    *,
};

pub(super) fn xz(at: PlanPoint) -> [f32; 2] {
    [at.x, at.z]
}

fn ranking(call: PlanCall<'_>, start: PlanPoint) -> Vec<usize> {
    let costs: Vec<_> = call
        .goals
        .iter()
        .map(|g| squared(xz(start), [g.x, g.z]) - g.weight * 1_000_000.)
        .collect();
    let mut order: Vec<_> = (0..costs.len()).collect();
    quick_sort(&mut order, &costs);
    order
}

fn graph_flags(flags: u32) -> u32 {
    (u32::from(flags & 0x0080_0000 != 0) << 6)
        | (u32::from(flags & 0x0900_8000 != 0) << 7)
        | (u32::from(flags & 0x8000 != 0) << 8)
        | (u32::from(flags & 0x40 != 0) << 9)
}

pub(super) struct Route<'a> {
    pub(super) call: PlanCall<'a>,
    pub(super) ends: Endpoints,
    pub(super) selected: Selection,
    pub(super) pass: Pass,
    pub(super) order: Vec<usize>,
    pub(super) options: [u32; 2],
    pub(super) points: [PlanPoint; 2],
    pub(super) boundary: [PlanPoint; 2],
    pub(super) exits: [LotExits; 2],
    pub(super) parts: [Option<PathPlan>; 2],
    pub(super) obstacles: Option<Vec<PathObstacle>>,
    pub(super) trip: Travel,
}

impl<'a> Route<'a> {
    pub(super) fn new(
        call: PlanCall<'a>,
        ends: Endpoints,
        mut selected: Selection,
        pass: Pass,
    ) -> Result<Self, Unsupported> {
        let (mut options, _) = exit_preferences()?;
        if ends.retry {
            for value in &mut options {
                *value |= 0x20;
            }
        }
        let mut points = ends.points;
        if let Some(g) = call.goals.get(selected.goal) {
            points[1].level = g.level
        }
        selected.start = 0;
        Ok(Self {
            call,
            ends,
            selected,
            pass,
            points,
            options,
            order: ranking(call, points[0]),
            exits: Default::default(),
            boundary: points,
            parts: Default::default(),
            obstacles: None,
            trip: Travel {
                params: *call.params,
                mode: call.mode,
                flags: graph_flags(call.flags),
                original: ends.points.map(xz),
                ..Default::default()
            },
        })
    }

    pub(super) fn prepare(&mut self, world: &impl PathWorld) -> Result<Option<u32>, Unsupported> {
        for side in 0..2 {
            let Some(lot) = self.ends.lots[side] else {
                continue;
            };
            let at = self.ends.points[side];
            let gate = &mut self.trip.ends[side];
            gate.point = xz(at);
            gate.roots = world.reached_exits(lot.id, self.call.params, at, side == 1)?;
            if gate.roots.is_empty() && side == 1 {
                for &index in &self.order {
                    let next = goal_point(self.call.goals[index]);
                    if next == at || !world.goal_clear(lot.id, next, self.call.params)? {
                        continue;
                    }
                    gate.point = xz(next);
                    gate.roots = world.reached_exits(lot.id, self.call.params, next, true)?;
                    if !gate.roots.is_empty() {
                        break;
                    }
                }
            }
            if gate.roots.is_empty() {
                return Ok(Some(if side == 0 { 5 } else { 4 }));
            }
            self.trip.flags |= 16 << side;
            if lot.submerged {
                self.options[side] &= !0x103;
            }
            gate.key = world.lot_waypoint(lot.id)?;
            self.exits[side] = world.lot_exits(
                Some(lot.id),
                self.points[side],
                self.points[1 - side],
                &gate.roots,
                self.call.params,
                self.options[side],
            )?;
        }
        if let Some(lot) = self.ends.lots[0] {
            let flags = &mut self.exits[0].flags;
            if lot.submerged {
                *flags = (*flags & !0x40) | 0x100;
                if is_water_path(self.call.params.path_type & 0xcf00) {
                    *flags |= 0x400
                }
            } else {
                *flags |= 0x40;
            }
        }
        Ok(None)
    }

    pub(super) fn refresh_goal(&mut self) {
        if self.ends.lots[0].is_none() {
            return;
        }
        let start = PlanPoint {
            level: 0,
            ..self.boundary[0]
        };
        self.points[0] = start;
        let goal = &mut self.exits[1];
        goal.min_other = f32::MAX;
        goal.max_other = f32::MIN_POSITIVE;
        for exit in &mut goal.exits {
            let dx = f64::from(start.x) - f64::from(exit.point[0]);
            let dz = f64::from(start.z) - f64::from(exit.point[1]);
            exit.other = (dx * dx + dz * dz).sqrt() as f32;
            goal.min_other = goal.min_other.min(exit.other);
            goal.max_other = goal.max_other.max(exit.other);
        }
    }

    pub(super) fn goal_flags(&mut self, world: &impl PathWorld) -> Result<(), Unsupported> {
        let Some(lot) = self.ends.lots[1] else {
            return Ok(());
        };
        let flags = &mut self.exits[1].flags;
        if !lot.submerged {
            *flags |= 0x40;
            return Ok(());
        }
        *flags &= !0x40;
        if *flags & 0x200 != 0 || self.ends.lots[0].is_some_and(|l| l.submerged) {
            return Ok(());
        }
        let connected = if self.call.flags & 0x1000_0000 != 0 {
            world.grid()?.is_some_and(|grid| {
                let [a, b] = self.ends.points.map(|p| grid.record(grid.cell(xz(p)))[0]);
                a == b
            })
        } else {
            world.same_component(self.ends.points)?
        };
        if connected {
            *flags |= 0x200
        }
        Ok(())
    }

    pub(super) fn outside(
        &self,
        world: &impl PathWorld,
        side: usize,
        from: [f32; 2],
    ) -> Result<Option<Waypoint>, Unsupported> {
        let flags = self.call.flags;
        let (water, special) = if side == 0 {
            let water = if self.ends.lots[1].is_some() {
                0x0900_8000
            } else {
                0x4900_8000
            };
            (water, 0x100 | ((flags & 0x1000_0000) >> 15))
        } else {
            (0x8900_0000, (flags >> 16) & 0x2000)
        };
        let mask = self.call.mode | special | if flags & water != 0 { 0x1000 } else { 0 };
        let to = xz(self.boundary[1 - side]);
        Ok(world
            .waypoints(
                from,
                to,
                None,
                side == 0 && self.ends.retry,
                mask,
                self.call.params,
                false,
                1,
            )?
            .into_iter()
            .next())
    }
}

/// Before the first graph walk the obstruction query uses the first position
/// in the packed tile table, even when no vertex belongs to tile zero.
fn initial_position(world: &impl PathWorld) -> Result<[f32; 2], Unsupported> {
    let components = world.components()?;
    if !components.tile(0)?.is_empty() {
        return Ok(waypoint_xz(vertex(world, [0, 0])?));
    }
    // Each empty tile occupies a single zero count. With no vertex table in
    // tile zero, the count in tile one doubles as the position record offset.
    let second = components.tile(1)?;
    let count = second.len();
    let bytes = if count == 0 {
        [0, components.tile(2)?.len() as u8]
    } else {
        // The position falls entirely within the second tile's offset table.
        // Only the two relevant bytes are needed, in file order.
        let nodes = world.graph()?.nodes.get(second).ok_or(Unsupported)?;
        let mut table = nodes
            .iter()
            .scan(2 + 2 * count, |offset, node| {
                let value = u16::try_from(*offset).ok()?;
                *offset += 5 + 3 * node.edges.len();
                Some(value.to_le_bytes())
            })
            .flatten()
            .skip(count - 1);
        [
            table.next().ok_or(Unsupported)?,
            table.next().ok_or(Unsupported)?,
        ]
    };
    Ok(bytes.map(|byte| f32::from(byte) * 0.125))
}

pub(super) fn blocker(
    world: &impl PathWorld,
    nearest: Option<Waypoint>,
    to: [f32; 2],
) -> Result<Option<PathObstacle>, Unsupported> {
    let from = match nearest {
        Some([u16::MAX, _]) => return Ok(None),
        Some(key) => waypoint_xz(vertex(world, key)?),
        None => initial_position(world)?,
    };
    let delta = [to[0] - from[0], to[1] - from[1]];
    let mut remaining = squared(from, to).sqrt();
    let step = if remaining > 0.01 { 1. / remaining } else { 1. };
    let mut t = 0f32;
    while remaining > 0. {
        let at = std::array::from_fn(|i| {
            (f64::from(from[i]) + f64::from(delta[i]) * f64::from(t)) as f32
        });
        let bits = world.point_rejection(at, std::f32::consts::FRAC_1_SQRT_2)?;
        if bits != 0 {
            let kind = if bits & 4 != 0 {
                8
            } else if bits & 0x18 != 0 {
                14
            } else if bits & 0x20 != 0 {
                8
            } else {
                1
            };
            return Ok(Some(PathObstacle {
                kind,
                x: at[0],
                z: at[1],
                ..Default::default()
            }));
        }
        if remaining - 1. == remaining {
            return Err(Unsupported);
        }
        remaining -= 1.;
        t += step;
    }
    Ok(None)
}

#[cfg(test)]
pub(super) mod tests {
    use super::super::test_world::{network, World};
    use super::*;

    pub(in crate::route_search::planner::path) fn point(x: f32) -> PlanPoint {
        PlanPoint {
            x,
            ..Default::default()
        }
    }

    pub(in crate::route_search::planner::path) fn request<'a>(
        start: &'a StartRecord,
        goals: &'a [GoalRecord],
    ) -> PlanCall<'a> {
        const PARAMS: PlanParams = PlanParams {
            path_type: 0,
            follower: 0,
            water: [0.; 3],
            pedestrian: true,
            option_1000: false,
        };
        PlanCall {
            params: &PARAMS,
            starts: std::slice::from_ref(start),
            goal: goal_point(goals[0]),
            weight: goals[0].weight,
            goals,
            flags: 0,
            mode: 1,
        }
    }

    pub(in crate::route_search::planner::path) fn trip<'a>(
        world: &World,
        call: PlanCall<'a>,
    ) -> Route<'a> {
        let points = [start_point(call.starts[0]), call.goal];
        let lots = points.map(|p| world.lot(p).unwrap());
        Route::new(
            call,
            Endpoints {
                points,
                lots,
                ..Default::default()
            },
            Selection::default(),
            Pass::Plan,
        )
        .unwrap()
    }

    #[test]
    fn only_reachable_clear_targets_replace_the_original_flood_point() {
        let world = World {
            reachable: vec![(point(1.), 7), (point(16.), 17)],
            forbidden: vec![[12., 0.]],
            ..Default::default()
        };
        let start = StartRecord {
            x: 1.,
            ..Default::default()
        };
        let goals = [(11., 4.), (16., 2.), (12., 3.), (14., 2.)].map(|(x, weight)| GoalRecord {
            x,
            weight,
            ..Default::default()
        });
        let mut r = trip(&world, request(&start, &goals));
        assert_eq!(r.order, [0, 2, 3, 1]);
        assert_eq!(r.prepare(&world).unwrap(), None);
        assert_eq!(
            *world.probes.borrow(),
            [
                (point(1.), false),
                (point(11.), true),
                (point(14.), true),
                (point(16.), true)
            ]
        );
        assert_eq!(r.trip.ends[1].roots, BTreeSet::from([17]));
        assert_eq!(r.trip.ends[1].point, [16., 0.]);
        assert_eq!(r.trip.original[1], [11., 0.]);
        assert_eq!(r.trip.flags, 0x30);
    }

    #[test]
    fn empty_sets_fail_on_the_corresponding_side() {
        let mut world = World::default();
        let start = StartRecord::default();
        let goal = GoalRecord {
            x: 12.,
            ..Default::default()
        };
        let call = request(&start, std::slice::from_ref(&goal));
        assert_eq!(trip(&world, call).prepare(&world).unwrap(), Some(5));
        world.reachable.push((point(0.), 0));
        assert_eq!(trip(&world, call).prepare(&world).unwrap(), Some(4));
    }

    #[test]
    fn submerged_exits_clear_road_preferences_and_record_the_water_family() {
        let world = World {
            submerged: true,
            reachable: vec![(point(0.), 1)],
            ..Default::default()
        };
        let start = StartRecord::default();
        let goal = GoalRecord {
            x: -14.,
            ..Default::default()
        };
        let params = PlanParams {
            path_type: 0xe00,
            ..Default::default()
        };
        let call = PlanCall {
            params: &params,
            flags: 0x808040,
            ..request(&start, std::slice::from_ref(&goal))
        };
        let mut r = trip(&world, call);
        assert_eq!(r.prepare(&world).unwrap(), None);
        assert_eq!(r.trip.flags, 0x3d0);
        assert_eq!(r.options[0] & 0x103, 0);
        assert_eq!(r.exits[0].flags & 0x540, 0x500);
    }

    #[test]
    fn replacing_the_exit_recomputes_only_the_opposite_distances() {
        let world = World::default();
        let start = StartRecord::default();
        let goal = GoalRecord {
            x: 12.,
            ..Default::default()
        };
        let mut r = trip(&world, request(&start, std::slice::from_ref(&goal)));
        r.exits[1].exits = vec![
            LotExit {
                point: [5., 4.],
                own: 14.,
                ..Default::default()
            },
            LotExit {
                point: [2., 0.],
                own: 9.,
                ..Default::default()
            },
        ];
        r.boundary[0] = point(2.);
        r.refresh_goal();
        assert_eq!(r.exits[1].exits[0].other, 5.);
        assert_eq!(r.exits[1].exits[0].own, 14.);
        assert_eq!(r.exits[1].min_other, 0.);
        assert_eq!(r.exits[1].max_other, 5.);
    }

    #[test]
    fn open_land_uses_side_specific_water_flags_and_opposite_anchor() {
        let world = World {
            keys: vec![([-20., 0.], [1, 2]), ([-3., 0.], [2, 1])],
            ..Default::default()
        };
        let start = StartRecord {
            x: -20.,
            ..Default::default()
        };
        let goal = GoalRecord {
            x: -3.,
            ..Default::default()
        };
        let call = PlanCall {
            flags: 0x50000000,
            ..request(&start, std::slice::from_ref(&goal))
        };
        let r = trip(&world, call);
        assert_eq!(r.outside(&world, 0, [-20., 0.]).unwrap(), Some([1, 2]));
        assert_eq!(r.outside(&world, 1, [-3., 0.]).unwrap(), Some([2, 1]));
        assert_eq!(
            *world.visits.borrow(),
            [([-20., 0.], 0x3101), ([-3., 0.], 1)]
        );
    }

    #[test]
    fn the_first_world_obstacle_is_reported_before_the_endpoint_only() {
        let mut world = network(&[([0, 0], 4, &[])]);
        world.forbidden = vec![[3., 0.]];
        assert_eq!(blocker(&world, Some([0, 0]), [3., 0.]).unwrap(), None);
        world.forbidden.push([2., 0.]);
        let result = blocker(&world, Some([0, 0]), [3., 0.]).unwrap().unwrap();
        assert_eq!((result.kind, result.x, result.z), (8, 2., 0.));
        assert_eq!(
            blocker(&world, Some([u16::MAX, 1]), [3., 0.]).unwrap(),
            None
        );
    }
}
