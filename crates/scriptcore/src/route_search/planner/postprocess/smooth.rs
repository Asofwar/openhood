//! Interpolate only those portions of a segment that pass the clearance tests.

use super::{
    delta, dot, intersection, offset, point, same_floor, set_xz, shortcut::ShortcutWorld, tiny,
    unit, xz, Lot, PlanNode, PlanPoint, Unsupported, Xz,
};

#[cfg(test)]
mod tests;

#[cfg(native_stubs)]
mod connections;
#[cfg(native_stubs)]
pub(crate) use connections::smooth_connections;

pub(super) trait SmoothWorld: ShortcutWorld {
    fn blocked(
        &self,
        lot: u64,
        from: PlanPoint,
        to: PlanPoint,
        radius: f32,
    ) -> Result<bool, Unsupported>;
}

fn tangent(dir: Xz, adjacent: Xz, portal: bool) -> Xz {
    if adjacent == [0.0; 2] {
        return dir;
    }
    let other = unit(adjacent);
    if portal {
        return other;
    }
    let sum = [other[0] + dir[0], other[1] + dir[1]];
    if tiny(sum) {
        sum
    } else {
        unit(sum)
    }
}

fn limit(v: Xz, reference: Xz) -> Xz {
    if dot(v, reference) >= 0.0 {
        return v;
    }
    let right = [reference[1], -reference[0]];
    if dot(right, v) > 0.0 {
        right
    } else {
        right.map(|x| -x)
    }
}

fn tangents(
    nodes: &[PlanNode],
    i: usize,
    dir: Xz,
    start: Xz,
    goal: Xz,
    flags: u32,
) -> Option<[Xz; 2]> {
    let a = &nodes[i];
    let b = &nodes[i + 1];
    let mut enter = if i > 0 {
        tangent(dir, delta(xz(&nodes[i - 1]), xz(a)), a.kind == 3)
    } else if start != [0.0; 2] {
        start
    } else {
        dir
    };
    let mut leave = if let Some(after) = nodes.get(i + 2) {
        tangent(dir, delta(xz(b), xz(after)), b.kind == 2)
    } else if goal != [0.0; 2] {
        let g = unit(goal);
        if flags & 0x0400_0000 != 0
            || (dir[0] + g[0]).abs() <= 0.01 && (dir[1] + g[1]).abs() <= 0.01
        {
            return None;
        }
        goal
    } else {
        dir
    };
    if flags & 0x4000 != 0 && i + 3 >= nodes.len() {
        leave = limit(leave, enter);
    }
    if flags & 0x2000 != 0 && i < 2 && start != [0.0; 2] {
        enter = limit(enter, leave);
    }
    Some([enter, leave])
}

fn allowance(
    world: &impl SmoothWorld,
    a: &PlanNode,
    b: &PlanNode,
    lots: [Option<Lot>; 2],
) -> Result<f32, Unsupported> {
    let p = point(xz(a), i32::from(a.level));
    let q = point(xz(b), i32::from(b.level));
    corridor(world, p, q, lots)
}

fn corridor(
    world: &impl SmoothWorld,
    p: PlanPoint,
    q: PlanPoint,
    lots: [Option<Lot>; 2],
) -> Result<f32, Unsupported> {
    let (a, b) = ([p.x, p.z], [q.x, q.z]);
    let compatible = match lots {
        [Some(lot), None] => p.level == i32::from(lot.special) && q.level == 0,
        [None, Some(lot)] => q.level == i32::from(lot.special) && p.level == 0,
        _ => p.level == q.level,
    };
    if !compatible {
        return Ok(0.0);
    }
    let mut width = 0.0;
    if let Some(lot) = lots[0].filter(|_| lots[0] == lots[1]) {
        for radius in [0.125, 0.25] {
            if !world.blocked(lot.id, p, q, radius)? {
                break;
            }
            width = radius;
        }
    } else {
        let [dx, dz] = delta(a, b);
        let normal = unit([dz, -dx]);
        for radius in [0.25, 0.5] {
            let free = |distance| {
                world.passable(
                    point(offset(a, normal, distance), p.level),
                    point(offset(b, normal, distance), q.level),
                )
            };
            if !free(radius)? || !free(-radius)? {
                break;
            }
            width = radius;
        }
    }
    Ok(width)
}

fn line_distance(p: Xz, a: Xz, b: Xz) -> f64 {
    let [dx, dz] = delta(a, b);
    let intercept = f64::from(a[1] * dx - a[0] * dz);
    let [dx, dz] = [dx, dz].map(f64::from);
    ((f64::from(p[0]) * dz - f64::from(p[1]) * dx + intercept) / (dx * dx + dz * dz).sqrt()).abs()
}

fn curve(a: Xz, b: Xz, [start, end]: [Xz; 2], length: f32, t: f32, scale: f32) -> Xz {
    let u = 1.0 - t;
    let v = t * 2.0;
    let from = (1.0 + v) * u * u;
    let to = (3.0 - v) * t * t;
    let incoming = u * u * t;
    let outgoing = (t - 1.0) * t * t;
    let slope = std::array::from_fn(|i| (start[i] * incoming + end[i] * outgoing) * length);
    let squared = dot(slope, slope);
    let damp = if squared > 0.0 {
        scale / (squared + scale)
    } else {
        1.0
    };
    std::array::from_fn(|i| a[i] * from + b[i] * to + slope[i] * damp)
}

