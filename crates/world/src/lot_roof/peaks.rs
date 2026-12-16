//! Highest point of a roof piece in the frame of its lot.

use super::{
    grid::{RoofShape, SurfaceGrid, EAVE_DROP, PAGODA_OVERHANG},
    outline, Profiles,
};

/// Very small mansards are built as their untruncated counterparts. For a
/// diamond, the shorter side is the distance between two adjacent tips of
/// the outline after extending each tip by one metre.
pub fn constructed_kind(shape: RoofShape) -> u32 {
    let [x, z] = [0, 1].map(|i| (shape.end[i] - shape.start[i]).abs());
    match shape.kind {
        4 | 27 if x.min(z) < 7. => {
            if shape.kind == 4 {
                5
            } else {
                21
            }
        }
        17 | 28 if (x - z).abs() * 0.5 + 1. < 7.021_067_6 * std::f32::consts::FRAC_1_SQRT_2 => {
            if shape.kind == 17 {
                13
            } else {
                26
            }
        }
        29 | 30 if x.max(z) < 9. => {
            if shape.kind == 29 {
                22
            } else {
                9
            }
        }
        kind => kind,
    }
}

fn round_peak(shape: RoofShape, base: f32, lot: [f32; 2]) -> f32 {
    let octagon = matches!(shape.kind, 9 | 22);
    let radius = outline::round_geometry(shape, lot).radius;
    let rise = if shape.kind == 8 { 1. } else { shape.rise };
    let factor = if octagon { 1.4_f32 } else { 1. };
    (f64::from(base) + f64::from(radius) * f64::from(rise) * f64::from(factor)) as f32
}

/// Grid shared by the peak query and point projection. The catalog kind
/// selects an outline independently of the profile evaluated on that grid.
pub(super) fn grid(mut shape: RoofShape, base: f32, lot: [f32; 2]) -> Option<SurfaceGrid> {
    let kind = constructed_kind(shape);
    shape.kind = match kind {
        // Pagodas share the linear grids but supply their own rise curves.
        18 => 1,
        19 => 2,
        20 => 3,
        4 | 21 | 27 => 5,
        23 => 10,
        24 => 11,
        25 => 12,
        17 | 26 | 28 => 13,
        _ => kind,
    };
    if matches!(kind, 4 | 17 | 27 | 28) {
        shape.rise = 0.5;
    }
    if matches!(kind, 18..=21 | 27) {
        SurfaceGrid::rectangular(shape, base, lot, PAGODA_OVERHANG)
    } else {
        SurfaceGrid::new(shape, base, lot)
    }
}

pub fn height(
    shape: RoofShape,
    base: f32,
    lot: [f32; 2],
    profiles: Option<&Profiles>,
) -> Option<f32> {
    let kind = constructed_kind(shape);
    match kind {
        7..=9 | 22 => return Some(round_peak(RoofShape { kind, ..shape }, base, lot)),
        29 | 30 => return Some(base + 3.),
        _ => {}
    };
    let grid = grid(shape, base, lot)?;
    let [x, z] = grid.cells;
    let centre = [(x + 1) / 2, (z + 1) / 2];
    let half = centre[0].min(centre[1]);
    let steps = match kind {
        3 | 12 => grid.cells[1 - grid.ridge] as f32,
        4 => (half - 1).clamp(1, 7) as f32,
        17 => (half - 2).clamp(1, 8) as f32 * 1.19,
        // A half hip has its ridge cut at one edge. Its peak can lie beyond
        // the centre of the cut footprint.
        6 | 14 => centre[0].max(centre[1]).min(x.min(z)) as f32,
        18 | 19 | 23 | 24 => {
            let n = grid.cells[1 - grid.ridge] + 1;
            let sample = if matches!(kind, 19 | 24) {
                (n / 2) as f32 / ((n + 1) / 2) as f32
            } else {
                1.
            };
            n as f32 * 0.5 * profiles?.sample("PagodaGableCurves", sample)?
        }
        20 | 25 => {
            grid.cells[1 - grid.ridge] as f32 * profiles?.sample("PagodaHalfGableCurves", 1.)?
        }
        21 | 26 => {
            let steps =
                (x.min(z) + 1) as f32 * 0.5 * profiles?.sample("PagodaHippedCenterCurves", 1.)?;
            return Some(grid.elevation(steps, 0.));
        }
        27 | 28 => profiles?.mansard(centre, grid.diagonal)?,
        _ => return Some(grid.height(centre)),
    };
    Some(grid.elevation(steps, EAVE_DROP))
}
