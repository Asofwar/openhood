//! Solid wall geometry: two finished sides, a top cap and mitered joins.

use std::collections::BTreeMap;

use glam::{Vec2, Vec3};
use oh_formats::rcol::Mesh;
use oh_world::lot::WallSpec;

use super::{grid_point, push_face, xyz, WallHeights, WallSide};

/// Full thickness of a lot wall, in meters, centered on its grid line.
///
/// The original lot renderer builds both wall sides half this distance from the
/// wall line (local analysis of TS3W.exe 1.67.2).
pub const WALL_THICKNESS: f32 = 0.15;

/// Full thickness of the low wall that some fence presets name, in meters.
const HALF_WALL_THICKNESS: f32 = 0.13;

/// Height of that low wall above the floor at each of its ends, in meters.
pub(in crate::lot_data) const HALF_WALL_HEIGHT: f32 = 1.025;

/// Height one repeat of a wall texture covers on a low wall, in meters.
const TEXTURE_HEIGHT: f32 = 3.;

/// Top cap color: the default `wallTopColor` of the `WallTop` effect, 0.25 in linear
/// light, stored as an sRGB texel. The cap shader uses no texture.
pub(super) const WALL_TOP_COLOR: [u8; 4] = [137, 137, 137, 255];

/// How far from the wall line a cap half looks for a covering floor, in meters.
/// It lies past the cap edge, inside the neighboring cell.
const CAP_PROBE: f32 = 0.25;

/// A shared wall endpoint: level, whether the wall is low, bottom elevation bits
/// and grid point.
type JoinNode = (u32, bool, u32, [u32; 2]);

/// Longest miter, in half thicknesses, kept at a sharp corner.
const MITER_LIMIT: f32 = 4.;

/// How far each side of a wall reaches past its grid endpoints, in meters.
///
/// Index 0 is the front side, which faces `(to - from).perp()`, index 1 the back.
/// A negative value stops the side short of the endpoint.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(in crate::lot_data) struct WallEnds {
    pub start: [f32; 2],
    pub end: [f32; 2],
    /// Endpoints without another wall of the same floor, which get an end face.
    pub free: [bool; 2],
}

/// Computes the mitered ends of every wall where it meets other walls of its floor.
///
/// Walls join when they share a grid endpoint, a level and a bottom elevation at that
/// endpoint, as `heights` gives it. Low walls join only each other, as in the
/// original, so an ordinary wall stays closed where a low wall meets it. Each
/// side is cut where it meets the nearest side of the neighboring wall around that
/// endpoint, so L corners close, T junctions butt into the through wall and straight
/// runs continue unchanged.
pub(in crate::lot_data) fn wall_joins(
    walls: &[WallSpec],
    cell: f32,
    heights: impl Fn(&WallSpec) -> WallHeights,
) -> Vec<WallEnds> {
    let mut nodes: BTreeMap<JoinNode, Vec<(usize, Vec2)>> = BTreeMap::new();
    for (index, wall) in walls.iter().enumerate() {
        let along = (grid_point(wall.to, cell) - grid_point(wall.from, cell)).normalize_or_zero();
        if along == Vec2::ZERO {
            continue;
        }
        let heights = heights(wall);
        let bottom = heights.bottom.map(f32::to_bits);
        for (point, outgoing, bottom) in
            [(wall.from, along, bottom[0]), (wall.to, -along, bottom[1])]
        {
            nodes
                .entry((wall.level, heights.half_wall.is_some(), bottom, point))
                .or_default()
                .push((index, outgoing));
        }
    }
    let mut ends = vec![WallEnds::default(); walls.len()];
    for ((_, low, ..), incident) in &nodes {
        let half = half_thickness(*low);
        for &(index, outgoing) in incident {
            let at_start = outgoing
                .dot(grid_point(walls[index].to, cell) - grid_point(walls[index].from, cell))
                > 0.;
            let others = incident.iter().filter(|(other, _)| *other != index);
            // Angles in (0, 2π) from this wall, positive toward its left side.
            let angle = |v: Vec2| {
                let turn = outgoing.perp_dot(v).atan2(outgoing.dot(v));
                if turn <= 0. {
                    turn + std::f32::consts::TAU
                } else {
                    turn
                }
            };
            let left = others
                .clone()
                .map(|&(_, v)| v)
                .min_by(|a, b| angle(*a).total_cmp(&angle(*b)));
            let right = others
                .map(|&(_, v)| v)
                .max_by(|a, b| angle(*a).total_cmp(&angle(*b)));
            let (Some(left), Some(right)) = (left, right) else {
                if at_start {
                    ends[index].free[0] = true;
                } else {
                    ends[index].free[1] = true;
                }
                continue;
            };
            let normal = outgoing.perp();
            // Our left side meets the neighbor's right side, and the other way round.
            let left_reach = -miter(outgoing, normal * half, left, -left.perp() * half);
            let right_reach = -miter(outgoing, -normal * half, right, right.perp() * half);
            // At the start the outgoing direction runs along the wall, so its left is
            // the front; at the end it runs backward and the sides swap.
            if at_start {
                ends[index].start = [left_reach, right_reach];
            } else {
                ends[index].end = [right_reach, left_reach];
            }
        }
    }
    ends
}

