//! Apply the last published lot grid once per rendered revision.

use super::{ensure, terrain, wgpu, OpenLot, PreparedMesh, Result};

pub(super) struct TerrainUpdate {
    size: [u32; 2],
    cell_size: f32,
    holes: Vec<bool>,
    revision: u64,
    vertices: Vec<f32>,
}

impl TerrainUpdate {
    /// The ground under a rebuilt building, if its holes changed. `heights`
    /// are those of the building's streams, older than any live height.
    pub(super) fn cover(
        &mut self,
        holes: Vec<bool>,
        heights: &mut [f32],
    ) -> Result<Option<PreparedMesh>> {
        ensure!(
            heights.len() == self.vertices.len() && holes.len() == self.holes.len(),
            "the rebuilt lot has another size"
        );
        if self.revision == 0 {
            self.vertices.copy_from_slice(heights);
        } else {
            heights.copy_from_slice(&self.vertices);
        }
        if self.holes == holes {
            return Ok(None);
        }
        let mesh = terrain::TerrainGrid::new(self.size, self.cell_size, &self.vertices)?
            .mesh_with_holes(16, &holes)?;
        self.holes = holes;
        Ok(Some(mesh))
    }

    /// A cleared lot has no floor cells hiding portions of the ground.
    pub(super) fn clear_holes(&mut self, initial: &[f32]) -> Result<PreparedMesh> {
        self.holes.fill(false);
        if self.revision == 0 {
            ensure!(
                self.vertices.len() == initial.len(),
                "incompatible restored terrain"
            );
            self.vertices.copy_from_slice(initial);
        }
        terrain::TerrainGrid::new(self.size, self.cell_size, &self.vertices)?
            .mesh_with_holes(16, &self.holes)
    }
    pub(super) fn new(size: [u32; 2], cell_size: f32, holes: Vec<bool>) -> Self {
        let [width, depth] = size;
        Self {
            size,
            cell_size,
            holes,
            revision: 0,
            vertices: vec![0.; ((width + 1) * (depth + 1)) as usize],
        }
    }

    fn read(
        &mut self,
        copy: impl FnOnce(u64, [u32; 2], &mut [f32]) -> u64,
    ) -> Result<Option<(u64, PreparedMesh)>> {
        let next = copy(self.revision, self.size, &mut self.vertices);
        if next == self.revision {
            return Ok(None);
        }
        ensure!(next != u64::MAX, "cannot read the live lot terrain");
        let grid = terrain::TerrainGrid::new(self.size, self.cell_size, &self.vertices)?;
        Ok(Some((next, grid.mesh_with_holes(16, &self.holes)?)))
    }
}

impl OpenLot {
    /// Receive a new row-major heightfield for the current lot. The source
    /// writes the entire slice for a fresh revision and leaves it alone when
    /// returning the current revision. A failed upload is retried next frame.
    pub fn refresh_terrain(
        &mut self,
        device: &wgpu::Device,
        copy: impl FnOnce(u64, [u32; 2], &mut [f32]) -> u64,
    ) -> Result<()> {
        let update = &mut self.terrain_update;
        let Some((revision, mesh)) = update.read(copy)? else {
            return Ok(());
        };
        self.terrain.update_terrain_vertices(device, &mesh)?;
        self.scene
            .set_ground_heights(update.size, &update.vertices)?;
        if let Some(elevation) = &mut self.terrain_elevation {
            elevation.minimum_world_y = update
                .vertices
                .iter()
                .copied()
                .map(|y| y + elevation.origin_y)
                .fold(f32::INFINITY, f32::min);
        }
        update.revision = revision;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_batch_recomputes_normals_preserves_floor_holes_and_skips_unchanged_uploads() -> Result<()>
    {
        let mut update =
            TerrainUpdate::new([3, 2], 1., vec![true, false, false, false, false, false]);
        let (rev, mesh) = update
            .read(|prev, size, vertices| {
                assert_eq!(prev, 0);
                assert_eq!(size, [3, 2]);
                assert_eq!(vertices.len(), 12);
                vertices[6] = -1.;
                16
            })?
            .unwrap();
        assert_eq!(mesh.vertices[6].position, [2., -1., 1.]);
        assert!(mesh.vertices[5].normal[0] > 0.);
        assert_eq!(mesh.triangles.len(), 30);
        assert!(!mesh.triangles.contains(&0));
        update.revision = rev;
        assert!(update.read(|prev, _, _| prev)?.is_none());
        assert!(update.read(|_, _, _| u64::MAX).is_err());
        assert_eq!(update.revision, 16);
        Ok(())
    }
}
