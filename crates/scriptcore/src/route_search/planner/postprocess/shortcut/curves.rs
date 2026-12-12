//! Preserve road transitions while removing sharp turns and redundant endpoints.

use super::super::{intersection, offset, same_floor, tiny, unit};
use super::{
    delta, distance_sq, dot, point, set_xz, xz, PlanNode, ShortcutWorld, Unsupported, Xz, NEAR_SQ,
};

fn road(kind: u32) -> bool {
    matches!(kind, 1 | 11)
}

/// Promote road neighbors, then remove unprotected ends of each marker run.
pub(super) fn mark(nodes: &mut Vec<PlanNode>, crossings: bool) {
    let last = nodes.len() - 1;
    let mut marker = None;
    let mut has_road = false;
    for i in 1..last {
        if matches!(nodes[i].kind, 0 | 8 | 9)
            && (nodes[i].data == 9 || road(nodes[i - 1].kind) || road(nodes[i + 1].kind))
        {
            nodes[i].kind = 10;
        }
        if nodes[i].kind == 10 {
            marker = Some(i);
        }
        has_road |= road(nodes[i].kind);
    }
    if let Some(i) = marker.filter(|_| crossings && !has_road) {
        release_turns(nodes, i + 1, 4, 0.0, true);
    }
    let mut in_run = false;
    for i in 1..last {
        if nodes[i].kind != 10 {
            continue;
        }
        let prev = nodes[i - 1].kind;
        let next = nodes[i + 1].kind;
        let protected = nodes[i].flags & 0x20 != 0;
        let drop = match (in_run, next == 10) {
            (true, true) => false,
            (true, false) => prev == 10 && !road(next) && !protected,
            (false, true) => !road(prev) && !protected,
            (false, false) => prev != 10 && !road(prev) && !road(next),
        };
        if drop {
            nodes[i].kind = 0;
        }
        in_run = next == 10;
    }
    let goal = xz(&nodes[last]);
    while nodes.len() >= 4
        && nodes
            .iter()
            .rev()
            .skip(1)
            .take(2)
            .all(|n| n.kind == 0 && distance_sq(goal, xz(n)) < NEAR_SQ)
    {
        nodes.remove(nodes.len() - 2);
    }
}

pub(super) fn release_turns(
    nodes: &mut [PlanNode],
    anchor: usize,
    extent: usize,
    threshold: f32,
    crossings: bool,
) {
    let first = anchor.saturating_sub(extent).max(3);
    for i in (first..=anchor).rev().map(|n| n - 2) {
        let prev = &nodes[i - 1];
        let current = &nodes[i];
        if prev.kind == 1 || !matches!(current.kind, 0 | 1 | 10 | 11) {
            break;
        }
        if current.kind == 0 || !matches!(current.data, 7 | 9 | 18) {
            continue;
        }
        let enter = delta(xz(prev), xz(current));
        let exit = delta(xz(current), xz(&nodes[anchor]));
        if tiny(enter) || tiny(exit) {
            break;
        }
        if dot(unit(enter), unit(exit)) < threshold {
            nodes[i].kind = 0;
            if crossings {
                nodes[i - 1].flags |= 0x20;
            }
        }
    }
}

pub(super) fn shift_markers(
    world: &impl ShortcutWorld,
    nodes: &mut [PlanNode],
) -> Result<(), Unsupported> {
    for i in 1..nodes.len().saturating_sub(2) {
        if (nodes[i].kind != 10 && nodes[i + 1].kind != 10)
            || nodes[i - 1..=i + 2].iter().any(|n| n.level != 0)
        {
            continue;
        }
        let (a, b) = (xz(&nodes[i]), xz(&nodes[i + 1]));
        let dir = delta(a, b);
        if world.road_ray(a, b)? || tiny(dir) {
            continue;
        }
        let [dx, dz] = dir.map(f64::from);
        let inv = (dx * dx + dz * dz).sqrt().recip();
        let normal = [(-dz * inv) as f32, (dx * inv) as f32];
        let shifts = (1..=8).flat_map(|n| [n as f32 * 0.125, n as f32 * -0.125]);
        for distance in shifts {
            let from = offset(a, normal, distance);
            let to = offset(b, normal, distance);
            if world.road_ray(from, to)? {
                set_xz(&mut nodes[i], from);
                set_xz(&mut nodes[i + 1], to);
                break;
            }
        }
    }
    Ok(())
}

fn candidate(
    world: &impl ShortcutWorld,
    level: i32,
    neighbor: Xz,
    hit: Option<Xz>,
) -> Result<Option<(f32, Xz)>, Unsupported> {
    if let Some(pos) = hit {
        if world.passable(point(neighbor, level), point(pos, level))? {
            return Ok(Some((distance_sq(neighbor, pos), pos)));
        }
    }
    Ok(None)
}

pub(super) fn bend(world: &impl ShortcutWorld, nodes: &mut [PlanNode]) -> Result<(), Unsupported> {
    if nodes.len() < 4 {
        return Ok(());
    }
    for i in 1..nodes.len() - 1 {
        let (a, b, c) = (&nodes[i - 1], &nodes[i], &nodes[i + 1]);
        if matches!(b.kind, 2 | 3)
            || (b.kind == 10 && (a.kind == 1 || c.kind == 1))
            || !same_floor(a, b)
            || !same_floor(b, c)
        {
            continue;
        }
        let level = i32::from(b.level);
        let (a, b, c) = (xz(a), xz(b), xz(c));
        let (enter, exit) = (delta(a, b), delta(b, c));
        if tiny(enter) || tiny(exit) || dot(unit(enter), unit(exit)) >= -0.3 {
            continue;
        }
        let mut best = None;
        if i >= 2 {
            let start = xz(&nodes[i - 2]);
            let hit = intersection(start, offset(a, delta(start, a), 10.0), b, c);
            best = candidate(world, level, a, hit)?;
        }
        if let Some(end) = nodes.get(i + 2).map(xz) {
            let hit = intersection(a, b, end, offset(c, delta(end, c), 10.0));
            if let Some(new) = candidate(world, level, c, hit)? {
                if best.map_or(true, |(d, _)| new.0 <= d) {
                    best = Some(new);
                }
            }
        }
        if let Some((_, p)) = best {
            set_xz(&mut nodes[i], p);
        }
    }
    Ok(())
}
