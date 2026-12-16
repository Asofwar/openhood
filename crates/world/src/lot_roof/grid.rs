//! Roof surface heights over a lot point, as the walls that run up to the
//! roof read them.
//!
//! A rectangular roof piece is a grid of vertices every half metre over its
//! outline widened by the eave overhang. Each vertex has a step count by
//! the roof kind (how many half-metre steps it lies in from the eaves); its
//! height is that count times the piece's rise per step, less the eave
//! drop, over the floor of the piece's level at its start corner. Between
//! vertices the height follows one of the two triangles of the grid cell.
//!
//! See `docs/scriptcore/Audio.md`, «Стены в луче при поднятых стенах».

use std::f32::consts::FRAC_1_SQRT_2;

/// Spacing of the surface grid.
const STEP: f32 = 0.5;
/// Overhang of the rectangular roof kinds past the outline.
const OVERHANG: f32 = 0.5;
/// How far the eave edge sits under the zero step count.
pub const EAVE_DROP: f32 = 0.42;
/// Rise per step below which shallow roofs are lifted to a full step.
const SHALLOW: f32 = 0.499;

/// Roof kinds with a rectangular surface grid.
const GABLE: u32 = 1;
const GABLE_ACROSS: u32 = 2;
const SHED: u32 = 3;
const HIP: u32 = 5;
const HALF_HIP: u32 = 6;
const DIAGONAL_GABLE: u32 = 10;
const DIAGONAL_GABLE_ACROSS: u32 = 11;
const DIAGONAL_SHED: u32 = 12;
const DIAGONAL_HIP: u32 = 13;
const DIAGONAL_HALF_HIP: u32 = 14;
/// Overhang of the diagonal roof kinds.
const DIAGONAL_OVERHANG: f32 = 1.;
/// Overhang of the pagoda roof kinds.
pub const PAGODA_OVERHANG: f32 = 1.5;
/// Kinds the under-roof walls test; others never cover a wall.
const UNDER_ROOF_KINDS: [u32; 14] = [1, 2, 3, 6, 10, 11, 12, 14, 18, 19, 20, 23, 24, 25];

/// One saved roof piece with its catalog roof kind.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RoofShape {
    pub kind: u32,
    pub start: [f32; 2],
    pub end: [f32; 2],
    /// Rise per half-metre step (0.5 is 45°).
    pub rise: f32,
    pub square_ridge_x: bool,
}

/// The same vertices drive wall heights and physical roof intersections.
/// The wall sampler ignores roof kinds that have no wall beneath a slope.
#[derive(Clone, Copy, Debug)]
pub struct SurfaceGrid {
    pub origin: [f32; 2],
    pub step: [f32; 2],
    pub cells: [i32; 2],
    pub diagonal: bool,
    pub even: bool,
    shape: RoofShape,
    base: f32,
    pub ridge: usize,
}

impl SurfaceGrid {
    pub fn new(shape: RoofShape, base: f32, lot: [f32; 2]) -> Option<Self> {
        if (DIAGONAL_GABLE..=DIAGONAL_HALF_HIP).contains(&shape.kind) {
            return Self::diagonal(shape, base, lot);
        }
        Self::rectangular(shape, base, lot, OVERHANG)
    }

    pub fn rectangular(shape: RoofShape, base: f32, lot: [f32; 2], reach: f32) -> Option<Self> {
        if !matches!(shape.kind, GABLE | GABLE_ACROSS | SHED | HIP | HALF_HIP) {
            return None;
        }
        let [dx, dz] = [0, 1].map(|i| (shape.end[i] - shape.start[i]).abs());
        // An across gable and a half hip choose the opposite axis, including
        // the tie breaker recorded by the lot.
        let turned = matches!(shape.kind, GABLE_ACROSS | HALF_HIP);
        let ridge_x = if turned { dz > dx } else { dx > dz }
            || ((dx - dz).abs() < 0.001 && shape.square_ridge_x != turned);
        let ridge = usize::from(!ridge_x);
        let mut overhang = [[reach; 2]; 2];
        let cut = match shape.kind {
            SHED => Some(1 - ridge),
            HALF_HIP => Some(ridge),
            _ => None,
        };
        if let Some(i) = cut {
            // The high side of a shed and cut edge of a half hip stop
            // exactly at the second corner.
            overhang[i][usize::from(shape.start[i] <= shape.end[i])] = 0.;
        }
        let origin = [0, 1].map(|i| (shape.start[i].min(shape.end[i]) - overhang[i][0]).max(0.));
        let end = [0, 1].map(|i| (shape.start[i].max(shape.end[i]) + overhang[i][1]).min(lot[i]));
        let extent = [0, 1].map(|i| end[i] - origin[i]);
        let cells = extent.map(|v| (v / STEP).round_ties_even() as i32);
        let step = [0, 1].map(|i| extent[i] / cells[i] as f32);
        Self::build(
            Self {
                origin,
                step,
                cells,
                shape,
                base,
                ridge,
                diagonal: false,
                even: false,
            },
            origin,
        )
    }

