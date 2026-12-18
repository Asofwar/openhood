//! The scene ray of the sound focus: a segment from the camera eye along
//! the view that finds the nearest terrain or lot floor.
//!
//! The mixer places its focus listener where this ray first meets the
//! ground: the world terrain or a floor of a lot. Roofs, walls (outside
//! the walls-up view), objects, sims and water are not tested. The hit is
//! the exact point on the surface; a floor triangle only counts where the
//! lot has a floor on that part of the tile.

#![cfg_attr(not(native_stubs), allow(dead_code))]

pub(crate) mod roofs;

/// Length of the ray from the eye, in metres.
pub(crate) const RAY_LENGTH: f32 = 1000.;
/// Eye movement below which the last result is kept.
pub(crate) const MOVE_TOLERANCE: f32 = 1.5e-5;

/// A ray with a unit direction and a length.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Ray {
    pub(crate) origin: [f32; 3],
    pub(crate) direction: [f32; 3],
    pub(crate) length: f32,
}

impl Ray {
    /// The view ray of a camera: from the eye towards the target, [`RAY_LENGTH`]
    /// long. `None` when the eye and target coincide.
    pub(crate) fn view(eye: [f32; 3], target: [f32; 3]) -> Option<Self> {
        let offset: [f32; 3] = std::array::from_fn(|i| target[i] - eye[i]);
        let norm = offset.iter().map(|v| v * v).sum::<f32>().sqrt();
        (norm > 0. && norm.is_finite()).then(|| Self {
            origin: eye,
            direction: offset.map(|v| v / norm),
            length: RAY_LENGTH,
        })
    }

    pub(crate) fn in_frame(self, (origin, heading): ([f32; 3], f32)) -> Self {
        let (sin, cos) = heading.sin_cos();
        // Inverse of the lot frame: world = origin + (cos·x + sin·z, y, −sin·x + cos·z).
        let to_local = |[x, y, z]: [f32; 3]| [cos * x - sin * z, y, sin * x + cos * z];
        Self {
            origin: to_local(std::array::from_fn(|i| self.origin[i] - origin[i])),
            direction: to_local(self.direction),
            length: self.length,
        }
    }

    pub(crate) fn at(&self, t: f32) -> [f32; 3] {
        std::array::from_fn(|i| self.origin[i] + self.direction[i] * t)
    }
}

/// The world terrain as a height grid: vertex heights every `spacing`
/// metres from the origin, `columns` × `rows` vertices.
pub(crate) trait Terrain {
    fn spacing(&self) -> f32;
    fn vertices(&self) -> [usize; 2];
    fn height(&self, column: usize, row: usize) -> Option<f32>;
}

impl Terrain for oh_formats::world_heightmap::WorldHeightmap {
    fn spacing(&self) -> f32 {
        oh_formats::world_heightmap::WorldHeightmap::spacing(self)
    }

    fn vertices(&self) -> [usize; 2] {
        self.dimensions()
    }

    fn height(&self, column: usize, row: usize) -> Option<f32> {
        let spacing = Terrain::spacing(self);
        self.sample_height(column as f32 * spacing, row as f32 * spacing)
    }
}

/// A lot's floors in lot-local coordinates: tiles of one metre, levels
/// from `levels[0]` to `levels[1]`.
pub(crate) trait FloorLot {
    fn dimensions(&self) -> [u32; 2];
    fn levels(&self) -> [i32; 2];
    /// Lot-local floor height of a level at a lot-local point.
    fn floor(&self, level: i32, point: [f32; 2]) -> Option<f64>;
    /// The lot has a floor on the part (`sector` 1, 2, 4 or 8 for the
    /// quarter towards -z, +x, +z, -x).
    fn has_floor(&self, level: i32, tile: [i32; 2], sector: u8) -> bool;
    /// The lot's origin and heading.
    fn frame(&self) -> ([f32; 3], f32);
}

/// Distance along the ray to the nearest hit, the terrain and every lot
/// tested; `None` when nothing lies within its length.
pub(crate) fn cast<'a, L: FloorLot + 'a>(
    ray: Ray,
    terrain: Option<&impl Terrain>,
    lots: impl IntoIterator<Item = &'a L>,
) -> Option<f32> {
    let mut nearest = terrain.and_then(|terrain| terrain_hit(ray, terrain));
    for lot in lots {
        if let Some(t) = lot_hit(ray, lot) {
            if nearest.is_none_or_greater(t) {
                nearest = Some(t);
            }
        }
    }
    nearest
}

