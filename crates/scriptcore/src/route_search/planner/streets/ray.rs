//! Visibility along a segment, with separate walks for land and water.

use crate::route_plan::Unsupported;

use super::{add, cross, dot, scale, sub, Point};

/// Horizontal world coordinates. Intersection arithmetic uses single precision.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Segment(pub(super) Point, pub(super) Point);

impl Segment {
    pub(super) fn intersection(self, other: Self) -> Option<Point> {
        let direction = sub(self.1, self.0);
        let edge = sub(other.0, other.1);
        let det = cross(direction, edge);
        if det.abs() < 0.01 {
            return None;
        }
        let diff = sub(other.0, self.0);
        let t = cross(diff, edge) * det.recip();
        let u = cross(direction, diff) * det.recip();
        ((0.0..=1.).contains(&t) && (0.0..=1.).contains(&u))
            .then(|| add(self.0, scale(direction, t)))
    }

    pub(super) fn crosses(self, polygon: &[Point]) -> bool {
        if polygon.len() < 2 {
            return false;
        }
        let mut a = polygon[polygon.len() - 1];
        for &b in polygon {
            if Self(a, b).intersection(self).is_some() {
                return true;
            }
            a = b;
        }
        false
    }

    pub(super) fn tiles(self, dimensions: [u32; 2]) -> impl Iterator<Item = u32> {
        let [cols, rows] = [0, 1].map(|axis| {
            let [i, j] = [self.0, self.1].map(|p| (p[axis] / 32.) as i64);
            (i.min(j) - 1).max(0)..(i.max(j) + 2).min(i64::from(dimensions[axis]))
        });
        cols.flat_map(move |x| {
            rows.clone()
                .map(move |z| z as u32 * dimensions[0] + x as u32)
        })
    }

    /// Check the centre first, then each half. Equality with the sampling
    /// step still subdivides the segment.
    pub(super) fn sample(
        self,
        mask: u32,
        step: f32,
        visit: &mut impl FnMut(u32, Point) -> Result<bool, Unsupported>,
    ) -> Result<bool, Unsupported> {
        let delta = sub(self.1, self.0);
        let half = dot(delta, delta).sqrt() * 0.5;
        if !half.is_finite() || !step.is_finite() || step < 0.1 {
            return Ok(false);
        }
        self.subdivide(mask, half, step, visit)
    }

    fn subdivide(
        self,
        mut mask: u32,
        half: f32,
        step: f32,
        visit: &mut impl FnMut(u32, Point) -> Result<bool, Unsupported>,
    ) -> Result<bool, Unsupported> {
        if half < 0.25 {
            mask &= !0x40;
        }
        let mid = scale(add(self.0, self.1), 0.5);
        if !visit(mask, mid)? {
            return Ok(false);
        }
        if step > half {
            return Ok(true);
        }
        let next = half * 0.5;
        Ok(Self(self.0, mid).subdivide(mask, next, step, visit)?
            && Self(mid, self.1).subdivide(mask, next, step, visit)?)
    }

    /// Traverse metre by metre. The starting sample keeps its fractional
    /// coordinates, even though the number of steps uses whole cells.
    pub(super) fn water_walk(
        self,
        mut visit: impl FnMut(Point) -> Result<bool, Unsupported>,
    ) -> Result<bool, Unsupported> {
        const AXIS_EPSILON: f32 = 1. / 65536.;
        let mut p = self.0;
        let [dx, dz] = sub(self.1, p).map(f32::abs);
        let mut count = 1;
        let mut advances = [0.; 2];
        let mut error = 100000.;
        for (i, extent) in [dx, dz].into_iter().enumerate() {
            if extent <= AXIS_EPSILON {
                if i == 1 {
                    error = -100000.;
                }
                continue;
            }
            let a = p[i].floor();
            let b = self.1[i].floor();
            count += (a - b).abs() as usize;
            let positive = self.1[i] > p[i];
            advances[i] = if positive { 1. } else { -1. };
            let gap = if positive {
                f64::from(a) - f64::from(p[i]) + 1.
            } else {
                f64::from(p[i]) - f64::from(a)
            };
            let change = gap * f64::from(if i == 0 { dz } else { dx });
            // Decreasing Z replaces the initial X error instead of subtracting.
            error = if i == 1 && positive {
                (f64::from(error) - change) as f32
            } else {
                change as f32
            };
        }
        for _ in 0..count {
            if !visit(p)? {
                return Ok(false);
            }
            if error > 0. {
                p[1] += advances[1];
                error -= dx;
            } else {
                p[0] += advances[0];
                error += dz;
            }
        }
        Ok(true)
    }

