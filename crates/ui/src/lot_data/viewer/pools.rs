//! The water of the pools, storey by storey. It follows the edits of the lot.

use super::*;
use installed::lot_pools;
use oh_render::preview::{PoolMaterial, PoolMaterialSource};

/// The water on screen, by the ID of the level whose floor the pool opens in.
#[derive(Default)]
pub(super) struct PoolWater {
    pub(super) shown: Shown,
    meshes: BTreeMap<u32, WorldContextMesh>,
    /// Tests that compare whole pictures start it again for each.
    pub(super) ripples: Ripples,
}

/// What another version of the water is compared with and drawn with.
#[derive(Clone, Default)]
pub(super) struct Shown {
    pub(super) levels: BTreeMap<u32, Arc<PreparedMesh>>,
    material: Option<PoolMaterial>,
}

/// The pools after an edit.
pub(super) struct NewPools {
    shown: Shown,
    meshes: BTreeMap<u32, WorldContextMesh>,
}

impl Shown {
    /// The water that replaces this one, if the edit changed it. Only a lot
    /// with a pool loads the material.
    pub(super) fn follow(
        &self,
        pools: &lot_pools::Pools,
        (device, queue): (&wgpu::Device, &wgpu::Queue),
        preview: &PreviewRenderer,
        vfs: &Vfs,
    ) -> Result<Option<NewPools>> {
        let levels = pools.meshes(vfs)?;
        let same = levels.len() == self.levels.len()
            && (levels.iter().zip(&self.levels)).all(|((a, new), (b, old))| {
                a == b && new.triangles == old.triangles && new.vertices == old.vertices
            });
        if same {
            return Ok(None);
        }
        let mut material = self.material.clone();
        if material.is_none() && !levels.is_empty() {
            let limit = device.limits().max_texture_dimension_2d;
            let source = lot_pools::load_material(vfs, limit)?;
            let source = PoolMaterialSource {
                ripples: source.ripples.each_ref().map(Vec::as_slice),
                sky: &source.sky,
            };
            material = Some(preview.upload_pool_material(device, queue, &source)?);
        }
        let mut meshes = BTreeMap::new();
        if let Some(material) = &material {
            let images = preview.bind_images(std::iter::empty());
            for (&level, water) in &levels {
                let parts = vec![None; water.parts.len()];
                let mut mesh = preview.upload(device, water, &images, &parts)?;
                mesh.set_pool_water(material);
                meshes.insert(level, WorldContextMesh::new(mesh, water));
            }
        }
        let levels = (levels.into_iter())
            .map(|(level, water)| (level, Arc::new(water)))
            .collect();
        let shown = Shown { levels, material };
        Ok(Some(NewPools { shown, meshes }))
    }
}

impl PoolWater {
    pub(super) fn replace(&mut self, new: NewPools) {
        (self.shown, self.meshes) = (new.shown, new.meshes);
    }

    pub(super) fn is_empty(&self) -> bool {
        self.meshes.is_empty()
    }

    /// Moves the ripples on. Returns how long they have run and the last step.
    pub(super) fn run(&mut self, now: Instant) -> [f32; 2] {
        [self.ripples.run(now), self.ripples.step]
    }

    /// The water of the levels on view.
    pub(super) fn batches<'a>(
        &'a self,
        levels: Option<&'a [u32]>,
        camera: &'a CameraView,
    ) -> impl Iterator<Item = StaticBatch<'a>> + 'a {
        self.meshes
            .iter()
            .filter(move |(level, _)| levels.is_none_or(|levels| levels.contains(level)))
            .filter_map(|(_, mesh)| mesh.batch_if_visible(|bounds| camera.aabb_visible(bounds)))
    }
}

/// The clock of the ripples counts real seconds, also while the game is
/// paused. A slow frame moves them by a sixth of a second at most.
#[derive(Default)]
pub(super) struct Ripples {
    seconds: f32,
    step: f32,
    last: Option<Instant>,
}

impl Ripples {
    fn run(&mut self, now: Instant) -> f32 {
        let last = self.last.replace(now).unwrap_or(now);
        let step = now.saturating_duration_since(last).as_secs_f32();
        self.step = step.min(1. / 6.);
        self.seconds += self.step;
        if self.seconds > 50_000. {
            self.seconds = 0.;
        }
        self.seconds
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_slow_frame_does_not_make_the_ripples_jump() {
        let start = Instant::now();
        let at = |millis| start + Duration::from_millis(millis);
        let mut water = PoolWater::default();
        assert_eq!(water.run(start), [0.; 2]);
        assert!((water.run(at(100))[0] - 0.1).abs() < 1e-5);
        assert!((water.run(at(5_100))[0] - 0.1 - 1. / 6.).abs() < 1e-5);
        water.ripples.seconds = 50_000.;
        assert_eq!(water.run(at(5_200))[0], 0.);
    }
}
