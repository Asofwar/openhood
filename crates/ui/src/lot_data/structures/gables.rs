//! Gable end walls: upper-level wall graph edges whose tops follow the roof slopes.

use glam::{Vec2, Vec3};
use oh_formats::rcol::Mesh;
use oh_world::lot::Opening;

use super::walls::{push_oriented, WALL_THICKNESS};
use super::{grid_point, xyz};

/// One wall graph edge of a gable row, built like a wall with a sloped top.
#[derive(Clone, Debug, PartialEq)]
pub(in crate::lot_data) struct GableWall {
    pub roof_id: u32,
    /// Wall graph edge ID, which also keys the side finishes.
    pub id: u32,
    pub level: u32,
    pub from: [u32; 2],
    pub to: [u32; 2],
    /// Absolute bottom elevation.
    pub base: f32,
    /// Absolute top elevation at `from` and at `to`.
    pub top: [f32; 2],
    /// Height of a full wall on this level, which maps the finish texture like a wall's.
    pub height: f32,
    /// Whether the front side, facing `(to - from).perp()`, is the outside of the roof end.
    pub front_outside: bool,
    /// Whether `from` and `to` end the row at an eave.
    pub free: [bool; 2],
    /// Windows, as in a wall of `height`.
    pub openings: Vec<Opening>,
}

impl GableWall {
    fn line(&self, cell: f32) -> (Vec2, Vec2) {
        (grid_point(self.from, cell), grid_point(self.to, cell))
    }

    /// Bottom corner of one side at one end. At an eave the outer side reaches the outer
    /// corner of the wall below and the inner side stops at its inner corner, as at a
    /// closed L corner.
    fn corner(&self, cell: f32, end: usize, side: usize) -> Vec2 {
        let (from, to) = self.line(cell);
        let along = (to - from).normalize();
        let half = WALL_THICKNESS * 0.5;
        let outside = (side == 0) == self.front_outside;
        let reach = match (self.free[end], outside) {
            (false, _) => 0.,
            (true, true) => half,
            (true, false) => -half,
        };
        let (point, away) = if end == 0 {
            (from, -along)
        } else {
            (to, along)
        };
        let offset = along.perp() * if side == 0 { half } else { -half };
        point + away * reach + offset
    }

    /// Splits the wall at its windows into quads `[left, right]` along it, each with
    /// the elevations `[bottom, top]` of its solid spans at both ends.
    fn spans(&self) -> Vec<([f32; 2], [[f32; 2]; 2])> {
        let mut columns = vec![0., 1.];
        columns.extend(self.openings.iter().flat_map(|opening| opening.along));
        columns.sort_by(f32::total_cmp);
        columns.dedup();
        let mut spans = Vec::new();
        for column in columns.array_windows::<2>() {
            let roof = column.map(|x| self.top[0] + (self.top[1] - self.top[0]) * x);
            let mut gaps: Vec<_> = (self.openings.iter())
                .filter(|gap| gap.along[0] <= column[0] && gap.along[1] >= column[1])
                .map(|gap| gap.vertical.map(|y| self.base + y))
                .collect();
            gaps.sort_by(|a, b| a[0].total_cmp(&b[0]));
            let mut bottom = [self.base; 2];
            for [low, high] in gaps.into_iter().chain([[f32::INFINITY; 2]]) {
                let top = roof.map(|roof| roof.min(low));
                if top[0] > bottom[0] || top[1] > bottom[1] {
                    let ends = [0, 1].map(|end| [bottom[end], top[end].max(bottom[end])]);
                    spans.push((*column, ends));
                }
                bottom = [0, 1].map(|end| roof[end].min(high).max(bottom[end]));
            }
        }
        spans
    }

    /// Emits one finished side (0 front, 1 back) up to the sloped top. The outer side
    /// also closes the eave ends of the row.
    pub fn side_faces(&self, mesh: &mut Mesh, cell: f32, side: usize) {
        let (from, to) = self.line(cell);
        let along = (to - from).normalize();
        let length = from.distance(to);
        let u = |point: Vec2| (point - from).dot(along) / length;
        let v = |y: f32| 1. - (y - self.base) / self.height;
        let [a, b] = [0, 1].map(|end| self.corner(cell, end, side));
        let normal = along.perp() * if side == 0 { 1. } else { -1. };
        let point = |x: f32| {
            if x <= 0. {
                a
            } else if x >= 1. {
                b
            } else {
                from + along * (length * x) + normal * (WALL_THICKNESS * 0.5)
            }
        };
        for ([left, right], [[low_a, top_a], [low_b, top_b]]) in self.spans() {
            let (a, b) = (point(left), point(right));
            push_oriented(
                mesh,
                [xyz(a, low_a), xyz(b, low_b), xyz(b, top_b), xyz(a, top_a)],
                [
                    [u(a), v(low_a)],
                    [u(b), v(low_b)],
                    [u(b), v(top_b)],
                    [u(a), v(top_a)],
                ],
                xyz(normal, 0.),
            );
        }
        if (side == 0) != self.front_outside {
            return;
        }
        for (end, away) in [(0, -along), (1, along)] {
            if !self.free[end] {
                continue;
            }
            let (front, back) = (self.corner(cell, end, 0), self.corner(cell, end, 1));
            let top = self.top[end];
            push_oriented(
                mesh,
                [
                    xyz(front, self.base),
                    xyz(back, self.base),
                    xyz(back, top),
                    xyz(front, top),
                ],
                [
                    [0., v(self.base)],
                    [0.075, v(self.base)],
                    [0.075, v(top)],
                    [0., v(top)],
                ],
                xyz(away, 0.),
            );
        }
    }