fn water_segment(a: &PlanNode, b: &PlanNode, flags: u32) -> bool {
    flags & 0x8000 != 0
        && (a.flags | b.flags) & 0x2000 == 0
        && (a.data == 20 || a.kind == 6 && flags & 0x4000_0000 != 0)
        && (b.data == 20 || b.kind == 7 && flags & 0x8000_0000 != 0)
}

/// Insert the reachable samples of a Hermite curve, keeping both original endpoints.
pub(super) fn interpolate(
    world: &impl SmoothWorld,
    nodes: &mut Vec<PlanNode>,
    start: Xz,
    goal: Xz,
    flags: u32,
) -> Result<(), Unsupported> {
    if nodes.len() < 2 {
        return Ok(());
    }
    let mut out = Vec::with_capacity(nodes.len());
    let mut lot = world.lot(xz(&nodes[0]))?;
    for (i, pair) in nodes.windows(2).enumerate() {
        let (a, b) = (&pair[0], &pair[1]);
        out.push(*a);
        let mut current = lot;
        lot = world.lot(xz(b))?;
        let v = delta(xz(a), xz(b));
        if matches!(a.kind, 1 | 2) || b.kind == 1 || tiny(v) {
            continue;
        }
        let spacing: f32 = if current.is_none() && lot.is_none() {
            0.5
        } else {
            0.05
        };
        let [dx, dz] = v.map(f64::from);
        let length = (dx * dx + dz * dz).sqrt() as f32;
        if length < spacing {
            continue;
        }
        let dir = v.map(|x| x * length.recip());
        let Some(tangent) = tangents(nodes, i, dir, start, goal, flags) else {
            continue;
        };
        let count = ((f64::from(length) + f64::from(spacing)) / f64::from(spacing)) as usize;
        if count == 0 || count > i32::MAX as usize {
            return Err(Unsupported);
        }
        let step = (1.0 / count as f64) as f32;
        let tolerance = allowance(world, a, b, [current, lot])?;
        let water = water_segment(a, b, flags);
        let mut sample = *a;
        if water {
            sample.kind = 13;
            sample.data = 20;
        } else if a.kind != 11 {
            sample.kind = 0;
        }
        let mut j = 1;
        while j < count {
            let index = j;
            let pos = curve(
                xz(a),
                xz(b),
                tangent,
                length,
                j as f32 * step,
                if water { 4.0 } else { 1.0 },
            );
            if current != lot {
                current = world.lot(pos)?;
                if current == lot {
                    sample.level = b.level;
                }
            }
            let stride = if spacing == 0.05 && current.is_none() {
                10
            } else {
                1
            };
            j += stride;
            if j > 10 && count > 20 && j < count - 10 {
                j += (count - 10 - j).div_ceil(stride) * stride;
            }
            let prev = out.len() - 1;
            if tolerance <= 0.0 || line_distance(pos, xz(a), xz(b)) > f64::from(tolerance) {
                let here = point(pos, i32::from(sample.level));
                if !world.passable(here, point(xz(b), i32::from(b.level)))?
                    || !world.passable(point(xz(&out[prev]), i32::from(out[prev].level)), here)?
                {
                    continue;
                }
            }
            set_xz(&mut sample, pos);
            if index > 1
                && prev > 0
                && line_distance(xz(&out[prev]), xz(&out[prev - 1]), pos) < f64::from(0.005_f32)
            {
                out[prev] = sample;
            } else {
                out.push(sample);
            }
        }
    }
    out.push(nodes[nodes.len() - 1]);
    *nodes = out;
    Ok(())
}

pub(super) fn split_turns(nodes: &mut Vec<PlanNode>) {
    if nodes.len() < 4 {
        return;
    }
    let mut remaining = 2;
    for i in (1..nodes.len() - 1).rev() {
        let (a, b, c) = (&nodes[i - 1], &nodes[i], &nodes[i + 1]);
        if b.kind != 0 || !same_floor(a, b) || !same_floor(b, c) {
            continue;
        }
        let (enter, exit) = (delta(xz(a), xz(b)), delta(xz(b), xz(c)));
        if tiny(enter) || tiny(exit) {
            continue;
        }
        let (incoming, outgoing) = (unit(enter), unit(exit));
        if dot(incoming, outgoing) >= -0.7 {
            continue;
        }
        let [x, z] = unit(delta(outgoing, incoming));
        let mut first = offset(xz(b), [z, -x], 0.0625);
        let mut last = offset(xz(b), [z, -x], -0.0625);
        if intersection(xz(a), first, last, xz(c)).is_some() {
            std::mem::swap(&mut first, &mut last);
        }
        let mut copy = *b;
        set_xz(&mut copy, last);
        set_xz(&mut nodes[i], first);
        nodes.insert(i + 1, copy);
        remaining -= 1;
        if remaining == 0 {
            break;
        }
    }
}
