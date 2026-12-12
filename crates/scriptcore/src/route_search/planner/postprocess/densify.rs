//! Sample long travel segments and prepare the ends of stroller runs.

use super::{delta, point, xz, PlanNode, PlanPoint, Unsupported, Xz};

#[cfg(test)]
mod tests;

pub(super) trait SampleWorld {
    fn submerged(&self, point: PlanPoint) -> Result<bool, Unsupported>;
    fn special(&self, at: Xz) -> Result<bool, Unsupported>;
    fn transition(&self, from: Xz, to: Xz) -> Result<Option<i16>, Unsupported>;
}

const APPROACH: u16 = 0x40;

fn motion(a: &PlanNode, b: &PlanNode) -> [f32; 3] {
    std::array::from_fn(|i| b.position[i] - a.position[i])
}

fn span([dx, dy, dz]: [f32; 3], marked: bool) -> (f32, [f32; 3]) {
    let squared = if marked {
        dx * dx + dy * dy + dz * dz
    } else {
        dx * dx + dz * dz + dy * dy
    };
    if squared <= 0.0 {
        return (0.0, [0.0; 3]);
    }
    let inv = f64::from(squared).sqrt().recip();
    (
        (inv * f64::from(squared)) as f32,
        [dx, dy, dz].map(|v| v * inv as f32),
    )
}

/// Insert approach points in reverse order from the last long segment before a portal.
fn approach(out: &mut Vec<PlanNode>, to: &PlanNode) {
    let Some(last) = out.last() else { return };
    let [x, z] = delta(xz(last), xz(to)).map(f64::from);
    let mut distance = (x * x + z * z).sqrt() as f32;
    for i in (1..out.len()).rev() {
        let (start, end) = (out[i - 1], out[i]);
        let back = motion(&end, &start);
        let [x, y, z] = back.map(f64::from);
        let length = (z * z + y * y + x * x).sqrt() as f32;
        if distance + length <= 0.5 {
            distance += length;
            continue;
        }
        if length <= 0.5 {
            break;
        }
        let step = (0.5 - distance).max(0.2);
        let count = (1.25 / f64::from(step) + 1.0) as usize;
        let increment = back.map(|v| v * length.recip() * step);
        let mut remaining = length;
        for k in 1..=count {
            if remaining <= 0.0 {
                break;
            }
            let mut sample = start;
            if sample.kind == 6 {
                sample.kind = 0;
            }
            if k < count {
                sample.flags |= APPROACH;
            }
            sample.position = std::array::from_fn(|j| end.position[j] + increment[j] * k as f32);
            out.insert(i, sample);
            remaining -= step;
        }
        break;
    }
}

fn marked_start(
    out: &mut Vec<PlanNode>,
    mut template: PlanNode,
    direction: [f32; 3],
    length: f32,
    step: f32,
    limit: f32,
) -> f32 {
    let start = out.last_mut().expect("segment origin");
    start.flags |= APPROACH;
    let origin = start.position;
    template.flags |= APPROACH;
    let mut at = limit.min(step);
    while at < step + limit && at < length {
        template.position = std::array::from_fn(|j| origin[j] + direction[j] * at);
        out.push(template);
        at += step;
    }
    at
}

fn transition_start(out: &mut Vec<PlanNode>, a: &PlanNode, b: &PlanNode, limit: f32) {
    let (length, direction) = span(motion(a, b), true);
    if length > limit {
        marked_start(out, *a, direction, length, 0.5, limit);
        let mut copy = out[out.len() - 1];
        copy.flags &= !APPROACH;
        out.push(copy);
    }
}

pub(super) fn densify(
    world: &impl SampleWorld,
    nodes: &mut Vec<PlanNode>,
    flags: u32,
) -> Result<(), Unsupported> {
    if nodes.len() < 2 {
        return Ok(());
    }
    let stroller = flags & 0x800 != 0;
    let limit = if flags & 0x1000 != 0 { 2.0 } else { 0.002 };
    let mut out = Vec::with_capacity(nodes.len());
    for (i, pair) in nodes.windows(2).enumerate() {
        let (a, b) = (&pair[0], &pair[1]);
        out.push(*a);
        let start =
            stroller && flags & 0x2000 == 0 && a.kind != 1 && (i == 0 || nodes[i - 1].kind == 1);
        let water = matches!(a.data, 20 | 21)
            || (i == 0 && flags & 0x4000_0000 != 0)
            || world.submerged(point(xz(a), i32::from(a.level)))?
            || (a.level == 1 && world.special(xz(a))?);
        if a.data != 0 && !water {
            if start {
                transition_start(&mut out, a, b, limit);
            } else if stroller && b.kind == 2 {
                approach(&mut out, b);
            }
            continue;
        }
        if matches!(a.kind, 1 | 2 | 4) {
            continue;
        }
        let step = if a.data == 0 { 0.5 } else { 4.0 };
        let (length, direction) = span(motion(a, b), false);
        if !length.is_finite() || length >= step * (1_u32 << 24) as f32 {
            return Err(Unsupported);
        }
        if length <= step || (length - step).abs() < 1.0 / 65536.0 {
            continue;
        }
        let mut at = if start {
            marked_start(&mut out, nodes[0], direction, length, step, limit)
        } else {
            step
        };
        let mut sample = *a;
        if matches!(a.kind, 3 | 5..=7) {
            sample.kind = 0;
        }
        let mut previous = xz(a);
        while at < length {
            sample.position = std::array::from_fn(|j| a.position[j] + direction[j] * at);
            if water {
                if let Some(level) = world.transition(previous, xz(&sample))? {
                    sample.level = level;
                }
            }
            out.push(sample);
            previous = xz(&sample);
            at += step;
        }
    }
    out.push(nodes[nodes.len() - 1]);
    *nodes = out;
    Ok(())
}