    /// Emits the sloped cap between the tops of both sides.
    pub fn cap(&self, mesh: &mut Mesh, cell: f32) {
        let [front_a, front_b, back_a, back_b] =
            [(0, 0), (1, 0), (0, 1), (1, 1)].map(|(end, side)| self.corner(cell, end, side));
        push_oriented(
            mesh,
            [
                xyz(front_a, self.top[0]),
                xyz(front_b, self.top[1]),
                xyz(back_b, self.top[1]),
                xyz(back_a, self.top[0]),
            ],
            [[0., 0.], [1., 0.], [1., 1.], [0., 1.]],
            Vec3::Y,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn eave_cell() -> GableWall {
        GableWall {
            roof_id: 7,
            id: 40,
            level: 1,
            from: [2, 4],
            to: [3, 4],
            base: 3.,
            top: [3.05, 3.35],
            height: 3.,
            // The front side of a +X wall faces +Z; here the outside is -Z.
            front_outside: false,
            free: [true, false],
            openings: Vec::new(),
        }
    }

    #[test]
    fn a_window_leaves_a_hole_under_the_slope() {
        let mut wall = eave_cell();
        wall.top = [4., 6.];
        wall.openings.push(Opening {
            along: [0.25, 0.75],
            vertical: [0.5, 2.],
        });
        let mut mesh = Mesh::default();
        wall.side_faces(&mut mesh, 1., 0);
        let area = |x: [f32; 2]| -> f32 {
            triangles(&mesh)
                .into_iter()
                .filter(|face| face.iter().all(|p| (x[0]..=x[1]).contains(&p.x)))
                .map(|face| winding(face).z.abs() * 0.5)
                .sum()
        };
        // The slope is 1.5 m high at the left jamb and 2.5 m at the right one,
        // the window ends at 2 m: a triangle of 0.25 m by 0.5 m is left above.
        let above = area([2.25, 2.75]) - 0.25;
        assert!((above - 0.125).abs() < 1e-4, "{above}");
        assert!((area([2.75, 3.]) - 0.6875).abs() < 1e-4);
    }

    fn triangles(mesh: &Mesh) -> Vec<[Vec3; 3]> {
        mesh.indices
            .as_chunks::<3>()
            .0
            .iter()
            .map(|triangle| triangle.map(|index| Vec3::from(mesh.positions[index as usize])))
            .collect()
    }

    fn winding(triangle: [Vec3; 3]) -> Vec3 {
        (triangle[1] - triangle[0]).cross(triangle[2] - triangle[0])
    }

    #[test]
    fn a_gable_side_rises_to_the_roof_slope_half_a_wall_from_the_line() {
        let wall = eave_cell();
        for (side, z) in [(0, 4.075), (1, 3.925)] {
            let mut mesh = Mesh::default();
            wall.side_faces(&mut mesh, 1., side);
            let sides: Vec<_> = triangles(&mesh)
                .into_iter()
                .filter(|triangle| triangle.iter().all(|point| (point.z - z).abs() < 1e-5))
                .collect();
            assert_eq!(sides.len(), 2, "side {side}");
            for triangle in &sides {
                assert!(
                    winding(*triangle).z * (z - 4.) > 0.,
                    "side {side} faces out"
                );
            }
            let tops: Vec<_> = sides
                .iter()
                .flatten()
                .filter(|point| point.y > 3.)
                .collect();
            let has = |x: f32, y: f32| {
                tops.iter()
                    .any(|point| (point.x - x).abs() < 1e-5 && point.y == y)
            };
            // The outer side reaches past the eave end; the inner side stops short of it.
            let start = if side == 1 { 1.925 } else { 2.075 };
            assert!(has(start, 3.05), "side {side}: {tops:?}");
            assert!(has(3., 3.35), "side {side}: {tops:?}");
        }
    }

    #[test]
    fn only_the_outer_side_closes_the_eave_end() {
        let wall = eave_cell();
        let mut outer = Mesh::default();
        wall.side_faces(&mut outer, 1., 1);
        let ends: Vec<_> = triangles(&outer)
            .into_iter()
            .filter(|triangle| winding(*triangle).x < -1e-6)
            .collect();
        assert_eq!(ends.len(), 2);
        let mut inner = Mesh::default();
        wall.side_faces(&mut inner, 1., 0);
        assert_eq!(triangles(&inner).len(), 2);
    }

    #[test]
    fn the_gable_cap_follows_the_slope_across_the_wall_thickness() {
        let wall = eave_cell();
        let mut mesh = Mesh::default();
        wall.cap(&mut mesh, 1.);
        let cap = triangles(&mesh);
        assert_eq!(cap.len(), 2);
        for triangle in &cap {
            let normal = winding(*triangle).normalize();
            assert!(normal.y > 0.9, "{normal}");
            assert!(normal.x < 0., "the cap tilts toward the eave: {normal}");
        }
        let points: Vec<_> = cap.iter().flatten().collect();
        assert!(points
            .iter()
            .any(|point| (point.z - 3.925).abs() < 1e-5 && point.y == 3.05));
        assert!(points
            .iter()
            .any(|point| (point.z - 4.075).abs() < 1e-5 && point.y == 3.35));
    }
}
