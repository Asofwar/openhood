//! Point tests for roads, sidewalks and bridges of the world road network.
//!
//! Splines are cubic Bezier curves. A point is on a spline when it lies in
//! the box of the control points widened by 6 m, the curve's nearest point
//! falls within the segment, and that point is close enough. The nearest
//! point comes from six probes along the curve, a few parabolic steps
//! through the three best and a few Newton steps.

#![cfg_attr(not(native_stubs), allow(dead_code))]

use oh_formats::world_roads::{Intersection, Spline, WorldRoads};

mod bridges;

/// How far the box of a spline reaches past its control points.
const SPLINE_MARGIN: f32 = 6.;
/// Distance from a road's axis that still counts as road.
const ROAD_HALF_WIDTH: f32 = 4.;
/// Distance from a bridge's axis that still counts as bridge.
const BRIDGE_HALF_WIDTH: f32 = 6.;
/// Half size of a road intersection's box before rotation.
const ROAD_INTERSECTION_RADIUS: f32 = 6.;
/// Distance of an arm piece's centre from the intersection centre.
const ARM_OFFSET: f32 = 5.;

/// A spline in power form, with its widened box.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Curve {
    coefficients: [[f32; 2]; 4],
    ends: [[f32; 2]; 2],
    min: [f32; 2],
    max: [f32; 2],
}

fn sub(a: [f32; 2], b: [f32; 2]) -> [f32; 2] {
    [a[0] - b[0], a[1] - b[1]]
}

fn dot(a: [f32; 2], b: [f32; 2]) -> f32 {
    a[0] * b[0] + a[1] * b[1]
}

impl Curve {
    pub(crate) fn new(spline: &Spline) -> Self {
        Self::from_points(spline.points)
    }

    fn from_points(points: [[f32; 2]; 4]) -> Self {
        let [p0, mut p1, mut p2, mut p3] = points;
        // Degenerate control points are nudged so the curve has a direction.
        if p3 == p0 {
            p3[0] += 0.01;
        }
        if p1 == p0 {
            p1 = [0, 1].map(|axis| p0[axis] + 0.01 * (p3[axis] - p0[axis]));
        }
        if p2 == p3 {
            p2 = [0, 1].map(|axis| p3[axis] + 0.01 * (p0[axis] - p3[axis]));
        }
        let points = [p0, p1, p2, p3];
        let coefficient = |f: fn(f32, f32, f32, f32) -> f32| {
            [0, 1].map(|axis| f(p0[axis], p1[axis], p2[axis], p3[axis]))
        };
        let a = coefficient(|p0, p1, p2, p3| 3. * (p1 - p2) + p3 - p0);
        let b = coefficient(|p0, p1, p2, _| 3. * (p0 - 2. * p1 + p2));
        let c = coefficient(|p0, p1, _, _| 3. * (p1 - p0));
        let min = [0, 1].map(|axis| {
            points
                .iter()
                .map(|point| point[axis])
                .fold(f32::INFINITY, f32::min)
                - SPLINE_MARGIN
        });
        let max = [0, 1].map(|axis| {
            points
                .iter()
                .map(|point| point[axis])
                .fold(f32::NEG_INFINITY, f32::max)
                + SPLINE_MARGIN
        });
        Self {
            coefficients: [a, b, c, p0],
            ends: [p0, p3],
            min,
            max,
        }
    }

    fn in_box(&self, point: [f32; 2]) -> bool {
        (0..2).all(|axis| self.min[axis] <= point[axis] && point[axis] < self.max[axis])
    }

    /// The curve at `t`; the ends are the end control points exactly.
    pub(crate) fn at(&self, t: f32) -> [f32; 2] {
        if t == 0. {
            return self.ends[0];
        }
        if t == 1. {
            return self.ends[1];
        }
        let [a, b, c, d] = self.coefficients;
        [0, 1].map(|axis| ((a[axis] * t + b[axis]) * t + c[axis]) * t + d[axis])
    }

    fn derivatives(&self, t: f32) -> ([f32; 2], [f32; 2]) {
        let [a, b, c, _] = self.coefficients;
        (
            [0, 1].map(|axis| (3. * a[axis] * t + 2. * b[axis]) * t + c[axis]),
            [0, 1].map(|axis| 6. * a[axis] * t + 2. * b[axis]),
        )
    }

    fn distance_squared(&self, t: f32, point: [f32; 2]) -> f32 {
        let offset = sub(self.at(t), point);
        dot(offset, offset)
    }

    /// Parameter of the curve point nearest `point`; not limited to 0..=1.
    pub(crate) fn nearest(&self, point: [f32; 2]) -> f32 {
        let mut best: Vec<(f32, f32)> = [0., 1. / 6., 1. / 3., 2. / 3., 5. / 6., 1.]
            .into_iter()
            .map(|t| (t, self.distance_squared(t, point)))
            .collect();
        best.sort_by(|a, b| a.1.total_cmp(&b.1));
        best.truncate(3);
        for _ in 0..4 {
            let [(t1, d1), (t2, d2), (t3, d3)] = [best[0], best[1], best[2]];
            let s = (t2 - t3).abs() * d1 + (t3 - t1).abs() * d2 + (t1 - t2).abs() * d3;
            if s == 0. {
                break;
            }
            let n = (t2 * t2 - t3 * t3).abs() * d1
                + (t3 * t3 - t1 * t1).abs() * d2
                + (t1 * t1 - t2 * t2).abs() * d3;
            let t = 0.5 * n / s;
            let d = self.distance_squared(t, point);
            if d.partial_cmp(&d3) != Some(std::cmp::Ordering::Less) {
                break;
            }
            best[2] = (t, d);
            best.sort_by(|a, b| a.1.total_cmp(&b.1));
        }
        let mut t = best[0].0;
        for _ in 0..4 {
            let (first, second) = self.derivatives(t);
            let offset = sub(self.at(t), point);
            let slope = dot(offset, first);
            let curvature = dot(first, first) + dot(offset, second);
            if curvature == 0. {
                return t;
            }
            let step = slope / curvature;
            if step.abs() > 1. / 6. {
                return t;
            }
            t -= step;
        }
        t
    }

    /// Both distances from the axis are inclusive, after the half-open box test.
    fn holds(&self, point: [f32; 2], inner: f32, outer: f32) -> bool {
        if !self.in_box(point) {
            return false;
        }
        let t = self.nearest(point);
        if !(0. ..=1.).contains(&t) {
            return false;
        }
        let offset = sub(self.polynomial(t), point);
        (inner * inner..=outer * outer).contains(&dot(offset, offset))
    }
}

