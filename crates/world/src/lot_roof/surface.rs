//! The placement surface of one constructed roof piece. Grid pitches and
//! eaves are shared with the scene intersection and map-tag calculations.

use super::{
    grid::{interpolate, RoofShape, SurfaceGrid, EAVE_DROP},
    outline::{self, Round},
    peaks, Profiles,
};
use std::f32::consts::{FRAC_1_SQRT_2, FRAC_PI_4, FRAC_PI_8, TAU};

type Point = [f32; 2];

#[derive(Clone, Copy, Debug)]
enum Surface {
    Grid(SurfaceGrid),
    Radial(Round),
}

/// A resolved catalog shape in the coordinate frame of the owning lot.
#[derive(Clone, Copy, Debug)]
pub struct Piece {
    pub shape: RoofShape,
    pub level: i32,
    pub base: f32,
    lot: Point,
    surface: Surface,
}

impl Piece {
    pub fn new(shape: RoofShape, level: i32, base: f32, lot: Point) -> Option<Self> {
        let shape = RoofShape {
            kind: peaks::constructed_kind(shape),
            ..shape
        };
        let surface = if matches!(shape.kind, 7..=9 | 22 | 29 | 30) {
            Surface::Radial(outline::round_geometry(shape, lot))
        } else {
            Surface::Grid(peaks::grid(shape, base, lot)?)
        };
        Some(Self {
            shape,
            level,
            base,
            lot,
            surface,
        })
    }

    /// Apply a new rise to the same constructed piece and bounds.
    pub fn with_rise(&self, rise: f32) -> Option<Self> {
        Self::new(
            RoofShape { rise, ..self.shape },
            self.level,
            self.base,
            self.lot,
        )
    }

    /// Physical grid for the route scene. Its diagonal parity can differ
    /// from the interpolation used by point and wall-height queries.
    pub fn grid(&self) -> Option<&SurfaceGrid> {
        match &self.surface {
            Surface::Grid(grid) => Some(grid),
            Surface::Radial(_) => None,
        }
    }

    pub(super) fn round(&self) -> Option<Round> {
        match self.surface {
            Surface::Radial(round) => Some(round),
            Surface::Grid(_) => None,
        }
    }

    /// Elevation of a grid node, including any selected curved profile.
    pub fn vertex_height(&self, index: [i32; 2], profiles: Option<&Profiles>) -> Option<f32> {
        let grid = self.grid()?;
        if (0..2).any(|i| !(0..=grid.cells[i]).contains(&index[i])) {
            return None;
        }
        grid_height(self.shape.kind, grid, index, profiles)
    }

    /// The editable roof mesh lies on the exact half-cell grid. The
    /// collision contour of a diagonal grid has its own edge tolerance.
    pub fn vertex(&self, index: [i32; 2], profiles: Option<&Profiles>) -> Option<[f32; 3]> {
        let grid = self.grid()?;
        let y = self.vertex_height(index, profiles)?;
        let [i, j] = index.map(|n| n as f32);
        let [dx, dz] = if grid.diagonal {
            [(i - j) * 0.25, (i + j) * 0.25]
        } else {
            [i * grid.step[0], j * grid.step[1]]
        };
        Some([grid.origin[0] + dx, y, grid.origin[1] + dz])
    }

    /// Account for expanded eaves and the actual outline.
    pub fn covers(&self, point: Point) -> bool {
        outline::contains(self.shape, self.lot, point, true)
    }

    /// Whether the point lies on the piece without its eaves of half a cell.
    /// A diagonal piece keeps its eaves and only loses the tolerance at the
    /// tips of its outline.
    pub fn within_eaves(&self, point: Point) -> bool {
        const EAVES: f32 = 0.5;
        match &self.surface {
            Surface::Grid(grid) if grid.diagonal => outline::exact_diagonal(self.shape, point),
            Surface::Grid(grid) => (0..2).all(|i| {
                let low = grid.origin[i];
                let high = low + grid.step[i] * grid.cells[i] as f32;
                (low + EAVES..=high - EAVES).contains(&point[i])
            }),
            Surface::Radial(round) => (0..2).all(|i| {
                let [low, high] = [-1., 1.].map(|side| round.centre[i] + side * round.radius);
                (low + EAVES..=high - EAVES).contains(&point[i])
            }),
        }
    }

