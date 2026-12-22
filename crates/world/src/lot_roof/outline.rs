//! Exact horizontal footprints, including eaves and clipped radial shapes.

use super::grid::{RoofShape, SurfaceGrid, PAGODA_OVERHANG};
use crate::lot_lighting::roof_order;

type Point = [f32; 2];

pub fn contains(mut shape: RoofShape, lot: Point, point: Point, eaves: bool) -> bool {
    let kind = shape.kind;
    match kind {
        1..=6 | 18..=21 | 27 => {
            shape.kind = match kind {
                1 | 18 => 1,
                2 | 19 => 2,
                3 | 20 => 3,
                6 => 6,
                _ => 5,
            };
            let reach = if kind >= 18 { PAGODA_OVERHANG } else { 0.5 };
            let Some(grid) = SurfaceGrid::rectangular(shape, 0., lot, reach) else {
                return false;
            };
            (0..2).all(|axis| {
                let a = shape.start[axis];
                let b = shape.end[axis];
                let low = grid.origin[axis];
                let high = low + grid.cells[axis] as f32 * grid.step[axis];
                (low..=high).contains(&point[axis])
                    && (eaves || (a.min(b)..=a.max(b)).contains(&point[axis]))
            })
        }
        10..=14 | 17 | 23..=26 | 28 => diagonal(shape, point, eaves),
        7..=9 | 22 | 29 | 30 => round(shape, lot, point),
        // The roof manager does not construct other catalog kinds.
        _ => false,
    }
}

/// Whether the piece keeps rain and snow off the point: its outline
/// without eaves. A round piece uses an octagon of whole tiles instead of
/// its rim, an odd number of tiles wide around the middle of a tile. A
/// mansard with a flat top measures its longer side, the others their x.
pub fn shelters(shape: RoofShape, lot: Point, point: Point) -> bool {
    if !matches!(shape.kind, 7..=9 | 22 | 29 | 30) {
        return contains(shape, lot, point, false);
    }
    let round = round_geometry(shape, lot);
    let centre = round
        .centre
        .map(|v| if v.fract() == 0. { v + 0.5 } else { v });
    let [lo, hi] = round_bounds(shape, lot);
    let [x, z] = [0, 1].map(|i| hi[i] - lo[i]);
    let width = match (shape.kind, round.cap) {
        (7 | 8, _) => x - 1.,
        (_, Some(_)) => x.max(z),
        _ => x,
    };
    let across = f64::from(std::f32::consts::SQRT_2) * f64::from(width);
    let mut tiles = across.floor();
    if tiles % 2. == 0. {
        tiles -= 1.;
    }
    let long = (tiles * 0.5) as f32;
    let short = long - (tiles / 3.).floor() as f32;
    let local = [0, 1].map(|i| point[i] - centre[i]);
    fan(long, short, local, None)
}

fn side(a: Point, b: Point, p: Point) -> f32 {
    (b[0] - a[0]) * (p[1] - a[1]) - (b[1] - a[1]) * (p[0] - a[0])
}

/// Diagonal pieces use two diamonds. The expanded left tip has an
/// inward centimetre bias, while the three other tips point outwards.
fn diagonal(shape: RoofShape, point: Point, eaves: bool) -> bool {
    diamond(shape, point, 1., 0.01) && (eaves || diamond(shape, point, 0., 0.01))
}

/// The expanded outline of a diagonal piece without the tolerance.
pub(super) fn exact_diagonal(shape: RoofShape, point: Point) -> bool {
    diamond(shape, point, 1., 0.)
}

fn diamond(shape: RoofShape, point: Point, reach: f32, margin: f32) -> bool {
    let ([x, z], [u, v]) = roof_order(shape.start, shape.end);
    let a = [(x + z + u - v) * 0.5, (x + z - u + v) * 0.5];
    let b = [(x - z + u + v) * 0.5, (z - x + u + v) * 0.5];
    let [left, top, right, bottom] = if v - z > u - x {
        [a, [x, z], b, [u, v]]
    } else {
        [[x, z], a, [u, v], b]
    };
    let left = [
        left[0] - reach + if reach == 0. { -margin } else { margin },
        left[1],
    ];
    let right = [right[0] + reach + margin, right[1]];
    let top = [top[0], top[1] - reach - margin];
    let bottom = [bottom[0], bottom[1] + reach + margin];
    if side(left, right, point) < 0. {
        side(left, top, point) >= 0. && side(top, right, point) >= 0.
    } else {
        side(right, bottom, point) >= 0. && side(bottom, left, point) >= 0.
    }
}