trait NearestExt {
    fn is_none_or_greater(&self, t: f32) -> bool;
}

impl NearestExt for Option<f32> {
    fn is_none_or_greater(&self, t: f32) -> bool {
        !self.is_some_and(|nearest| nearest <= t)
    }
}

/// The nearest hit on the terrain: each grid cell is split into two
/// triangles along its diagonal from the low corner to the high corner.
pub(crate) fn terrain_hit(ray: Ray, terrain: &impl Terrain) -> Option<f32> {
    let spacing = terrain.spacing();
    let [columns, rows] = terrain.vertices();
    if spacing.partial_cmp(&0.) != Some(std::cmp::Ordering::Greater) || columns < 2 || rows < 2 {
        return None;
    }
    let cells = [columns - 1, rows - 1].map(|n| n as i32);
    let start = [ray.origin[0] / spacing, ray.origin[2] / spacing];
    let step = [ray.direction[0] / spacing, ray.direction[2] / spacing];
    let mut nearest: Option<f32> = None;
    for [cx, cz] in grid_cells(start, step, ray.length, cells) {
        let vertex = |dx: i32, dz: i32| {
            let (column, row) = ((cx + dx) as usize, (cz + dz) as usize);
            let y = terrain.height(column, row)?;
            Some([column as f32 * spacing, y, row as f32 * spacing])
        };
        let (Some(a), Some(b), Some(c), Some(d)) =
            (vertex(0, 0), vertex(1, 0), vertex(0, 1), vertex(1, 1))
        else {
            continue;
        };
        for triangle in [[a, b, d], [a, d, c]] {
            if let Some(t) = triangle_hit(ray, triangle) {
                if nearest.is_none_or_greater(t) {
                    nearest = Some(t);
                }
            }
        }
        // Cells come in order along the ray; a hit in this cell is nearer
        // than anything in the next ones.
        if nearest.is_some() {
            break;
        }
    }
    nearest
}

/// The nearest hit on a floor of the lot. Each tile is four triangles
/// meeting at its centre; a triangle counts only where the lot has a floor
/// on that part and level.
pub(crate) fn lot_hit(ray: Ray, lot: &impl FloorLot) -> Option<f32> {
    lot_intersection(ray, lot, true, |_, _, _, _| true)
}

/// A physical sight ray starting on a floor can still meet a higher floor.
pub(crate) fn lot_hit_ahead(ray: Ray, lot: &impl FloorLot) -> Option<f32> {
    lot_intersection(ray, lot, false, |_, _, _, _| true)
}

/// Reject individual intersections without stopping the ray at the
/// rejected tile. The point supplied to the filter is lot-local.
pub(crate) fn lot_hit_where(
    ray: Ray,
    lot: &impl FloorLot,
    accept: impl FnMut(i32, [i32; 2], u8, [f32; 3]) -> bool,
) -> Option<f32> {
    lot_intersection(ray, lot, true, accept)
}

fn lot_intersection(
    ray: Ray,
    lot: &impl FloorLot,
    include_origin: bool,
    mut accept: impl FnMut(i32, [i32; 2], u8, [f32; 3]) -> bool,
) -> Option<f32> {
    let local = ray.in_frame(lot.frame());
    let [width, depth] = lot.dimensions();
    let [low, high] = lot.levels();
    let mut nearest: Option<f32> = None;
    let start = [local.origin[0], local.origin[2]];
    let step = [local.direction[0], local.direction[2]];
    for [x, z] in grid_cells(start, step, local.length, [width as i32, depth as i32]) {
        for level in low..=high {
            let point = |px: f32, pz: f32| {
                let y = lot.floor(level, [px, pz])? as f32;
                Some([px, y, pz])
            };
            let (fx, fz) = (x as f32, z as f32);
            let (Some(a), Some(b), Some(c), Some(d), Some(m)) = (
                point(fx, fz),
                point(fx + 1., fz),
                point(fx, fz + 1.),
                point(fx + 1., fz + 1.),
                point(fx + 0.5, fz + 0.5),
            ) else {
                continue;
            };
            for (sector, edge) in [(1, [a, b]), (2, [b, d]), (4, [d, c]), (8, [c, a])] {
                let Some(t) = triangle_hit(local, [m, edge[0], edge[1]]) else {
                    continue;
                };
                if (include_origin || t > 0.)
                    && nearest.is_none_or_greater(t)
                    && lot.has_floor(level, [x, z], sector)
                    && accept(level, [x, z], sector, local.at(t))
                {
                    nearest = Some(t);
                }
            }
        }
        if nearest.is_some() {
            break;
        }
    }
    nearest
}

