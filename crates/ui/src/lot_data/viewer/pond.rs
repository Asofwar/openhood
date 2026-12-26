//! The water of the open lot, which follows the edits of its ground.

use super::*;

/// The water on screen and what it takes to draw another in its place.
#[derive(Clone)]
pub(super) struct Pond {
    /// Installed world with the material of the water.
    pub(super) world: PathBuf,
    pub(super) heading: f32,
    /// The bytes that the surroundings leave to the water.
    pub(super) budget: usize,
    pub(super) shown: Option<Arc<PreparedMesh>>,
}

/// The water after an edit, none where the pond is filled.
pub(super) struct NewWater {
    shown: Option<Arc<PreparedMesh>>,
    mesh: Option<WorldContextMesh>,
}

/// Whether two ponds look the same. The water of a lot has no parts or
/// materials that could differ.
fn same(a: Option<&PreparedMesh>, b: Option<&PreparedMesh>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => a.triangles == b.triangles && a.vertices == b.vertices,
        (a, b) => a.is_none() && b.is_none(),
    }
}

impl NewWater {
    pub(super) fn into_parts(self) -> (Option<Arc<PreparedMesh>>, Option<WorldContextMesh>) {
        (self.shown, self.mesh)
    }
}

impl Pond {
    /// The water that replaces the one on screen, if the edit changed it.
    pub(super) fn follow(
        &self,
        water: Option<PreparedMesh>,
        gpu: (&wgpu::Device, &wgpu::Queue),
        preview: &PreviewRenderer,
        vfs: &Vfs,
    ) -> Result<Option<NewWater>> {
        if same(self.shown.as_deref(), water.as_ref()) {
            return Ok(None);
        }
        let place = (self.world.as_path(), self.heading);
        let mesh = (water.as_ref())
            .map(|water| upload_water(gpu, preview, vfs, place, (water, true), self.budget))
            .transpose()?
            .map(|(mesh, _)| mesh);
        let shown = water.map(Arc::new);
        Ok(Some(NewWater { shown, mesh }))
    }
}

impl OpenLot {
    pub(super) fn replace_water(&mut self, new: NewWater) {
        if let Some(pond) = &mut self.pond {
            (pond.shown, self.lot_water) = new.into_parts();
        }
    }
}
