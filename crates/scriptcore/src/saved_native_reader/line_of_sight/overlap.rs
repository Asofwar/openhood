//! Oriented placement boxes against active steering bodies.

use oh_world::native_objects::rotate_vector;

use super::{cross, dot, IndexItem, Shape};
use crate::route_search::radial::normalize;

type Point = [f32; 3];
type Rotation = [f32; 4];

fn inverse([x, y, z, w]: Rotation) -> Rotation {
    [-x, -y, -z, w]
}

fn relative([x, y, z, w]: Rotation, [i, j, k, s]: Rotation) -> Rotation {
    let candidate = [x, y, z];
    let owner_inverse = [i, j, k];
    let axis = cross(candidate, owner_inverse);
    let [a, b, c] = std::array::from_fn(|n| axis[n] + w * owner_inverse[n] + s * candidate[n]);
    [a, b, c, w * s - dot(candidate, owner_inverse)]
}

impl IndexItem {
    /// Footprint and placement range queries include the record's radius.
    #[cfg(native_stubs)]
    pub(in crate::saved_native_reader) fn touches_range(
        &self,
        exact: bool,
        center: Point,
        radius: f32,
    ) -> Option<bool> {
        use crate::saved_native_reader::{record_within, rounding_margin};
        let drop = match self.shape {
            Shape::Capsule { half_height, .. } => -half_height,
            Shape::Box { .. } => 0.,
        };
        let squared = radius * radius;
        // Preserve the separately rounded cross term at a sphere tangency.
        let cross = (f64::from(self.bound_squared * squared).sqrt() * 2.) as f32;
        let limit = cross + (self.bound_squared + squared);
        let margin = if exact {
            0.
        } else {
            rounding_margin(self.center)
        };
        record_within(self.center, drop, center, limit, limit.sqrt(), margin)
    }

    /// Placement tests use the body regardless of its display or sight flags.
    pub(in crate::saved_native_reader) fn overlaps_box(
        &self,
        half: Point,
        center: Point,
        rotation: Rotation,
    ) -> bool {
        let delta = std::array::from_fn(|i| center[i] - self.center[i]);
        let local = if rotation
            .into_iter()
            .zip([0., 0., 0., 1.])
            .all(|(a, b)| (a - b).abs() <= f32::EPSILON)
        {
            delta
        } else {
            rotate_vector(inverse(rotation), delta)
        };
        let reach = self.bound_squared.sqrt();
        // The box must reach the sphere from below, which a NaN cannot.
        let misses = |i: usize| {
            let reaches = -reach <= local[i] + half[i];
            !reaches || reach < local[i] - half[i]
        };
        if (0..3).any(misses) {
            return false;
        }
        let inv = inverse(self.rotation);
        let offset = rotate_vector(inv, delta);
        let orientation = relative(rotation, inv);
        match self.shape {
            Shape::Box { half: fixed } => boxes(fixed, half, offset, orientation),
            Shape::Capsule {
                radius,
                half_height,
            } => {
                let endpoint = |y| {
                    let [x, dy, z] = offset;
                    rotate_vector(inverse(orientation), [-x, y - dy, -z])
                };
                clip(endpoint(-half_height), endpoint(half_height), half, radius)
            }
        }
    }
}

/// Clip the capsule's segment to six offset planes. A cylinder grazing a
/// corner is tested against the planes, even outside the rounded corner.
fn clip(mut start: Point, mut end: Point, half: Point, radius: f32) -> bool {
    let [x, y, z] = std::array::from_fn(|i| end[i] - start[i]);
    let unit = normalize([x, y, z, 0.]);
    for (axis, limit) in half.into_iter().enumerate() {
        for sign in [-1., 1.] {
            let plane = sign * (limit + radius);
            let a = sign * start[axis] > limit + radius;
            let b = sign * end[axis] > limit + radius;
            if a && b {
                return false;
            }
            if a == b || unit[axis].abs() <= 1e-5 {
                continue;
            }
            let t = (plane - start[axis]) / unit[axis];
            let mut cut = std::array::from_fn(|i| start[i] + unit[i] * t);
            cut[axis] = plane;
            if a {
                start = cut;
            } else {
                end = cut;
            }
        }
    }
    true
}

/// Basis columns of the placed box. Premultiplying the quaternion keeps
/// face and edge projections rounded the same way at contact.
fn basis(rotation: Rotation) -> [Point; 3] {
    let [x, y, z, w] = rotation.map(|v| v * std::f32::consts::SQRT_2);
    let [xx, yy, zz] = [x, y, z].map(|v| 0.5 - v * v);
    [
        [yy + zz, x * y + w * z, z * x - w * y],
        [x * y - w * z, zz + xx, y * z + w * x],
        [z * x + w * y, y * z - w * x, xx + yy],
    ]
}