/// Thickness of the solid box a wall fills, centred on its segment.
pub(crate) const WALL_THICKNESS: f32 = 0.15;

/// A wall of a lot in the lot frame: a solid box along the segment from `a`
/// to `b` (`x`, `z`), from `bottom` to `top`, [`WALL_THICKNESS`] across.
/// It ends exactly at the segment ends.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct WallBox {
    pub(crate) a: [f32; 2],
    pub(crate) b: [f32; 2],
    pub(crate) bottom: f32,
    pub(crate) top: f32,
    /// The level the wall stands on; levels above the lot's shown one are
    /// switched off.
    pub(crate) level: i32,
    /// Whether `top` is the wall's own top rather than a stand-in for a
    /// roof OpenHood does not restore.
    pub(crate) exact_top: bool,
}

/// The walls of one lot and where the lot lies in the world.
pub(crate) struct WallLot<'a> {
    pub(crate) frame: ([f32; 3], f32),
    pub(crate) walls: &'a [WallBox],
    /// The lot's shown level; `None` leaves every level on.
    pub(crate) top: Option<i32>,
}

/// Where the segment from `start` to `end` first enters a wall of any lot,
/// as a fraction of the segment in `[0, 1)`. A segment starting inside a
/// wall hits at once.
pub(crate) fn wall_hit<'a>(
    start: [f32; 3],
    end: [f32; 3],
    lots: impl IntoIterator<Item = &'a WallLot<'a>>,
) -> Option<f32> {
    let mut nearest: Option<f32> = None;
    for lot in lots {
        let (origin, heading) = lot.frame;
        let (sin, cos) = heading.sin_cos();
        let to_local = |[x, y, z]: [f32; 3]| [cos * x - sin * z, y, sin * x + cos * z];
        let from = to_local(std::array::from_fn(|i| start[i] - origin[i]));
        let to = to_local(std::array::from_fn(|i| end[i] - origin[i]));
        for wall in lot.walls {
            if lot.top.is_some_and(|top| wall.level > top) {
                continue;
            }
            if let Some(t) = box_hit(from, to, wall) {
                if nearest.is_none_or_greater(t) {
                    nearest = Some(t);
                }
            }
        }
    }
    nearest
}

/// TS3W's spatial index found a wall the segment starts in or on, and
/// OpenHood cannot tell whether it meets that wall at once or not at all.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct WallDoubt;

/// How far a start may lie from a wall face, or a segment's unit direction
/// from the slab across the wall's length, before OpenHood's frame and
/// TS3W's rounding could disagree. World coordinates run to about 2000 m,
/// where a single-precision step is about 1e-4 m.
const WALL_START_DOUBT: f32 = 1e-3;
const WALL_ACROSS_DOUBT: f32 = 1e-5;
/// The distance at which TS3W's box meets a segment with no run along the
/// wall: the initial near bound of its slab test.
const WALL_AT_ONCE: f32 = 1e-10;