/// Whether a point lies in a rectangle piece of an intersection.
fn in_piece(
    point: [f32; 2],
    centre: [f32; 2],
    direction: [f32; 2],
    across: f32,
    along: f32,
) -> bool {
    let d = sub(centre, point);
    (d[0] * direction[1] - d[1] * direction[0]).abs() <= across && dot(d, direction).abs() <= along
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Surface {
    Road,
    Sidewalk,
    Footpath,
}

/// A road crossing has a centre, four arms and four corners. A standalone
/// footpath crossing is one two-metre square.
fn on_intersection(
    intersection: &Intersection,
    objects: usize,
    point: [f32; 2],
    surface: Surface,
) -> bool {
    let (sin, cos) = intersection.angle.sin_cos();
    let radius = match surface {
        Surface::Footpath => 1.,
        _ => ROAD_INTERSECTION_RADIUS,
    };
    let reach = radius * (cos.abs() + sin.abs());
    let centre = intersection.position;
    let in_box = (0..2)
        .all(|axis| centre[axis] - reach <= point[axis] && point[axis] < centre[axis] + reach);
    if !in_box {
        return false;
    }
    let u = [cos, -sin];
    let v = [sin, cos];
    if surface == Surface::Footpath {
        return in_piece(point, centre, v, 1., 1.);
    }
    if surface == Surface::Road && in_piece(point, centre, v, 4., 4.) {
        return true;
    }
    let arms = [u, v, [-u[0], -u[1]], [-v[0], -v[1]]];
    arms.iter().enumerate().any(|(index, &arm)| {
        let piece = [0, 1].map(|axis| centre[axis] + ARM_OFFSET * arm[axis]);
        if surface == Surface::Sidewalk {
            let next = arms[(index + 1) % 4];
            let corner = [0, 1].map(|axis| piece[axis] + ARM_OFFSET * next[axis]);
            if in_piece(point, corner, next, 1., 1.) {
                return true;
            }
        }
        let linked = intersection.links.iter().any(|link| {
            usize::from(link.slot) == index && (1..=objects).contains(&usize::from(link.object))
        });
        linked == (surface == Surface::Road) && in_piece(point, piece, arm, 4., 1.)
    })
}

/// The road network with its curves prepared.
#[derive(Debug, Default)]
pub(crate) struct Roads {
    network: WorldRoads,
    roads: Vec<Curve>,
    sidewalks: Vec<Curve>,
}

/// One bridge, with the road shape and the object's routing slots in world space.
#[derive(Clone, Copy, Debug)]
pub(crate) struct BridgeDeck {
    object: u64,
    curve: Curve,
    pub(crate) slots: Option<[[f32; 3]; 3]>,
}

/// A bridge whose curve passes near a point beyond the bridge's ends, so
/// the bridge object's footprint decides.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct FootprintCheck {
    pub(crate) object: u64,
}

impl Roads {
    pub(crate) fn new(network: WorldRoads) -> Self {
        let roads = network.roads.iter().map(Curve::new).collect();
        let sidewalks = network.sidewalks.iter().map(Curve::new).collect();
        Self {
            network,
            roads,
            sidewalks,
        }
    }

    /// Whether the point lies on a road or a road intersection, as the snow
    /// query asks: sidewalks and sidewalk intersections do not count.
    pub(crate) fn on_road(&self, point: [f32; 2]) -> bool {
        self.roads
            .iter()
            .any(|curve| curve.holds(point, 0., ROAD_HALF_WIDTH))
            || self.network.road_intersections.iter().any(|intersection| {
                on_intersection(
                    intersection,
                    self.network.object_count(),
                    point,
                    Surface::Road,
                )
            })
    }

    fn road_strip(&self, point: [f32; 2], inner: f32) -> bool {
        let count = self.network.object_count();
        self.roads.iter().any(|curve| curve.holds(point, inner, 6.))
            || self
                .network
                .road_intersections
                .iter()
                .any(|i| on_intersection(i, count, point, Surface::Sidewalk))
    }

    fn footpath(&self, point: [f32; 2]) -> bool {
        let count = self.network.object_count();
        self.sidewalks
            .iter()
            .any(|curve| curve.holds(point, 0., 1.))
            || self
                .network
                .sidewalk_intersections
                .iter()
                .any(|i| on_intersection(i, count, point, Surface::Footpath))
    }

    /// Test both road edges and, when requested, the independent footpath network.
    pub(crate) fn on_sidewalk(&self, point: [f32; 2], include_footpaths: bool) -> bool {
        self.road_strip(point, ROAD_HALF_WIDTH) || include_footpaths && self.footpath(point)
    }

    /// Road and independent footpath bits for a relocated boundary portal.
    /// A road spline includes both its lanes and its sidewalks here, while
    /// a crossing contributes only the pedestrian pieces.
    pub(crate) fn lot_edge_flags(&self, point: [f32; 2]) -> [bool; 2] {
        [self.road_strip(point, 0.), self.footpath(point)]
    }

    /// Whether a bridge spans the point. A curve that passes near the point
    /// only beyond the bridge's ends leaves the answer to the bridge
    /// object's footprint, which `footprint` reports.
    pub(crate) fn under_bridge(
        &self,
        point: [f32; 2],
        mut footprint: impl FnMut(FootprintCheck) -> bool,
    ) -> bool {
        self.network.bridges.iter().any(|bridge| {
            let Some(spline) = self.network.spline(bridge.spline) else {
                return false;
            };
            let curve = Curve::new(spline);
            if !curve.in_box(point) {
                return false;
            }
            let t = curve.nearest(point);
            if !(0. ..=1.).contains(&t)
                && !footprint(FootprintCheck {
                    object: bridge.object,
                })
            {
                return false;
            }
            curve.distance_squared(t, point) <= BRIDGE_HALF_WIDTH * BRIDGE_HALF_WIDTH
        })
    }
}

/// The bridge search test on a curve: its box holds the point and the
/// nearest curve point lies past an end, or within a road width.
fn curve_may_hold(curve: &Curve, point: [f32; 2]) -> bool {
    if !curve.in_box(point) {
        return false;
    }
    let t = curve.nearest(point);
    !(0. ..=1.).contains(&t) || curve.distance_squared(t, point) <= ROAD_WIDTH * ROAD_WIDTH
}

/// Slack that keeps a straight bridge line's test on the safe side of
/// rounding, since its control points are not known.
const LINE_SLACK: f32 = 0.01;

/// The bridge search test on the straight line between `ends`, widened by
/// a little so that rounding never rules a point out.
fn line_may_hold([start, end]: [[f32; 2]; 2], point: [f32; 2]) -> bool {
    let margin = SPLINE_MARGIN + LINE_SLACK;
    let inside = (0..2).all(|axis| {
        start[axis].min(end[axis]) - margin <= point[axis]
            && point[axis] <= start[axis].max(end[axis]) + margin
    });
    if !inside {
        return false;
    }
    let along = sub(end, start);
    let offset = sub(point, start);
    let length = dot(along, along);
    if length <= 0. {
        return true;
    }
    let t = dot(along, offset) / length;
    if !(LINE_SLACK..=1. - LINE_SLACK).contains(&t) {
        return true;
    }
    let near = [0, 1].map(|axis| start[axis] + t * along[axis]);
    let gap = sub(near, point);
    let reach = ROAD_WIDTH + LINE_SLACK;
    dot(gap, gap) <= reach * reach
}

/// Widths of the road and sidewalk used to offset placements from the road axis.
const ROAD_WIDTH: f32 = 6.;
const SIDEWALK_WIDTH: f32 = 1.;
/// Minimum squared length for a usable tangent direction.
const MIN_TANGENT_SQUARED: f32 = 1e-6;
/// Number of roads to examine after ordering their bounding boxes by distance.
const NEAREST_CANDIDATES: usize = 5;