fn boxes(fixed: Point, half: Point, delta: Point, rotation: Rotation) -> bool {
    let inner = half[0].min(half[1]).min(half[2]);
    if (0..3).all(|i| delta[i].abs() < fixed[i]) || delta.iter().all(|d| d.abs() < inner) {
        return true;
    }
    let axes = basis(rotation);
    for i in 0..3 {
        let row = axes.map(|axis| axis[i].abs());
        if delta[i].abs() > fixed[i] + dot(row, half)
            || dot(axes[i], delta).abs() > half[i] + dot(axes[i].map(f32::abs), fixed)
        {
            return false;
        }
    }
    // The other nine separating axes are perpendicular to pairs of edges.
    for i in 0..3 {
        let mut edge = [0.; 3];
        edge[i] = 1.;
        for (j, axis) in axes.iter().enumerate() {
            if axis[i].abs() >= 0.9999 {
                continue;
            }
            let n = cross(edge, *axis);
            let mut radius = dot(n.map(f32::abs), fixed);
            for k in 0..3 {
                if k != j {
                    radius += dot(n, axes[k]).abs() * half[k];
                }
            }
            if dot(n, delta).abs() > radius {
                return false;
            }
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f32::consts::FRAC_1_SQRT_2;

    const IDENTITY: [f32; 4] = [0., 0., 0., 1.];
    const TURN: [f32; 4] = [0., FRAC_1_SQRT_2, 0., FRAC_1_SQRT_2];

    fn body(shape: Shape, bound_squared: f32) -> IndexItem {
        IndexItem {
            shape,
            center: [0.; 3],
            rotation: IDENTITY,
            bound_squared,
            flags: 0,
            groups: Vec::new(),
        }
    }

    #[test]
    fn a_zero_size_body_only_hits_the_closed_box_it_touches() {
        let point = body(Shape::Box { half: [0.; 3] }, 0.);
        assert!(point.overlaps_box([0.; 3], [0.; 3], IDENTITY));
        assert!(!point.overlaps_box([0.; 3], [0., f32::EPSILON, 0.], IDENTITY));
        let ball = body(
            Shape::Capsule {
                radius: 0.25,
                half_height: 0.,
            },
            0.0625,
        );
        assert!(ball.overlaps_box([1., 0., 1.], [0., 0.25, 0.], IDENTITY));
        assert!(!ball.overlaps_box([1., 0., 1.], [0., 0.25001, 0.], IDENTITY));
    }

    #[test]
    fn a_box_off_the_number_line_touches_no_body() {
        // The bounding test asks whether the box reaches the body's sphere
        // from below and does not start above it; neither holds for a
        // centre that is not a number.
        const INF: f32 = f32::INFINITY;
        let capsule = body(
            Shape::Capsule {
                radius: 0.25,
                half_height: 1.,
            },
            1.5625,
        );
        let cuboid = body(Shape::Box { half: [1.; 3] }, 3.);
        for item in [capsule, cuboid] {
            for center in [[INF, -100., INF], [-INF, 0., 0.], [0., 0., f32::NAN]] {
                for rotation in [IDENTITY, TURN] {
                    assert!(!item.overlaps_box([0.5; 3], center, rotation));
                    // An empty model box has negative infinite halves.
                    assert!(!item.overlaps_box([-INF; 3], center, rotation));
                }
            }
        }
    }

    #[test]
    fn boxes_allow_touching_and_resolve_the_owners_rotation() {
        let mut item = body(
            Shape::Box {
                half: [2., 1., 0.5],
            },
            5.25,
        );
        assert!(item.overlaps_box([1.; 3], [3., 0., 0.], IDENTITY));
        assert!(!item.overlaps_box([1.; 3], [3.0001, 0., 0.], IDENTITY));
        item.rotation = TURN;
        item.center = [2., 2., 2.];
        assert!(!item.overlaps_box([1.; 3], [4., 2., 2.], IDENTITY));
        assert!(item.overlaps_box([1.; 3], [2., 2., 4.], IDENTITY));
        assert!(item.overlaps_box([0.5, 0.5, 2.], [4., 2., 2.], TURN));
    }

    #[test]
    fn an_edge_cross_product_can_separate_two_boxes_with_overlapping_face_projections() {
        let item = body(
            Shape::Box {
                half: [1., 0.2, 0.2],
            },
            1.08,
        );
        let rotation = [0.5, 0.5, 0., FRAC_1_SQRT_2];
        let half = [1.5, 0.3, 0.3];
        assert!(!item.overlaps_box(half, [0.6, 1., 0.1], rotation));
        assert!(item.overlaps_box(half, [0.6, 0.3, 0.1], rotation));
    }

    #[test]
    fn capsule_clips_its_axis_against_box_faces_expanded_by_the_radius() {
        let item = body(
            Shape::Capsule {
                radius: 0.25,
                half_height: 1.,
            },
            1.5625,
        );
        let half = [0.5; 3];
        assert!(item.overlaps_box(half, [0.75, 1.75, 0.75], IDENTITY));
        assert!(!item.overlaps_box(half, [0.751, 1.75, 0.75], IDENTITY));
        assert!(!item.overlaps_box(half, [0., 1.751, 0.], IDENTITY));
        let roll = [0., 0., FRAC_1_SQRT_2, FRAC_1_SQRT_2];
        assert!(item.overlaps_box([2., 0.1, 0.1], [0., 2., 0.], roll));
        assert!(!item.overlaps_box([2., 0.1, 0.1], [2., 0., 0.], roll));
    }
}
