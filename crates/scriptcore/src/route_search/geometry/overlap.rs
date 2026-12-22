//! Closed contour checks for portal and clearance tests.

use super::{ShapeInfo, Square};
use oh_formats::lot_routing::ShapeGroup;

pub(super) fn inside(points: &[[f32; 2]], x: f32, z: f32) -> bool {
    let Some(mut prev) = points.last().copied() else {
        return false;
    };
    let mut result = false;
    for &[px, pz] in points {
        if (pz > z) != (prev[1] > z) && px + (z - pz) * (prev[0] - px) / (prev[1] - pz) > x {
            result = !result;
        }
        prev = [px, pz];
    }
    result
}

impl Square {
    fn bounds(self, padding: f32) -> [f32; 4] {
        let r = self.size * 0.5;
        [
            self.x - r - padding,
            self.z - r - padding,
            self.x + r + padding,
            self.z + r + padding,
        ]
    }

    /// A square that only touches the group's outer bounds is disjoint.
    fn intersects(self, bounds: [f32; 4], padding: f32) -> bool {
        let [x0, z0, x1, z1] = self.bounds(padding);
        bounds[2] > x0 && bounds[0] < x1 && bounds[3] > z0 && bounds[1] < z1
    }

    pub(super) fn overlaps(self, info: ShapeInfo<'_>) -> bool {
        let Some(group) = info.shape.groups.first() else {
            return false;
        };
        self.overlaps_group(group, info.padding)
    }

    pub(super) fn overlaps_group(self, group: &ShapeGroup, padding: f32) -> bool {
        if !group.cached || group.contours.is_empty() || !self.intersects(group.bounds, padding) {
            return false;
        }
        let [x0, z0, x1, z1] = self.bounds(padding);
        let [left, bottom, right, top] = group.bounds;
        if left >= x0 && bottom >= z0 && right <= x1 && top <= z1 {
            return true;
        }
        group
            .contours
            .iter()
            .any(|points| self.overlaps_contour(points, padding))
    }

    /// Full coverage requires one contour enclosing the center without
    /// any edge touching the padded square. Project onto the two axes and
    /// the segment normal using the segment midpoint and half vector.
    pub(super) fn covered_by(self, group: &ShapeGroup, padding: f32) -> bool {
        let [x0, z0, x1, z1] = self.bounds(padding);
        let (x, z) = ((x0 + x1) * 0.5, (z0 + z1) * 0.5);
        let (rx, rz) = ((x1 - x0) * 0.5, (z1 - z0) * 0.5);
        group.contours.iter().any(|points| {
            if !inside(points, x, z) {
                return false;
            }
            let mut prev = points[points.len() - 1];
            for &[px, pz] in points {
                let dx = (px - prev[0]) * 0.5;
                let dz = (pz - prev[1]) * 0.5;
                let mx = (px + prev[0]) * 0.5 - x;
                let mz = (pz + prev[1]) * 0.5 - z;
                if mx.abs() <= rx + dx.abs()
                    && mz.abs() <= rz + dz.abs()
                    && (mx * dz - mz * dx).abs() <= rx * dz.abs() + rz * dx.abs()
                {
                    return false;
                }
                prev = [px, pz];
            }
            true
        })
    }

    /// Clip each edge to the square's X interval. If none reaches the
    /// square, containment of the center is sufficient for either winding.
    pub(super) fn overlaps_contour(self, points: &[[f32; 2]], padding: f32) -> bool {
        let Some(&[mut ax, mut az]) = points.last() else {
            return false;
        };
        let [x0, z0, x1, z1] = self.bounds(padding);
        for &[bx, bz] in points {
            if ax.min(bx) <= x1 && ax.max(bx) >= x0 {
                let clipped_z = |x: f32, z: f32| {
                    if x >= x0 && x <= x1 {
                        z
                    } else {
                        az + (bz - az) * (x.clamp(x0, x1) - ax) / (bx - ax)
                    }
                };
                let a = clipped_z(ax, az);
                let b = clipped_z(bx, bz);
                if a.min(b) <= z1 && a.max(b) >= z0 {
                    return true;
                }
            }
            ax = bx;
            az = bz;
        }
        inside(points, self.x, self.z)
    }
}
