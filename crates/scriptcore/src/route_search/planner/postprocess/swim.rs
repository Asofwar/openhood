//! Water groups and ocean portal transitions. See RoutePostprocessSwim.md.

use super::water::{along, place, point, squared, water_kind, xz, WaterWorld, DEPTH, SWIM, WADE};
use super::{PlanNode, PlanParams, PostprocessWorld, Unsupported};

mod depth;
mod portals;

const APPROACH: f32 = 0.1;

/// Only the accumulated distance is stored as a single-precision value.
fn advance(total: f32, a: PlanNode, b: PlanNode) -> f32 {
    let dx = f64::from(b.position[0]) - f64::from(a.position[0]);
    let dz = f64::from(b.position[2]) - f64::from(a.position[2]);
    (f64::from(total) + (dx * dx + dz * dz).sqrt()) as f32
}

pub(super) fn prepare(
    world: &impl PostprocessWorld,
    nodes: &mut [PlanNode],
    flags: u32,
) -> Result<bool, Unsupported> {
    mark_runs(world, nodes, flags, world.sea_level())?;
    Ok(true)
}

fn mark_runs(
    world: &impl WaterWorld,
    nodes: &mut [PlanNode],
    flags: u32,
    sea: f32,
) -> Result<(), Unsupported> {
    let threshold = world.water_travel()?.map_or(0.0, |(minimum, _)| minimum);
    let mut skip = flags & (1 << 30) != 0;
    let mut start = None;
    let mut length = 0.0;
    for i in 0..=nodes.len() {
        if let Some(&node) = nodes.get(i) {
            if matches!(node.data, 19..=21)
                || water_kind(
                    world,
                    point(xz(node), node.level),
                    1.5,
                    sea,
                    false,
                    None,
                    true,
                )? != 0
            {
                if !skip {
                    if start.is_some() {
                        length = advance(length, nodes[i - 1], node);
                    } else {
                        start = Some(i);
                        length = 0.0;
                    }
                }
                continue;
            }
        } else if flags & (1 << 31) != 0 {
            break;
        }
        skip = false;
        if let Some(first) = start.take() {
            if length < threshold {
                for node in &mut nodes[first..i] {
                    node.flags |= 0x2000;
                }
            }
        }
    }
    Ok(())
}

fn surface(world: &impl WaterWorld, pos: [f32; 2], bridges: bool) -> Result<f32, Unsupported> {
    let p = point(pos, 0);
    let pond = world.pond_level(p, bridges)?.is_some();
    Ok(world.water_surface(p, bridges, pond)?.0)
}

fn before(a: PlanNode, b: PlanNode) -> Option<[f32; 2]> {
    let length = squared(xz(a), xz(b)).sqrt();
    (length > APPROACH).then(|| along(xz(a), xz(b), (length - APPROACH) / length))
}

pub(super) fn process(
    world: &impl PostprocessWorld,
    nodes: &mut Vec<PlanNode>,
    flags: u32,
    params: &PlanParams,
) -> Result<bool, Unsupported> {
    process_water(world, nodes, flags, params, world.sea_level())
}

fn process_water(
    world: &impl WaterWorld,
    nodes: &mut Vec<PlanNode>,
    flags: u32,
    params: &PlanParams,
    sea: f32,
) -> Result<bool, Unsupported> {
    let [limit, entry, exit] = params.water;
    depth::classify(world, nodes, flags, sea, limit)?;
    depth::regroup(nodes);
    let Some((_, owner)) = world.water_travel()? else {
        return Ok(false);
    };
    *nodes = portals::pair(world, nodes, owner, entry, exit)?;
    Ok(true)
}

pub(super) fn finish(
    world: &impl WaterWorld,
    nodes: &mut Vec<PlanNode>,
) -> Result<bool, Unsupported> {
    let mut path = Vec::with_capacity(nodes.len());
    for (i, mut node) in nodes.iter().copied().enumerate() {
        let next = nodes.get(i + 1).unwrap_or(&node);
        let water = next.flags & DEPTH;
        if water != 0 && next.kind == 2 {
            node.kind = 12;
            if let Some(&previous) = path.last() {
                if let Some(pos) = before(previous, node) {
                    let y = if water == WADE {
                        world.water_floor(point(pos, 0), true, false)?
                    } else {
                        node.position[1]
                    };
                    path.push(place(previous, pos, y));
                }
            }
        }
        path.push(node);
    }
    *nodes = path;
    Ok(true)
}

#[cfg(test)]
mod tests;
