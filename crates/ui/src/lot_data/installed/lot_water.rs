//! Surface of a pond dug on a lot, from the lot's own grid of water heights.

use anyhow::{ensure, Context, Result};
use oh_dbpf::{Package, Tgi};
use oh_formats::{
    lot::{self, floors},
    rcol::Mesh,
};
use oh_render::preview::{prepare_mesh, PreparedMesh};

/// Builds the surface in the lot's frame, laid out like the sea: UVs carry world
/// XZ in metres and normal.x the depth. A lot without water has none.
pub(in crate::lot_data) fn load(
    package: &Package,
    lot: &lot::Description,
    heights: &lot::HeightGrid<'_>,
    instance: u64,
) -> Result<Option<PreparedMesh>> {
    let key: Tgi = floors::terrain_grid_key(instance);
    if !package.entries().iter().any(|entry| entry.tgi == key) {
        return Ok(None);
    }
    let bytes = super::resource(package, key)?;
    let grid = floors::TerrainGrid::parse(&bytes)?;
    ensure!(
        grid.dimensions() == heights.size,
        "water grid {key} disagrees with the floor heights"
    );
    let layer = super::ground_layer(heights, lot.level_range)?;
    let mesh = surface(
        heights.size,
        |[x, z]| {
            let water = grid.vertex([x, z]).context("missing water height")?;
            let floor = heights
                .sample(layer, x, z)
                .context("missing lot ground sample")?;
            Ok([water, floor])
        },
        lot.origin,
        lot.heading,
    )?;
    (!mesh.indices.is_empty())
        .then(|| prepare_mesh(&mesh))
        .transpose()
}

/// World XZ of a point of the lot, which the ripples of its water follow.
pub(super) fn world_xz([x0, _, z0]: [f32; 3], heading: f32, [x, z]: [f32; 2]) -> [f32; 2] {
    let (sin, cos) = heading.sin_cos();
    [x0 + cos * x + sin * z, z0 - sin * x + cos * z]
}

/// A triangle has water when any of its corners stands above the floor. The
/// ground itself hides the part that runs into the shore.
fn surface(
    [columns, rows]: [u32; 2],
    corner: impl Fn([u32; 2]) -> Result<[f32; 2]>,
    origin: [f32; 3],
    heading: f32,
) -> Result<Mesh> {
    let mut mesh = Mesh::default();
    for z in 0..rows.saturating_sub(1) {
        for x in 0..columns.saturating_sub(1) {
            let tile = [[x, z], [x, z + 1], [x + 1, z + 1], [x + 1, z]];
            for triangle in [[0, 1, 2], [0, 2, 3]] {
                let corners = triangle.map(|i| tile[i]);
                let mut levels = [[0.; 2]; 3];
                for (level, at) in levels.iter_mut().zip(corners) {
                    *level = corner(at)?;
                    ensure!(level.iter().all(|y| y.is_finite()), "invalid water height");
                }
                if levels.iter().all(|[water, floor]| water <= floor) {
                    continue;
                }
                let base = mesh.positions.len() as u32;
                for ([water, floor], [x, z]) in levels.into_iter().zip(corners) {
                    let [x, z] = [x as f32, z as f32];
                    mesh.positions.push([x, water, z]);
                    mesh.normals.push([water - floor, 0., 0.]);
                    mesh.uvs.push(world_xz(origin, heading, [x, z]));
                }
                mesh.indices.extend([base, base + 1, base + 2]);
            }
        }
    }
    Ok(mesh)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn water_covers_every_triangle_with_a_flooded_corner() -> Result<()> {
        // One corner of a lot of two tiles by one lies below the water.
        let corner = |[x, z]: [u32; 2]| Ok([2., if [x, z] == [0, 0] { 0.5 } else { 3. }]);
        let mesh = surface([3, 2], corner, [100., 7., 200.], 0.)?;
        assert_eq!(mesh.indices.len(), 6, "both triangles of the first tile");
        assert!(mesh.positions.iter().all(|&[x, y, _]| y == 2. && x <= 1.));
        assert_eq!(mesh.normals[0], [1.5, 0., 0.]);
        assert_eq!(mesh.normals[1][0], -1.);
        assert_eq!(mesh.uvs[..2], [[100., 200.], [100., 201.]]);
        let dry = surface([3, 2], |_| Ok([2., 3.]), [0.; 3], 0.)?;
        assert!(dry.indices.is_empty());
        Ok(())
    }

    #[test]
    fn waves_run_along_the_world_on_a_turned_lot() -> Result<()> {
        let turn = std::f32::consts::FRAC_PI_2;
        let mesh = surface([2, 2], |_| Ok([1., 0.]), [10., 0., 20.], turn)?;
        // The lot's X axis points along world -Z, its Z axis along world X.
        for (&[x, _, z], &[u, v]) in mesh.positions.iter().zip(&mesh.uvs) {
            assert!((u - (10. + z)).abs() < 1e-4 && (v - (20. - x)).abs() < 1e-4);
        }
        Ok(())
    }
}