/// One Newton step after `rsqrtps`, repeated; the seed here is the exact
/// value, TS3W seeds with the processor's 12-bit estimate.
fn rsqrt(x: f32, steps: u32) -> f32 {
    let mut r = 1. / x.sqrt();
    for _ in 0..steps {
        r += (1. - r * r * x) * (r * 0.5);
    }
    r
}

/// `v · rsqrt((z² + y²) + x²)` with two Newton steps.
pub(crate) fn normalized(v: [f32; 3]) -> [f32; 3] {
    let r = rsqrt((v[2] * v[2] + v[1] * v[1]) + v[0] * v[0], 2);
    v.map(|value| value * r)
}

/// A lane placement uses the same processor estimate as a radial search.
fn placement_axis([x, y, z]: [f32; 3]) -> [f32; 3] {
    let [x, y, z, _] = crate::route_search::radial::normalize([x, y, z, 0.]);
    [x, y, z]
}

fn unit_tangent([x, z]: [f32; 2]) -> [f32; 2] {
    let [x, z, _] = placement_axis([x, z, 0.]);
    [x, z]
}

/// The rotation of the row-vector basis with rows `R`, `U` and `D` as a
/// quaternion `(x, y, z, w)`.
fn basis_quaternion(right: [f32; 3], up: [f32; 3], back: [f32; 3]) -> [f32; 4] {
    let [m00, m10, m20] = right;
    let [m01, m11, m21] = up;
    let [m02, m12, m22] = back;
    let diagonal = m00 + m11;
    let trace = m22 + diagonal;
    let root = |value: f32| {
        let s = (1. + value).sqrt();
        (0.5 / s, s * 0.5)
    };
    if trace > 0. {
        let (k, half) = root(trace);
        [(m12 - m21) * k, (m20 - m02) * k, (m01 - m10) * k, half]
    } else if m00 > m11 && m00 > m22 {
        let (k, half) = root(m00 - (m22 + m11));
        [half, (m10 + m01) * k, (m20 + m02) * k, (m12 - m21) * k]
    } else if m11 > m22 {
        let (k, half) = root(m11 - (m22 + m00));
        [(m10 + m01) * k, half, (m12 + m21) * k, (m20 - m02) * k]
    } else {
        let (k, half) = root(m22 - diagonal);
        [(m20 + m02) * k, (m12 + m21) * k, half, (m01 - m10) * k]
    }
}

/// Ranks roads by the sum of the X and Z gaps from the point to the
/// curve's widened bounding box.
fn box_gap(curve: &Curve, point: [f32; 2]) -> f32 {
    let gap = |axis: usize| {
        if curve.min[axis] > point[axis] {
            curve.min[axis] - point[axis]
        } else if point[axis] > curve.max[axis] {
            point[axis] - curve.max[axis]
        } else {
            0.
        }
    };
    gap(1) + gap(0)
}

/// Restores the max-heap by `key`, choosing the right child on ties
/// to match the order of `std::_Adjust_heap` and `_Push_heap`.
fn adjust_heap(items: &mut [usize], mut hole: usize, bottom: usize, value: usize, key: &[f32]) {
    let top = hole;
    let mut child = 2 * hole + 2;
    while child < bottom {
        if key[items[child - 1]] > key[items[child]] {
            child -= 1;
        }
        items[hole] = items[child];
        hole = child;
        child = 2 * child + 2;
    }
    if child == bottom {
        items[hole] = items[bottom - 1];
        hole = bottom - 1;
    }
    while hole > top {
        let parent = (hole - 1) / 2;
        if key[items[parent]] >= key[value] {
            break;
        }
        items[hole] = items[parent];
        hole = parent;
    }
    items[hole] = value;
}

/// Matches `std::partial_sort` by sorting the `middle` smallest items first
/// and leaving the remaining items in the order produced by the heap.
fn partial_sort(items: &mut [usize], middle: usize, key: &[f32]) {
    if middle >= 2 {
        let mut hole = (middle - 2) / 2 + 1;
        while hole > 0 {
            hole -= 1;
            adjust_heap(items, hole, middle, items[hole], key);
        }
    }
    for next in middle..items.len() {
        if key[items[0]] > key[items[next]] {
            let value = items[next];
            items[next] = items[0];
            adjust_heap(items, 0, middle, value, key);
        }
    }
    for len in (2..=middle).rev() {
        let value = items[len - 1];
        items[len - 1] = items[0];
        adjust_heap(items, 0, len - 1, value, key);
    }
}

/// A place beside a road: its position and facing.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct RoadPlace {
    pub(crate) position: [f32; 3],
    pub(crate) rotation: [f32; 4],
}

impl Curve {
    /// The power form at `t` without the exact end points.
    pub(crate) fn polynomial(&self, t: f32) -> [f32; 2] {
        let [a, b, c, d] = self.coefficients;
        [0, 1].map(|axis| ((a[axis] * t + b[axis]) * t + c[axis]) * t + d[axis])
    }

    /// Place a candidate of a radial search on the side facing its target.
    pub(crate) fn radial_place<E>(
        &self,
        t: f32,
        target: [f32; 2],
        kind: u32,
        ground: &mut impl FnMut([f32; 2], bool) -> Result<f32, E>,
    ) -> Result<RoadPlace, E> {
        let tangent = self.derivatives(t).0;
        let direction = unit_tangent(tangent);
        place_beside(
            self.polynomial(t),
            direction,
            target,
            Roads::search_offset(kind),
            ground,
        )
    }

    /// The nearest point within `reach` of `point`, its
    /// parameter clamped to the segment, and its distance.
    fn within(&self, point: [f32; 2], reach: f32) -> Option<(f32, f32)> {
        let inside = point[0] >= self.min[0] - reach
            && point[1] >= self.min[1] - reach
            && self.max[0] + reach > point[0]
            && self.max[1] + reach > point[1];
        if !inside {
            return None;
        }
        let t = self.nearest(point);
        let t = t.clamp(0., 1.);
        let offset = sub(self.polynomial(t), point);
        let distance = (offset[1] * offset[1] + offset[0] * offset[0]).sqrt();
        (reach > distance).then_some((t, distance))
    }
}

impl Roads {
    /// Tests up to five leading candidates by box distance and returns the
    /// nearest road and its curve parameter. Kind 3 requests sidewalks,
    /// which the road list at `+0x30` excludes.
    fn nearest_road(&self, point: [f32; 2], kind: u32) -> Option<(usize, f32)> {
        let key: Vec<f32> = self
            .roads
            .iter()
            .map(|curve| box_gap(curve, point))
            .collect();
        let mut order: Vec<usize> = (0..self.roads.len()).collect();
        let count = if order.len() > NEAREST_CANDIDATES {
            partial_sort(&mut order, NEAREST_CANDIDATES - 1, &key);
            NEAREST_CANDIDATES
        } else {
            // Preserve the original insertion order for equal distances.
            order.sort_by(|a, b| {
                key[*a]
                    .partial_cmp(&key[*b])
                    .unwrap_or(std::cmp::Ordering::Equal)
            });
            order.len()
        };
        if kind == 3 {
            return None;
        }
        let mut best = None;
        let mut reach = f32::MAX;
        for &road in &order[..count] {
            if let Some((t, distance)) = self.roads[road].within(point, reach) {
                best = Some((road, t));
                reach = distance;
            }
        }
        best
    }