    fn diagonal(shape: RoofShape, base: f32, lot: [f32; 2]) -> Option<Self> {
        // The saved corners lie on either the horizontal or the vertical
        // diagonal. Sort them along the longer coordinate before deriving
        // the other two corners and extending each tip by a metre.
        let ([x, z], [u, v]) = crate::lot_lighting::roof_order(shape.start, shape.end);
        let a = [(x + z + u - v) * 0.5, (x + z - u + v) * 0.5];
        let b = [(x - z + u + v) * 0.5, (z - x + u + v) * 0.5];
        let (mut left, mut top, mut right) = if v - z > u - x {
            (a, [x, z], b)
        } else {
            ([x, z], a, [u, v])
        };
        left[0] -= DIAGONAL_OVERHANG;
        top[1] -= DIAGONAL_OVERHANG;
        right[0] += DIAGONAL_OVERHANG;
        let length = |a: [f32; 2], b: [f32; 2]| {
            let [x, z] = [0, 1].map(|i| f64::from(a[i]) - f64::from(b[i]));
            (x * x + z * z).sqrt()
        };
        let mut cells = [0; 2];
        for (n, other) in cells.iter_mut().zip([right, left]) {
            let span = (length(top, other) * f64::from(FRAC_1_SQRT_2)) as f32;
            if span > lot[0].max(lot[1]) + 1. {
                return None;
            }
            *n = (span.round_ties_even() as i32).checked_mul(4)?;
        }
        let turned = matches!(shape.kind, DIAGONAL_GABLE_ACROSS | DIAGONAL_HALF_HIP);
        let ridge_x = cells[0] > cells[1] || (cells[0] == cells[1] && shape.square_ridge_x);
        let ridge = usize::from(ridge_x == turned);
        // Physics measures the size on the secondary contour. Both side
        // tips move towards +X, whereas the top moves towards -Z.
        left[0] += 0.01;
        right[0] += 0.01;
        let tip = [top[0], top[1] - 0.01];
        let step = [0, 1].map(|i| length(tip, [right, left][i]) as f32 / cells[i] as f32);
        Self::build(
            Self {
                origin: top,
                step,
                cells,
                shape,
                base,
                ridge,
                diagonal: true,
                even: false,
            },
            [left[0], tip[1]],
        )
    }

    fn build(mut grid: Self, low: [f32; 2]) -> Option<Self> {
        let [x, z] = grid.cells;
        if x <= 0 || z <= 0 || !grid.step.into_iter().all(|v| v.is_finite() && v > 0.) {
            return None;
        }
        x.checked_add(z)?.checked_add(2)?;
        let [i, j] = [0, 1].map(|k| (low[k] / grid.step[k]) as i32);
        grid.even = (i ^ j) & 1 == 0;
        Some(grid)
    }

    pub fn height(&self, index: [i32; 2]) -> f32 {
        let shape = self.shape;
        let across = 1 - self.ridge;
        let from_start = |i: usize| self.offset_from_start(index, i);
        let edge = |i: usize| index[i].min(self.cells[i] - index[i]);
        let steps = match shape.kind {
            SHED | DIAGONAL_SHED => from_start(across),
            HALF_HIP | DIAGONAL_HALF_HIP => edge(across).min(from_start(self.ridge)),
            HIP | DIAGONAL_HIP => edge(0).min(edge(1)),
            _ => edge(across),
        };
        self.elevation(steps as f32, EAVE_DROP)
    }

    pub(super) fn offset_from_start(&self, index: [i32; 2], axis: usize) -> i32 {
        let shape = self.shape;
        let [dx, dz] = [0, 1].map(|i| shape.end[i] - shape.start[i]);
        let forward = if self.diagonal {
            [dx + dz, dz - dx][axis] >= 0.
        } else {
            shape.start[axis] <= shape.end[axis]
        };
        if forward {
            index[axis]
        } else {
            self.cells[axis] - index[axis]
        }
    }