/// Distance from a wall's grid line to each of its sides.
fn half_thickness(low: bool) -> f32 {
    0.5 * if low {
        HALF_WALL_THICKNESS
    } else {
        WALL_THICKNESS
    }
}

/// Distance along `u` from the shared endpoint where the line `offset + t·u` crosses
/// `other_offset + s·v`. Parallel lines keep the endpoint.
fn miter(u: Vec2, offset: Vec2, v: Vec2, other_offset: Vec2) -> f32 {
    let det = u.perp_dot(v);
    if det.abs() < 1e-3 {
        return 0.;
    }
    let t = (other_offset - offset).perp_dot(v) / det;
    let limit = MITER_LIMIT * WALL_THICKNESS * 0.5;
    t.clamp(-limit, limit)
}

/// One wall with its resolved joins, ready to emit faces at a given top height.
pub(in crate::lot_data) struct WallGeometry<'a> {
    pub wall: &'a WallSpec,
    pub from: Vec2,
    pub to: Vec2,
    /// Bottom and top elevations at the `from` and `to` ends; the wall's
    /// heights scale between them along its length.
    pub heights: WallHeights,
    pub ends: &'a WallEnds,
}

impl WallGeometry<'_> {
    /// Elevation of the point `height` meters up a wall of `wall.height` at a
    /// wall length fraction, which may reach past the ends at a join.
    pub(super) fn y(&self, along: f32, height: f32) -> f32 {
        let lerp = |[start, end]: [f32; 2]| start + (end - start) * along;
        let (bottom, top) = (lerp(self.heights.bottom), lerp(self.heights.top));
        bottom + height * ((top - bottom) / self.wall.height)
    }

    /// Split positions along the wall: its ends and every opening edge, as fractions.
    fn columns(&self) -> Vec<f32> {
        let mut columns = vec![0., 1.];
        for opening in &self.wall.openings {
            columns.extend(opening.along);
        }
        columns.sort_by(f32::total_cmp);
        columns.dedup();
        columns
    }

    /// Heights of the wall at both edges of a column, when it is `top` high at its
    /// ends. The slope between unequal ends stays outside the outermost openings.
    fn column_top(&self, left: f32, right: f32, top: [f32; 2]) -> [f32; 2] {
        [left, right].map(|fraction| {
            if fraction <= 0. {
                top[0]
            } else if fraction >= 1. {
                top[1]
            } else {
                top[0].min(top[1])
            }
        })
    }

    /// Solid spans of the column `[left, right]` below `top`, bottom first: the bottom
    /// and the heights at the left and right edges. A sloped column has nothing above
    /// an opening: the opening reaches the raised end, and the other end is down.
    fn solid_spans(&self, left: f32, right: f32, top: [f32; 2]) -> Vec<(f32, [f32; 2])> {
        let mut openings: Vec<_> = self
            .wall
            .openings
            .iter()
            .filter(|opening| opening.along[0] <= left && opening.along[1] >= right)
            .map(|opening| opening.vertical)
            .collect();
        openings.sort_by(|a, b| a[0].total_cmp(&b[0]));
        let height = self.wall.height;
        let mut spans = Vec::new();
        let mut bottom: f32 = 0.;
        for [gap_bottom, next] in openings.into_iter().chain([[height, height]]) {
            let span_top = top.map(|top| gap_bottom.min(top).max(bottom));
            if span_top != [bottom; 2] {
                spans.push((bottom, span_top));
            }
            bottom = bottom.max(next);
            if top[0] != top[1] || bottom >= top[0] {
                break;
            }
        }
        spans
    }

    /// Wall length fraction of a column edge on one side, stretched to its join.
    fn reach(&self, fraction: f32, side: usize) -> f32 {
        let length = self.from.distance(self.to);
        if fraction <= 0. {
            -self.ends.start[side] / length
        } else if fraction >= 1. {
            1. + self.ends.end[side] / length
        } else {
            fraction
        }
    }

    fn point(&self, fraction: f32, side: usize) -> Vec2 {
        let along = self.to - self.from;
        let offset = along.perp().normalize() * half_thickness(self.heights.half_wall.is_some());
        let offset = if side == 0 { offset } else { -offset };
        self.from + along * self.reach(fraction, side) + offset
    }

    /// Emits one finished side, cut by the openings, and the end faces of free ends.
    /// `top` gives the height at the `from` and `to` ends.
    pub fn side_faces(&self, mesh: &mut Mesh, side: WallSide, top: [f32; 2]) {
        let side = match side {
            WallSide::Front => 0,
            WallSide::Back => 1,
        };
        // A low wall shows the bottom of its texture at the scale of a full storey.
        let height = match self.heights.half_wall {
            Some(_) => TEXTURE_HEIGHT,
            None => self.wall.height,
        };
        let along = (self.to - self.from).normalize();
        let normal = along.perp() * if side == 0 { 1. } else { -1. };
        let columns = self.columns();
        let last = columns.len() - 2;
        for (index, column) in columns.windows(2).enumerate() {
            let [left, right] = [column[0], column[1]];
            let spans = self.solid_spans(left, right, self.column_top(left, right, top));
            let (u0, u1) = (self.reach(left, side), self.reach(right, side));
            let (a, b) = (self.point(left, side), self.point(right, side));
            let v = |y: f32| 1. - y / height;
            for &(bottom, [top_a, top_b]) in &spans {
                push_oriented(
                    mesh,
                    [
                        xyz(a, self.y(u0, bottom)),
                        xyz(b, self.y(u1, bottom)),
                        xyz(b, self.y(u1, top_b)),
                        xyz(a, self.y(u0, top_a)),
                    ],
                    [
                        [u0, v(bottom)],
                        [u1, v(bottom)],
                        [u1, v(top_b)],
                        [u0, v(top_a)],
                    ],
                    xyz(normal, 0.),
                );
            }
            // Free ends close the wall between its two sides.
            for (free, end, fraction, outward) in [
                (self.ends.free[0] && index == 0, 0, 0., -along),
                (self.ends.free[1] && index == last, 1, 1., along),
            ] {
                if !free {
                    continue;
                }
                let (front, back) = (self.point(fraction, 0), self.point(fraction, 1));
                let (u_front, u_back) = (self.reach(fraction, 0), self.reach(fraction, 1));
                for &(bottom, span_top) in &spans {
                    let span_top = span_top[end];
                    let (v0, v1) = (v(bottom), v(span_top));
                    push_oriented(
                        mesh,
                        [
                            xyz(front, self.y(u_front, bottom)),
                            xyz(back, self.y(u_back, bottom)),
                            xyz(back, self.y(u_back, span_top)),
                            xyz(front, self.y(u_front, span_top)),
                        ],
                        [[0., v0], [0.075, v0], [0.075, v1], [0., v1]],
                        xyz(outward, 0.),
                    );
                }
            }
        }
    }

    /// Closes the raised end of every sloped column with an opening above that opening,
    /// where the next wall goes on.
    pub fn close_above_openings(&self, mesh: &mut Mesh, top: [f32; 2]) {
        for column in self.columns().windows(2) {
            let [left, right] = [column[0], column[1]];
            let top = self.column_top(left, right, top);
            if top[0] != top[1] {
                self.close_above_opening(mesh, [left, right], top);
            }
        }
    }

    /// Emits the section of the wall above the opening of a sloped column, at its
    /// raised end.
    fn close_above_opening(&self, mesh: &mut Mesh, [left, right]: [f32; 2], top: [f32; 2]) {
        let along = (self.to - self.from).normalize();
        let (fraction, inward) = if top[0] > top[1] {
            (left, along)
        } else {
            (right, -along)
        };
        let below = self.solid_spans(left, right, top).len();
        let raised = [top[0].max(top[1]); 2];
        for (bottom, [top, _]) in self.solid_spans(left, right, raised).split_off(below) {
            let corner = |side, height| {
                let y = self.y(self.reach(fraction, side), height);
                xyz(self.point(fraction, side), y)
            };
            push_oriented(
                mesh,
                [
                    corner(0, bottom),
                    corner(1, bottom),
                    corner(1, top),
                    corner(0, top),
                ],
                [[0., 0.], [0., 0.5], [1., 0.5], [1., 0.]],
                xyz(inward, 0.),
            );
        }
    }

    /// Emits the cap at the heights `top` of both ends, leaving out columns opened up
    /// to the top. A sloped column with an opening has its cap under the opening.
    ///
    /// The cap is split along the wall line into a front and a back half. A half is
    /// emitted only if `keep` accepts a point a quarter meter out on its side, at the
    /// middle of its column; this lets a floor of the level above own the half under it.
    pub fn cap(&self, mesh: &mut Mesh, top: [f32; 2], keep: impl Fn(Vec2) -> bool) {
        let outward = (self.to - self.from).perp().normalize_or_zero() * CAP_PROBE;
        for column in self.columns().windows(2) {
            let [left, right] = [column[0], column[1]];
            let top = self.column_top(left, right, top);
            let spans = self.solid_spans(left, right, top);
            let last = spans.last().map(|&(_, span)| span);
            let closed =
                last.is_some_and(|span| span[0] >= top[0] - 1e-4 && span[1] >= top[1] - 1e-4);
            let top = if closed {
                top
            } else if top[0] != top[1] {
                let Some(span) = last else { continue };
                span
            } else {
                continue;
            };
            let corner = |fraction, side| {
                let top = if fraction == left { top[0] } else { top[1] };
                xyz(
                    self.point(fraction, side),
                    self.y(self.reach(fraction, side), top),
                )
            };
            let middle = |fraction| (corner(fraction, 0) + corner(fraction, 1)) * 0.5;
            let center = self.from + (self.to - self.from) * ((left + right) * 0.5);
            for (side, probe) in [(0, outward), (1, -outward)] {
                if !keep(center + probe) {
                    continue;
                }
                push_oriented(
                    mesh,
                    [
                        corner(left, side),
                        corner(right, side),
                        middle(right),
                        middle(left),
                    ],
                    [[0., 0.], [1., 0.], [1., 0.5], [0., 0.5]],
                    Vec3::Y,
                );
            }
        }
    }
}