    /// Whether the road has a neighbour at either end (`vt+0x2C`): the last
    /// link of that end names an object of the network.
    fn connected(&self, road: usize) -> bool {
        let objects = self.network.object_count();
        let links = &self.network.roads[road].links;
        (0..2).any(|end| {
            links
                .iter()
                .rev()
                .find(|link| link.slot == end)
                .is_some_and(|link| (1..=objects).contains(&usize::from(link.object)))
        })
    }

    /// Connected entries of the street list, in file order. Independent
    /// sidewalks belong to a different list.
    pub(crate) fn connected_roads(&self) -> impl Iterator<Item = &Curve> {
        self.roads
            .iter()
            .enumerate()
            .filter_map(|(i, road)| self.connected(i).then_some(road))
    }

    fn search_offset(kind: u32) -> f32 {
        if kind == 5 {
            ROAD_WIDTH
        } else {
            Self::lane_offset(kind)
        }
    }

    /// Distance from the road axis depends on placement kind.
    /// Kind 4 on a road keeps to the sidewalk beside it.
    fn lane_offset(kind: u32) -> f32 {
        match kind {
            0 => (ROAD_WIDTH - SIDEWALK_WIDTH * 2.) * 0.5,
            1 => (ROAD_WIDTH - SIDEWALK_WIDTH * 2.) * 0.75,
            2 | 4 => ROAD_WIDTH - SIDEWALK_WIDTH * 0.5,
            3 => SIDEWALK_WIDTH * 0.5,
            5 => ROAD_WIDTH - 2. - 0.4,
            _ => ROAD_WIDTH,
        }
    }

    /// Retest a rejected pose one metre farther along the unit tangent,
    /// recomputing the nearest road and the side at each attempt.
    pub(crate) fn place_on_road(
        &self,
        position: [f32; 3],
        kind: u32,
        mut ground: impl FnMut(f32, f32) -> Option<f32>,
        mut accepted: impl FnMut(RoadPlace) -> Result<bool, ()>,
    ) -> Result<Option<RoadPlace>, ()> {
        let mut query = [position[0], position[2]];
        for _ in 0..20 {
            let Some((road, t)) = self.nearest_road(query, kind) else {
                return Ok(None);
            };
            // Without a neighbour the attempt repeats with the same point
            // until the limit of 20 and fails.
            if !self.connected(road) {
                return Ok(None);
            }
            let curve = &self.roads[road];
            let offset = Self::lane_offset(kind);
            let centre = curve.polynomial(t);
            let tangent = curve.derivatives(t).0;
            let length = tangent[1] * tangent[1] + tangent[0] * tangent[0];
            if length.partial_cmp(&MIN_TANGENT_SQUARED) != Some(std::cmp::Ordering::Greater) {
                return Ok(None);
            }
            let direction = unit_tangent(tangent);
            let place = place_beside(centre, direction, query, offset, &mut |[x, z], _| {
                ground(x, z).ok_or(())
            })?;
            if accepted(place)? {
                return Ok(Some(place));
            }
            query = [
                place.position[0] + direction[0],
                place.position[2] + direction[1],
            ];
            ground(query[0], query[1]).ok_or(())?;
        }
        Ok(None)
    }
}

/// The place `offset` beside the road axis point `centre`, on the side
/// nearer `query`, at the ground height and facing along `direction`.
/// The second height argument identifies the side that permits bridge decks.
fn place_beside<E>(
    centre: [f32; 2],
    direction: [f32; 2],
    query: [f32; 2],
    offset: f32,
    ground: &mut impl FnMut([f32; 2], bool) -> Result<f32, E>,
) -> Result<RoadPlace, E> {
    let side = [offset * direction[1], offset * (0. - direction[0])];
    let left = [side[0] + centre[0], side[1] + centre[1]];
    let right = [centre[0] - side[0], centre[1] - side[1]];
    let distance = |point: [f32; 2]| {
        let d = sub(query, point);
        d[1] * d[1] + d[0] * d[0]
    };
    let right_side = distance(right) <= distance(left);
    let (place, ahead) = if right_side {
        let ahead = [right[0] - direction[0], right[1] - direction[1]];
        (right, ahead)
    } else {
        let ahead = [left[0] + direction[0], left[1] + direction[1]];
        (left, ahead)
    };
    let height = ground(place, right_side)?;
    let ahead_height = ground(ahead, right_side)?;
    let back = placement_axis([
        0. - (ahead[0] - place[0]),
        0. - (ahead_height - height),
        0. - (ahead[1] - place[1]),
    ]);
    let up = [0., 1., 0.];
    let right_axis = placement_axis([
        up[1] * back[2] - up[2] * back[1],
        up[2] * back[0] - up[0] * back[2],
        up[0] * back[1] - up[1] * back[0],
    ]);
    let up_axis = [
        right_axis[2] * back[1] - right_axis[1] * back[2],
        right_axis[0] * back[2] - right_axis[2] * back[0],
        right_axis[1] * back[0] - right_axis[0] * back[1],
    ];
    Ok(RoadPlace {
        position: [place[0], height, place[1]],
        rotation: basis_quaternion(right_axis, up_axis, back),
    })
}

/// Size of a range that the road and place sorts finish by insertion.
const QUICK_SORT_LIMIT: usize = 28;
/// Smallest parameter step that counts as moving along a road.
const PARAMETER_STEP: f32 = 1e-4;
/// Steps along one road before the search gives up as unsupported.
const MAX_ROAD_STEPS: usize = 1 << 16;

/// Median of three keys as the introsort picks its pivot.
fn median(a: f32, b: f32, c: f32) -> f32 {
    if a < b {
        if b < c {
            b
        } else if a < c {
            c
        } else {
            a
        }
    } else if a < c {
        a
    } else if b < c {
        c
    } else {
        b
    }
}

/// Hoare partition around a pivot value; the start of the upper part.
fn partition(items: &mut [usize], pivot: f32, key: &[f32]) -> usize {
    let (mut first, mut last) = (0, items.len());
    loop {
        while key[items[first]] < pivot {
            first += 1;
        }
        last -= 1;
        while pivot < key[items[last]] {
            last -= 1;
        }
        if first >= last {
            return first;
        }
        items.swap(first, last);
        first += 1;
    }
}

fn quick_sort_range(items: &mut [usize], mut limit: u32, key: &[f32]) {
    let mut last = items.len();
    while last > QUICK_SORT_LIMIT && limit > 0 {
        let pivot = median(key[items[0]], key[items[last / 2]], key[items[last - 1]]);
        let position = partition(&mut items[..last], pivot, key);
        limit -= 1;
        quick_sort_range(&mut items[position..last], limit, key);
        last = position;
    }
    if limit == 0 {
        let range = &mut items[..last];
        partial_sort(range, range.len(), key);
    }
}

/// The game's introsort by ascending key: median-of-three partitions down
/// to ranges of 28, a heap sort past a depth of twice the binary logarithm,
/// then one insertion pass. Equal keys keep the order the partitions leave.
/// Keys must be finite.
pub(crate) fn quick_sort(items: &mut [usize], key: &[f32]) {
    let count = items.len();
    if count > 1 {
        quick_sort_range(items, 2 * count.ilog2(), key);
    }
    for next in 1..count {
        let value = items[next];
        let mut hole = next;
        while hole > 0 && key[items[hole - 1]] > key[value] {
            items[hole] = items[hole - 1];
            hole -= 1;
        }
        items[hole] = value;
    }
}

