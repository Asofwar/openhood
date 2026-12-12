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

#![cfg_attr(not(native_stubs), allow(dead_code))]

/// Spacing of the surface grid.
const STEP: f32 = 0.5;
/// Overhang of the rectangular roof kinds past the outline.
const OVERHANG: f32 = 0.5;
/// How far the eave edge sits under the zero step count.
const EAVE_DROP: f32 = 0.42;
/// Rise per step below which shallow roofs are lifted to a full step.
const SHALLOW: f32 = 0.499;

/// Roof kinds with a rectangular surface grid.
const GABLE: u32 = 1;
const GABLE_ACROSS: u32 = 2;
const SHED: u32 = 3;
const HALF_HIP: u32 = 6;
/// Overhang of the diagonal roof kinds.
const DIAGONAL_OVERHANG: f32 = 1.;
/// Overhang of the pagoda roof kinds.
const PAGODA_OVERHANG: f32 = 1.5;
const PAGODA_KINDS: [u32; 4] = [18, 19, 20, 25];
/// Kinds the under-roof walls test; others never cover a wall.
const UNDER_ROOF_KINDS: [u32; 14] = [1, 2, 3, 6, 10, 11, 12, 14, 18, 19, 20, 23, 24, 25];

/// One saved roof piece with its catalog roof kind.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct RoofShape {
    pub(crate) kind: u32,
    pub(crate) start: [f32; 2],
    pub(crate) end: [f32; 2],
    /// Rise per half-metre step (0.5 is 45°).
    pub(crate) rise: f32,
}

/// The surface of a piece over a point.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Surface {
    /// The piece does not cover the point, or walls ignore its kind.
    Outside,
    At(f32),
    /// The kind covers walls but its surface is not modelled (diagonal and
    /// pagoda roofs).
    Unsupported,
}