    pub fn sample(&self, [u, v]: Point) -> Option<Point> {
        let point = match &self.surface {
            Surface::Grid(grid) if grid.diagonal => {
                // The placement generator uses the vertex counts and a
                // quarter-cell pitch in the two diagonal basis directions.
                let [a, b] =
                    [0, 1].map(|i| (grid.cells[i] as f32 + 1. + 0.999) * [u, v][i] * 0.125);
                [grid.origin[0] + a - b, grid.origin[1] + a + b]
            }
            Surface::Grid(grid) => {
                [0, 1].map(|i| grid.origin[i] + grid.step[i] * grid.cells[i] as f32 * [u, v][i])
            }
            Surface::Radial(round) if matches!(self.shape.kind, 7 | 8) => {
                let distance = round.radius * v;
                let (sin, cos) = (u * TAU).sin_cos();
                [
                    round.centre[0] + distance * cos,
                    round.centre[1] + distance * sin,
                ]
            }
            Surface::Radial(round) if round.cap.is_none() => {
                // Each eighth of the first coordinate spans one polygon side.
                let sector = 8. * u;
                let angle = (sector.floor() / 8. - 0.5) * TAU;
                let (s0, c0) = angle.sin_cos();
                let (s1, c1) = (angle + FRAC_PI_4).sin_cos();
                let lerp = |a: f32, b: f32| (a + (b - a) * sector.fract()) * (round.radius * v);
                [
                    round.centre[0] + lerp(c0, c1),
                    round.centre[1] + lerp(s0, s1),
                ]
            }
            Surface::Radial(round) => {
                [0, 1].map(|i| round.centre[i] + (2. * [u, v][i] - 1.) * round.radius)
            }
        };
        self.covers(point).then_some(point)
    }

    pub fn height(&self, point: Point, profiles: Option<&Profiles>) -> Option<f32> {
        self.elevation(point, profiles, false)
    }

    /// Reproject an existing rendered vertex. In particular, diagonal
    /// roof tips lie exactly on the mathematical grid, before the small
    /// inward bias of the placement contour is applied.
    pub fn mesh_height(&self, point: Point, profiles: Option<&Profiles>) -> Option<f32> {
        self.elevation(point, profiles, true)
    }

    /// Elevation of the surface the original draws, as the distance models
    /// of the installed worlds store it. The other queries follow the
    /// collision surface, which differs from it for some shapes.
    pub fn drawn_height(&self, point: Point, profiles: Option<&Profiles>) -> Option<f32> {
        // The flat top of a mansard is drawn exactly this high above its floor.
        const MANSARD_TOP: f32 = 3.;
        // Drawn half pagodas lie this much higher.
        const HALF_PAGODA_LIFT: f32 = 0.1;
        let height = self.mesh_height(point, profiles)?;
        Some(match self.shape.kind {
            4 | 17 => {
                let eave = self.base - EAVE_DROP;
                let top = peaks::height(self.shape, self.base, self.lot, profiles)?;
                eave + (height - eave) * (MANSARD_TOP + EAVE_DROP) / (top - eave)
            }
            7 | 8 => height - EAVE_DROP,
            // An across pagoda reaches the end of its curve at the ridge.
            19 => {
                let shape = RoofShape {
                    kind: 18,
                    ..self.shape
                };
                Self { shape, ..*self }.mesh_height(point, profiles)?
            }
            20 => height + HALF_PAGODA_LIFT,
            _ => height,
        })
    }

    fn elevation(&self, point: Point, profiles: Option<&Profiles>, mesh: bool) -> Option<f32> {
        match &self.surface {
            Surface::Grid(grid) => {
                let [x, z] = [0, 1].map(|i| point[i] - grid.origin[i]);
                let index = if grid.diagonal {
                    if !mesh && !outline::contains(self.shape, self.lot, point, true) {
                        return None;
                    }
                    [2. * (z + x), 2. * (z - x)]
                } else {
                    [x / grid.step[0], z / grid.step[1]]
                };
                let margin = if grid.diagonal {
                    0.021
                } else if mesh {
                    0.002
                } else {
                    0.
                };
                if (0..2).any(|i| !(-margin..=grid.cells[i] as f32 + margin).contains(&index[i])) {
                    return None;
                }
                let index = [0, 1].map(|i| index[i].clamp(0., grid.cells[i] as f32));
                interpolate(grid, index, |ij| {
                    grid_height(self.shape.kind, grid, ij, profiles)
                })
            }
            Surface::Radial(round) => {
                // The elevation query checks the bounding square. The
                // stricter polygon or circle belongs to placement only.
                let [x, z] = [0, 1].map(|i| (point[i] - round.centre[i]).abs());
                let margin = if mesh { 0.001 } else { 0. };
                if x.max(z) > round.radius + margin {
                    return None;
                }
                let rise = match self.shape.kind {
                    7 => (round.radius - x.hypot(z)) * self.shape.rise,
                    8 => (round.radius.powi(2) - (x * x + z * z)).max(0.).sqrt(),
                    _ => octagon(self.shape, round, [x.max(z), x.min(z)], profiles)?,
                };
                Some(self.base + rise)
            }
        }
    }
}

