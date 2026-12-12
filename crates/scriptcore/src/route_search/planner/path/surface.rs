//! Costed four-metre grid sections inside a world route.

use std::cell::Cell;

use super::super::local::{plan_lot, SegmentCost};
use super::{PathObstacle, PathPlan, PathWorld, PlanCall, PlanPoint, Unsupported, WorldGrid};

struct WorldCost<'a, W> {
    world: &'a W,
    grid: &'a WorldGrid,
    call: PlanCall<'a>,
    penalty: f32,
    error: Cell<Option<Unsupported>>,
}

impl<'a, W: PathWorld> WorldCost<'a, W> {
    fn new(world: &'a W, grid: &'a WorldGrid, call: PlanCall<'a>, trespass: f32) -> Self {
        let penalty = if call.flags & 0x800000 != 0 {
            10.0
        } else {
            trespass
        };
        Self {
            world,
            grid,
            call,
            penalty,
            error: Cell::new(None),
        }
    }

    fn cost(&self, from: [f32; 2], to: [f32; 2]) -> Result<f64, Unsupported> {
        let endpoint = PlanPoint {
            x: to[0],
            z: to[1],
            level: 0,
        };
        let underwater = self.grid.flags(self.grid.cell(to)) & 1 != 0
            && self.world.lot(endpoint)?.is_some_and(|lot| lot.submerged);
        let dx = f64::from(to[0]) - f64::from(from[0]);
        let dz = f64::from(to[1]) - f64::from(from[1]);
        let mut cost = ((dx * dx + dz * dz).sqrt() * 0.25) as f32;
        if self
            .world
            .segment_blocked(from, to, self.call.params, true)?
        {
            cost *= 40.0;
        }
        let multiplier = if underwater { self.penalty } else { 1.0 };
        Ok(f64::from(multiplier) * f64::from(cost))
    }
}

impl<W: PathWorld> SegmentCost for WorldCost<'_, W> {
    fn segment_cost(&self, from: [f32; 2], to: [f32; 2]) -> f64 {
        // The grid search accepts a scalar only. Discard the entire search
        // after a failed cost query, even if another path was found.
        self.cost(from, to).unwrap_or_else(|error| {
            self.error.set(Some(error));
            f64::from(f32::MAX)
        })
    }
}

#[derive(Clone, Copy, Debug)]
pub(super) struct SurfaceRun {
    pub(super) cells: [u32; 2],
    pub(super) points: [[f32; 2]; 2],
}

impl SurfaceRun {
    pub(super) fn append(
        self,
        world: &impl PathWorld,
        grid: &WorldGrid,
        call: PlanCall<'_>,
        trespass: f32,
        plan: &mut PathPlan,
        obstacles: Option<&mut Vec<PathObstacle>>,
    ) -> Result<u32, Unsupported> {
        if grid.width == 0 || grid.height == 0 {
            return Ok(5);
        }
        let cost = WorldCost::new(world, grid, call, trespass);
        let mut cells = Vec::new();
        let found = plan_lot(
            &grid.lot_grid(),
            &cost,
            call.params.path_type,
            self.cells[0],
            self.points[0],
            self.cells[1],
            self.points[1],
            &mut cells,
        );
        if let Some(error) = cost.error.get() {
            return Err(error);
        }
        if !found {
            return Ok(5);
        }
        Ok(
            if world.append_lot(&call, &cells, self.points, plan, obstacles)? {
                0
            } else {
                6
            },
        )
    }
}

#[cfg(test)]
mod tests {
    use super::super::{test_world::World, PlanParams};
    use super::*;

    fn grid() -> WorldGrid {
        let mut grid = WorldGrid {
            width: 3,
            height: 2,
            cells: vec![[1, 0]; 6],
            ..WorldGrid::default()
        };
        grid.layers[0] = vec![1; 6];
        grid.cells[1] = [1, 1];
        grid
    }

    fn call(params: &PlanParams, flags: u32) -> PlanCall<'_> {
        PlanCall {
            params,
            starts: &[],
            goals: &[],
            goal: PlanPoint::default(),
            weight: 1.0,
            flags,
            mode: 1,
        }
    }

    #[test]
    fn submerged_cost_applies_only_at_marked_destinations() {
        let grid = grid();
        let world = World {
            submerged: true,
            blocked: Some(true),
            ..World::default()
        };
        let params = PlanParams::default();
        let sample = |flags| WorldCost::new(&world, &grid, call(&params, flags), 2.5);
        let cost = sample(0);
        assert_eq!(cost.segment_cost([2.0, 2.0], [6.0, 2.0]), 100.0);
        assert_eq!(cost.segment_cost([6.0, 2.0], [2.0, 2.0]), 40.0);
        assert_eq!(sample(0x800000).segment_cost([2.0, 2.0], [6.0, 2.0]), 400.0);
        assert!(world.segments.borrow().iter().all(|&(.., water)| water));
    }

    #[test]
    fn fractional_endpoint_cost_rounds_the_quarter_length_before_the_penalty() {
        let grid = grid();
        let world = World {
            submerged: false,
            blocked: Some(false),
            ..World::default()
        };
        let params = PlanParams::default();
        let cost = WorldCost::new(&world, &grid, call(&params, 0), 3.0);
        assert_eq!(
            cost.segment_cost([2.0, 1.0], [5.0, 3.0]),
            f64::from((13_f64.sqrt() / 4.0) as f32)
        );
    }

    const RUN: SurfaceRun = SurfaceRun {
        cells: [0, 2],
        points: [[0.75, 1.0], [9.5, 1.5]],
    };

    #[test]
    fn passes_exact_endpoints_and_distinguishes_the_two_failure_codes() {
        let mut grid = grid();
        let params = PlanParams::default();
        let request = call(&params, 0);
        let world = World {
            blocked: Some(false),
            ..World::default()
        };
        assert_eq!(
            RUN.append(&world, &grid, request, 2.0, &mut PathPlan::default(), None),
            Ok(6)
        );
        assert_eq!(world.additions.borrow()[0].first(), Some(&0));
        assert_eq!(world.additions.borrow()[0].last(), Some(&2));
        assert!(world
            .segments
            .borrow()
            .iter()
            .any(|(p, _, _)| *p == RUN.points[0]));
        assert!(world
            .segments
            .borrow()
            .iter()
            .any(|(_, p, _)| *p == RUN.points[1]));
        grid.cells[2][0] = 2;
        assert_eq!(
            RUN.append(&world, &grid, request, 2.0, &mut PathPlan::default(), None),
            Ok(5)
        );
        assert_eq!(world.additions.borrow().len(), 1);
    }

    #[test]
    fn an_unsupported_segment_cannot_become_a_completed_route() {
        let world = World {
            append_ok: true,
            ..World::default()
        };
        let params = PlanParams::default();
        let answer = RUN.append(
            &world,
            &grid(),
            call(&params, 0),
            2.0,
            &mut PathPlan::default(),
            None,
        );
        assert_eq!(answer, Err(Unsupported));
        assert!(world.additions.borrow().is_empty());
    }

    #[test]
    fn a_single_region_can_start_and_end_in_one_cell() {
        let world = World {
            append_ok: true,
            blocked: Some(false),
            ..World::default()
        };
        let span = SurfaceRun {
            cells: [0, 0],
            points: [[0.25, 0.25], [2.5, 1.25]],
        };
        let params = PlanParams::default();
        assert_eq!(
            span.append(
                &world,
                &grid(),
                call(&params, 0),
                2.0,
                &mut PathPlan::default(),
                None
            ),
            Ok(0)
        );
        assert_eq!(world.additions.borrow()[0], [0]);
    }
}