/// Height of the piece's surface over `point` in the lot frame. `base` is
/// the floor of the piece's level at its start corner and `lot` the lot's
/// size in metres, which clips the overhang.
pub(crate) fn surface(shape: RoofShape, base: f32, lot: [f32; 2], point: [f32; 2]) -> Surface {
    if !UNDER_ROOF_KINDS.contains(&shape.kind) {
        return Surface::Outside;
    }
    if !matches!(shape.kind, GABLE | GABLE_ACROSS | SHED | HALF_HIP) {
        // Only a point within the piece's outline and widest overhang can
        // lie under it.
        let reach = if PAGODA_KINDS.contains(&shape.kind) {
            PAGODA_OVERHANG
        } else {
            DIAGONAL_OVERHANG
        };
        let near = (0..2).all(|axis| {
            let (a, b) = (shape.start[axis], shape.end[axis]);
            a.min(b) - reach <= point[axis] && point[axis] <= a.max(b) + reach
        });
        return if near {
            Surface::Unsupported
        } else {
            Surface::Outside
        };
    }
    let [dx, dz] = [shape.end[0] - shape.start[0], shape.end[1] - shape.start[1]];
    // The ridge (or the eave line of a shed) runs along x when the piece is
    // longer in x; the across gable turns it.
    let ridge_x = if shape.kind == GABLE_ACROSS {
        dz.abs() > dx.abs()
    } else {
        dx.abs() > dz.abs()
    };
    let (ridge, across) = if ridge_x { (0, 1) } else { (1, 0) };
    let low = [0, 1].map(|axis| shape.start[axis].min(shape.end[axis]));
    let high = [0, 1].map(|axis| shape.start[axis].max(shape.end[axis]));
    // Overhang on the low and high side of each axis.
    let mut overhang = [[OVERHANG; 2]; 2];
    match shape.kind {
        // No overhang on the high side of a shed: its eave is at the start.
        SHED => {
            let high_side = usize::from(shape.start[across] <= shape.end[across]);
            overhang[across][high_side] = 0.;
        }
        // The gable end of a half hip, away from the start, has none.
        HALF_HIP => {
            let gable_side = usize::from(shape.start[ridge] <= shape.end[ridge]);
            overhang[ridge][gable_side] = 0.;
        }
        _ => {}
    }
    let from = [0, 1].map(|axis| (low[axis] - overhang[axis][0]).max(0.));
    let to = [0, 1].map(|axis| (high[axis] + overhang[axis][1]).min(lot[axis]));
    if (0..2).any(|axis| !(from[axis] <= point[axis] && point[axis] <= to[axis])) {
        return Surface::Outside;
    }
    let counts = [0, 1].map(|axis| ((to[axis] - from[axis]) / STEP).round() as i32 + 1);
    let steps = |index: [i32; 2]| -> f32 {
        let (a, b) = (index[ridge], index[across]);
        let (along, wide) = (counts[ridge], counts[across]);
        let eaves = b.min(wide - 1 - b);
        let value = match shape.kind {
            SHED => {
                if shape.start[across] <= shape.end[across] {
                    b
                } else {
                    wide - 1 - b
                }
            }
            HALF_HIP => {
                let hip = if shape.start[ridge] <= shape.end[ridge] {
                    a
                } else {
                    along - 1 - a
                };
                eaves.min(hip)
            }
            _ => eaves,
        };
        value as f32
    };
    let extra = if shape.rise < SHALLOW {
        0.5 - shape.rise
    } else {
        0.
    };
    let height = |index: [i32; 2]| steps(index) * shape.rise - EAVE_DROP + base + extra;
    let cell = [0, 1].map(|axis| {
        let at = (point[axis] - from[axis]) / STEP;
        (at.floor() as i32).clamp(0, (counts[axis] - 2).max(0))
    });
    let [u, v] = [0, 1].map(|axis| (point[axis] - from[axis]) / STEP - cell[axis] as f32);
    let corner = |di: i32, dj: i32| height([cell[0] + di, cell[1] + dj]);
    let (h00, h10, h01, h11) = (corner(0, 0), corner(1, 0), corner(0, 1), corner(1, 1));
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
    Surface::At(value)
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
    fn a_shed_rises_away_from_its_start_without_a_high_overhang() {
        let shed = piece(SHED, [10., 10.], [20., 14.]);
        assert!((at(shed, [15., 10.]) - (3. + 0.5 - 0.42)).abs() < 1e-5);
        assert!((at(shed, [15., 14.]) - (3. + 9. * 0.5 - 0.42)).abs() < 1e-5);
        assert_eq!(surface(shed, 3., [40.; 2], [15., 14.2]), Surface::Outside);
    }

    #[test]
    fn a_half_hip_slopes_at_its_start_end_and_stops_at_its_gable() {
        let half = piece(HALF_HIP, [10., 10.], [20., 14.]);
        // Near the start end the hip pulls the surface down.
        assert!((at(half, [10., 12.]) - (3. + 0.5 - 0.42)).abs() < 1e-5);
        // At the gable end the ridge runs to the edge.
        assert!((at(half, [20., 12.]) - (3. + 2.5 - 0.42)).abs() < 1e-5);
        assert_eq!(surface(half, 3., [40.; 2], [20.2, 12.]), Surface::Outside);
    }

    #[test]
    fn shallow_roofs_are_lifted_and_other_kinds_are_ignored_or_unsupported() {
        let flat = RoofShape {
            rise: 0.2,
            ..piece(GABLE, [10., 10.], [20., 14.])
        };
        assert!((at(flat, [15., 9.5]) - (3. - 0.42 + 0.3)).abs() < 1e-5);
        let hip = piece(5, [10., 10.], [20., 14.]);
        assert_eq!(surface(hip, 3., [40.; 2], [15., 12.]), Surface::Outside);
        let diagonal = piece(10, [10., 10.], [20., 14.]);
        assert_eq!(
            surface(diagonal, 3., [40.; 2], [15., 12.]),
            Surface::Unsupported
        );
    }
}
