//! Projection and travel costs on the two sides of a cell boundary.

use super::Cell;

const INSET: f32 = 0.01;
pub(super) const BLOCKED: f32 = f32::MAX * 0.5;

#[derive(Clone, Copy, Debug)]
pub(super) struct Step {
    pub(super) point: [f32; 2],
    pub(super) cost: f64,
}

pub(super) fn distance(a: [f32; 2], b: [f32; 2]) -> f64 {
    let dx = f64::from(a[0]) - f64::from(b[0]);
    let dz = f64::from(a[1]) - f64::from(b[1]);
    (dx * dx + dz * dz).sqrt()
}

/// The first and last segments each use just one rate and f32 deltas.
pub(super) fn endpoint(from: [f32; 2], point: [f32; 2], rate: f32) -> Step {
    let dx = f64::from(point[0] - from[0]);
    let dz = f64::from(point[1] - from[1]);
    Step {
        point,
        cost: (dx * dx + dz * dz).sqrt() * f64::from(rate),
    }
}

pub(super) fn enter(start: [f32; 2], cell: Cell) -> Step {
    let lo = cell.min();
    let hi = cell.max();
    let point = std::array::from_fn(|i| start[i].max(lo[i]).min(hi[i]));
    endpoint(start, point, cell.cost)
}

/// Aim across the common side, leaving a small margin at each end.
fn entry_point(from: [f32; 2], source: Cell, target: Cell, focus: [f32; 2]) -> [f32; 2] {
    let lo = source.min();
    let hi = source.max();
    let dest_lo = target.min();
    let dest_hi = target.max();
    let gap = |i: usize| (lo[i] - dest_hi[i]).max(dest_lo[i] - hi[i]);
    let normal = usize::from(gap(1) >= gap(0));
    let along = 1 - normal;
    let center = [source.x, source.z][normal];
    let boundary = if dest_lo[normal] > center {
        dest_lo[normal] + INSET
    } else {
        dest_hi[normal] - INSET
    };
    let mut point = focus;
    point[normal] = boundary;
    let between = (center.min(focus[normal])..=center.max(focus[normal])).contains(&boundary);
    let delta = f64::from(focus[normal]) - f64::from(from[normal]);
    if between && delta.abs() > f64::from(0.0001_f32) {
        let slope = (focus[along] - from[along]) / delta as f32;
        point[along] = from[along] + slope * (boundary - from[normal]);
    }
    let left = lo[along].max(dest_lo[along]) + INSET;
    let right = hi[along].min(dest_hi[along]) - INSET;
    point[along] = if point[along] <= left {
        left
    } else {
        point[along].min(right)
    };
    point
}

/// Fraction measured from the destination back to the first crossed plane.
fn fraction(from: [f32; 2], to: [f32; 2], source: Cell) -> f32 {
    let lo = source.min();
    let hi = source.max();
    for axis in 0..2 {
        let dest = to[axis];
        if from[axis] == dest || (lo[axis]..=hi[axis]).contains(&dest) {
            continue;
        }
        let plane = if dest > hi[axis] { hi[axis] } else { lo[axis] };
        let delta = f64::from(dest) - f64::from(from[axis]);
        return (((f64::from(dest) - f64::from(plane)) / delta) as f32).clamp(0.0, 1.0);
    }
    0.0
}

/// A lock can be entered from the tunnel, including where it overlaps the lock.
pub(super) fn cross(
    from: [f32; 2],
    source: Cell,
    target: Cell,
    focus: [f32; 2],
    flags: u32,
) -> Option<Step> {
    if target.lock && !source.tunnel || source.cost > BLOCKED || target.cost > BLOCKED {
        return None;
    }
    let point = entry_point(from, source, target, focus);
    let part = fraction(from, point, source);
    let before = (1.0 - part) * source.cost;
    let after = part * target.cost;
    let length = distance(from, point) as f32;
    let mut cost = (f64::from(before) + f64::from(after)) * f64::from(length);
    if flags & 0x20 != 0 && target.class == 13 && matches!(source.class, 0 | 1) {
        cost += 50.0;
    }
    Some(Step {
        point,
        cost: f64::from(cost as f32),
    })
}
