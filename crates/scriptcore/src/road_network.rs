//! Point tests against the world road network: whether a point lies on a
//! road (the snow query) or under a bridge (the pond query).
//!
//! Splines are cubic Bezier curves. A point is on a spline when it lies in
//! the box of the control points widened by 6 m, the curve's nearest point
//! falls within the segment, and that point is close enough. The nearest
//! point comes from six probes along the curve, a few parabolic steps
//! through the three best and a few Newton steps.

#![cfg_attr(not(native_stubs), allow(dead_code))]

use oh_formats::world_roads::{Intersection, Spline, WorldRoads};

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
        let [p0, mut p1, mut p2, mut p3] = spline.points;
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

    /// Whether the point lies within `half_width` of the segment.
    fn holds(&self, point: [f32; 2], half_width: f32) -> bool {
        if !self.in_box(point) {
            return false;
        }
        let t = self.nearest(point);
        (0. ..=1.).contains(&t) && self.distance_squared(t, point) <= half_width * half_width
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

/// Whether a point lies on a road intersection: its centre square or the
/// arm pieces of the arms linked to an existing object.
fn on_intersection(intersection: &Intersection, objects: usize, point: [f32; 2]) -> bool {
    let (sin, cos) = intersection.angle.sin_cos();
    let reach = ROAD_INTERSECTION_RADIUS * (cos.abs() + sin.abs());
    let centre = intersection.position;
    let in_box = (0..2)
        .all(|axis| centre[axis] - reach <= point[axis] && point[axis] < centre[axis] + reach);
    if !in_box {
        return false;
    }
    let u = [cos, -sin];
    let v = [sin, cos];
    if in_piece(point, centre, v, 4., 4.) {
        return true;
    }
    let arms = [u, v, [-u[0], -u[1]], [-v[0], -v[1]]];
    intersection.links.iter().any(|link| {
        let linked = (1..=objects).contains(&usize::from(link.object));
        linked
            && arms.get(usize::from(link.slot)).is_some_and(|&arm| {
                let piece = [0, 1].map(|axis| centre[axis] + ARM_OFFSET * arm[axis]);
                in_piece(point, piece, arm, 4., 1.)
            })
    })
}

/// The road network with its curves prepared.
#[derive(Debug, Default)]
pub(crate) struct Roads {
    network: WorldRoads,
    roads: Vec<Curve>,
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
        Self { network, roads }
    }

    /// Whether the point lies on a road or a road intersection, as the snow
    /// query asks: sidewalks and sidewalk intersections do not count.
    pub(crate) fn on_road(&self, point: [f32; 2]) -> bool {
        self.roads
            .iter()
            .any(|curve| curve.holds(point, ROAD_HALF_WIDTH))
            || self.network.road_intersections.iter().any(|intersection| {
                on_intersection(intersection, self.network.object_count(), point)
            })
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
    fn bridges_cover_six_metres_and_ask_their_footprint_past_the_ends() {
        let mut net = network(vec![straight([0., 0.], [30., 0.])], Vec::new());
        net.bridges.push(Bridge {
            spline: 1,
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
