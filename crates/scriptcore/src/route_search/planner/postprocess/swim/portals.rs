//! Ocean portal endpoints and approach points.

use super::{
    along, before, place, point, squared, surface, xz, PlanNode, Unsupported, WaterWorld, APPROACH,
    DEPTH, SWIM, WADE,
};

/// Estimate for a nonnegative squared distance. The local SSE unit uses ten
/// fraction bits of the operand and returns twelve fraction bits of precision.
pub(super) fn estimate(value: f32) -> f32 {
    const INPUT_BIN: u32 = 1 << (23 - 10);
    const OUTPUT_BIN: u32 = 1 << (23 - 12);
    if value < f32::MIN_POSITIVE {
        return f32::INFINITY;
    }
    if !value.is_finite() {
        return 1.0 / value;
    }
    let middle = f32::from_bits((value.to_bits() & !(INPUT_BIN - 1)) + INPUT_BIN / 2);
    let inverse = (1.0 / f64::from(middle).sqrt()) as f32;
    f32::from_bits((inverse.to_bits() + OUTPUT_BIN / 2) & !(OUTPUT_BIN - 1))
}

fn direction(a: [f32; 2], b: [f32; 2]) -> [f32; 2] {
    let square = squared(a, b);
    let mut inverse = estimate(square);
    for _ in 0..2 {
        inverse += (1.0 - inverse * inverse * square) * (0.5 * inverse);
    }
    std::array::from_fn(|i| (b[i] - a[i]) * inverse)
}

fn portal(mut node: PlanNode, kind: u32, owner: u64) -> PlanNode {
    node.kind = kind;
    node.tag = 0xB0C2;
    node.object = owner;
    node
}

/// Insert the exit in the direction of the first node outside the radius.
fn enter(
    path: &mut Vec<PlanNode>,
    node: PlanNode,
    origin: [f32; 2],
    radius: f32,
    owner: u64,
) -> bool {
    let distance = squared(origin, xz(node)).sqrt();
    if distance <= radius {
        return false;
    }
    let to = along(origin, xz(node), radius / distance);
    if path.len() > 2 {
        let index = path.len() - 2;
        let support = path[index];
        let pos = xz(support);
        let dir = direction(pos, xz(node));
        let shifted = std::array::from_fn(|i| pos[i] - APPROACH * dir[i]);
        path.insert(index, place(support, shifted, support.position[1]));
    }
    let exit = place(node, to, node.position[1]);
    path.push(portal(exit, 3, owner));
    true
}

/// Look backwards for an approach beyond the radius, replacing the near tail.
fn leave(
    world: &impl WaterWorld,
    path: &mut Vec<PlanNode>,
    next: PlanNode,
    radius: f32,
    owner: u64,
) -> Result<bool, Unsupported> {
    let center = xz(next);
    let Some(index) = path
        .iter()
        .rposition(|n| squared(xz(*n), center).sqrt() > radius)
    else {
        return Ok(false);
    };
    path.truncate(index + 1);
    path[index].kind = 0;
    let base = path[index];
    let length = squared(xz(base), center).sqrt();
    let pos = along(xz(base), center, (length - radius) / length);
    let entry = place(base, pos, base.position[1]);
    if let Some(q) = before(base, entry) {
        path.push(place(base, q, surface(world, q, false)?));
    }
    path.push(portal(entry, 2, owner));
    path.push(portal(next, 3, owner));
    Ok(true)
}

pub(super) fn pair(
    world: &impl WaterWorld,
    nodes: &[PlanNode],
    owner: u64,
    entry: f32,
    exit: f32,
) -> Result<Vec<PlanNode>, Unsupported> {
    let mut path = Vec::with_capacity(nodes.len());
    let mut pending = None;
    let mut i = 0;
    while i < nodes.len() {
        let node = nodes[i];
        let next = nodes.get(i + 1).copied().unwrap_or(node);
        i += 1;
        if let Some(origin) = pending {
            if enter(&mut path, node, origin, entry, owner) {
                pending = None;
                path.push(node);
            }
            continue;
        }
        match (node.flags & DEPTH, next.flags & DEPTH) {
            (WADE, SWIM) => {
                if let Some(&previous) = path.last() {
                    if let Some(q) = before(previous, node) {
                        let floor = world.water_floor(point(q, 0), true, false)?;
                        path.push(place(previous, q, floor));
                    }
                }
                path.push(portal(node, 2, owner));
                pending = Some(xz(next));
            }
            (SWIM, WADE) if leave(world, &mut path, next, exit, owner)? => i += 1,
            _ => path.push(node),
        }
    }
    if let Some(origin) = pending {
        if entry > 2.0 {
            // Discard this pass. The shorter fallback radii allow only one retry.
            return pair(world, nodes, owner, 0.595, 0.888);
        }
        // A pending transition always has both an entry and a following node.
        let mut end = nodes[nodes.len() - 1];
        let dir = direction(xz(nodes[nodes.len() - 2]), xz(end));
        let at = |length| std::array::from_fn(|i| origin[i] + length * dir[i]);
        end.flags = (end.flags & !DEPTH) | SWIM;
        path.push(portal(place(end, at(entry), end.position[1]), 3, owner));
        path.push(place(end, at(entry + 0.25), end.position[1]));
    }
    Ok(path)
}