fn grid_height(
    kind: u32,
    grid: &SurfaceGrid,
    index: [i32; 2],
    profiles: Option<&Profiles>,
) -> Option<f32> {
    // Curved profiles fill a quadrant including the central row, then
    // reflect it. When clipping leaves an even number of vertices, both
    // central rows receive the last sample of the quadrant.
    let [x, z] = [0, 1].map(|i| {
        let n = grid.cells[i];
        let edge = index[i].min(n - index[i]);
        if edge == n / 2 {
            (n + 1) / 2
        } else {
            edge
        }
    });
    let edge = x.min(z);
    let half = (grid.cells[0].min(grid.cells[1]) + 1) / 2;
    let across = 1 - grid.ridge;
    let steps = match kind {
        4 => edge.min((half - 1).clamp(1, 7)) as f32,
        17 => edge.min((half - 2).clamp(1, 8)) as f32 * 1.19,
        18 | 19 | 23 | 24 => {
            let width = grid.cells[across] + 1;
            let length = if matches!(kind, 19 | 24) {
                (width + 1) / 2
            } else {
                width / 2
            };
            let t = [x, z][across] as f32 / length as f32;
            width as f32 * 0.5 * profiles?.sample("PagodaGableCurves", t)?
        }
        20 | 25 => {
            let length = grid.cells[across] as f32;
            let t = grid.offset_from_start(index, across) as f32 / length;
            length * profiles?.sample("PagodaHalfGableCurves", t)?
        }
        21 | 26 => {
            let width = grid.cells[0].min(grid.cells[1]) + 1;
            // The distance from a hip to the middle of its face uses
            // the length of that face, even on a long rectangular piece.
            let face = if x > z { grid.cells[0] } else { grid.cells[1] };
            let span = ((face + 1) / 2 - edge).min(9);
            let t = edge as f32 / (width / 2) as f32;
            let centre = profiles?.sample("PagodaHippedCenterCurves", t)?;
            let distance = (x - z).abs();
            let factor = if distance >= span {
                centre
            } else {
                let corner = profiles?.sample("PagodaHippedCornerCurves", t)?;
                let weight = (1. - distance as f32 / span as f32).powi(2);
                centre * (1. - weight) + corner * weight
            };
            return Some(grid.elevation(width as f32 * 0.5 * factor, 0.));
        }
        27 | 28 => profiles?.mansard([x, z], grid.diagonal)?,
        _ => return Some(grid.height(index)),
    };
    Some(grid.elevation(steps, EAVE_DROP))
}