impl Roads {
    /// The object linked at an end of a road, as its index from 1.
    fn neighbour(&self, road: usize, end: u8) -> Option<usize> {
        let objects = self.network.object_count();
        self.network.roads[road]
            .links
            .iter()
            .rev()
            .find(|link| link.slot == end)
            .map(|link| usize::from(link.object))
            .filter(|object| (1..=objects).contains(object))
    }

    /// Whether an object index names a street intersection, the type the
    /// end offsets treat as an open end.
    fn is_street_intersection(&self, object: usize) -> bool {
        let first = 1 + self.network.stickers.len();
        (first..first + self.network.road_intersections.len()).contains(&object)
    }

    /// A road end moved into the road by `spacing`, or by half of it when
    /// the end has no neighbour or meets a street intersection.
    fn inset_end(&self, road: usize, end: u8, spacing: f32) -> Option<[f32; 2]> {
        let curve = &self.roads[road];
        let t = f32::from(end);
        let tangent = curve.derivatives(t).0;
        let length = (tangent[1] * tangent[1] + tangent[0] * tangent[0]).sqrt();
        let direction = tangent.map(|value| value / length);
        let full = self
            .neighbour(road, end)
            .is_some_and(|object| !self.is_street_intersection(object));
        let step = if full { spacing } else { spacing * 0.5 };
        let sign = if end == 0 { 1. } else { -1. };
        let point = curve.polynomial(t);
        let inset = [0, 1].map(|axis| point[axis] + sign * (step * direction[axis]));
        inset.iter().all(|value| value.is_finite()).then_some(inset)
    }

    /// The edge facing the street: the one whose midpoint (world X, Z) lies
    /// nearest its nearest road, a road whose tangent there is too short
    /// leaving the midpoint out; ties keep the lower edge.
    pub(crate) fn street_edge(&self, midpoints: [[f32; 2]; 4]) -> usize {
        const MIN_TANGENT: f32 = 1e-5;
        let mut best = (0, f32::MAX);
        for (edge, midpoint) in midpoints.into_iter().enumerate() {
            let Some((road, t)) = self.nearest_road(midpoint, 0) else {
                continue;
            };
            let curve = &self.roads[road];
            let tangent = curve.derivatives(t).0;
            if tangent[1] * tangent[1] + tangent[0] * tangent[0] <= MIN_TANGENT {
                continue;
            }
            let offset = sub(curve.polynomial(t), midpoint);
            let distance = offset[1] * offset[1] + offset[0] * offset[0];
            if distance < best.1 {
                best = (edge, distance);
            }
        }
        best.0
    }

    /// Whether the deck of some bridge may give the height at `point`, set
    /// up or not. A bridge's search uses its spline, which the bridge's
    /// setup replaces by the straight line between the bridge object's
    /// first and last routing slots unless the spline keeps its shape
    /// (`flag_b`). `rebuilt` gives that line for a bridge object: `Ok(None)`
    /// when the object cannot be set up (it never holds a point then) and
    /// `Err(())` when OpenHood cannot tell. A bridge without a known spline
    /// may hold any point.
    pub(crate) fn may_reach_bridge_deck(
        &self,
        point: [f32; 2],
        mut rebuilt: impl FnMut(u64) -> Result<Option<[[f32; 2]; 2]>, ()>,
    ) -> bool {
        self.network.bridges.iter().any(|bridge| {
            let Some(spline) = self
                .network
                .spline(bridge.spline)
                .or(bridge.embedded.as_ref())
            else {
                return true;
            };
            if curve_may_hold(&Curve::new(spline), point) {
                return true;
            }
            if spline.flag_b {
                return false;
            }
            match rebuilt(bridge.object) {
                Err(()) => true,
                Ok(None) => false,
                Ok(Some(ends)) => line_may_hold(ends, point),
            }
        })
    }

    /// `World_FindPlacesOnRoad` for more than one place: places every
    /// `spacing` metres along the roads nearest `position`, kept where
    /// `valid` allows, nearest first. The second value is whether at least
    /// `count` were found; at most `count` places are returned. `Err(())`
    /// means a ground height or a validity OpenHood cannot give.
    pub(crate) fn places_on_road(
        &self,
        position: [f32; 3],
        kind: u32,
        count: u32,
        spacing: f32,
        mut ground: impl FnMut([f32; 2], bool) -> Result<f32, ()>,
        mut valid: impl FnMut([f32; 3]) -> Result<bool, ()>,
    ) -> Result<(Vec<RoadPlace>, bool), ()> {
        if !spacing.is_finite() || spacing <= 0. || !position.iter().all(|v| v.is_finite()) {
            return Err(());
        }
        let query = [position[0], position[2]];
        let offset = Self::search_offset(kind);
        let gaps: Vec<f32> = self
            .roads
            .iter()
            .map(|curve| box_gap(curve, query))
            .collect();
        if !gaps.iter().all(|gap| gap.is_finite()) {
            return Err(());
        }
        let mut order: Vec<usize> = (0..self.roads.len()).collect();
        quick_sort(&mut order, &gaps);
        let mut found: Vec<(f32, RoadPlace)> = Vec::new();
        let wanted = count as usize;
        for (index, &road) in order.iter().enumerate() {
            // The road list holds no sidewalks, so every kind may use it.
            if self.neighbour(road, 0).is_some() || self.neighbour(road, 1).is_some() {
                self.places_along(
                    road,
                    query,
                    position,
                    offset,
                    spacing,
                    &mut ground,
                    &mut valid,
                    &mut found,
                )?;
            }
            if found.len() >= wanted && index > 3 {
                break;
            }
        }
        let keys: Vec<f32> = found.iter().map(|(distance, _)| *distance).collect();
        if !keys.iter().all(|key| key.is_finite()) {
            return Err(());
        }
        let mut sorted: Vec<usize> = (0..found.len()).collect();
        quick_sort(&mut sorted, &keys);
        let enough = found.len() >= wanted;
        let places = sorted
            .into_iter()
            .take(wanted)
            .map(|entry| found[entry].1)
            .collect();
        Ok((places, enough))
    }