    /// Convert the height profile's potentially fractional step count into
    /// lot elevation, applying the same pitch adjustment as the regular grid.
    pub(super) fn elevation(&self, steps: f32, drop: f32) -> f32 {
        let shape = self.shape;
        let extra = if shape.rise < SHALLOW {
            0.5 - shape.rise
        } else {
            0.
        };
        let mut rise = steps * shape.rise;
        if self.diagonal {
            rise *= FRAC_1_SQRT_2;
        }
        (f64::from(rise) - f64::from(drop) + f64::from(self.base) + f64::from(extra)) as f32
    }
}

/// The surface of a piece over a point.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Surface {
    /// The piece does not cover the point, or walls ignore its kind.
    Outside,
    At(f32),
    /// A covering surface could not be resolved, for example if a
    /// required pagoda profile is absent.
    Unsupported,
}

/// Height of the piece's surface over `point` in the lot frame. `base` is
/// the floor of the piece's level at its start corner and `lot` the lot's
/// size in metres, which clips the overhang.
pub fn surface(shape: RoofShape, base: f32, lot: [f32; 2], point: [f32; 2]) -> Surface {
    surface_with_profiles(shape, base, lot, point, None)
}

/// The under-roof wall query deliberately excludes hips and round
/// pieces, even though their surfaces do participate in direct rays.
pub fn surface_with_profiles(
    shape: RoofShape,
    base: f32,
    lot: [f32; 2],
    point: [f32; 2],
    profiles: Option<&super::Profiles>,
) -> Surface {
    if !UNDER_ROOF_KINDS.contains(&shape.kind) {
        return Surface::Outside;
    }
    let Some(piece) = super::Piece::new(shape, 0, base, lot) else {
        return Surface::Unsupported;
    };
    match piece.height(point, profiles) {
        Some(height) => Surface::At(height),
        None if piece.covers(point) => Surface::Unsupported,
        None => Surface::Outside,
    }
}

