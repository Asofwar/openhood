//! First-pass exterior wall ray samples in lot-local X/Z coordinates.

use glam::Vec2;
use oh_formats::lot::{room_grid::RoomGrid, HeightGrid};

/// Returns solver+98 in lot-local coordinates (its +D4 origin cancels when
/// the sample heights and hit heights both use the lot-local frame).
/// 6A59A0 scans allocated lighting tiles. Room labels other than zero and
/// registered partition tiles allocate through 6A4300. An unknown tile may
/// only affect the result if its elevation is below every proven tile.
pub(super) fn get_base_height(
    grid: &RoomGrid<'_>,
    heights: &HeightGrid<'_>,
    layer: u32,
    known_registered_cells: impl IntoIterator<Item = [i32; 2]>,
) -> Option<f32> {
    if layer >= grid.levels
        || layer >= heights.levels
        || (0..2).any(|i| heights.size[i] < grid.size[i])
    {
        return None;
    }
    let mut lower_bound = 100_000.0_f32;
    let mut known = 100_000.0_f32;
    for x in 0..grid.size[0] {
        for z in 0..grid.size[1] {
            let h = heights.sample(layer, x, z)?;
            lower_bound = lower_bound.min(h);
            if grid.cell(layer, x, z)?.iter().any(|&id| id != 0) {
                known = known.min(h);
            }
        }
    }
    for [x, z] in known_registered_cells {
        let x = u32::try_from(x).ok()?;
        let z = u32::try_from(z).ok()?;
        if x >= grid.size[0] || z >= grid.size[1] {
            return None;
        }
        known = known.min(heights.sample(layer, x, z)?);
    }
    (known == lower_bound).then_some(known)
}

/// 69A460 builds ray targets on the partition centreline. Wall atlas
/// sampling starts on a parallel, slightly displaced face (6AB180).
pub(super) fn segment([x, z]: [i32; 2], direction: usize, steps: usize) -> Option<[[f32; 2]; 2]> {
    let (x, z, n) = (x as f32, z as f32, steps as f32);
    Some(match direction {
        0 => [[x, z], [x + n, z]],
        1 => [[x, z + 1.], [x + n, z + 1.]],
        2 => [[x + 1., z], [x + 1., z + n]],
        3 => [[x, z], [x, z + n]],
        4 | 5 => [[x, z + 1.], [x + n, z + 1. - n]],
        6 | 7 => [[x, z], [x + n, z + n]],
        _ => return None,
    })
}

/// The exterior room's traced surfaces and the floor solver's absolute base height.
pub(super) struct RayFloor {
    pub(super) base_height: f32,
    pub(super) segments: Vec<[[f32; 2]; 2]>,
}

/// ADCBA0 visits each exterior room. 6A50F0 rejects its closest hit when the
/// distance is zero, even when another surface lies farther along the ray.
pub(super) fn trace(
    floors: &[RayFloor],
    origin: [f32; 2],
    direction: [f32; 2],
) -> Option<Vec<Hit>> {
    let origin = Vec2::from_array(origin);
    let delta = Vec2::from_array(direction) * 100.0;
    if !origin.is_finite() || !delta.is_finite() || delta == Vec2::ZERO {
        return None;
    }
    let mut hits = Vec::new();
    for floor in floors {
        if !floor.base_height.is_finite() {
            return None;
        }
        let mut nearest = f32::INFINITY;
        for segment in &floor.segments {
            let [a, b] = segment.map(Vec2::from_array);
            if !a.is_finite() || !b.is_finite() {
                return None;
            }
            let edge = b - a;
            let det = delta.perp_dot(edge);
            if det == 0.0 {
                continue;
            }
            let offset = a - origin;
            let t = offset.perp_dot(edge) / det;
            let u = offset.perp_dot(delta) / det;
            if (0.0..=1.0).contains(&t) && (0.0..=1.0).contains(&u) {
                nearest = nearest.min((origin + delta * t).distance(origin));
            }
        }
        if nearest.is_finite() && nearest > 0.0 {
            hits.push(Hit {
                bottom: floor.base_height,
                top: floor.base_height + 3.0,
                distance: nearest,
            });
        }
    }
    Some(hits)
}

#[derive(Clone, Copy)]
pub(super) struct RayConfig {
    pub(super) texels_per_sample: usize,
    pub(super) rays_per_quadrant: usize,
    pub(super) blur_texels: usize,
    pub(super) height_bands: usize,
}

#[derive(Clone, Copy)]
pub(super) struct Hit {
    pub(super) bottom: f32,
    pub(super) top: f32,
    pub(super) distance: f32,
}

