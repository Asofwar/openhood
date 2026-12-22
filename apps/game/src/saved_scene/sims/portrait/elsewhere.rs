//! Models of the Sims in the HUD that no open lot holds, for their portraits.
use std::cell::Cell;

use oh_scriptcore::sim_frame::{NeedSimModelV1, SimSinkV2};

use super::*;

/// The household is in the HUD wherever the camera and its Sims are, so its
/// portraits must not depend on the lots that the renderer has open.
#[derive(Default)]
pub(in crate::saved_scene) struct Elsewhere {
    actors: BTreeMap<u32, (Actor, GpuMesh)>,
    /// Handles of the current models of the Sims last asked for.
    current: Vec<u32>,
    pipelines: Option<Pipelines>,
    pub(in crate::saved_scene) error: Option<String>,
}

impl Elsewhere {
    /// Reads which models the Sims have now and loads one that is neither held
    /// here nor `open` on a lot. One upload in a frame keeps the frame short.
    pub(in crate::saved_scene) fn refresh(
        &mut self,
        visit: impl FnOnce(NeedSimModelV1, SimSinkV2, *mut c_void) -> i32,
        open: impl Fn(u32, u64) -> bool,
        vfs: &Vfs,
        gpu: Gpu<'_>,
        preview: &PreviewRenderer,
    ) -> Result<()> {
        let actors = &self.actors;
        let spent = Cell::new(false);
        let mut collector = Collector {
            vfs,
            has_root: &|_| false,
            active: &|handle, guid| {
                open(handle, guid)
                    || actors.get(&handle).is_some_and(|(a, _)| a.guid == guid)
                    || spent.replace(true)
            },
            inputs: BTreeMap::new(),
            heads: Vec::new(),
            stats: Stats::default(),
            error: None,
        };
        let count = visit(
            need_model,
            accept,
            std::ptr::from_mut(&mut collector).cast(),
        );
        if let Some(error) = collector.error {
            return Err(error);
        }
        ensure!(
            usize::try_from(count).ok() == Some(collector.stats.placed),
            "incomplete portrait Sims"
        );
        let inputs = collector.inputs;
        self.current = inputs.keys().copied().collect();
        self.actors
            .retain(|handle, (actor, _)| inputs.contains_key(handle) && !open(*handle, actor.guid));
        for (handle, input) in inputs {
            if let Some(model) = input.model {
                let pipelines = Pipelines::get(&mut self.pipelines, gpu.0)?;
                let built = pipelines.upload(input.guid, model, vfs, gpu, preview)?;
                self.actors.insert(handle, built);
            }
        }
        Ok(())
    }

    /// Adds the models held here and those of lots that are open but not drawn.
    /// Such a lot may still hold what a Sim wore when it was last drawn.
    pub(in crate::saved_scene) fn publish<'a>(
        &self,
        lots: impl Iterator<Item = &'a Scene>,
        models: &mut Vec<ModelId>,
    ) {
        let actors = lots.flat_map(|scene| &scene.actors).chain(
            self.actors
                .iter()
                .map(|(handle, (actor, _))| (handle, actor)),
        );
        for (&handle, actor) in actors {
            if self.current.contains(&handle) && models.iter().all(|m| m.handle != handle) {
                models.push(ModelId {
                    handle,
                    guid: actor.guid,
                    outfit: actor.outfit,
                });
            }
        }
    }

    pub(in crate::saved_scene) fn portrait(
        &self,
        request: Request,
        vfs: &Vfs,
        gpu: Gpu<'_>,
        preview: &PreviewRenderer,
    ) -> Result<Vec<u8>> {
        let (actor, mesh) = self
            .actors
            .get(&request.model.handle)
            .filter(|(a, _)| a.guid == request.model.guid && a.outfit == request.model.outfit)
            .context("portrait model is no longer resident")?;
        let pipelines = self.pipelines.as_ref().context("missing Sim pipelines")?;
        let (view, skin) = Scene::prepared(actor, pipelines, vfs, request.frame(), gpu, None)?;
        let target = RenderTarget::new(gpu.0, request.extent);
        preview.draw_portrait(gpu.0, gpu.1, &target, mesh, &skin, &view)?;
        readback(gpu, &target)
    }
}

#[cfg(test)]
mod installed;
