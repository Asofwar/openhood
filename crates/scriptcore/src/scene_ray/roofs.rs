//! Scene geometry included in route visibility rays. The sound focus still
//! uses only the walls, floors and terrain selected by the mixer.

use super::{clip, grid_cells, triangle_hit, Ray};
use crate::roof_surface::RoofShape;
use oh_world::lot_roof::{Piece, Profiles, RadialMesh};
use std::sync::OnceLock;

#[derive(Clone, Debug)]
pub(crate) struct Roof {
    pub(crate) id: u32,
    pub(crate) level: i32,
    pub(crate) shape: RoofShape,
    pub(crate) base: Option<f32>,
    pub(crate) profiles: Option<Profiles>,
    pub(crate) radial: OnceLock<Option<RadialMesh>>,
}

pub(crate) struct RoofHits {
    pub(crate) hit: Option<(f32, u64)>,
    /// First possible hit on an unknown surface. A closer known object
    /// shields it, even when that object belongs to another lot.
    pub(crate) uncertain: f32,
}

/// How far below its base an unresolved piece is taken to reach. OpenHood's
/// bound: resolved eaves sit [`oh_world::lot_roof::EAVE_DROP`] under the
/// base; the margin covers longer overhangs.
const UNRESOLVED_DROP: f32 = 1.;

/// `eaves_only` marks a ray that stays away from the lot's walls, where
/// only overhangs reach: an unresolved piece then counts only if the ray
/// rises to [`UNRESOLVED_DROP`] under its base over the piece's square.
pub(crate) fn intersections(
    ray: Ray,
    frame: ([f32; 3], f32),
    lot: [u32; 2],
    pieces: &[Roof],
    top: i32,
    eaves_only: bool,
) -> RoofHits {
    let mut ray = ray.in_frame(frame);
    let mut hits = RoofHits {
        hit: None,
        uncertain: f32::INFINITY,
    };
    for roof in pieces {
        if roof.level >= top {
            continue;
        }
        let Some(hit) = roof
            .base
            .and_then(|h| Piece::new(roof.shape, roof.level, h, lot.map(|v| v as f32)))
            .and_then(|piece| surface_hit(ray, &piece, roof))
        else {
            // A diagonal piece can extend past either of the saved
            // corners. Use the bounding square with the widest overhang.
            let shape = roof.shape;
            let span = [0, 1].map(|i| (shape.end[i] - shape.start[i]).abs());
            let radius = span[0].max(span[1]) * 0.5 + 1.5;
            let start =
                [0, 1].map(|i| ray.origin[2 * i] - (shape.start[i] + shape.end[i]) * 0.5 + radius);
            let step = [ray.direction[0], ray.direction[2]];
            if let Some((entry, exit)) = clip(start, step, ray.length, [2. * radius; 2]) {
                let highest = ray.at(entry)[1].max(ray.at(exit)[1]);
                let below = roof
                    .base
                    .is_some_and(|base| eaves_only && highest < base - UNRESOLVED_DROP);
                if !below {
                    hits.uncertain = hits.uncertain.min(entry);
                }
            }
            continue;
        };
        if let Some(t) = hit {
            hits.hit = Some((t, i64::from(roof.id as i32) as u64));
            ray.length = t;
        }
    }
    hits
}

/// None means the geometry could not be resolved. A resolved surface
/// outside the ray has no intersection and does not create uncertainty.
fn surface_hit(mut ray: Ray, piece: &Piece, roof: &Roof) -> Option<Option<f32>> {
    let profiles = roof.profiles.as_ref();
    let Some(grid) = piece.grid() else {
        let mesh = roof
            .radial
            .get_or_init(|| piece.radial_mesh(profiles))
            .as_ref()?;
        return Some(radial_hit(ray, mesh));
    };
    let [x, z] = grid.origin;
    let yaw = if grid.diagonal {
        -std::f32::consts::FRAC_PI_4
    } else {
        0.
    };
    ray = ray.in_frame(([x, 0., z], yaw));
    let start = [0, 1].map(|i| ray.origin[2 * i] / grid.step[i]);
    let step = [0, 1].map(|i| ray.direction[2 * i] / grid.step[i]);
    let vertex = |x: i32, z: i32| {
        Some([
            x as f32 * grid.step[0],
            piece.vertex_height([x, z], profiles)?,
            z as f32 * grid.step[1],
        ])
    };
    for [x, z] in grid_cells(start, step, ray.length, grid.cells) {
        let a = vertex(x, z)?;
        let b = vertex(x + 1, z)?;
        let c = vertex(x, z + 1)?;
        let d = vertex(x + 1, z + 1)?;
        let faces = if ((x ^ z) & 1 == 0) == grid.even {
            [[a, d, b], [a, c, d]]
        } else {
            [[a, c, b], [b, c, d]]
        };
        if let Some(t) = faces
            .into_iter()
            .filter_map(|face| triangle_hit(ray, face))
            .filter(|&t| t > 0. && t < ray.length)
            .min_by(f32::total_cmp)
        {
            return Some(Some(t));
        }
    }
    Some(None)
}