/// Where the segment first enters a wall of any lot, as [`wall_hit`]
/// finds it, but with the walls TS3W's spatial index keeps: a wall box the
/// segment starts in has its entry behind the start and is not met. A
/// vertical segment has no run along the wall (walls turn only about the
/// vertical) and leaves the first slab unset, so the box is met at once.
/// For any other segment, a run along the wall too small to tell from
/// TS3W's rotation (zero included), a start near a face, and a start over
/// the wall's plan whose top is not restored are doubtful.
pub(crate) fn index_wall_hit<'a>(
    start: [f32; 3],
    end: [f32; 3],
    lots: impl IntoIterator<Item = &'a WallLot<'a>>,
) -> Result<Option<f32>, WallDoubt> {
    // Walls turn only about the vertical, so only a vertical segment has
    // exactly no run along a wall in TS3W's frame too.
    let vertical = start[0] == end[0] && start[2] == end[2];
    let mut nearest: Option<f32> = None;
    for lot in lots {
        let (origin, heading) = lot.frame;
        let (sin, cos) = heading.sin_cos();
        let to_local = |[x, y, z]: [f32; 3]| [cos * x - sin * z, y, sin * x + cos * z];
        let from = to_local(std::array::from_fn(|i| start[i] - origin[i]));
        let to = to_local(std::array::from_fn(|i| end[i] - origin[i]));
        for wall in lot.walls {
            if lot.top.is_some_and(|top| wall.level > top) {
                continue;
            }
            let Some((origin, direction, half)) = box_frame(from, to, wall) else {
                continue;
            };
            let depth = |axes: &[usize]| {
                axes.iter()
                    .map(|&axis| half[axis] - origin[axis].abs())
                    .fold(f32::INFINITY, f32::min)
            };
            let plan = depth(&[0, 2]);
            let start = depth(&[0, 1, 2]);
            let rough = !wall.exact_top && plan > -WALL_START_DOUBT && origin[1] > -half[1];
            if start.abs() <= WALL_START_DOUBT || rough {
                return Err(WallDoubt);
            }
            let hit = if start > 0. {
                let length = direction.iter().map(|d| d * d).sum::<f32>().sqrt();
                if vertical && length > 0. {
                    Some(WALL_AT_ONCE / length)
                } else if length > 0. && direction[0].abs() / length <= WALL_ACROSS_DOUBT {
                    return Err(WallDoubt);
                } else {
                    None
                }
            } else {
                box_hit(from, to, wall)
            };
            if let Some(t) = hit {
                if nearest.is_none_or_greater(t) {
                    nearest = Some(t);
                }
            }
        }
    }
    Ok(nearest)
}

/// The segment's start relative to the wall box's centre and its run, both
/// in the box's axes (along the wall, up, across), with the box's half
/// sizes.
fn box_frame(
    from: [f32; 3],
    to: [f32; 3],
    wall: &WallBox,
) -> Option<([f32; 3], [f32; 3], [f32; 3])> {
    let along = [wall.b[0] - wall.a[0], wall.b[1] - wall.a[1]];
    let length = (along[0] * along[0] + along[1] * along[1]).sqrt();
    if !(length > 0. && wall.top > wall.bottom) {
        return None;
    }
    let (u, w) = (
        [along[0] / length, along[1] / length],
        [-along[1] / length, along[0] / length],
    );
    let centre = [
        (wall.a[0] + wall.b[0]) / 2.,
        (wall.bottom + wall.top) / 2.,
        (wall.a[1] + wall.b[1]) / 2.,
    ];
    let half = [
        length / 2.,
        (wall.top - wall.bottom) / 2.,
        WALL_THICKNESS / 2.,
    ];
    let axes = |p: [f32; 3]| [p[0] * u[0] + p[2] * u[1], p[1], p[0] * w[0] + p[2] * w[1]];
    let origin = axes(std::array::from_fn(|i| from[i] - centre[i]));
    let direction = axes(std::array::from_fn(|i| to[i] - from[i]));
    Some((origin, direction, half))
}

/// Slab test of the segment against the wall's box, in the box's own axes.
pub(crate) fn box_hit(from: [f32; 3], to: [f32; 3], wall: &WallBox) -> Option<f32> {
    let (origin, direction, half) = box_frame(from, to, wall)?;
    let (mut near, mut far) = (1e-10f32, 1e10f32);
    for axis in 0..3 {
        if direction[axis] == 0. {
            if origin[axis].abs() > half[axis] {
                return None;
            }
            continue;
        }
        let inverse = 1. / direction[axis];
        let mut t0 = (-half[axis] - origin[axis]) * inverse;
        let mut t1 = (half[axis] - origin[axis]) * inverse;
        if t0 > t1 {
            std::mem::swap(&mut t0, &mut t1);
        }
        near = near.max(t0);
        far = far.min(t1);
        if near > far {
            return None;
        }
    }
    (near < 1.).then_some(near)
}