    /// Clip in the pond frame. Each crossing is interpolated from the
    /// second point, including when it is that point that is outside.
    pub(super) fn clip(mut self, rect: [i32; 4]) -> Option<Self> {
        for i in [0, 1] {
            for upper in [false, true] {
                let edge = rect[if upper { i + 2 } else { i }] as f32;
                let outside = |p: Point| if upper { p[i] > edge } else { p[i] < edge };
                let (a, b) = (outside(self.0), outside(self.1));
                if a && b {
                    return None;
                }
                if a || b {
                    let t = (edge - self.1[i]) / (self.0[i] - self.1[i]);
                    let mut cut = add(self.1, scale(sub(self.0, self.1), t));
                    cut[i] = edge;
                    if a {
                        self.0 = cut;
                    } else {
                        self.1 = cut;
                    }
                }
            }
        }
        Some(self)
    }

    /// Test horizontal intersections at the water surface against the
    /// collision triangles of each terrain block. Endpoints are checked
    /// separately by the caller.
    pub(super) fn terrain_crosses(
        self,
        level: f32,
        mut hit: impl FnMut([i32; 2], [f32; 3], [f32; 3]) -> Result<Option<(f32, f32)>, Unsupported>,
        mut submerged: impl FnMut(Point) -> Result<bool, Unsupported>,
    ) -> Result<bool, Unsupported> {
        if self.0 == self.1 {
            return Ok(false);
        }
        let [cols, rows] = [0, 1].map(|i| {
            let [a, b] = [self.0, self.1].map(|p| p[i].floor() as i32);
            (a.min(b)..a.max(b).saturating_add(256)).step_by(256)
        });
        for x in cols {
            for z in rows.clone() {
                let mut origin = self.0;
                let mut delta = sub(self.1, origin);
                let mut skipped = false;
                while let Some((t, ny)) = hit(
                    [x, z],
                    [origin[0], level, origin[1]],
                    [delta[0], 0., delta[1]],
                )? {
                    if !t.is_finite() || t < 0. {
                        return Err(Unsupported);
                    }
                    if t >= 1. {
                        break;
                    }
                    let advance = scale(delta, t + 0.001);
                    origin = add(origin, advance);
                    delta = sub(delta, advance);
                    if !skipped && ny.abs() <= f32::EPSILON {
                        skipped = true;
                    } else if submerged(origin)? {
                        return Ok(true);
                    }
                    if delta.iter().all(|v| v.abs() <= f32::EPSILON) {
                        break;
                    }
                }
            }
        }
        Ok(false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extension_excludes_the_shared_edge_and_the_upper_bounds() {
        let inside = |p| super::super::in_extension([3., 4., 13., 14.], p);
        assert!(inside([3., 14.5]));
        assert!(!inside([3., 14.]));
        assert!(!inside([3., 2062.]));
        assert!(!inside([13., 15.]));
    }

    #[test]
    fn contour_edges_are_closed_and_include_endpoints_except_near_parallel_edges() {
        let ray = Segment([0., 0.], [1., 0.]);
        let crosses = |edge| ray.intersection(edge).is_some();
        assert!(crosses(Segment([1., 0.], [1., 0.01])));
        assert!(!crosses(Segment([1., 0.], [1., 0.009])));
        assert!(!crosses(Segment([0., 0.], [1., 0.])));
        assert!(!crosses(Segment([0.2, 1.], [0.2, 2.])));
        let polygon = [[0.8, 1.], [2., 1.], [2., -1.], [0.8, -1.]];
        assert!(ray.crosses(&polygon));
        assert!(!ray.crosses(&polygon[..1]));
        assert_eq!(
            ray.intersection(Segment([0.5, -1.], [0.5, 1.])),
            Some([0.5, 0.])
        );
    }

    #[test]
    fn tile_rectangle_includes_one_extra_tile_and_skips_outside_tiles() {
        assert_eq!(
            Segment([91., 67.], [1., 65.])
                .tiles([3, 3])
                .collect::<Vec<_>>(),
            [3, 6, 4, 7, 5, 8]
        );
        assert!(Segment([161., 0.], [162., 0.])
            .tiles([3, 3])
            .next()
            .is_none());
    }

    #[test]
    fn midpoints_stop_at_first_failure_and_only_clear_the_contour_bit_below_a_quarter() {
        let ray = Segment([0., 0.], [1., 0.]);
        let mut visits = Vec::new();
        let clear = ray.sample(0x44, 0.25, &mut |mask, p| {
            visits.push((mask, p[0]));
            Ok(p[0] < 0.75)
        });
        assert_eq!(clear, Ok(false));
        assert_eq!(
            visits,
            [
                (0x44, 0.5),
                (0x44, 0.25),
                (4, 0.125),
                (4, 0.375),
                (0x44, 0.75)
            ]
        );
    }

    #[test]
    fn water_walk_keeps_the_fractional_origin_and_the_decreasing_z_tie_rule() {
        let visit = |ray: Segment| {
            let mut visits = Vec::new();
            ray.water_walk(|p| {
                visits.push(p);
                Ok(true)
            })
            .unwrap();
            visits
        };
        assert_eq!(
            visit(Segment([0.5, 0.5], [2.5, 2.5])),
            [[0.5, 0.5], [1.5, 0.5], [1.5, 1.5], [2.5, 1.5], [2.5, 2.5]]
        );
        assert_eq!(
            visit(Segment([0., 2.25], [2., 0.25])),
            [[0., 2.25], [0., 1.25], [1., 1.25], [1., 0.25], [2., 0.25]]
        );
        assert_eq!(
            visit(Segment([3., 2.], [3., 0.])),
            [[3., 2.], [3., 2.], [3., 1.]]
        );
        assert_eq!(
            Segment([0., 0.], [1., 0.]).water_walk(|_| Err(Unsupported)),
            Err(Unsupported)
        );
    }

    #[test]
    fn clipping_a_pond_tests_inclusive_edges_in_x_then_z_order() {
        let rect = [1, 2, 5, 4];
        let ray = Segment([0., 0.], [10., 10.]);
        assert_eq!(ray.clip(rect), Some(Segment([2., 2.], [4., 4.])));
        assert_eq!(
            Segment([5., 5.], [5., 3.]).clip(rect),
            Some(Segment([5., 4.], [5., 3.]))
        );
        assert_eq!(Segment([0., 3.], [0., 7.]).clip(rect), None);
    }

    #[test]
    fn terrain_restarts_each_block_and_skips_only_the_first_vertical_face() {
        let ray = Segment([0., 0.], [300., 0.]);
        let mut blocks = Vec::new();
        let mut probes = Vec::new();
        let result = ray.terrain_crosses(
            5.,
            |block, origin, delta| {
                blocks.push(block);
                assert_eq!(origin[1], 5.);
                assert_eq!(delta[1], 0.);
                if block == [0, 0] {
                    Ok(Some((1., 1.)))
                } else {
                    Ok(Some((0.5, 0.)))
                }
            },
            |p| {
                probes.push(p);
                Ok(true)
            },
        );
        assert_eq!(result, Ok(true));
        assert_eq!(blocks, [[0, 0], [256, 0], [256, 0]]);
        assert_eq!(probes.len(), 1);
        assert!((probes[0][0] - 225.2997).abs() < 0.001);
    }
}