/// Interpolate over the alternating triangles, including the outer grid
/// boundary. Curved roofs evaluate their own profile at each corner.
pub(super) fn interpolate(
    grid: &SurfaceGrid,
    coordinates: [f32; 2],
    mut vertex: impl FnMut([i32; 2]) -> Option<f32>,
) -> Option<f32> {
    let cell = [0, 1].map(|i| (coordinates[i].floor() as i32).min(grid.cells[i] - 1));
    let [u, v] = [0, 1].map(|i| coordinates[i] - cell[i] as f32);
    let mut corner = |di: i32, dj: i32| vertex([cell[0] + di, cell[1] + dj]);
    let (h00, h10, h01, h11) = (corner(0, 0)?, corner(1, 0)?, corner(0, 1)?, corner(1, 1)?);
    // The cell diagonal alternates with the parity of the cell.
    let value = if (cell[0] + cell[1]) % 2 == 0 {
        if u >= v {
            h00 + (h10 - h00) * u + (h11 - h10) * v
        } else {
            h00 + (h01 - h00) * v + (h11 - h01) * u
        }
    } else if u + v <= 1. {
        h00 + (h10 - h00) * u + (h01 - h00) * v
    } else {
        h11 + (h01 - h11) * (1. - u) + (h10 - h11) * (1. - v)
    };
    Some(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn piece(kind: u32, start: [f32; 2], end: [f32; 2]) -> RoofShape {
        RoofShape {
            kind,
            start,
            end,
            rise: 0.5,
            square_ridge_x: false,
        }
    }

    fn at(shape: RoofShape, point: [f32; 2]) -> f32 {
        match surface(shape, 3., [40.; 2], point) {
            Surface::At(height) => height,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_gable_rises_from_its_eaves_to_a_ridge_along_its_long_side() {
        // 10 × 4 m, ridge along x; with the overhang the grid runs 9.5..14.5 in z.
        let gable = piece(GABLE, [10., 10.], [20., 14.]);
        // The wall line is one step in from the overhang edge.
        assert!((at(gable, [15., 10.]) - (3. + 0.5 - 0.42)).abs() < 1e-5);
        assert!((at(gable, [15., 12.]) - (3. + 5. * 0.5 - 0.42)).abs() < 1e-5);
        assert!((at(gable, [15., 9.5]) - (3. - 0.42)).abs() < 1e-5);
        assert_eq!(surface(gable, 3., [40.; 2], [15., 16.]), Surface::Outside);
        // The across gable turns the ridge to run along z.
        let across = piece(GABLE_ACROSS, [10., 10.], [20., 14.]);
        assert!((at(across, [15., 12.]) - (3. + 11. * 0.5 - 0.42)).abs() < 1e-5);
    }

    #[test]
    fn square_gables_use_the_lot_preference_in_opposite_directions() {
        let mut gable = piece(GABLE, [10., 10.], [14., 14.]);
        for choice in [false, true] {
            gable.square_ridge_x = choice;
            let turned = RoofShape {
                kind: GABLE_ACROSS,
                ..gable
            };
            let high = 3. + 2.5 - 0.42;
            let low = 3. + 0.5 - 0.42;
            let [first, second] = if choice {
                [gable, turned]
            } else {
                [turned, gable]
            };
            assert!((at(first, [10., 12.]) - high).abs() < 1e-5);
            assert!((at(second, [10., 12.]) - low).abs() < 1e-5);
        }
    }

    #[test]
    fn a_shed_rises_away_from_its_start_without_a_high_overhang() {
        let shed = piece(SHED, [10., 10.], [20., 14.]);
        assert!((at(shed, [15., 10.]) - (3. + 0.5 - 0.42)).abs() < 1e-5);
        assert!((at(shed, [15., 14.]) - (3. + 9. * 0.5 - 0.42)).abs() < 1e-5);
        assert_eq!(surface(shed, 3., [40.; 2], [15., 14.2]), Surface::Outside);
    }

    #[test]
    fn a_half_hip_cuts_along_the_short_axis_and_keeps_the_other_two_eaves() {
        let half = piece(HALF_HIP, [10., 10.], [20., 14.]);
        // The short axis Z has no overhang at its far end. On the long
        // axis, both ends slope even along that far edge.
        assert!((at(half, [10., 14.]) - (3. + 0.5 - 0.42)).abs() < 1e-5);
        assert!((at(half, [20., 14.]) - (3. + 0.5 - 0.42)).abs() < 1e-5);
        assert!((at(half, [15., 14.]) - (3. + 4.5 - 0.42)).abs() < 1e-5);
        assert_eq!(surface(half, 3., [40.; 2], [15., 14.2]), Surface::Outside);
        let back = piece(HALF_HIP, [20., 14.], [10., 10.]);
        assert!((at(back, [15., 10.]) - (3. + 4.5 - 0.42)).abs() < 1e-5);
    }

    #[test]
    fn diagonal_across_shed_and_half_hip_follow_the_saved_direction() {
        let grid = |kind, reverse: bool| {
            let (a, b) = ([24., 18.], [12., 18.]);
            let [p, q] = if reverse { [b, a] } else { [a, b] };
            SurfaceGrid::new(piece(kind, p, q), 3., [40.; 2]).unwrap()
        };
        let first = grid(10, false);
        let across = grid(11, false);
        assert_eq!(first.cells, [28, 28]);
        assert!(first.height([14, 0]) > across.height([14, 0]));
        for kind in [12, 14] {
            // On the square the ordinary gable runs along the second
            // diagonal. The shed rises and the half hip is cut along U.
            let back = grid(kind, false);
            let forward = grid(kind, true);
            assert!((back.height([28, 14]) - 2.58).abs() < 1e-6);
            assert!((forward.height([0, 14]) - 2.58).abs() < 1e-6);
            assert!(back.height([0, 14]) > 7.);
            assert!(forward.height([28, 14]) > 7.);
        }
    }

    #[test]
    fn shallow_roofs_are_lifted_and_only_wall_bearing_shapes_count() {
        let flat = RoofShape {
            rise: 0.2,
            ..piece(GABLE, [10., 10.], [20., 14.])
        };
        assert!((at(flat, [15., 9.5]) - (3. - 0.42 + 0.3)).abs() < 1e-5);
        let hip = piece(5, [10., 10.], [20., 14.]);
        assert_eq!(surface(hip, 3., [40.; 2], [15., 12.]), Surface::Outside);
        let diagonal = piece(10, [10., 10.], [20., 14.]);
        assert!(at(diagonal, [15., 12.]) > 3.);
        assert_eq!(surface(diagonal, 3., [40.; 2], [10., 5.]), Surface::Outside);
        let pagoda = piece(18, [10., 10.], [20., 14.]);
        assert_eq!(
            surface(pagoda, 3., [40.; 2], [15., 12.]),
            Surface::Unsupported
        );
        let profiles = crate::lot_roof::Profiles::parse("[PagodaGableCurves]\na=(0,0) (1,1)", 0);
        assert!(matches!(
            surface_with_profiles(pagoda, 3., [40.;2], [15.,12.], Some(&profiles)),
            Surface::At(height) if (height - 6.33).abs() < 1e-5
        ));
    }
}