    #[allow(clippy::too_many_arguments)]
    fn places_along(
        &self,
        road: usize,
        query: [f32; 2],
        position: [f32; 3],
        offset: f32,
        spacing: f32,
        ground: &mut impl FnMut([f32; 2], bool) -> Result<f32, ()>,
        valid: &mut impl FnMut([f32; 3]) -> Result<bool, ()>,
        found: &mut Vec<(f32, RoadPlace)>,
    ) -> Result<(), ()> {
        let curve = &self.roads[road];
        let (Some(start), Some(end)) = (
            self.inset_end(road, 0, spacing),
            self.inset_end(road, 1, spacing),
        ) else {
            return Err(());
        };
        let nearest = |point: [f32; 2]| curve.within(point, f32::MAX).map(|(t, _)| t).ok_or(());
        let t_end = nearest(end)?;
        let mut t = nearest(start)?;
        let mut point = curve.polynomial(t);
        let mut steps = 0;
        while t_end > t {
            steps += 1;
            if steps > MAX_ROAD_STEPS {
                return Err(());
            }
            let tangent = curve.derivatives(t).0;
            let length = (tangent[1] * tangent[1] + tangent[0] * tangent[0]).sqrt();
            let direction = tangent.map(|value| value / length);
            if !direction.iter().all(|value| value.is_finite()) {
                return Err(());
            }
            let place = place_beside(point, direction, query, offset, ground)?;
            let d = [0, 1, 2].map(|axis| position[axis] - place.position[axis]);
            let distance = (d[2] * d[2] + d[1] * d[1]) + d[0] * d[0];
            if valid(place.position)? {
                found.push((distance, place));
            }
            let ahead = [0, 1].map(|axis| direction[axis] * spacing + point[axis]);
            let next = nearest(ahead)?;
            point = curve.polynomial(next);
            let moved = next - t;
            if moved < -PARAMETER_STEP {
                break;
            }
            t = if moved < PARAMETER_STEP {
                spacing / length + next
            } else {
                next
            };
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use oh_formats::world_roads::{Bridge, Link};

    fn straight(from: [f32; 2], to: [f32; 2]) -> Spline {
        let lerp = |k: f32| [0, 1].map(|axis| from[axis] + k * (to[axis] - from[axis]));
        Spline {
            points: [from, lerp(1. / 3.), lerp(2. / 3.), to],
            texture_set: 0,
            flag: false,
            flag_b: false,
            flag_c: false,
            links: Vec::new(),
        }
    }

    #[test]
    fn nearest_points_follow_the_curve() {
        let curve = Curve::new(&straight([0., 0.], [30., 0.]));
        assert!((curve.nearest([15., 3.]) - 0.5).abs() < 1e-4);
        assert!((curve.nearest([3., -2.]) - 0.1).abs() < 1e-4);
        let bent = Curve::new(&Spline {
            points: [[0., 0.], [0., 10.], [10., 10.], [10., 0.]],
            ..straight([0., 0.], [1., 0.])
        });
        let t = bent.nearest([5., 9.]);
        assert!((t - 0.5).abs() < 1e-3, "{t}");
        assert!((bent.at(t)[1] - 7.5).abs() < 1e-3);
    }

    #[test]
    fn the_box_sort_keeps_the_heap_order_of_the_runtime() {
        let key = [5., 3., 9., 1., 7., 2., 8.];
        let mut order: Vec<usize> = (0..key.len()).collect();
        partial_sort(&mut order, 4, &key);
        // The fifth candidate is the heap's old top (key 9), not key 7.
        assert_eq!(order, [3, 5, 1, 0, 2, 4, 6]);
    }

    fn linked(mut spline: Spline) -> Spline {
        spline.links = vec![Link {
            slot: 1,
            object: 1,
            other_slot: 0,
        }];
        spline
    }

    #[test]
    fn a_place_lies_beside_the_nearest_connected_road_facing_along_it() {
        let roads = Roads::new(network(
            vec![linked(straight([0., 0.], [30., 0.]))],
            Vec::new(),
        ));
        let place = roads
            .place_on_road([15., 0., 3.], 4, |_, _| Some(2.), |_| Ok(true))
            .unwrap()
            .unwrap();
        let close = |a: [f32; 3], b: [f32; 3]| (0..3).all(|i| (a[i] - b[i]).abs() < 1e-5);
        assert!(
            close(place.position, [15., 2., 5.5]),
            "{:?}",
            place.position
        );
        let half = std::f32::consts::FRAC_1_SQRT_2;
        let [x, y, z, w] = place.rotation;
        assert!(x.abs() < 1e-6 && z.abs() < 1e-6, "{x} {z}");
        assert!(
            (y + half).abs() < 1e-6 && (w - half).abs() < 1e-6,
            "{y} {w}"
        );
        let other = roads
            .place_on_road([15., 0., -3.], 0, |_, _| Some(2.), |_| Ok(true))
            .unwrap()
            .unwrap();
        assert!(
            close(other.position, [15., 2., -2.]),
            "{:?}",
            other.position
        );
        assert!(roads
            .place_on_road([15., 0., 3.], 3, |_, _| Some(0.), |_| Ok(true))
            .unwrap()
            .is_none());
        assert!(roads
            .place_on_road([15., 0., 3.], 4, |_, _| None, |_| Ok(true))
            .is_err());
        let alone = Roads::new(network(vec![straight([0., 0.], [30., 0.])], Vec::new()));
        assert!(alone
            .place_on_road([15., 0., 3.], 4, |_, _| Some(0.), |_| Ok(true))
            .unwrap()
            .is_none());
    }

    #[test]
    fn a_rejected_object_pose_moves_the_search_forward_up_to_twenty_attempts() {
        let roads = Roads::new(network(
            vec![linked(straight([0., 0.], [60., 0.]))],
            Vec::new(),
        ));
        let mut xs = Vec::new();
        let pose = roads
            .place_on_road(
                [15., 0., 3.],
                4,
                |_, _| Some(1.),
                |place| {
                    xs.push(place.position[0]);
                    Ok(xs.len() == 3)
                },
            )
            .unwrap()
            .unwrap();
        assert!((pose.position[0] - 17.).abs() < 1e-3);
        let mut calls = 0;
        assert!(roads
            .place_on_road(
                [15., 0., -3.],
                0,
                |_, _| Some(1.),
                |_| {
                    calls += 1;
                    Ok(false)
                }
            )
            .unwrap()
            .is_none());
        assert_eq!(calls, 20);
    }

    #[test]
    fn degenerate_curves_still_have_a_direction() {
        let curve = Curve::new(&straight([5., 5.], [5., 5.]));
        assert!(curve.nearest([5., 5.]).is_finite());
    }

    fn network(roads: Vec<Spline>, intersections: Vec<Intersection>) -> WorldRoads {
        WorldRoads {
            version: 13,
            road_intersections: intersections,
            roads,
            ..WorldRoads::default()
        }
    }

    #[test]
    fn roads_reach_four_metres_from_their_axis_within_their_ends() {
        let roads = Roads::new(network(vec![straight([0., 0.], [30., 0.])], Vec::new()));
        assert!(roads.on_road([15., 3.9]));
        assert!(!roads.on_road([15., 4.1]));
        assert!(!roads.on_road([-1., 0.]));
        assert!(!roads.on_road([31., 0.]));
    }

    fn crossing(links: Vec<Link>, flag: bool) -> Intersection {
        Intersection {
            position: [100., 100.],
            angle: 0.,
            texture_set: 0,
            flag,
            flag_b: false,
            links,
        }
    }

    #[test]
    fn intersections_cover_their_centre_and_linked_arms() {
        let link = |slot| Link {
            slot,
            object: 1,
            other_slot: 0,
        };
        let roads = Roads::new(network(Vec::new(), vec![crossing(vec![link(0)], false)]));
        // The centre square is 4 m each way.
        assert!(roads.on_road([103.9, 96.1]));
        // Arm 0 points along +X: its piece spans X 104..106 and Z 96..104.
        assert!(roads.on_road([105.5, 103.]));
        // Arm 2 along -X is not linked.
        assert!(!roads.on_road([94.5, 100.]));
        // Beyond the intersection box nothing counts.
        assert!(!roads.on_road([106.5, 100.]));
        // Arms count only when linked to an existing object.
        let dangling = Roads::new(network(
            Vec::new(),
            vec![crossing(
                vec![Link {
                    slot: 0,
                    object: 9,
                    other_slot: 0,
                }],
                false,
            )],
        ));
        assert!(dangling.on_road([100., 100.]));
        assert!(!dangling.on_road([105.5, 103.]));
    }

    #[test]
    fn sidewalks_use_road_edges_and_optional_standalone_paths() {
        let roads = Roads::new(WorldRoads {
            roads: vec![straight([0., 0.], [30., 0.])],
            sidewalks: vec![straight([0., 20.], [30., 20.])],
            ..WorldRoads::default()
        });
        assert!(roads.on_sidewalk([15., 4.], false));
        assert!(roads.on_sidewalk([15., -6.], false));
        assert!(!roads.on_sidewalk([15., 6.], true));
        assert!(!roads.on_sidewalk([15., 3.99], true));
        assert!(!roads.on_sidewalk([-0.1, 4.5], true));
        assert!(!roads.on_sidewalk([15., 20.], false));
        assert!(roads.on_sidewalk([15., 20.], true));
        assert!(roads.on_sidewalk([15., 21.], true));
        assert!(!roads.on_sidewalk([15., 21.01], true));
    }

    #[test]
    fn portal_flags_keep_the_full_road_strip_distinct_from_footpaths() {
        let mut standalone = crossing(Vec::new(), true);
        standalone.position = [0., 45.];
        let roads = Roads::new(WorldRoads {
            roads: vec![straight([0., 0.], [30., 0.])],
            sidewalks: vec![straight([0., 6.], [30., 6.])],
            road_intersections: vec![crossing(Vec::new(), false)],
            sidewalk_intersections: vec![standalone],
            ..WorldRoads::default()
        });
        assert_eq!(roads.lot_edge_flags([15., 0.]), [true, false]);
        assert_eq!(roads.lot_edge_flags([15., 5.]), [true, true]);
        assert_eq!(roads.lot_edge_flags([15., 6.]), [false, true]);
        assert_eq!(roads.lot_edge_flags([15., 7.1]), [false, false]);
        assert_eq!(roads.lot_edge_flags([105., 105.]), [true, false]);
        assert_eq!(roads.lot_edge_flags([100., 100.]), [false, false]);
        assert_eq!(roads.lot_edge_flags([0., 45.]), [false, true]);
    }

    #[test]
    fn corners_and_unlinked_arms_are_walkable_even_without_standalone_paths() {
        let linked = Link {
            slot: 0,
            object: 1,
            other_slot: 0,
        };
        let mut standalone = crossing(vec![], true);
        standalone.position = [0.; 2];
        standalone.angle = std::f32::consts::FRAC_PI_4;
        let roads = Roads::new(WorldRoads {
            road_intersections: vec![crossing(vec![linked], false)],
            sidewalk_intersections: vec![standalone],
            ..WorldRoads::default()
        });
        assert!(!roads.on_sidewalk([100., 100.], true));
        assert!(!roads.on_sidewalk([105., 100.], true));
        assert!(roads.on_sidewalk([105., 105.], false));
        assert!(roads.on_sidewalk([95., 100.], false));
        assert!(!roads.on_sidewalk([106., 105.], false));
        assert!(roads.on_sidewalk([94., 95.], false));
        assert!(roads.on_sidewalk([0., 1.3], true));
        assert!(!roads.on_sidewalk([0., 1.3], false));
        assert!(!roads.on_sidewalk([0.9, 0.9], true));
    }

    #[test]
    fn bridge_decks_are_ruled_out_only_away_from_both_lines() {
        let mut net = network(vec![straight([0., 0.], [30., 0.])], Vec::new());
        net.bridges.push(Bridge {
            spline: 1,
            embedded: None,
            object: 5,
            flag: false,
        });
        let roads = Roads::new(net);
        let line = |_| Ok(Some([[0., 20.], [30., 20.]]));
        // Near the file curve, or past its end inside the box.
        assert!(roads.may_reach_bridge_deck([15., 5.], |_| Ok(None)));
        assert!(roads.may_reach_bridge_deck([-2., 0.], |_| Ok(None)));
        // Between the curve and the rebuilt line, near neither.
        assert!(!roads.may_reach_bridge_deck([15., 10.], line));
        assert!(roads.may_reach_bridge_deck([15., 18.], line));
        assert!(roads.may_reach_bridge_deck([15., 10.], |_| Err(())));
        // A bridge with no known spline may hold anything.
        let mut unknown = network(Vec::new(), Vec::new());
        unknown.bridges.push(Bridge {
            spline: 9,
            embedded: None,
            object: 1,
            flag: false,
        });
        assert!(Roads::new(unknown).may_reach_bridge_deck([500., 500.], |_| Ok(None)));
    }

    #[test]
    fn bridges_cover_six_metres_and_ask_their_footprint_past_the_ends() {
        let mut net = network(vec![straight([0., 0.], [30., 0.])], Vec::new());
        net.bridges.push(Bridge {
            spline: 1,
            embedded: None,
            object: 77,
            flag: false,
        });
        let roads = Roads::new(net);
        let mut asked = Vec::new();
        assert!(roads.under_bridge([15., 5.9], |check| {
            asked.push(check.object);
            false
        }));
        assert!(!roads.under_bridge([15., 6.1], |_| true));
        assert!(asked.is_empty());
        assert!(!roads.under_bridge([-2., 0.], |check| {
            asked.push(check.object);
            false
        }));
        assert_eq!(asked, [77]);
        assert!(roads.under_bridge([-2., 0.], |_| true));
        // A bridge without a spline spans nothing.
        let mut broken = network(Vec::new(), Vec::new());
        broken.bridges.push(Bridge {
            spline: 0,
            embedded: None,
            object: 1,
            flag: false,
        });
        assert!(!Roads::new(broken).under_bridge([0., 0.], |_| true));
    }

    #[test]
    #[ignore = "requires OPENHOOD_GAME_DIR"]
    fn installed_worlds_read_ponds_roads_and_lot_ponds() -> anyhow::Result<()> {
        use anyhow::Context;
        use oh_formats::{lot::ponds, world_pond, world_roads};

        let game = std::path::PathBuf::from(
            std::env::var_os("OPENHOOD_GAME_DIR").context("set OPENHOOD_GAME_DIR")?,
        );
        let mut pending = vec![game];
        let mut worlds = Vec::new();
        while let Some(dir) = pending.pop() {
            for entry in std::fs::read_dir(dir)? {
                let path = entry?.path();
                if path.is_dir() {
                    pending.push(path);
                } else if path
                    .extension()
                    .is_some_and(|e| e.eq_ignore_ascii_case("world"))
                {
                    worlds.push(path);
                }
            }
        }
        let (mut pond_count, mut water_cells, mut roads, mut bridges, mut lot_grids, mut lot_ponds) =
            (0, 0, 0, 0, 0, 0);
        let mut bridge_splines = 0;
        for world in &worlds {
            let package = oh_dbpf::Package::open(world)?;
            for entry in package.entries() {
                let tgi = entry.tgi;
                let bytes = package.read(entry)?;
                if tgi.type_id == world_pond::TYPE_ID && tgi.group == 0 {
                    let pond = world_pond::parse(&bytes).with_context(|| format!("{tgi}"))?;
                    let ([columns, rows], _) = pond.root_grid();
                    assert_eq!(pond.roots.len(), columns, "{tgi}");
                    assert!(pond.roots.iter().all(|column| column.len() == rows));
                    // A point at the centre of each water leaf is water.
                    for cell in pond.water_cells() {
                        let [min_x, min_z, max_x, max_z] = cell.rect;
                        assert!(pond.water_at([(min_x + max_x) / 2., (min_z + max_z) / 2.]));
                    }
                    pond_count += 1;
                    water_cells += pond.water_cells().count();
                } else if tgi.type_id == world_roads::TYPE_ID && tgi.group == 0 {
                    let network = world_roads::parse(&bytes).with_context(|| format!("{tgi}"))?;
                    roads += network.roads.len();
                    bridges += network.bridges.len();
                    bridge_splines += network
                        .bridges
                        .iter()
                        .filter(|bridge| network.spline(bridge.spline).is_some())
                        .count();
                    let _ = Roads::new(network);
                } else if tgi.type_id == world_roads::ID_GROUPS_TYPE {
                    world_roads::parse_id_groups(&bytes).with_context(|| format!("{tgi}"))?;
                } else if tgi.type_id == ponds::GRID_TYPE
                    && (tgi.group == ponds::POND_GRID_GROUP
                        || tgi.group == ponds::POND_GRID_FALLBACK_GROUP)
                {
                    ponds::BlockGrid::parse(&bytes).with_context(|| format!("{tgi}"))?;
                    lot_grids += 1;
                } else if tgi.type_id == ponds::RECORDS_TYPE {
                    lot_ponds += ponds::parse_records(&bytes)
                        .with_context(|| format!("{tgi}"))?
                        .len();
                }
            }
        }
        println!(
            "{} worlds: {pond_count} ponds with {water_cells} water cells, {roads} roads, \
             {bridges} bridges ({bridge_splines} with a spline), {lot_grids} lot pond grids, \
             {lot_ponds} lot ponds",
            worlds.len()
        );
        assert!(pond_count > 0 && roads > 0);
        Ok(())
    }
}

#[cfg(test)]
mod places_tests {
    use super::*;
    use oh_formats::world_roads::Link;

    fn road(from: [f32; 2], to: [f32; 2], links: Vec<Link>) -> Spline {
        let lerp = |k: f32| [0, 1].map(|axis| from[axis] + k * (to[axis] - from[axis]));
        Spline {
            points: [from, lerp(1. / 3.), lerp(2. / 3.), to],
            texture_set: 0,
            flag: false,
            flag_b: false,
            flag_c: false,
            links,
        }
    }

    fn link(slot: u8, object: u16) -> Link {
        Link {
            slot,
            object,
            other_slot: 0,
        }
    }

    #[test]
    fn the_introsort_orders_keys_and_keeps_small_ties_in_order() {
        let key = [3., 1., 3., 0., 1.];
        let mut order: Vec<usize> = (0..key.len()).collect();
        quick_sort(&mut order, &key);
        assert_eq!(order, [3, 1, 4, 0, 2]);
        let key: Vec<f32> = (0..200).map(|i| ((i * 37) % 101) as f32).collect();
        let mut order: Vec<usize> = (0..key.len()).collect();
        quick_sort(&mut order, &key);
        assert!(order.windows(2).all(|pair| key[pair[0]] <= key[pair[1]]));
        let mut seen = order.clone();
        seen.sort_unstable();
        assert_eq!(seen, (0..200).collect::<Vec<_>>());
    }

    #[test]
    fn places_step_along_the_road_nearest_first() {
        // End 1 links the road itself (a spline, not a street intersection),
        // so it is inset by the full spacing; the open end 0 by half.
        let roads = Roads::new(WorldRoads {
            version: 13,
            roads: vec![road([0., 0.], [30., 0.], vec![link(1, 1)])],
            ..WorldRoads::default()
        });
        let (places, enough) = roads
            .places_on_road([15., 0., 3.], 4, 3, 5., |_, _| Ok(1.), |_| Ok(true))
            .unwrap();
        assert!(enough);
        let xs: Vec<f32> = places.iter().map(|place| place.position[0]).collect();
        let expected = [12.5, 17.5, 7.5];
        assert!(
            xs.iter().zip(expected).all(|(x, e)| (x - e).abs() < 1e-3),
            "{xs:?}"
        );
        assert!(places
            .iter()
            .all(|place| (place.position[2] - 5.5).abs() < 1e-4 && place.position[1] == 1.));

        // Rejected places are left out, and too few places is not enough.
        let (places, enough) = roads
            .places_on_road(
                [15., 0., 3.],
                4,
                3,
                5.,
                |_, _| Ok(1.),
                |position| Ok(position[0] < 10.),
            )
            .unwrap();
        assert!(!enough);
        assert_eq!(places.len(), 2);
        assert!(roads
            .places_on_road([15., 0., 3.], 4, 3, 5., |_, _| Ok(1.), |_| Err(()))
            .is_err());
        assert!(roads
            .places_on_road([15., 0., 3.], 4, 3, 0., |_, _| Ok(1.), |_| Ok(true))
            .is_err());
    }

    #[test]
    fn the_street_edge_is_the_midpoint_nearest_a_road() {
        let roads = Roads::new(WorldRoads {
            version: 13,
            roads: vec![road([0., -5.], [30., -5.], Vec::new())],
            ..WorldRoads::default()
        });
        let midpoints = [[15., 0.], [30., 10.], [15., 20.], [0., 10.]];
        assert_eq!(roads.street_edge(midpoints), 0);
        let far = [[15., 20.], [30., 10.], [15., 0.], [0., 10.]];
        assert_eq!(roads.street_edge(far), 2);
        assert_eq!(Roads::default().street_edge(midpoints), 0);
    }

    #[test]
    fn a_street_intersection_or_an_open_end_insets_by_half_the_spacing() {
        let roads = Roads::new(WorldRoads {
            version: 13,
            road_intersections: vec![oh_formats::world_roads::Intersection {
                position: [100., 100.],
                angle: 0.,
                texture_set: 0,
                flag: false,
                flag_b: false,
                links: Vec::new(),
            }],
            roads: vec![road([0., 0.], [30., 0.], vec![link(0, 1), link(1, 2)])],
            ..WorldRoads::default()
        });
        let start = roads.inset_end(0, 0, 4.).unwrap();
        let end = roads.inset_end(0, 1, 4.).unwrap();
        assert!((start[0] - 2.).abs() < 1e-5, "{start:?}");
        assert!((end[0] - 26.).abs() < 1e-5, "{end:?}");
        // A road with no neighbour at either end gives no places.
        let alone = Roads::new(WorldRoads {
            version: 13,
            roads: vec![road([0., 0.], [30., 0.], Vec::new())],
            ..WorldRoads::default()
        });
        let (places, enough) = alone
            .places_on_road([15., 0., 3.], 4, 2, 5., |_, _| Some(0.), |_| Ok(true))
            .unwrap();
        assert!(places.is_empty() && !enough);
    }
}