/// Two-sided ray–triangle intersection: the distance along the ray, when
/// the hit lies within its length.
fn triangle_hit(ray: Ray, [a, b, c]: [[f32; 3]; 3]) -> Option<f32> {
    let sub = |p: [f32; 3], q: [f32; 3]| -> [f32; 3] { std::array::from_fn(|i| p[i] - q[i]) };
    let cross = |p: [f32; 3], q: [f32; 3]| {
        [
            p[1] * q[2] - p[2] * q[1],
            p[2] * q[0] - p[0] * q[2],
            p[0] * q[1] - p[1] * q[0],
        ]
    };
    let dot = |p: [f32; 3], q: [f32; 3]| p[0] * q[0] + p[1] * q[1] + p[2] * q[2];
    let (e1, e2) = (sub(b, a), sub(c, a));
    let p = cross(ray.direction, e2);
    let det = dot(e1, p);
    if det.abs() < 1e-9 {
        return None;
    }
    let inverse = 1. / det;
    let s = sub(ray.origin, a);
    let u = dot(s, p) * inverse;
    if !(-1e-6..=1. + 1e-6).contains(&u) {
        return None;
    }
    let q = cross(s, e1);
    let v = dot(ray.direction, q) * inverse;
    if v < -1e-6 || u + v > 1. + 1e-6 {
        return None;
    }
    let t = dot(e2, q) * inverse;
    (0. ..=ray.length).contains(&t).then_some(t)
}

/// Parameters where a segment enters and leaves a rectangle at the origin.
fn clip(start: [f32; 2], step: [f32; 2], length: f32, extent: [f32; 2]) -> Option<(f32, f32)> {
    let (mut t0, mut t1) = (0f32, length);
    for axis in 0..2 {
        let (lo, hi) = (0., extent[axis]);
        if step[axis].abs() < 1e-12 {
            if !(lo..=hi).contains(&start[axis]) {
                return None;
            }
            continue;
        }
        let (a, b) = (
            (lo - start[axis]) / step[axis],
            (hi - start[axis]) / step[axis],
        );
        t0 = t0.max(a.min(b));
        t1 = t1.min(a.max(b));
    }
    if t0 > t1 {
        return None;
    }
    Some((t0, t1))
}