/// Fold the eight faces into one quadrant. Each face interpolates between
/// the ridge and the eave, with a separate profile near a pagoda corner.
pub(super) fn octagon(
    shape: RoofShape,
    round: &Round,
    [x, z]: Point,
    profiles: Option<&Profiles>,
) -> Option<f32> {
    let (long, short) = match round.cap {
        Some([a, b]) => (a, b),
        None => (round.radius, round.radius * FRAC_PI_8.tan()),
    };
    if long <= 0. || short <= 0. {
        return None;
    }
    let straight = x / long >= (x + z) / (long + short);
    let (distance, offset, half_side, inside) = if straight {
        (x, z, short, long)
    } else {
        (
            (x + z) * FRAC_1_SQRT_2,
            (x - z) * FRAC_1_SQRT_2,
            (long - short) * FRAC_1_SQRT_2,
            (long + short) * FRAC_1_SQRT_2,
        )
    };
    let position = distance / inside;
    let (progress, height, centre_name, corner_name) = if round.cap.is_some() {
        if position <= 1. {
            return Some(3.);
        }
        let outer = round.radius / long.hypot(short);
        if position > outer || outer <= 1. {
            return Some(0.);
        }
        if shape.kind == 30 {
            return Some((round.radius * (1. - position / outer) * 0.7).min(3.));
        }
        // The pagoda samples all faces using the run of the first
        // diagonal face, including when the top is not a regular octagon.
        let cap = (long + short) * FRAC_1_SQRT_2;
        (
            (cap * outer - distance) / (cap * (outer - 1.)),
            3.,
            "PagodaOctagonalMansardCenterCurves",
            "PagodaOctagonalMansardCornerCurves",
        )
    } else {
        if position > 1. {
            return Some(0.);
        }
        (
            (1. - position).clamp(0., 1.),
            round.radius * shape.rise * 1.4,
            "PagodaOctagonalCenterCurves",
            "PagodaOctagonalCornerCurves",
        )
    };
    if matches!(shape.kind, 22 | 29) {
        let centre = profiles?.sample(centre_name, progress)?;
        let corner = profiles?.sample(corner_name, progress)?;
        let extent = half_side * position;
        let transition = extent.min(4.);
        let weight = if transition < f32::EPSILON {
            1.
        } else {
            (1. - (extent - offset) / transition).clamp(0., 1.).powi(2)
        };
        Some(height * (centre + weight * (corner - centre)))
    } else {
        Some(height * progress)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn piece(kind: u32, end: Point) -> Piece {
        let shape = RoofShape {
            kind,
            start: [6., 6.],
            end,
            rise: 0.5,
            square_ridge_x: true,
        };
        Piece::new(shape, 0, 3., [30.; 2]).unwrap()
    }

    /// Distance models of the installed worlds: mansards start 0.42 m under
    /// their floor and end 3 m above it, and round roofs also start 0.42 m
    /// under it, where the collision surface starts level with the floor.
    #[test]
    fn drawn_shapes_stand_where_the_distance_models_have_them() {
        let near = |piece: &Piece, point, expected: f32| {
            let drawn = piece.drawn_height(point, None).unwrap();
            assert!((drawn - expected).abs() < 0.001, "{drawn} not {expected}");
        };
        let mansard = piece(4, [18., 14.]);
        near(&mansard, [5.5, 5.5], 2.58);
        near(&mansard, [9., 9.], 6.);
        near(&mansard, [12., 10.], 6.);
        let cone = piece(7, [12., 12.]);
        near(&cone, [9., 9.], 2.58 + cone.round().unwrap().radius * 0.5);
        let dome = piece(8, [12., 12.]);
        near(&dome, [9., 9.], 2.58 + dome.round().unwrap().radius);
        // The other shapes are drawn on the surface of the queries.
        for kind in [1, 2, 3, 5, 6] {
            let piece = piece(kind, [16., 12.]);
            let query = piece.height([8.5, 9.], None).unwrap();
            near(&piece, [8.5, 9.], query);
        }
        assert_eq!(mansard.drawn_height([5., 5.], None), None);
    }

    #[test]
    fn a_drawn_across_pagoda_ends_its_curve_at_the_ridge() {
        let ini = "[PagodaGableCurves]\na = (0,0) (0.5,0.1) (1,1)\n\
                   [PagodaHalfGableCurves]\na = (0,0) (0.5,0.1) (1,1)";
        let profiles = Profiles::parse(ini, 0);
        let across = piece(19, [11., 11.]);
        let grid = across.grid().unwrap();
        let ridge = [0, 1].map(|i| grid.origin[i] + grid.step[i] * grid.cells[i] as f32 * 0.5);
        // Sixteen half-metre steps rise by half a metre over half of 17.
        let drawn = across.drawn_height(ridge, Some(&profiles)).unwrap();
        assert!((drawn - (2.58 + 8.5 * 0.5)).abs() < 0.001, "{drawn}");
        assert!(across.height(ridge, Some(&profiles)).unwrap() < drawn - 0.5);
        let half = piece(20, [14., 7.]);
        let query = half.height([9., 7.], Some(&profiles)).unwrap();
        let drawn = half.drawn_height([9., 7.], Some(&profiles)).unwrap();
        assert!((drawn - query - 0.1).abs() < 0.001);
    }
}
