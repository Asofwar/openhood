//! Intersection of two closed XZ outlines used by water and candidate tests.

type Point = [f32; 2];

/// Axis-aligned limits in the order min X, min Z, max X, max Z.
pub(crate) fn bounds(polygon: &[Point]) -> Option<[f32; 4]> {
    let &[x, z] = polygon.first()?;
    let mut limits = [x, z, x, z];
    for &[x, z] in &polygon[1..] {
        limits[0] = limits[0].min(x);
        limits[1] = limits[1].min(z);
        limits[2] = limits[2].max(x);
        limits[3] = limits[3].max(z);
    }
    Some(limits)
}

fn crosses(a: Point, b: Point, c: Point, d: Point, tolerance: f32) -> bool {
    let [u, v] = [0, 1].map(|i| b[i] - a[i]);
    let [s, t] = [0, 1].map(|i| c[i] - d[i]);
    let det = t * u - v * s;
    if det.abs() < tolerance {
        return false;
    }
    let [x, z] = [0, 1].map(|i| c[i] - a[i]);
    let reciprocal = 1. / det;
    (0.0..=1.).contains(&((t * x - z * s) * reciprocal))
        && (0.0..=1.).contains(&((z * u - v * x) * reciprocal))
}

pub(crate) fn inside(polygon: &[Point], [x, z]: Point) -> bool {
    let Some(mut previous) = polygon.last().copied() else {
        return false;
    };
    let mut odd = false;
    for &[px, pz] in polygon {
        let [qx, qz] = previous;
        if (qz >= z) != (pz >= z) && ((pz - z) * (qx - px) >= (qz - pz) * (px - x)) == (pz >= z) {
            odd = !odd;
        }
        previous = [px, pz];
    }
    odd
}

fn cyclic_match(first: &[Point], second: &[Point]) -> bool {
    if first.len() != second.len() {
        return false;
    }
    let near = |a: Point, b: Point| {
        let [dx, dz] = [0, 1].map(|i| a[i] - b[i]);
        dx * dx + dz * dz < 0.0001
    };
    let Some(start) = second.iter().position(|&p| near(first[0], p)) else {
        return false;
    };
    first
        .iter()
        .zip(second.iter().cycle().skip(start))
        .all(|(&a, &b)| near(a, b))
}

/// First require strict overlap of the supplied bounds, which can be clipped
/// to a smaller rectangle than the outline. Edge contacts then count.
pub(crate) fn overlap(first: &[Point], a: [f32; 4], second: &[Point], b: [f32; 4]) -> bool {
    if first.is_empty()
        || second.is_empty()
        || a[2] <= b[0]
        || b[2] <= a[0]
        || a[3] <= b[1]
        || b[3] <= a[1]
    {
        return false;
    }
    // The corner tests are cheap and settle most pairs of which one outline
    // lies within the other.
    if inside(second, first[0]) || inside(first, second[0]) {
        return true;
    }
    let tolerance = ((a[2] - a[0]).min(b[2] - b[0]) * 0.001).max(f32::EPSILON);
    for (&p, &q) in first.iter().zip(first.iter().cycle().skip(1)) {
        for (&r, &s) in second.iter().zip(second.iter().cycle().skip(1)) {
            if crosses(p, q, r, s, tolerance) {
                return true;
            }
        }
    }
    cyclic_match(first, second)
}