fn radial_hit(ray: Ray, surface: &RadialMesh) -> Option<f32> {
    let start = [0, 1].map(|i| ray.origin[i * 2] - surface.centre[i] + surface.radius);
    let step = [ray.direction[0], ray.direction[2]];
    let (first, last) = clip(start, step, ray.length, [2. * surface.radius; 2])?;
    let limits = [0, 2].map(|i| {
        let a = ray.origin[i] + first * ray.direction[i];
        let b = ray.origin[i] + last * ray.direction[i];
        (a.min(b), a.max(b))
    });
    surface
        .cells()
        .filter(|cell| {
            // Cull complete bands away from the visible segment before
            // testing the two triangles, particularly on steep dome rays.
            [0, 1].into_iter().all(|axis| {
                let (min, max) = limits[axis];
                !cell.iter().all(|p| p[axis * 2] < min) && !cell.iter().all(|p| p[axis * 2] > max)
            })
        })
        .flat_map(|[a, b, c, d]| [[a, c, d], [a, d, b]])
        .filter_map(|face| triangle_hit(ray, face))
        .filter(|&t| t > 0. && t < ray.length)
        .min_by(f32::total_cmp)
}

#[cfg(test)]
mod tests {
    use super::*;

    const FRAME: ([f32; 3], f32) = ([0.; 3], 0.);

    fn roof(kind: u32) -> Roof {
        Roof {
            id: 19,
            level: 1,
            base: Some(3.),
            profiles: None,
            radial: OnceLock::new(),
            shape: RoofShape {
                kind,
                start: [10., 10.],
                end: [20., 14.],
                rise: 0.5,
                square_ridge_x: true,
            },
        }
    }

    fn down(x: f32, z: f32) -> Ray {
        Ray {
            origin: [x, 20., z],
            direction: [0., -1., 0.],
            length: 40.,
        }
    }

    fn height(piece: &Roof, x: f32, z: f32) -> f32 {
        let ray = down(x, z);
        let (t, id) = intersections(ray, FRAME, [40, 40], std::slice::from_ref(piece), 2, false)
            .hit
            .unwrap();
        assert_eq!(id, 19);
        ray.at(t)[1]
    }

    #[test]
    fn a_roof_occupies_the_next_display_level_and_uses_its_signed_id() {
        let high = Roof {
            id: 0x8000_0011,
            level: 2,
            base: Some(6.),
            ..roof(1)
        };
        let roofs = [roof(1), high.clone()];
        let cast = |top| intersections(down(15., 12.), FRAME, [40, 40], &roofs, top, false);
        assert!(cast(1).hit.is_none());
        assert_eq!(cast(2).hit.unwrap().1, 19);
        assert_eq!(cast(3).hit.unwrap().1, 0xffff_ffff_8000_0011);
        let reverse = intersections(down(15., 12.), FRAME, [40, 40], &[high, roof(1)], 3, false);
        assert_eq!(reverse.hit, cast(3).hit);
    }

    #[test]
    fn hip_and_gable_use_different_heights_at_the_short_eave() {
        assert!((height(&roof(5), 10., 12.) - 3.08).abs() < 1e-5);
        assert!((height(&roof(1), 10., 12.) - 5.08).abs() < 1e-5);
        // A cell at the low corner has one raised vertex. The split
        // through that vertex must also pass through the centre.
        assert!((height(&roof(5), 9.75, 9.75) - 2.83).abs() < 1e-5);
        let mut offset = roof(5);
        offset.shape.start[0] += 0.5;
        assert!((height(&offset, 10.25, 9.75) - 2.58).abs() < 1e-5);
    }

    #[test]
    fn oblique_rays_follow_the_lot_rotation_and_stop_at_the_first_slope() {
        let frame = ([50., 4., 40.], std::f32::consts::FRAC_PI_2);
        let mut ray = Ray {
            origin: [58., 8.08, 25.],
            direction: [1., 0., 0.],
            length: 12.,
        };
        let cast = |r| intersections(r, frame, [40, 40], &[roof(1)], 2, false);
        let (t, _) = cast(ray).hit.unwrap();
        assert!((t - 3.).abs() < 1e-5);
        ray.length = 2.99;
        assert!(cast(ray).hit.is_none());
    }