/// Pushes a quad whose winding gives a normal on the side of `facing`.
pub(super) fn push_oriented(
    mesh: &mut Mesh,
    mut positions: [Vec3; 4],
    mut uv: [[f32; 2]; 4],
    facing: Vec3,
) {
    let normal = (positions[1] - positions[0]).cross(positions[2] - positions[0]);
    if normal.dot(facing) < 0. {
        positions.swap(1, 3);
        uv.swap(1, 3);
    }
    push_face(mesh, &positions, &uv);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wall(id: u32, from: [u32; 2], to: [u32; 2]) -> WallSpec {
        WallSpec {
            id,
            level: 0,
            room: None,
            from,
            to,
            height: 3.,
            material: 0,
            openings: Vec::new(),
        }
    }

    fn flat(elevation: f32, height: f32) -> WallHeights {
        WallHeights {
            bottom: [elevation; 2],
            top: [elevation + height; 2],
            half_wall: None,
        }
    }

    fn joins(walls: &[WallSpec]) -> Vec<WallEnds> {
        wall_joins(walls, 1., |_| flat(0., 3.))
    }

    const HALF: f32 = WALL_THICKNESS * 0.5;

    #[test]
    fn a_lone_wall_keeps_its_length_and_closes_both_ends() {
        assert_eq!(
            joins(&[wall(0, [0, 0], [2, 0])]),
            [WallEnds {
                free: [true, true],
                ..Default::default()
            }]
        );
    }

    #[test]
    fn an_l_corner_extends_the_outer_sides_and_shortens_the_inner_ones() {
        // Along +X then +Z: the front of the first wall faces +Z, into the corner.
        let ends = joins(&[wall(0, [0, 0], [2, 0]), wall(1, [2, 0], [2, 2])]);
        assert_eq!(ends[0].end, [-HALF, HALF]);
        assert_eq!(ends[1].start, [-HALF, HALF]);
        assert_eq!(ends[0].free, [true, false]);
        assert_eq!(ends[1].free, [false, true]);
        // The front of the second wall faces -X, into the corner too.
        let geometry = |index: usize, walls: &[WallSpec]| {
            let w = &walls[index];
            (grid_point(w.from, 1.), grid_point(w.to, 1.))
        };
        let walls = [wall(0, [0, 0], [2, 0]), wall(1, [2, 0], [2, 2])];
        let (from, to) = geometry(0, &walls);
        let first = WallGeometry {
            wall: &walls[0],
            from,
            to,
            heights: flat(0., 3.),
            ends: &ends[0],
        };
        let (from, to) = geometry(1, &walls);
        let second = WallGeometry {
            wall: &walls[1],
            from,
            to,
            heights: flat(0., 3.),
            ends: &ends[1],
        };
        // Both inner sides meet at one point, both outer sides at another.
        let inner = Vec2::new(2. - HALF, HALF);
        let outer = Vec2::new(2. + HALF, -HALF);
        assert!(first.point(1., 0).abs_diff_eq(inner, 1e-6));
        assert!(second.point(0., 0).abs_diff_eq(inner, 1e-6));
        assert!(first.point(1., 1).abs_diff_eq(outer, 1e-6));
        assert!(second.point(0., 1).abs_diff_eq(outer, 1e-6));
    }

    #[test]
    fn a_t_junction_butts_the_stem_into_the_through_wall() {
        let ends = joins(&[
            wall(0, [0, 0], [1, 0]),
            wall(1, [1, 0], [2, 0]),
            wall(2, [1, 0], [1, 2]),
        ]);
        // The through wall continues on its open side and stops at the stem on the other.
        assert_eq!(ends[0].end, [-HALF, 0.]);
        assert_eq!(ends[1].start, [-HALF, 0.]);
        assert_eq!(ends[2].start, [-HALF, -HALF]);
        assert_eq!(
            ends.iter().filter(|end| end.free.contains(&true)).count(),
            3
        );
    }

    #[test]
    fn walls_at_other_levels_or_elevations_do_not_join() {
        let mut upper = wall(1, [2, 0], [2, 2]);
        upper.level = 1;
        let ends = joins(&[wall(0, [0, 0], [2, 0]), upper]);
        assert_eq!(ends[0].free, [true, true]);
        let walls = [wall(0, [0, 0], [2, 0]), wall(1, [2, 0], [2, 2])];
        let ends = wall_joins(&walls, 1., |wall| flat(wall.id as f32, 3.));
        assert_eq!(ends[0].free, [true, true]);
    }

    fn low(elevation: f32) -> WallHeights {
        WallHeights {
            half_wall: Some("0418FE2A:00000000:AEA22B2BC2D2228D".parse().unwrap()),
            ..flat(elevation, HALF_WALL_HEIGHT)
        }
    }

    #[test]
    fn a_low_wall_joins_low_walls_and_leaves_a_full_wall_closed() {
        let walls = [
            wall(0, [0, 0], [2, 0]),
            wall(1, [2, 0], [4, 0]),
            wall(2, [4, 0], [4, 2]),
        ];
        let heights = |wall: &WallSpec| if wall.id == 0 { flat(0., 3.) } else { low(0.) };
        let ends = wall_joins(&walls, 1., heights);
        assert_eq!(ends[0].free, [true, true]);
        assert_eq!(ends[1].free, [true, false]);
        assert_eq!(ends[1].end.map(f32::abs), [HALF_WALL_THICKNESS / 2.; 2]);
    }

    #[test]
    fn a_low_wall_is_thinner_and_shows_the_bottom_of_its_texture() {
        let mut half = wall(0, [0, 0], [4, 0]);
        half.height = HALF_WALL_HEIGHT;
        let geometry = WallGeometry {
            wall: &half,
            from: Vec2::ZERO,
            to: Vec2::new(4., 0.),
            heights: low(2.),
            ends: &WallEnds::default(),
        };
        let mut side = Mesh::default();
        geometry.side_faces(&mut side, WallSide::Front, [half.height; 2]);
        assert_eq!(side.positions.len(), side.uvs.len());
        for (position, uv) in side.positions.iter().zip(&side.uvs) {
            assert_eq!(position[2], HALF_WALL_THICKNESS / 2.);
            let up = position[1] - 2.;
            assert!(up.abs() < 1e-5 || (up - 1.025).abs() < 1e-5, "{up}");
            assert!((uv[1] - (1. - up / 3.)).abs() < 1e-5, "{uv:?} at {up}");
        }
    }

    #[test]
    fn a_sharp_corner_limits_its_miter() {
        let ends = joins(&[wall(0, [0, 0], [4, 0]), wall(1, [4, 0], [0, 1])]);
        let limit = MITER_LIMIT * HALF;
        assert!(ends[0].end.iter().all(|reach| reach.abs() <= limit + 1e-6));
        assert!(ends[0].end.iter().any(|reach| reach.abs() > HALF));
    }

    #[test]
    fn the_cap_spans_the_thickness_and_skips_doorways_that_reach_the_top() {
        let mut solid = wall(0, [0, 0], [4, 0]);
        solid.openings = vec![
            oh_world::lot::Opening {
                along: [0.25, 0.5],
                vertical: [0., 2.],
            },
            oh_world::lot::Opening {
                along: [0.5, 0.75],
                vertical: [1., 2.],
            },
        ];
        let ends = WallEnds {
            free: [true, true],
            ..Default::default()
        };
        let geometry = WallGeometry {
            wall: &solid,
            from: Vec2::ZERO,
            to: Vec2::new(4., 0.),
            heights: flat(1., 3.),
            ends: &ends,
        };
        let cap_area = |top| {
            let mut mesh = Mesh::default();
            geometry.cap(&mut mesh, [top; 2], |_| true);
            assert!(mesh.positions.iter().all(|p| p[1] == 1. + top));
            assert!(mesh.normals.iter().all(|n| n[1] > 0.99));
            mesh.indices
                .chunks(3)
                .map(|t| {
                    let [a, b, c] = [0, 1, 2].map(|i| Vec3::from(mesh.positions[t[i] as usize]));
                    (b - a).cross(c - a).length() * 0.5
                })
                .sum::<f32>()
        };
        // A full wall closes above the door; the lowered copy leaves the doorway open.
        assert!((cap_area(3.) - 4. * WALL_THICKNESS).abs() < 1e-4);
        assert!((cap_area(0.15) - 3. * WALL_THICKNESS).abs() < 1e-4);
        let mut sides = Mesh::default();
        geometry.side_faces(&mut sides, WallSide::Front, [3.; 2]);
        assert!(sides
            .positions
            .iter()
            .zip(&sides.normals)
            .all(|(p, n)| (p[2] == HALF && n[2] > 0.99) || (p[0].abs() < 1e-6 || p[0] == 4.)));
    }

    #[test]
    fn a_wall_lowered_at_one_end_slopes_beside_its_window() {
        let mut solid = wall(0, [0, 0], [4, 0]);
        let ends = WallEnds {
            free: [true, true],
            ..Default::default()
        };
        // Highest point of the side over each quarter point, and of the cap.
        let tops = |solid: &WallSpec| {
            let geometry = WallGeometry {
                wall: solid,
                from: Vec2::ZERO,
                to: Vec2::new(4., 0.),
                heights: flat(1., 3.),
                ends: &ends,
            };
            [true, false].map(|side| {
                let mut mesh = Mesh::default();
                if side {
                    geometry.side_faces(&mut mesh, WallSide::Front, [3., 0.2]);
                } else {
                    geometry.cap(&mut mesh, [3., 0.2], |_| true);
                }
                [0., 1., 3., 4.].map(|x| {
                    (mesh.positions.iter())
                        .filter(|p| (p[0] - x).abs() < 1e-5)
                        .map(|p| p[1] - 1.)
                        .fold(f32::NEG_INFINITY, f32::max)
                })
            })
        };
        let near = |a: [f32; 4], b: [f32; 4]| {
            a.iter()
                .zip(b)
                .all(|(a, b)| *a == b || (a - b).abs() < 1e-5)
        };
        const NONE: f32 = f32::NEG_INFINITY;
        for line in tops(&solid) {
            assert!(near(line, [3., NONE, NONE, 0.2]), "{line:?}");
        }
        solid.openings = vec![oh_world::lot::Opening {
            along: [0.25, 0.75],
            vertical: [1., 2.],
        }];
        for line in tops(&solid) {
            assert!(near(line, [3., 0.2, 0.2, 0.2]), "{line:?}");
        }
    }

    #[test]
    fn nothing_hangs_over_an_opening_that_reaches_the_raised_end() {
        let ends = WallEnds::default();
        for raised in [0, 1] {
            let mut solid = wall(0, [0, 0], [4, 0]);
            solid.openings = vec![oh_world::lot::Opening {
                along: [[0., 0.5], [0.5, 1.]][raised],
                vertical: [1., 2.],
            }];
            let geometry = WallGeometry {
                wall: &solid,
                from: Vec2::ZERO,
                to: Vec2::new(4., 0.),
                heights: flat(0., 3.),
                ends: &ends,
            };
            let mut top = [0.2; 2];
            top[raised] = 3.;
            let end = 4. * raised as f32;
            let mut sides = Mesh::default();
            geometry.side_faces(&mut sides, WallSide::Front, top);
            let highest = |mesh: &Mesh, at: &dyn Fn(f32) -> bool| {
                (mesh.positions.iter())
                    .filter(|p| at(p[0]))
                    .map(|p| p[1])
                    .fold(0., f32::max)
            };
            // The sill slopes from its own height and has a cap of its own.
            assert_eq!(highest(&sides, &|x| x == end), 1.);
            assert_eq!(highest(&sides, &|x| x != end), 0.2);
            let mut cap = Mesh::default();
            geometry.cap(&mut cap, top, |_| true);
            geometry.close_above_openings(&mut cap, top);
            assert_eq!(highest(&cap, &|x| x != end), 0.2);
            // The section of the next wall over the opening is closed at the joint.
            let section: Vec<_> = (cap.positions.iter().zip(&cap.normals))
                .filter(|(_, normal)| normal[0].abs() > 0.99)
                .collect();
            assert_eq!(section.len(), 4);
            for (p, normal) in section {
                assert_eq!(p[0], end);
                assert!(p[1] == 2. || p[1] == 3., "{p:?}");
                assert_eq!(normal[0] > 0., raised == 0);
            }
        }
    }

    #[test]
    fn a_wall_with_sloped_ends_follows_them_on_both_sides_and_the_cap() {
        let solid = wall(0, [0, 0], [4, 0]);
        let ends = WallEnds {
            free: [true, true],
            ..Default::default()
        };
        let geometry = WallGeometry {
            wall: &solid,
            from: Vec2::ZERO,
            to: Vec2::new(4., 0.),
            heights: WallHeights {
                bottom: [0., 1.],
                top: [3., 4.],
                half_wall: None,
            },
            ends: &ends,
        };
        let mut mesh = Mesh::default();
        geometry.side_faces(&mut mesh, WallSide::Front, [3.; 2]);
        geometry.cap(&mut mesh, [3.; 2], |_| true);
        for p in &mesh.positions {
            let base = p[0] / 4.;
            assert!(
                (p[1] - base).abs() < 1e-5 || (p[1] - base - 3.).abs() < 1e-5,
                "{p:?}"
            );
        }
        assert!(mesh.positions.iter().any(|p| p[0] == 4. && p[1] == 4.));
    }
}
