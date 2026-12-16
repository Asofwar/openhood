//! Radial surfaces used by the edited lot and its visibility rays.
//! The first band starts at the centre; a mansard has a separate flat cap.

use super::{surface::octagon, Piece, Profiles};
use std::f32::consts::{FRAC_PI_2, FRAC_PI_8, TAU};

type Point = [f32; 3];

#[derive(Clone, Debug)]
pub struct RadialMesh {
    pub centre: [f32; 2],
    pub radius: f32,
    /// Each ring has the same number of vertices, in clockwise XZ order.
    rings: Vec<Vec<Point>>,
}

impl RadialMesh {
    /// Two inner vertices followed by the corresponding two outer
    /// vertices. In the first band both inner vertices are the centre.
    pub fn cells(&self) -> impl Iterator<Item = [Point; 4]> + '_ {
        self.rings.windows(2).flat_map(|pair| {
            let [a, b] = [&pair[0], &pair[1]];
            (0..a.len()).map(move |i| {
                let j = (i + 1) % a.len();
                [a[i], a[j], b[i], b[j]]
            })
        })
    }

    pub fn rim(&self) -> &[Point] {
        self.rings.last().map_or(&[], Vec::as_slice)
    }
}

impl Piece {
    pub fn radial_mesh(&self, profiles: Option<&Profiles>) -> Option<RadialMesh> {
        let round = self.round()?;
        let radius = round.radius;
        if !radius.is_finite() || radius <= 0. {
            return None;
        }
        let circular = matches!(self.shape.kind, 7 | 8);
        let dome = self.shape.kind == 8;
        let cap = round.cap.map(|[x, z]| x.hypot(z));
        let [long, short] = round.cap.unwrap_or([radius, radius * FRAC_PI_8.tan()]);
        let outer = cap.map_or(1., |n| radius / n);
        if !outer.is_finite() || outer < 1. || short <= 0. || long < short {
            return None;
        }
        // Sample circular eaves twice per rounded metre of circumference.
        // Subdivide each straight octagonal edge at half-cell intervals.
        let mut rim = Vec::new();
        if circular {
            let steps = ((radius * TAU + 0.5).round_ties_even() as usize)
                .max(2)
                .checked_mul(2)?;
            rim.try_reserve_exact(steps).ok()?;
            for i in 0..steps {
                let angle = -(i as f32 / steps as f32) * TAU;
                let (s, c) = angle.sin_cos();
                rim.push([radius * c, radius * s]);
            }
        } else {
            let corners = [
                [long, -short],
                [short, -long],
                [-short, -long],
                [-long, -short],
                [-long, short],
                [-short, long],
                [short, long],
                [long, short],
            ];
            for (i, a) in corners.into_iter().enumerate() {
                let b = corners[(i + 1) & 7];
                let length = (b[0] - a[0]).hypot(b[1] - a[1]) * outer;
                let steps = (length * 2.).ceil() as usize;
                rim.try_reserve_exact(steps).ok()?;
                for j in 0..steps {
                    let t = j as f32 / steps as f32;
                    rim.push([0, 1].map(|k| (a[k] + (b[k] - a[k]) * t) * outer));
                }
            }
        }
        if rim.is_empty() {
            return None;
        }
        let length = if dome {
            radius * FRAC_PI_2
        } else {
            radius - cap.unwrap_or(0.)
        };
        let steps = ((length * 2.).ceil() as usize).max(1);
        let mut rings = Vec::new();
        rings.try_reserve_exact(steps.checked_add(2)?).ok()?;
        let [x, z] = round.centre;
        let peak = self.height(round.centre, profiles)?;
        rings.push(vec![[x, peak, z]; rim.len()]);
        let start = outer.recip();
        if cap.is_some() {
            rings.push(
                rim.iter()
                    .map(|&[a, b]| [x + a * start, peak, z + b * start])
                    .collect(),
            );
        }
        for step in 1..=steps {
            let t = step as f32 / steps as f32;
            let scale = if dome {
                (t * FRAC_PI_2).sin()
            } else if cap.is_some() {
                start + (1. - start) * t
            } else {
                t
            };
            let mut ring = Vec::with_capacity(rim.len());
            for &[a, b] in &rim {
                let [u, v] = [a * scale, b * scale];
                let rise = match self.shape.kind {
                    7 => (1. - scale) * radius * self.shape.rise,
                    8 => radius * (t * FRAC_PI_2).cos().max(0.),
                    _ => {
                        let folded = [u.abs().max(v.abs()), u.abs().min(v.abs())];
                        octagon(self.shape, &round, folded, profiles)?
                    }
                };
                ring.push([x + u, self.base + rise, z + v]);
            }
            rings.push(ring);
        }
        Some(RadialMesh {
            centre: round.centre,
            radius,
            rings,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lot_roof::RoofShape;

    #[test]
    fn concentric_bands_share_edges_and_preserve_the_octagonal_cap() {
        for kind in [7, 8, 9, 30] {
            let shape = RoofShape {
                kind,
                start: [10., 10.],
                end: [22., 22.],
                rise: 0.4,
                square_ridge_x: true,
            };
            let piece = Piece::new(shape, 2, 4., [40.; 2]).unwrap();
            let mesh = piece.radial_mesh(None).unwrap();
            assert!(mesh.rim().len() >= 8);
            let [a, b, c, d] = mesh.cells().next().unwrap();
            assert_eq!(a, b);
            assert!(a[1] >= c[1] && c != d);
            if kind == 30 {
                assert_eq!((a[1], c[1], d[1]), (7., 7., 7.));
            }
            assert!(mesh.rim().iter().all(|p| (p[1] - 4.).abs() < 1e-4));
            let sign = (c[2] - a[2]) * (d[0] - a[0]) - (c[0] - a[0]) * (d[2] - a[2]);
            assert!(sign > 0.);
        }
    }
}