fn length([x, z]: Point) -> f64 {
    (f64::from(x).powi(2) + f64::from(z).powi(2)).sqrt()
}

/// A regular or truncated octagonal piece is tested as a fan of
/// triangles around the centre. Edge tolerance applies to each cross
/// product, including the two radial edges.
fn fan(long: f32, short: f32, point: Point, radial: Option<f32>) -> bool {
    let vertices = [
        [short, -long],
        [long, -short],
        [long, short],
        [short, long],
        [-short, long],
        [-long, short],
        [-long, -short],
        [-short, -long],
    ];
    let vertices = vertices.map(|v| match radial {
        None => v,
        Some(radius) => {
            let scale = length(v).recip() as f32;
            v.map(|x| x * scale * radius)
        }
    });
    let inside = |a, b| side(a, b, point) > -0.001;
    (0..8).any(|i| {
        let a = vertices[i];
        let b = vertices[(i + 1) % 8];
        inside([0.; 2], a) && inside(a, b) && inside(b, [0.; 2])
    })
}

/// Shared outline of a conical, domed or eight-sided roof. A mansard
/// stores the half axes of the truncated top separately from the rim.
#[derive(Clone, Copy, Debug)]
pub(super) struct Round {
    pub(super) centre: Point,
    pub(super) radius: f32,
    pub(super) cap: Option<Point>,
}

/// The authored rectangle with its eaves, cut at the lot.
fn round_bounds(shape: RoofShape, lot: Point) -> [Point; 2] {
    let reach = if matches!(shape.kind, 22 | 29) {
        PAGODA_OVERHANG
    } else {
        0.5
    };
    [
        [0, 1].map(|i| (shape.start[i].min(shape.end[i]) - reach).max(0.)),
        [0, 1].map(|i| (shape.start[i].max(shape.end[i]) + reach).min(lot[i])),
    ]
}

pub(super) fn round_geometry(shape: RoofShape, lot: Point) -> Round {
    let mansard = matches!(shape.kind, 29 | 30)
        && (0..2).any(|i| (shape.start[i] - shape.end[i]).abs() >= 9.);
    let [lo, hi] = round_bounds(shape, lot);
    let size = [0, 1].map(|i| hi[i] - lo[i]);
    if mansard {
        let width = size[0].max(size[1]);
        let shift = if width % 2. == 0. { 0.5 } else { 0. };
        let centre = lo.map(|x| (x + width * 0.5).floor() + shift);
        let span = width - if shape.kind == 29 { 9. } else { 7. };
        let long = span * 0.5;
        let short = long - (span * (1. / 3.)).floor();
        let radius = (length([width; 2]) * 0.5) as f32;
        return Round {
            centre,
            radius,
            cap: Some([long, short]),
        };
    }
    let circle = matches!(shape.kind, 7 | 8);
    let mut radius = (length(size) * 0.5) as f32;
    let centre = [0, 1].map(|i| {
        let centre = if circle {
            (shape.start[i] + shape.end[i]) * 0.5
        } else {
            (lo[i] + hi[i]) * 0.5
        };
        radius = radius.min(centre).min(lot[i] - centre);
        centre
    });
    Round {
        centre,
        radius,
        cap: None,
    }
}

fn round(shape: RoofShape, lot: Point, point: Point) -> bool {
    let Round {
        centre,
        radius,
        cap,
    } = round_geometry(shape, lot);
    let local = [0, 1].map(|i| point[i] - centre[i]);
    if let Some([long, short]) = cap {
        fan(long, short, local, None) || fan(long, short, local, Some(radius))
    } else if matches!(shape.kind, 7 | 8) {
        local[0].powi(2) + local[1].powi(2) <= radius * radius
    } else {
        let side = (std::f64::consts::FRAC_PI_8.tan() * f64::from(radius)) as f32;
        fan(radius, side, local, None)
    }
}