    #[test]
    fn diagonal_roofs_use_the_rotated_grid_and_have_four_exposed_corners() {
        let mut hip = roof(13);
        hip.shape.start = [24., 18.];
        hip.shape.end = [12., 18.];
        let mut gable = hip.clone();
        gable.shape.kind = 10;
        for piece in [&hip, &gable] {
            assert!(intersections(
                down(13., 13.),
                FRAME,
                [40, 40],
                std::slice::from_ref(piece),
                2,
                false,
            )
            .hit
            .is_none());
            assert!((height(piece, 18., 11.) - 2.58).abs() < 1e-5);
            // Four cells per metre along each projection, giving 14
            // steps at the ridge before the collision contour adjustment.
            let peak = 2.58 + 14. * 0.5 * std::f32::consts::FRAC_1_SQRT_2;
            assert!((height(piece, 18., 18.) - peak).abs() < 0.01);
        }
        assert!(height(&gable, 15., 15.) > height(&hip, 15., 15.) + 3.);
        hip.shape.start = [18., 12.];
        hip.shape.end = [18., 24.];
        assert!((height(&hip, 18., 11.) - 2.58).abs() < 1e-5);
    }

    #[test]
    fn rays_reach_mansard_plateaus_and_the_active_curve_of_a_pagoda() {
        let mut mansard = roof(4);
        mansard.shape.end = [20., 20.];
        assert!((height(&mansard, 15., 15.) - 6.08).abs() < 1e-5);
        let mut pagoda = roof(18);
        let profiles = Profiles::parse("[PagodaGableCurves]\na=(0,0) (1,1)\nb=(0,0) (1,0.5)", 0);
        pagoda.profiles = Some(profiles.clone());
        assert!((height(&pagoda, 15., 12.) - 6.33).abs() < 1e-5);
        pagoda.profiles = Some(profiles.select(1));
        assert!((height(&pagoda, 15., 12.) - 4.455).abs() < 1e-5);
    }

    #[test]
    fn the_round_surface_is_cached_and_a_ray_through_a_corner_misses() {
        for kind in [7, 8, 9, 30] {
            let mut round = roof(kind);
            round.shape.end = [22., 22.];
            let y = height(&round, 16., 16.);
            let expected = oh_world::lot_roof::height(round.shape, 3., [40.; 2], None).unwrap();
            assert!((y - expected).abs() < 1e-4);
            let cast = intersections(
                down(8., 8.),
                FRAME,
                [40, 40],
                std::slice::from_ref(&round),
                2,
                false,
            );
            assert!(cast.hit.is_none() && cast.uncertain.is_infinite());
            assert!(round.radial.get().is_some());
        }
    }

    #[test]
    fn only_a_visible_unresolved_piece_in_reach_is_uncertain() {
        let unknown = roof(18);
        let cast = |ray, top| {
            intersections(
                ray,
                FRAME,
                [40, 40],
                std::slice::from_ref(&unknown),
                top,
                false,
            )
        };
        assert!(cast(down(15., 12.), 1).uncertain.is_infinite());
        assert!(cast(down(1., 1.), 2).uncertain.is_infinite());
        assert_eq!(cast(down(15., 12.), 2).uncertain, 0.);
    }

    #[test]
    fn past_the_walls_an_unresolved_piece_counts_only_up_at_its_eaves() {
        // Kind 18 does not resolve; its base is 3 m in the lot frame.
        let unknown = roof(18);
        let level = |y: f32| Ray {
            origin: [0., y, 12.],
            direction: [1., 0., 0.],
            length: 40.,
        };
        let cast = |ray, eaves_only| {
            intersections(
                ray,
                FRAME,
                [40, 40],
                std::slice::from_ref(&unknown),
                2,
                eaves_only,
            )
            .uncertain
        };
        // A Sim's eyes on the sidewalk pass under the overhang.
        assert!(cast(level(1.69), true).is_infinite());
        assert!(cast(level(1.69), false).is_finite());
        assert!(cast(level(2.5), true).is_finite());
        let mut baseless = roof(18);
        baseless.base = None;
        let baseless = intersections(
            level(1.69),
            FRAME,
            [40, 40],
            std::slice::from_ref(&baseless),
            2,
            true,
        );
        assert!(baseless.uncertain.is_finite());
    }
}
