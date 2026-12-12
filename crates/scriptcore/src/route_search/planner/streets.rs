//! The outdoor part of a world path. See docs/scriptcore/RouteStreets.md.

mod closest;
mod components;
mod exits;
mod lanes;
mod preferences;
mod ray;
mod waypoints;

#[cfg(native_stubs)]
pub(crate) mod world;

#[cfg(all(test, native_stubs))]
mod installed;

#[cfg(all(test, native_stubs))]
mod saved_links;

#[cfg(test)]
mod reselect_tests;

pub(crate) use components::Components;
pub(crate) type UpdatedExits = std::collections::BTreeMap<usize, bool>;

use super::{
    job::{PlanParams, PlanPoint},
    path::{self, LotExits, PathPlan, PathWorld, PlanNode, Waypoint},
};
use crate::route_plan::Unsupported;

pub(crate) fn exit_preferences() -> Result<([u32; 2], f32), Unsupported> {
    preferences::options()
}

pub(crate) fn mark_crossings() -> Result<bool, Unsupported> {
    preferences::crossings()
}

/// After a lot plan, a visible exit near an interior bend can replace the
/// original contact. Keep only the part leading to or from that bend.
pub(crate) fn reselect(
    world: &impl PathWorld,
    side: &LotExits,
    plan: &mut PathPlan,
    params: &PlanParams,
    start: bool,
) -> Result<Option<Waypoint>, Unsupported> {
    let Some(lot) = side.lot else { return Ok(None) };
    let len = plan.nodes.len();
    if len < 3 {
        return Ok(None);
    }
    let same_level = |n: &PlanNode| i32::from(n.level) == side.level;
    // A ground-level portal divides the plan. Neither scan crosses it.
    if plan.nodes[1..len - 1]
        .iter()
        .any(|n| same_level(n) && matches!(n.kind, 2 | 3))
    {
        return Ok(None);
    }
    let (options, limit) = exit_preferences()?;
    let options = options[usize::from(!start)] | 0xc4;
    let clear = |[x, z]: Point, [tx, tz]: Point, level| {
        path::clear_ray(
            world,
            PlanPoint { x, z, level: 0 },
            PlanPoint {
                x: tx,
                z: tz,
                level,
            },
            params,
        )
    };
    for step in 1..len - 1 {
        let index = if start { step } else { len - 1 - step };
        let node = &plan.nodes[index];
        if node.flags & 0x1c == 0 || !same_level(node) {
            continue;
        }
        let [x, _, z] = node.position;
        let Some(exit) = closest::nearest(side, [x, z], options, limit, clear)? else {
            continue;
        };
        let [px, pz] = world
            .exit_point(lot, exit.waypoint, true)?
            .ok_or(Unsupported)?;
        let endpoint = PlanNode {
            position: [px, -100., pz],
            level: side.level as i16,
            ..PlanNode::default()
        };
        const EPS: f32 = 1. / 65_536.;
        let duplicate = (px - x).abs() < EPS && (pz - z).abs() < EPS;
        if start {
            plan.nodes.truncate(index + 1);
            if !duplicate {
                plan.nodes.push(endpoint);
            }
        } else {
            plan.nodes.drain(..index);
            if !duplicate {
                plan.nodes.insert(0, endpoint);
            }
        }
        return Ok(Some(exit.waypoint));
    }
    Ok(None)
}

/// Houseboats may occupy the strip immediately beyond the high-Z edge.
#[cfg(native_stubs)]
pub(crate) fn off_world(extents: [f32; 4], point: Point) -> bool {
    crate::resources::installed_product_flags() & 0x4_0000 != 0 && in_extension(extents, point)
}

fn in_extension([min_x, _, max_x, max_z]: [f32; 4], [x, z]: Point) -> bool {
    min_x <= x && x < max_x && max_z < z && z < max_z + 2048.
}

type Point = [f32; 2];

fn sub(a: Point, b: Point) -> Point {
    [a[0] - b[0], a[1] - b[1]]
}

fn add(a: Point, b: Point) -> Point {
    [a[0] + b[0], a[1] + b[1]]
}

fn scale(v: Point, k: f32) -> Point {
    [v[0] * k, v[1] * k]
}

fn dot(a: Point, b: Point) -> f32 {
    a[0] * b[0] + a[1] * b[1]
}

fn cross(a: Point, b: Point) -> f32 {
    a[0] * b[1] - a[1] * b[0]
}

fn distance(a: Point, b: Point) -> f64 {
    let dx = f64::from(a[0]) - f64::from(b[0]);
    let dz = f64::from(a[1]) - f64::from(b[1]);
    (dx * dx + dz * dz).sqrt()
}

fn unit(v: Point) -> Option<Point> {
    if v[0].abs() <= f32::EPSILON && v[1].abs() <= f32::EPSILON {
        None
    } else {
        Some(scale(v, distance(v, [0.0; 2]).recip() as f32))
    }
}