/// Unit grid cells crossed by a 2D segment from `start` along `step` (per
/// unit of `length`), in order, clipped to `0..cells`.
fn grid_cells(start: [f32; 2], step: [f32; 2], length: f32, cells: [i32; 2]) -> Vec<[i32; 2]> {
    let mut out = Vec::new();
    if cells[0] <= 0 || cells[1] <= 0 || !start.iter().chain(&step).all(|v| v.is_finite()) {
        return out;
    }
    let Some((t0, t1)) = clip(start, step, length, cells.map(|v| v as f32)) else {
        return out;
    };
    let clamp = |value: f32, axis: usize| (value.floor() as i32).clamp(0, cells[axis] - 1);
    let entry = [start[0] + step[0] * t0, start[1] + step[1] * t0];
    let mut cell = [clamp(entry[0], 0), clamp(entry[1], 1)];
    let exit = [start[0] + step[0] * t1, start[1] + step[1] * t1];
    let last = [clamp(exit[0], 0), clamp(exit[1], 1)];
    let direction = step.map(|s| if s > 0. { 1 } else { -1 });
    let delta = step.map(|s| if s == 0. { f32::INFINITY } else { 1. / s.abs() });
    let mut next: [f32; 2] = std::array::from_fn(|axis| {
        if step[axis] == 0. {
            return f32::INFINITY;
        }
        let boundary = if step[axis] > 0. {
            cell[axis] as f32 + 1.
        } else {
            cell[axis] as f32
        };
        t0 + (boundary - entry[axis]) / step[axis]
    });
    let limit = (cells[0] + cells[1] + 2) as usize;
    for _ in 0..limit {
        out.push(cell);
        if cell == last {
            break;
        }
        let axis = usize::from(next[1] < next[0]);
        cell[axis] += direction[axis];
        if !(0..cells[axis]).contains(&cell[axis]) {
            break;
        }
        next[axis] += delta[axis];
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Slope {
        size: usize,
        height: fn(f32, f32) -> f32,
    }

    impl Terrain for Slope {
        fn spacing(&self) -> f32 {
            1.
        }
        fn vertices(&self) -> [usize; 2] {
            [self.size, self.size]
        }
        fn height(&self, column: usize, row: usize) -> Option<f32> {
            Some((self.height)(column as f32, row as f32))
        }
    }

    struct Lot {
        origin: [f32; 3],
        heading: f32,
        /// Floor heights by level from level 0 up.
        floors: Vec<f32>,
        /// Parts with a floor above the ground: (level, tile, sector).
        parts: Vec<(i32, [i32; 2], u8)>,
    }

    impl FloorLot for Lot {
        fn dimensions(&self) -> [u32; 2] {
            [4, 4]
        }
        fn levels(&self) -> [i32; 2] {
            [0, self.floors.len() as i32 - 1]
        }
        fn floor(&self, level: i32, _: [f32; 2]) -> Option<f64> {
            self.floors.get(level as usize).map(|&h| f64::from(h))
        }
        fn has_floor(&self, level: i32, tile: [i32; 2], sector: u8) -> bool {
            level == 0 || self.parts.contains(&(level, tile, sector))
        }
        fn frame(&self) -> ([f32; 3], f32) {
            (self.origin, self.heading)
        }
    }

    fn down_at(x: f32, z: f32) -> Ray {
        Ray::view([x, 50., z], [x, 0., z]).unwrap()
    }

    #[test]
    fn standing_on_a_floor_does_not_hide_a_ceiling_from_a_sight_ray() {
        let lot = Lot {
            origin: [0.; 3],
            heading: 0.,
            floors: vec![0., 3.],
            parts: vec![(1, [0, 0], 1)],
        };
        let ray = Ray::view([0.5, 0., 0.25], [0.5, 30., 0.25]).unwrap();
        assert_eq!(lot_hit(ray, &lot), Some(0.));
        assert_eq!(lot_hit_ahead(ray, &lot), Some(3.));
    }

    #[test]
    fn the_view_ray_is_a_unit_segment_of_a_thousand_metres() {
        let ray = Ray::view([0., 10., 0.], [0., 10., 2.]).unwrap();
        assert_eq!(ray.direction, [0., 0., 1.]);
        assert_eq!(ray.length, RAY_LENGTH);
        assert!(Ray::view([1.; 3], [1.; 3]).is_none());
    }

    #[test]
    fn a_ray_meets_flat_terrain_where_it_crosses_the_height() {
        let flat = Slope {
            size: 16,
            height: |_, _| 2.,
        };
        assert_eq!(terrain_hit(down_at(5.3, 7.9), &flat), Some(48.));
        // A slanted ray from outside the grid enters it and hits the ground.
        let ray = Ray::view([-10., 12., 8.], [0., 2., 8.]).unwrap();
        let t = terrain_hit(ray, &flat).unwrap();
        let hit = ray.at(t);
        assert!(
            (hit[1] - 2.).abs() < 1e-4 && (hit[0]).abs() < 1e-3,
            "{hit:?}"
        );
        // Pointing away from the ground, nothing is hit.
        assert_eq!(
            terrain_hit(Ray::view([5., 10., 5.], [5., 20., 5.]).unwrap(), &flat),
            None
        );
    }

    #[test]
    fn terrain_cells_split_along_their_low_to_high_diagonal() {
        // Only the vertex at (1, 0) is raised: the triangle (0,0)-(1,0)-(1,1)
        // tilts, the other stays flat.
        let bump = Slope {
            size: 2,
            height: |x, z| if (x, z) == (1., 0.) { 1. } else { 0. },
        };
        let lifted = terrain_hit(down_at(0.75, 0.25), &bump).unwrap();
        assert!((50. - lifted - 0.5).abs() < 1e-4, "{lifted}");
        assert_eq!(terrain_hit(down_at(0.25, 0.75), &bump), Some(50.));
    }

    #[test]
    fn a_lot_floor_counts_only_where_the_part_has_a_floor() {
        let lot = Lot {
            origin: [10., 0., 10.],
            heading: 0.,
            floors: vec![0., 3.],
            parts: vec![(1, [1, 1], 1)],
        };
        // Over the -z quarter of tile (1, 1) the upper floor is hit.
        assert_eq!(lot_hit(down_at(11.5, 11.2), &lot), Some(47.));
        // Over another quarter of the same tile the ray falls to the ground.
        assert_eq!(lot_hit(down_at(11.5, 11.8), &lot), Some(50.));
        // Off the lot nothing is hit.
        assert_eq!(lot_hit(down_at(5., 5.), &lot), None);
    }

    #[test]
    fn lot_rays_turn_into_the_lot_frame() {
        let lot = Lot {
            origin: [0., 1., 0.],
            heading: std::f32::consts::FRAC_PI_2,
            floors: vec![0.],
            parts: Vec::new(),
        };
        // A quarter turn maps local (x, z) to world (z, −x): the lot covers
        // world x in 0..4 and z in −4..0.
        assert_eq!(lot_hit(down_at(1., -1.), &lot), Some(49.));
        assert_eq!(lot_hit(down_at(1., 1.), &lot), None);
    }

    #[test]
    fn the_nearest_hit_wins_between_terrain_and_lots() {
        let flat = Slope {
            size: 32,
            height: |_, _| 0.,
        };
        let lot = Lot {
            origin: [10., 0., 10.],
            heading: 0.,
            floors: vec![0., 3.],
            parts: vec![(1, [0, 0], 4)],
        };
        assert_eq!(cast(down_at(10.5, 10.8), Some(&flat), [&lot]), Some(47.));
        assert_eq!(cast(down_at(20., 20.), Some(&flat), [&lot]), Some(50.));
        assert_eq!(cast(down_at(20., 20.), None::<&Slope>, [&lot]), None);
    }

    #[test]
    fn a_segment_enters_a_wall_box_at_its_face() {
        let wall = WallBox {
            a: [0., -1.],
            b: [0., 1.],
            bottom: 0.,
            top: 3.,
            level: 0,
            exact_top: true,
        };
        let lot = WallLot {
            frame: ([0.; 3], 0.),
            walls: &[wall],
            top: None,
        };
        let t = wall_hit([-1., 1., 0.], [1., 1., 0.], [&lot]).unwrap();
        assert!((t - (1. - 0.075) / 2.).abs() < 1e-6);
        // Over the top, past the end, or stopping short misses.
        assert_eq!(wall_hit([-1., 3.5, 0.], [1., 3.5, 0.], [&lot]), None);
        assert_eq!(wall_hit([-1., 1., 1.2], [1., 1., 1.2], [&lot]), None);
        assert_eq!(wall_hit([-1., 1., 0.], [-0.5, 1., 0.], [&lot]), None);
        // Starting inside the box hits at once.
        let inside = wall_hit([0., 1., 0.], [1., 1., 0.], [&lot]).unwrap();
        assert!(inside < 1e-6);
    }

    #[test]
    fn the_index_misses_a_wall_the_segment_starts_in() {
        // A wall along z: its box spans x within 0.075 of 0.
        let wall = WallBox {
            a: [0., -1.],
            b: [0., 1.],
            bottom: 0.,
            top: 3.,
            level: 0,
            exact_top: true,
        };
        let lot = WallLot {
            frame: ([0.; 3], 0.),
            walls: &[wall],
            top: None,
        };
        let t = index_wall_hit([-1., 1., 0.], [1., 1., 0.], [&lot])
            .unwrap()
            .unwrap();
        assert!((t - (1. - 0.075) / 2.).abs() < 1e-6);
        assert_eq!(
            index_wall_hit([-1., 1., 0.], [-0.5, 1., 0.], [&lot]),
            Ok(None)
        );
        // From inside, the entry lies behind the start and the box is not
        // met, whichever way the segment leaves.
        assert_eq!(
            index_wall_hit([0.01, 1., 0.], [1., 1., 0.2], [&lot]),
            Ok(None)
        );
        assert_eq!(
            index_wall_hit([0.01, 2., 0.], [0.02, 0., 0.3], [&lot]),
            Ok(None)
        );
        // A vertical segment has no run along the wall in either frame: the
        // first slab leaves the bounds unset, and the box is met at once.
        let t = index_wall_hit([0.01, 1., 0.], [0.01, 30., 0.], [&lot])
            .unwrap()
            .unwrap();
        assert!(t > 0. && t < 1e-9);
        // Any other run along the wall too small to tell from TS3W's
        // rotation, zero here included, is doubtful.
        for end in [[1., 1., 0.], [1., 1., 1e-6]] {
            assert_eq!(index_wall_hit([0.01, 1., 0.], end, [&lot]), Err(WallDoubt));
        }
        // Near a face the entry may round either way.
        for start in [[-0.075, 1., 0.], [-0.0755, 1., 0.], [0.01, 2.9995, 0.]] {
            assert_eq!(index_wall_hit(start, [1., 1., 0.3], [&lot]), Err(WallDoubt));
        }
        // Over the wall's plan, a top that is not restored may hold the
        // start; elsewhere it does not matter.
        let rough = WallBox {
            exact_top: false,
            ..wall
        };
        let rough = WallLot {
            walls: &[rough],
            ..lot
        };
        for start in [[0.01, 2., 0.], [0.01, 3.5, 0.]] {
            assert_eq!(
                index_wall_hit(start, [1., 1., 0.3], [&rough]),
                Err(WallDoubt)
            );
        }
        assert!(index_wall_hit([-1., 1., 0.], [1., 1., 0.], [&rough])
            .unwrap()
            .is_some());
    }

    #[test]
    fn walls_above_the_shown_level_and_lot_frames_apply() {
        let wall = WallBox {
            a: [0., -1.],
            b: [0., 1.],
            bottom: 0.,
            top: 3.,
            level: 1,
            exact_top: true,
        };
        let hidden = WallLot {
            frame: ([0.; 3], 0.),
            walls: &[wall],
            top: Some(0),
        };
        assert_eq!(wall_hit([-1., 1., 0.], [1., 1., 0.], [&hidden]), None);
        // A lot turned a quarter: the wall along local z lies along world x,
        // from 9 to 11.
        let turned = WallLot {
            frame: ([10., 0., 0.], std::f32::consts::FRAC_PI_2),
            walls: &[wall],
            top: None,
        };
        assert!(wall_hit([10.5, 1., -1.], [10.5, 1., 1.], [&turned]).is_some());
        assert!(wall_hit([12., 1., -1.], [12., 1., 1.], [&turned]).is_none());
    }

    #[test]
    fn grid_walks_cover_every_cell_in_order() {
        let cells = grid_cells([0.5, 0.5], [1., 1.], 2.9, [8, 8]);
        assert_eq!(cells.first(), Some(&[0, 0]));
        assert_eq!(cells.last(), Some(&[3, 3]));
        for pair in cells.windows(2) {
            let d = (pair[1][0] - pair[0][0]).abs() + (pair[1][1] - pair[0][1]).abs();
            assert_eq!(d, 1, "{cells:?}");
        }
        assert!(grid_cells([-5., -5.], [-1., 0.], 10., [8, 8]).is_empty());
        assert_eq!(grid_cells([2.5, 2.5], [0., 0.], 10., [8, 8]), [[2, 2]]);
    }

    #[test]
    #[ignore = "requires OPENHOOD_GAME_DIR"]
    fn installed_terrain_rays_land_on_the_heightmap() -> anyhow::Result<()> {
        use anyhow::Context;
        use oh_formats::world_heightmap::{WorldHeightmap, TYPE_ID};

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
        let (mut maps, mut rays, mut hits, mut worst) = (0, 0, 0, 0f32);
        for world in &worlds {
            let package = oh_dbpf::Package::open(world)?;
            let Some(entry) = package.entries().iter().find(|e| e.tgi.type_id == TYPE_ID) else {
                continue;
            };
            let map = WorldHeightmap::parse(&package.read(entry)?)?;
            maps += 1;
            let [columns, rows] = map.dimensions();
            let extent = [(columns - 1) as f32, (rows - 1) as f32].map(|n| n * map.spacing());
            // A slanted camera at 40 m over a grid of points.
            for i in 1..20 {
                for j in 1..20 {
                    let target = [extent[0] * i as f32 / 20., 0., extent[1] * j as f32 / 20.];
                    let Some(ground) = map.sample_height(target[0], target[2]) else {
                        continue;
                    };
                    let target = [target[0], ground, target[2]];
                    let eye = [target[0] - 20., ground + 40., target[2] - 20.];
                    rays += 1;
                    let ray = Ray::view(eye, target).context("ray")?;
                    if let Some(t) = terrain_hit(ray, &map) {
                        hits += 1;
                        let hit = ray.at(t);
                        let below = map.sample_height(hit[0], hit[2]).unwrap_or(hit[1]);
                        worst = worst.max((hit[1] - below).abs());
                    }
                }
            }
        }
        println!("{maps} heightmaps: {hits} of {rays} rays hit, worst height gap {worst:.3} m");
        assert!(maps > 0 && hits * 10 >= rays * 9);
        Ok(())
    }
}
