//! Reconstruct a ground patch that joins the surrounding world at all four sides.

use anyhow::{ensure, Context, Result};
use oh_formats::lot::{floors::HeightGrid, Description};

use super::grids::words;

pub(super) struct Ground {
    pub(super) heights: Vec<u8>,
    pub(super) water: Vec<u8>,
    bounds: [f32; 2],
}

fn blend(a: f32, b: f32, fraction: f32) -> f32 {
    a * (1. - fraction) + b * fraction
}

impl Ground {
    pub(super) fn restore(
        input: &[u8],
        [width, depth]: [u32; 2],
        [low, high]: [i32; 2],
        sea: Option<f32>,
    ) -> Result<Self> {
        let source = HeightGrid::parse(input)?;
        let [nx, nz, levels] = source.dimensions();
        ensure!(
            low <= 0
                && high >= 0
                && [nx - 1, nz - 1] == [width, depth]
                && i64::from(levels) == i64::from(high) - i64::from(low) + 1,
            "lot elevation frame"
        );
        let point = |x, z| {
            source
                .vertex([x, z], low.unsigned_abs())
                .context("nonfinite lot boundary")
        };
        let left = (0..nz).map(|z| point(0, z)).collect::<Result<Vec<_>>>()?;
        let right = (0..nz)
            .map(|z| point(width, z))
            .collect::<Result<Vec<_>>>()?;
        let near = (0..nx).map(|x| point(x, 0)).collect::<Result<Vec<_>>>()?;
        let far = (0..nx)
            .map(|x| point(x, depth))
            .collect::<Result<Vec<_>>>()?;
        let minimum = sea
            .filter(|s| {
                left.iter()
                    .chain(&right)
                    .chain(&near)
                    .chain(&far)
                    .all(|v| v < s)
            })
            .map_or(f32::NEG_INFINITY, |s| s + 1.);
        let mut heights = words([1, nx, nz, 1]);
        let mut water = words([1, nx, nz]);
        let mut bounds = [f32::INFINITY, f32::NEG_INFINITY];
        for x in 0..nx {
            for z in 0..nz {
                let h = if x == 0 || x == width || z == 0 || z == depth {
                    point(x, z)?
                } else {
                    let (u, v) = (x as f32 / width as f32, z as f32 / depth as f32);
                    let a = blend(near[x as usize], far[x as usize], v);
                    let b = blend(left[z as usize], right[z as usize], u);
                    let corners = blend(
                        blend(left[0], left[depth as usize], v),
                        blend(right[0], right[depth as usize], v),
                        u,
                    );
                    (a + b - corners).max(minimum)
                };
                ensure!(h.is_finite(), "ground interpolation overflow");
                heights.extend(h.to_le_bytes());
                water.extend((h - 1.).to_le_bytes());
                bounds = [bounds[0].min(h), bounds[1].max(h)];
            }
        }
        Ok(Self {
            heights,
            water,
            bounds,
        })
    }

    pub(super) fn description(&self, original: &[u8], desc: &Description<'_>) -> Result<Vec<u8>> {
        // Three localization ids and the length-prefixed UTF-16 label precede
        // an optional id, the transform and the two grid dimensions.
        let count = u32::from_le_bytes(original.get(26..30).context("lot label")?.try_into()?);
        let levels: usize =
            (54 + u64::from(count) * 2 + u64::from(desc.version >= 32) * 8).try_into()?;
        let mut data = original.to_vec();
        let fields = data
            .get_mut(levels..)
            .and_then(|tail: &mut [u8]| tail.get_mut(..20))
            .context("lot level fields")?;
        fields.fill(0);
        fields[8..12].copy_from_slice(&self.bounds[0].to_le_bytes());
        fields[12..16].copy_from_slice(&self.bounds[1].to_le_bytes());
        Ok(data)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use oh_formats::lot::floors::TerrainGrid;

    fn input(vertices: [f32; 9]) -> Vec<u8> {
        let mut data = words([1, 3, 3, 3]);
        data.extend(
            [100f32; 9]
                .into_iter()
                .chain(vertices)
                .chain([-100.; 9])
                .flat_map(f32::to_le_bytes),
        );
        data
    }

    #[test]
    fn preserves_edges_and_counts_corner_gradient_once_on_level_zero() {
        let data = input([1., 2., 3., 2., 20., 4., 3., 4., 5.]);
        let ground = Ground::restore(&data, [2, 2], [-1, 1], None).unwrap();
        let grid = HeightGrid::parse(&ground.heights).unwrap();
        assert_eq!(grid.dimensions(), [3, 3, 1]);
        assert_eq!(grid.vertex([1, 1], 0), Some(3.));
        assert_eq!(grid.vertex([2, 2], 0), Some(5.));
        assert_eq!(ground.bounds, [1., 5.]);
        assert_eq!(
            TerrainGrid::parse(&ground.water).unwrap().vertex([1, 1]),
            Some(2.)
        );
    }

    #[test]
    fn submerged_boundary_lifts_only_the_interior_and_requires_strict_immersion() {
        for (sea, expected) in [(Some(0.), 1.), (Some(-2.), -2.), (None, -2.)] {
            let ground = Ground::restore(&input([-2.; 9]), [2, 2], [-1, 1], sea).unwrap();
            let grid = HeightGrid::parse(&ground.heights).unwrap();
            assert_eq!(grid.vertex([0, 1], 0), Some(-2.));
            assert_eq!(grid.vertex([1, 1], 0), Some(expected));
        }
    }
}
