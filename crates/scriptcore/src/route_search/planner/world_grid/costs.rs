//! Walk the metre boundaries crossed by each edge of a cost contour.

use super::{axis, WorldGrid, CLASS_MASKS};

fn classes(mask: u64) -> u16 {
    if mask == u64::MAX {
        return 1;
    }
    let mut selected = 0;
    for (i, &(low, high)) in CLASS_MASKS.iter().enumerate() {
        if mask & ((u64::from(high) << 32) | u64::from(low)) != 0 {
            selected |= 2 << i;
        }
    }
    selected
}

const PARALLEL: f32 = 1.0 / 65536.;

fn edge(mut point: [f32; 2], end: [f32; 2], mut visit: impl FnMut([f32; 2])) {
    let [dx, dz] = [0, 1].map(|i| (end[i] - point[i]).abs());
    if !dx.is_finite() || !dz.is_finite() {
        return;
    }
    let steps = [0, 1].map(|i| (end[i].floor() - point[i].floor()).abs() as u32);
    let [step_x, step_z] = [0, 1].map(|i| {
        let delta = end[i] - point[i];
        if delta.abs() <= PARALLEL {
            0.
        } else {
            delta.signum()
        }
    });
    let boundary = |i: usize| {
        let fraction = f64::from(point[i]) - f64::from(point[i].floor());
        if end[i] > point[i] {
            1. - fraction
        } else {
            fraction
        }
    };
    let to_x = if dx <= PARALLEL {
        100_000.
    } else {
        (boundary(0) * f64::from(dz)) as f32
    };
    // For a descending Z edge the native walk starts with the Z term alone.
    let mut error = if dz <= PARALLEL {
        -100_000.
    } else if step_z > 0. {
        (f64::from(to_x) - boundary(1) * f64::from(dx)) as f32
    } else {
        (boundary(1) * f64::from(dx)) as f32
    };
    let nx = if dx <= PARALLEL { 0 } else { steps[0] };
    let nz = if dz <= PARALLEL { 0 } else { steps[1] };
    let Some(count) = nx.checked_add(nz).filter(|&n| n < i32::MAX as u32) else {
        return;
    };
    for _ in 0..=count {
        visit(point);
        if error > 0. {
            point[1] += step_z;
            error -= dx;
        } else {
            point[0] += step_x;
            error += dz;
        }
    }
}

fn contour(points: &[[f32; 2]], width: u32, height: u32, mut visit: impl FnMut(usize)) {
    for (&a, &b) in points.iter().zip(points.iter().cycle().skip(1)) {
        edge(a, b, |point| {
            let [x, z] = point.map(|v| axis(f64::from(v)));
            if x < width && z < height {
                visit((z * width + x) as usize);
            }
        });
    }
}

impl WorldGrid {
    pub(super) fn mark_boundary(&mut self, corners: &[[f32; 2]; 4]) {
        contour(corners, self.width, self.height, |index| {
            for class in &mut self.classes {
                class[index] = 1;
            }
        });
    }

    /// Mark a footprint in every intersecting class, remembering only new costs.
    pub(crate) fn mark_outline(&mut self, lot: u64, key: u64, mask: u64, outline: &[[f32; 2]]) {
        let selected = classes(mask);
        let added = self.marks.entry((lot, key)).or_default();
        contour(outline, self.width, self.height, |index| {
            let mut new = false;
            for (i, class) in self.classes.iter_mut().enumerate() {
                if selected & (1 << i) != 0 {
                    new |= class[index] == 0;
                    class[index] = 1;
                }
            }
            if new && self.layers[0][index] != 0 {
                added.push(index);
            }
        });
    }

    /// Remove the recorded costs of a lot/owner pair.
    pub(crate) fn clear_outline(&mut self, lot: u64, key: u64, mask: u64) {
        if let Some(indices) = self.marks.remove(&(lot, key)) {
            let selected = classes(mask);
            for (i, class) in self.classes.iter_mut().enumerate() {
                if selected & (1 << i) != 0 {
                    for &index in &indices {
                        class[index] = 0;
                    }
                }
            }
        }
    }
}
