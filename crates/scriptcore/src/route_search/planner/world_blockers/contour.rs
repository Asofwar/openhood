//! Closed contours in world XZ coordinates.

use super::{outline_contains, Point, Unsupported};

pub(super) fn crosses(outline: &[Point], from: Point, to: Point) -> bool {
    let Some(&last) = outline.last() else {
        return false;
    };
    let [dx, dz] = [to[0] - from[0], to[1] - from[1]];
    let mut a = last;
    for &b in outline {
        let [ex, ez] = [b[0] - a[0], b[1] - a[1]];
        a = b;
        let determinant = ez * dx - dz * ex;
        if determinant.abs() < 0.01 {
            continue;
        }
        let inverse = 1.0 / determinant;
        let [x, z] = [b[0] - from[0], b[1] - from[1]];
        let segment = (ez * x - z * ex) * inverse;
        let edge = (z * dx - dz * x) * inverse;
        if (0.0..=1.0).contains(&segment) && (0.0..=1.0).contains(&edge) {
            return true;
        }
    }
    false
}

fn inverse_length([x, z]: Point) -> Option<f64> {
    if x.abs() <= f32::EPSILON && z.abs() <= f32::EPSILON {
        return None;
    }
    let [x, z] = [x, z].map(f64::from);
    Some(1.0 / (x * x + z * z).sqrt())
}

fn normal(a: Point, b: Point) -> Option<Point> {
    let [x, z] = [b[0] - a[0], b[1] - a[1]];
    let inverse = inverse_length([x, z])? as f32;
    Some([-(z * inverse), x * inverse])
}

/// Without an edge on either side the vertex moves like the one `before` it.
fn offset(
    before: Option<Point>,
    [previous, vertex, next]: [Point; 3],
) -> Result<Point, Unsupported> {
    let (incoming, outgoing) = match (normal(previous, vertex), normal(vertex, next)) {
        (Some(a), Some(b)) => (a, b),
        (Some(n), None) | (None, Some(n)) => return Ok(n),
        (None, None) => return before.ok_or(Unsupported),
    };
    let sum = [incoming[0] + outgoing[0], incoming[1] + outgoing[1]];
    let Some(inverse) = inverse_length(sum) else {
        return Ok([0.0; 2]);
    };
    let cosine = -incoming[1] * outgoing[1] + -incoming[0] * outgoing[0];
    let scale = if cosine > 0.95 {
        1.4
    } else {
        // As in the radial generator, the initial hardware estimate can
        // differ in the low bits. The contour offset takes one Newton step.
        let squared = (1.0 - cosine) * 0.5;
        let estimate = 1.0 / squared.sqrt();
        (1.0 - estimate * estimate * squared) * (estimate * 0.5) + estimate
    };
    Ok(sum.map(|v| (f64::from(v) * inverse) as f32 * scale))
}

/// The first corner tested for winding is the last vertex in storage order.
pub(super) fn expand(outline: &mut Vec<Point>, mut distance: f32) -> Result<(), Unsupported> {
    let n = outline.len();
    if n < 3 || distance <= f32::EPSILON {
        return Ok(());
    }
    let mut result = Vec::with_capacity(n);
    let [mut previous, mut vertex] = [outline[n - 2], outline[n - 1]];
    let mut before = None;
    for &next in outline.iter() {
        let direction = offset(before, [previous, vertex, next])?;
        before = Some(direction);
        let moved = |by: f32| [vertex[0] + direction[0] * by, vertex[1] + direction[1] * by];
        if result.is_empty() && outline_contains(outline, moved(distance)) {
            distance = -distance;
        }
        result.push(moved(distance));
        previous = vertex;
        vertex = next;
    }
    *outline = result;
    Ok(())
}
