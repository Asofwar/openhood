//! Refine a world plan before splitting it into movement intervals.
//! See docs/scriptcore/RoutePostprocess.md.

use super::job::{GoalRecord, PlanParams, PlanPoint, StartRecord};
use super::path::{intersect as intersection, Lot, PathPlan, PathWorld, PlanNode, Ray};
use crate::route_plan::Unsupported;
use crate::route_search::world_lot::LotView;

mod boundary;
mod densify;
mod pond;
mod sail;
mod saved;
mod shortcut;
mod smooth;
#[cfg(native_stubs)]
pub(crate) use smooth::smooth_connections;
mod stroller;
mod surface;
mod swim;
mod water;

#[cfg(test)]
mod pipeline;
#[cfg(test)]
mod tests;

type Xz = [f32; 2];

/// The full query set for walking and changes of movement mode.
pub(crate) trait PostprocessWorld:
    PathWorld + saved::Terrain + surface::SurfaceWorld + sail::SailWorld + stroller::StrollerWorld
{
}

impl<W> PostprocessWorld for W where
    W: PathWorld
        + saved::Terrain
        + surface::SurfaceWorld
        + sail::SailWorld
        + stroller::StrollerWorld
{
}

/// Refine a successful plan in place. Some callers keep the partial plan on
/// a failed pass, while the final world search turns that result into status 7.
pub(crate) fn postprocess(
    world: &impl PostprocessWorld,
    plan: &mut PathPlan,
    start: &StartRecord,
    goal: &GoalRecord,
    flags: u32,
    adjust: bool,
    params: &PlanParams,
) -> Result<bool, Unsupported> {
    let nodes = &mut plan.nodes;
    let allow_stroller = flags & 0x800 != 0;
    let allow_boat = flags & 0x8000 != 0;
    let allow_swim = flags & 0x0100_0000 != 0;
    let allow_pond = flags & 0x0800_0000 != 0;
    let ray = Ray {
        mask: 0x59,
        permit_obstacles: flags & 0x400 != 0,
    };
    let checks = saved::Checks { world, params, ray };
    world.trace("postprocess.boundary");
    boundary::prepare(&checks, nodes)?;
    collapse_pairs(nodes, flags);
    world.trace("postprocess.shorten");
    let shortcuts = saved::Checks {
        ray: Ray { mask: 0x7D, ..ray },
        ..checks
    };
    shortcut::shorten(
        &shortcuts,
        nodes,
        ray.permit_obstacles,
        world.crossings_enabled()?,
    )?;
    uncross(nodes);
    if allow_boat && allow_swim {
        world.trace("postprocess.water_start");
        if !swim::prepare(world, nodes, flags)? {
            return Ok(false);
        }
    }
    world.trace("postprocess.smooth");
    smooth::interpolate(&checks, nodes, start.facing, goal.facing, flags)?;
    smooth::split_turns(nodes);
    if allow_stroller {
        world.trace("postprocess.stroller_start");
        if !stroller::prepare(world, nodes, goal)? {
            return Ok(false);
        }
    }
    world.trace("postprocess.densify");
    densify::densify(&checks, nodes, flags)?;
    if allow_boat {
        world.trace("postprocess.sail");
        if !sail::process(world, nodes, flags, params)? {
            return Ok(false);
        }
    }
    if allow_swim {
        world.trace("postprocess.swim");
        if !swim::process(world, nodes, flags, params)? {
            return Ok(false);
        }
    }
    if allow_pond {
        world.trace("postprocess.pond");
        if !pond::process(world, nodes)? {
            return Ok(false);
        }
    }
    world.trace("postprocess.surface");
    if !surface::apply(world, nodes, world.sea_level(), params.water[0], adjust)? {
        return Ok(false);
    }
    if allow_stroller {
        world.trace("postprocess.stroller_end");
        if !stroller::finish(world, nodes, flags, goal)? {
            return Ok(false);
        }
    }
    if allow_swim {
        world.trace("postprocess.water_end");
        if !swim::finish(world, nodes)? {
            return Ok(false);
        }
    }
    clear_markers(nodes);
    Ok(true)
}

fn xz(node: &PlanNode) -> Xz {
    [node.position[0], node.position[2]]
}

fn set_xz(node: &mut PlanNode, [x, z]: Xz) {
    node.position[0] = x;
    node.position[2] = z;
}

fn point([x, z]: Xz, level: i32) -> PlanPoint {
    PlanPoint { x, z, level }
}

fn same_floor(a: &PlanNode, b: &PlanNode) -> bool {
    a.level == b.level || a.data != 0 || b.data != 0
}

fn tiny(v: Xz) -> bool {
    v.iter().all(|x| x.abs() <= f32::EPSILON)
}

fn distance_sq(a: Xz, b: Xz) -> f32 {
    let v = delta(a, b);
    dot(v, v)
}

fn delta(a: Xz, b: Xz) -> Xz {
    [b[0] - a[0], b[1] - a[1]]
}

fn dot(a: Xz, b: Xz) -> f32 {
    a[0] * b[0] + a[1] * b[1]
}

fn unit([x, z]: Xz) -> Xz {
    let inv = (1.0 / (f64::from(x).powi(2) + f64::from(z).powi(2)).sqrt()) as f32;
    [x * inv, z * inv]
}

fn offset(p: Xz, direction: Xz, distance: f32) -> Xz {
    [
        p[0] + direction[0] * distance,
        p[1] + direction[1] * distance,
    ]
}

fn uncross(nodes: &mut [PlanNode]) {
    for i in 0..nodes.len().saturating_sub(3) {
        let [a, b, c, d] = &mut nodes[i..i + 4] else {
            unreachable!()
        };
        if matches!(b.kind, 2 | 3) || matches!(c.kind, 2 | 3) {
            continue;
        }
        if let Some(hit) = intersection(xz(a), xz(b), xz(c), xz(d)) {
            set_xz(b, offset(xz(a), delta(xz(a), hit), 0.9));
            set_xz(c, offset(xz(d), delta(xz(d), hit), 0.9));
        }
    }
}

fn collapse_pairs(nodes: &mut [PlanNode], flags: u32) {
    if nodes.len() < 4 || flags & 0xC000_0280 != 0 {
        return;
    }
    let special = |n: &PlanNode| matches!(n.kind, 1 | 10 | 11);
    for i in 0..nodes.len() - 1 {
        if special(&nodes[i])
            && nodes[i].kind == nodes[i + 1].kind
            && !(i > 0 && special(&nodes[i - 1]))
            && !nodes.get(i + 2).is_some_and(special)
        {
            nodes[i].kind = 0;
            nodes[i + 1].kind = 0;
        }
    }
}

fn clear_markers(nodes: &mut [PlanNode]) {
    for node in nodes {
        if matches!(node.kind, 8..=10) {
            node.kind = 0;
        }
    }
}