impl Hit {
    fn coverage(self, height: f32) -> Option<f32> {
        if !self.bottom.is_finite()
            || !self.top.is_finite()
            || self.top < self.bottom
            || !self.distance.is_finite()
            || self.distance <= 0.0
        {
            return None;
        }
        let elevation = |y: f32| f64::from((y - height).max(0.0)).atan2(f64::from(self.distance));
        let angle = elevation(self.top) - elevation(self.bottom);
        Some((angle * f64::from(std::f32::consts::FRAC_2_PI)).clamp(0.0, 1.0) as f32)
    }
}

/// Returns surface occlusion in 0..255 units per vertically reversed atlas
/// row (the first returned row corresponds to the lowest height band).
/// `trace` yields the closest positive-distance surface in each solver's room
/// zero. Direction vectors are the native, unnormalized ray fan; a full ray's
/// second endpoint is origin + 100 * direction.
pub(super) fn surface_terms(
    width: usize,
    height: usize,
    endpoints: [[f32; 2]; 2],
    normal: [f32; 2],
    height_range: [f32; 2],
    config: RayConfig,
    mut trace: impl FnMut([f32; 2], [f32; 2]) -> Option<Vec<Hit>>,
) -> Option<Vec<f32>> {
    let points = endpoints.map(Vec2::from_array);
    let normal = Vec2::from_array(normal);
    let tangent = (points[1] - points[0]).try_normalize()?;
    let stride = config.texels_per_sample;
    let rays = config.rays_per_quadrant;
    let bands = config.height_bands;
    if width == 0
        || width > 1024
        || height == 0
        || height > 512
        || stride == 0
        || !(2..=1024).contains(&rays)
        || !(2..=512).contains(&bands)
        || config.blur_texels < stride
        || config.blur_texels > 1024
        || !normal.is_finite()
        || !height_range.iter().all(|h| h.is_finite())
    {
        return None;
    }
    let count = width / stride;
    if count == 0 {
        return Some(vec![0.0; width * height]);
    }
    let mut samples = vec![vec![0.0_f32; count]; bands];
    for column in 0..count {
        let point = points[0].lerp(points[1], (column + 1) as f32 / (count + 1) as f32);
        // The two sweeps intentionally have different bounds (TS3W 689EA0).
        for (edge, limit) in [(tangent, rays - 1), (-tangent, rays)] {
            for step in 1..limit {
                let direction = normal.lerp(edge, step as f32 / rays as f32);
                let hits = trace(point.to_array(), direction.to_array())?;
                for (band, row) in samples.iter_mut().enumerate() {
                    let fraction = band as f32 / (bands - 1) as f32;
                    let height = height_range[0] + fraction * (height_range[1] - height_range[0]);
                    for hit in &hits {
                        row[column] += hit.coverage(height)?;
                    }
                }
            }
        }
    }
    let scale = 255.0 / (2 * rays - 3) as f32;
    let kernel = config.blur_texels / stride;
    for band in &mut samples {
        for value in band.iter_mut() {
            *value *= scale;
        }
        let mut filtered = Vec::with_capacity(count + 1);
        for column in 0..count {
            let sum = (0..kernel)
                .map(|tap| {
                    let sample = (column + tap).saturating_sub(kernel / 2).min(count - 1);
                    band[sample]
                })
                .sum::<f32>();
            filtered.push(sum / kernel as f32);
        }
        filtered.push(filtered[count - 1]);
        *band = filtered;
    }

    let mut texels = Vec::with_capacity(width * height);
    for row in 0..height {
        // Native band selection and interpolation use different divisors.
        let lo = ((1.0 / height as f32) * row as f32 * (bands - 1) as f32) as usize;
        let hi = (lo + 1).min(bands - 1);
        let blend_y =
            (1.0 / height.saturating_sub(1).max(1) as f32) * row as f32 * (bands - 1) as f32
                - lo as f32;
        for x in 0..width {
            let column = (x / stride).min(count);
            let next = (column + 1).min(count);
            let blend_x = (x % stride) as f64 / stride as f64;
            let interp = |band: usize| {
                let a = f64::from(samples[band][column]);
                a + blend_x * (f64::from(samples[band][next]) - a)
            };
            let a = interp(lo);
            texels.push((a + f64::from(blend_y) * (interp(hi) - a)) as f32);
        }
    }
    Some(texels)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn closest_exterior_hit_per_floor_respects_endpoints_and_zero_distance() {
        let edge = |x| [[x, 0.0], [x, 2.0]];
        let floors = [
            RayFloor {
                base_height: 7.5,
                segments: vec![edge(8.0), [edge(4.0)[1], edge(4.0)[0]]],
            },
            RayFloor {
                base_height: 8.0,
                segments: vec![edge(10.0), edge(0.0)],
            },
            RayFloor {
                base_height: 10.0,
                segments: vec![edge(51.0), [[2.0, 0.0], [3.0, 0.0]], edge(50.0)],
            },
        ];
        let hits = trace(&floors, [0.0, 0.0], [0.5, 0.0]).unwrap();
        assert_eq!(hits.len(), 2);
        assert_eq!(
            (hits[0].bottom, hits[0].top, hits[0].distance),
            (7.5, 10.5, 4.0)
        );
        assert_eq!(
            (hits[1].bottom, hits[1].top, hits[1].distance),
            (10.0, 13.0, 50.0)
        );
    }

    const CONFIG: RayConfig = RayConfig {
        texels_per_sample: 8,
        rays_per_quadrant: 5,
        blur_texels: 19,
        height_bands: 4,
    };

    #[test]
    #[ignore = "requires the Aurora Skies P01 saved world"]
    fn aurora_solver_floor_bases() -> anyhow::Result<()> {
        use anyhow::Context;
        use oh_dbpf::{Package, Tgi};
        use oh_formats::{
            lot::{self, room_grid, rooms},
            types,
        };
        let package = Package::open(std::path::PathBuf::from(
            std::env::var_os("OPENHOOD_TEST_SAVE_WORLD").context("save NHD")?,
        ))?;
        let key = rooms::resource_key(0xae66_0050_4969_0af0);
        let rooms = super::super::super::resource(&package, key)?;
        let grid = room_grid::parse(&rooms)?;
        let raw = super::super::super::resource(
            &package,
            Tgi {
                type_id: types::LOT_GRID,
                group: 0x0093_d6d4,
                ..key
            },
        )?;
        let heights = lot::parse_height_grid(&raw)?;
        let root = std::path::PathBuf::from(std::env::var_os("OPENHOOD_GAME_DIR").context("game root")?);
        let vfs=oh_vfs::Vfs::new(vec![oh_vfs::Source::new(root.join("GameData/Shared/Packages/DeltaBuild0.package"),0)])?;
        let walls=super::super::WallSources::read(&package,key,&vfs)?;
        let mut values=Vec::new();
        for layer in 0..grid.levels {
           let cells=walls.sides.get(&(layer as i32-1)).into_iter().flatten().filter(|s|s.flags.is_some_and(|f| f.mask!=0)).map(|s|s.cell).collect::<Vec<_>>();
           let mut low=(f32::INFINITY,[0,0]);
           let mut low_known=(f32::INFINITY,[0,0]);
           for x in 0..grid.size[0] { for z in 0..grid.size[1] { let h=heights.sample(layer,x,z).unwrap(); if h<low.0 {low=(h,[x,z]);} if (grid.cell(layer,x,z).unwrap().iter().any(|&a|a!=0)||cells.contains(&[x as i32,z as i32])) && h<low_known.0 {low_known=(h,[x,z]);} } }
           eprintln!("layer {layer} low {low:?} known {low_known:?} at_origin {:?} registered {}",heights.sample(layer,0,0),cells.len());
           values.push(get_base_height(&grid,&heights,layer,cells));
        }
        eprintln!("Aurora local floor bases {values:?}");
        assert_eq!(values.len(), 5);
        Ok(())
    }

    #[test]
    fn short_wall_casts_no_rays() {
        let terms = surface_terms(
            5,
            13,
            [[0., 0.], [1., 0.]],
            [0., 1.],
            [0., 3.],
            CONFIG,
            |_, _| panic!("a five-texel strip has no sample columns"),
        )
        .unwrap();
        assert_eq!(terms, vec![0.; 65]);
    }

    #[test]
    fn interpolates_filtered_bands_and_repeats_the_end_sample() {
        let mut casts = Vec::new();
        let values = surface_terms(
            17,
            13,
            [[0., 0.], [3., 0.]],
            [0., 1.],
            [0., 3.],
            CONFIG,
            |point, direction| {
                casts.push((point, direction));
                Some(if point[0] == 1.0 {
                    vec![Hit {
                        bottom: 0.,
                        top: 3.,
                        distance: 3.,
                    }]
                } else {
                    Vec::new()
                })
            },
        )
        .unwrap();
        assert_eq!(casts.len(), 14);
        assert_eq!(casts[0], ([1., 0.], [0.2, 0.8]));
        assert_eq!(casts[7].0, [2., 0.]);
        assert!((values[0] - 127.5).abs() < 0.001);
        assert!((values[4] - 95.625).abs() < 0.001);
        assert!((values[16] - 63.75).abs() < 0.001);
        assert!(values[12 * 17..].iter().all(|&v| v == 0.0));
    }
}
