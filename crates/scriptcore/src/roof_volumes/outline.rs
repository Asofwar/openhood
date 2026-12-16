//! Horizontal coverage tests for the saved roof manager.

use crate::roof_surface::{RoofShape, SurfaceGrid, PAGODA_OVERHANG};
use oh_world::lot_lighting::roof_order;

#[cfg(native_stubs)]
use {
    super::{read_style, saved_resource},
    anyhow::{Context, Result},
    oh_dbpf::{Package, Tgi},
    oh_formats::{lot, types},
    std::collections::{BTreeMap, HashMap},
};

#[cfg(test)]
mod tests;

/// Read the roof manager once for a vertical query. Resolve a product
/// only if the scan reaches a piece that needs it.
#[cfg(native_stubs)]
pub(crate) struct Roofs<'a> {
    package: &'a Package,
    id: u64,
    lot: Point,
    roof: Option<lot::Roof>,
    keys: Option<BTreeMap<u16, Tgi>>,
    styles: HashMap<u16, u32>,
}

#[cfg(native_stubs)]
impl<'a> Roofs<'a> {
    pub(crate) fn read(package: &'a Package, id: u64, size: [u32; 2]) -> Result<Self> {
        let key = Tgi {
            type_id: types::LOT_ROOF,
            group: 0,
            instance: id,
        };
        let roof = saved_resource(package, key)?
            .map(|bytes| lot::parse_roof(&bytes))
            .transpose()?;
        Ok(Self {
            package,
            id,
            lot: size.map(|n| n as f32),
            roof,
            keys: None,
            styles: HashMap::new(),
        })
    }

    pub(crate) fn covers(&mut self, point: Point, level: i32, eaves: bool) -> Result<bool> {
        let Some(roof) = self.roof.as_ref().filter(|_| level >= 0) else {
            return Ok(false);
        };
        for piece in roof.pieces.iter().filter(|p| p.floors[0] == level) {
            let kind = match self.styles.entry(piece.shape_ref) {
                std::collections::hash_map::Entry::Occupied(value) => *value.get(),
                std::collections::hash_map::Entry::Vacant(slot) => {
                    let kind = style_kind(self.package, self.id, &mut self.keys, piece.shape_ref)?;
                    *slot.insert(kind)
                }
            };
            let shape = RoofShape {
                kind,
                start: piece.start,
                end: piece.end,
                square_ridge_x: roof.square_ridge_x,
                rise: piece.height,
            };
            if contains(shape, self.lot, point, eaves) {
                return Ok(true);
            }
        }
        Ok(false)
    }
}

#[cfg(native_stubs)]
fn style_kind(
    package: &Package,
    id: u64,
    keys: &mut Option<BTreeMap<u16, Tgi>>,
    ordinal: u16,
) -> Result<u32> {
    let keys = match keys {
        Some(table) => table,
        None => {
            let key = Tgi {
                type_id: types::LOT_KEYS,
                group: 0,
                instance: id,
            };
            let bytes = saved_resource(package, key)?.context("missing roof keys")?;
            keys.insert(lot::parse_key_table(&bytes)?.keys)
        }
    };
    let key = keys
        .get(&ordinal)
        .filter(|key| key.type_id == types::ROOF_STYLE)
        .context("missing roof style key")?;
    let (kind, _) = read_style(package, *key)?.context("missing roof style")?;
    Ok(kind)
}

type Point = [f32; 2];

pub(crate) fn contains(mut shape: RoofShape, lot: Point, point: Point, eaves: bool) -> bool {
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

fn side(a: Point, b: Point, p: Point) -> f32 {
    (b[0] - a[0]) * (p[1] - a[1]) - (b[1] - a[1]) * (p[0] - a[0])
}

/// Diagonal pieces use two diamonds. The expanded left tip has an
/// inward centimetre bias, while the three other tips point outwards.
fn diagonal(shape: RoofShape, point: Point, eaves: bool) -> bool {
    let ([x, z], [u, v]) = roof_order(shape.start, shape.end);
    let a = [(x + z + u - v) * 0.5, (x + z - u + v) * 0.5];
    let b = [(x - z + u + v) * 0.5, (z - x + u + v) * 0.5];
    let [left, top, right, bottom] = if v - z > u - x {
        [a, [x, z], b, [u, v]]
    } else {
        [[x, z], a, [u, v], b]
    };
    let inside = |reach: f32| {
        let left = [
            left[0] - reach + if reach == 0. { -0.01 } else { 0.01 },
            left[1],
        ];
        let right = [right[0] + reach + 0.01, right[1]];
        let top = [top[0], top[1] - reach - 0.01];
        let bottom = [bottom[0], bottom[1] + reach + 0.01];
        if side(left, right, point) < 0. {
            side(left, top, point) >= 0. && side(top, right, point) >= 0.
        } else {
            side(right, bottom, point) >= 0. && side(bottom, left, point) >= 0.
        }
    };
    inside(1.) && (eaves || inside(0.))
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

fn round(shape: RoofShape, lot: Point, point: Point) -> bool {
    let mansard = matches!(shape.kind, 29 | 30)
        && (0..2).any(|i| (shape.start[i] - shape.end[i]).abs() >= 9.);
    let reach = if matches!(shape.kind, 22 | 29) {
        PAGODA_OVERHANG
    } else {
        0.5
    };
    let lo = [0, 1].map(|i| (shape.start[i].min(shape.end[i]) - reach).max(0.));
    let hi = [0, 1].map(|i| (shape.start[i].max(shape.end[i]) + reach).min(lot[i]));
    let size = [0, 1].map(|i| hi[i] - lo[i]);
    if mansard {
        let width = size[0].max(size[1]);
        let shift = if width % 2. == 0. { 0.5 } else { 0. };
        let local = [0, 1].map(|i| point[i] - ((lo[i] + width * 0.5).floor() + shift));
        let span = width - if shape.kind == 29 { 9. } else { 7. };
        let long = span * 0.5;
        let short = long - (span * (1. / 3.)).floor();
        let radius = (length([width; 2]) * 0.5) as f32;
        return fan(long, short, local, None) || fan(long, short, local, Some(radius));
    }
    let circle = matches!(shape.kind, 7 | 8);
    let mut radius = (length(size) * 0.5) as f32;
    let local = [0, 1].map(|i| {
        let centre = if circle {
            (shape.start[i] + shape.end[i]) * 0.5
        } else {
            (lo[i] + hi[i]) * 0.5
        };
        radius = radius.min(centre).min(lot[i] - centre);
        point[i] - centre
    });
    if circle {
        local[0].powi(2) + local[1].powi(2) <= radius * radius
    } else {
        let side = (std::f64::consts::FRAC_PI_8.tan() * f64::from(radius)) as f32;
        fan(radius, side, local, None)
    }
}
