//! End-to-end plans over the synthetic path world.

use super::tests::n;
use super::*;
use crate::route_search::planner::path::{test_world::World, Height};

impl saved::Terrain for World {
    fn nearby_lot(&self, p: Xz, margin: f32) -> Result<Option<&LotView>, Unsupported> {
        Ok(self
            .lots
            .iter()
            .find(|lot| boundary::within(lot, p, margin)))
    }
    fn on_surface(&self, _: Xz, _: bool) -> Result<bool, Unsupported> {
        Ok(false)
    }
    fn crossings_enabled(&self) -> Result<bool, Unsupported> {
        Ok(false)
    }
    fn island_routes(&self) -> bool {
        true
    }
    fn trace(&self, _: &'static str) {}
}

impl surface::SurfaceWorld for World {
    fn basement(&self, _: PlanPoint) -> Result<bool, Unsupported> {
        Ok(false)
    }
    fn special_lot(&self, p: PlanPoint) -> Result<bool, Unsupported> {
        Ok(self.lot(p)?.is_some_and(|lot| lot.special))
    }
}

impl water::WaterWorld for World {
    fn water_floor(&self, p: PlanPoint, _: bool, _: bool) -> Result<f32, Unsupported> {
        self.height(p, Height::Ground)
    }
    fn water_surface(&self, p: PlanPoint, _: bool, _: bool) -> Result<(f32, bool), Unsupported> {
        Ok((self.height(p, Height::Surface)?, false))
    }
    fn pond_level(&self, _: PlanPoint, _: bool) -> Result<Option<f32>, Unsupported> {
        Ok(None)
    }
    fn swimming_lot(&self, _: PlanPoint, _: f32) -> Result<bool, Unsupported> {
        Ok(true)
    }
    fn pond_on_lot(&self, _: PlanPoint) -> Result<Option<bool>, Unsupported> {
        Ok(None)
    }
    fn water_travel(&self) -> Result<Option<(f32, u64)>, Unsupported> {
        Ok(self.enabled.then_some((4.0, 73)))
    }
}

impl sail::SailWorld for World {
    fn sail_lot(&self, p: PlanPoint) -> Result<Option<(u64, bool)>, Unsupported> {
        Ok(self.lot(p)?.map(|lot| (lot.id, false)))
    }
    fn sail_room(&self, _: u64, _: PlanPoint) -> Result<u16, Unsupported> {
        Ok(0)
    }
    fn sail_host(&self) -> Result<bool, Unsupported> {
        Ok(self.enabled)
    }
    fn sail_open(&self, _: PlanPoint, _: Option<u64>, _: &PlanParams) -> Result<bool, Unsupported> {
        Ok(true)
    }
}

impl stroller::StrollerWorld for World {
    fn stroller_restricted(&self, _: &PlanNode) -> Result<bool, Unsupported> {
        Ok(false)
    }
    fn stroller_height(&self, n: &PlanNode) -> Result<f32, Unsupported> {
        self.height(point(xz(n), i32::from(n.level)), Height::Surface)
    }
    fn stroller_limits(&self) -> Result<(f32, f32), Unsupported> {
        Ok((1.0, 0.25))
    }
}

fn request(
    world: &World,
    flags: u32,
    adjust: bool,
    plan: &mut PathPlan,
) -> Result<bool, Unsupported> {
    let start = StartRecord {
        x: -3.0,
        z: 0.0,
        ..StartRecord::default()
    };
    let goal = GoalRecord {
        x: -2.0,
        z: 0.0,
        ..GoalRecord::default()
    };
    let params = PlanParams {
        water: [1.5, 0.0, 0.0],
        ..PlanParams::default()
    };
    postprocess(world, plan, &start, &goal, flags, adjust, &params)
}

fn route() -> PathPlan {
    PathPlan {
        nodes: vec![n(-3.0, 0.0, 6), n(-2.0, 0.0, 7)],
    }
}

fn world() -> World {
    World {
        sea: -100.0,
        world_clear: true,
        lot_clear: true,
        enabled: true,
        ..World::default()
    }
}

#[test]
fn dry_route_with_water_modes_keeps_both_endpoints_and_uses_surface_height() {
    for flags in [0, 0x8000, 0x0100_8000, 0x0100_8400, 0x0900_8000] {
        let terrain = world();
        let mut plan = route();
        assert_eq!(request(&terrain, flags, true, &mut plan), Ok(true));
        let first = plan.nodes.first().unwrap();
        let last = plan.nodes.last().unwrap();
        assert_eq!(first.position, [-3.0, 1.0, 0.0]);
        assert_eq!(last.position, [-2.0, 1.0, 0.0]);
        assert_eq!((first.kind, last.kind), (6, 7));
        assert!(plan
            .nodes
            .iter()
            .all(|n| n.position[1] == 1.0 && n.flags & 0x1980 == 0));
    }
}

#[test]
fn a_disabled_adjustment_uses_the_floor_and_keeps_ray_modes_distinct() {
    let terrain = world();
    let mut plan = route();
    plan.nodes.insert(1, n(-2.5, 0.125, 0));
    assert_eq!(request(&terrain, 0, false, &mut plan), Ok(true));
    assert!(plan.nodes.iter().all(|node| node.position[1] == 0.0));
    let rays = terrain.outside.borrow();
    assert_eq!(rays[0].0, 0x7d);
    assert!(rays.iter().any(|r| r.0 == 0x59));
    assert!(rays.iter().all(|r| r.3 == 0.25 && r.4 == 1.0));
}

#[test]
fn water_pass_can_stop_before_projecting_or_cleaning_markers() {
    let terrain = World {
        enabled: false,
        ..world()
    };
    let mut plan = route();
    plan.nodes[0].kind = 8;
    assert_eq!(request(&terrain, 0x0100_0000, true, &mut plan), Ok(false));
    assert_eq!(plan.nodes[0].kind, 8);
    assert_eq!(plan.nodes[0].position[1], 3.0);
}

#[test]
fn an_unrepresentable_span_reaches_the_caller_before_height_checks() {
    let terrain = world();
    let mut plan = route();
    plan.nodes[1].position[0] = -f32::MAX;
    assert_eq!(request(&terrain, 0, true, &mut plan), Err(Unsupported));
    assert!(terrain.heights.borrow().is_empty());
}
