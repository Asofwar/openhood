//! Models of the Sims in the HUD that no open lot holds, for their portraits.
use std::{cell::Cell, time::Instant};

use oh_assets::AssetServer;
use oh_scriptcore::sim_frame::{NeedSimModelV1, SimSinkV2};

use super::*;
use crate::saved_scene::sims::{
    crowd::{has_room, FULL_PAUSE},
    dresser::{is_full, Dresser, Work},
};

struct Failure {
    guid: u64,
    /// When to try again, if only memory was short.
    again: Option<Instant>,
}

/// The household is in the HUD wherever the camera and its Sims are, so its
/// portraits must not depend on the lots that the renderer has open.
#[derive(Default)]
pub(in crate::saved_scene) struct Elsewhere {
    actors: BTreeMap<u32, (Actor, GpuMesh)>,
    /// Handles of the current models of the Sims last asked for.
    current: Vec<u32>,
    /// Models that could not be loaded. A Sim gets another one with its next
    /// outfit, so a bad one is not tried again while the HUD asks for it.
    failed: BTreeMap<u32, Failure>,
    pipelines: Option<Pipelines>,
    dresser: Dresser,
    pub(in crate::saved_scene) error: Option<String>,
}

impl Elsewhere {
    /// The colors share the budget of the renderer.
    pub(in crate::saved_scene) fn sharing(
        device: &wgpu::Device,
        colors: &Arc<Compositor>,
    ) -> Result<Self> {
        Ok(Self {
            pipelines: Some(Pipelines::sharing(device, colors)?),
            ..Default::default()
        })
    }

    /// Reads which models the Sims have now and loads one that is neither held
    /// here nor `open` on a lot. Its colors are composed on another thread.
    /// An error leaves the other Sims to the next frames.
    pub(in crate::saved_scene) fn refresh(
        &mut self,
        visit: impl FnOnce(NeedSimModelV1, SimSinkV2, *mut c_void) -> i32,
        open: impl Fn(u32, u64) -> bool,
        assets: &AssetServer,
        gpu: Gpu<'_>,
        preview: &PreviewRenderer,
    ) -> Result<()> {
        let asked = Cell::new(None);
        let loaded = self.load_one(visit, open, &asked, assets, gpu, preview);
        let Err(error) = loaded else {
            return Ok(());
        };
        // Only the Sim asked for brings a model. Any other error may pass.
        let Some((handle, guid)) = asked.get().filter(|_| error.is::<BadModel>()) else {
            return Err(error);
        };
        let again = is_full(&error).then(|| Instant::now() + FULL_PAUSE);
        let old = self.failed.insert(handle, Failure { guid, again });
        if again.is_some() && old.is_some_and(|old| old.guid == guid) {
            // Named already.
            return Ok(());
        }
        Err(error.context(format!("load the model of Sim {guid:016X}")))
    }

    fn load_one(
        &mut self,
        visit: impl FnOnce(NeedSimModelV1, SimSinkV2, *mut c_void) -> i32,
        open: impl Fn(u32, u64) -> bool,
        asked: &Cell<Option<(u32, u64)>>,
        assets: &AssetServer,
        gpu: Gpu<'_>,
        preview: &PreviewRenderer,
    ) -> Result<()> {
        let (actors, failed, dresser) = (&self.actors, &self.failed, &self.dresser);
        // Without room it waits: the crowd on the shown lot makes some.
        let room = (self.pipelines.as_ref()).map_or(true, |p| has_room(&p.colors, 1));
        let failed = |handle, guid| {
            failed.get(&handle).is_some_and(|failure| {
                let paused = failure.again.map_or(true, |again| Instant::now() < again);
                failure.guid == guid && paused
            })
        };
        let mut collector = Collector {
            has_root: &|_| false,
            active: &|handle, guid| {
                let held = open(handle, guid)
                    || actors.get(&handle).is_some_and(|(a, _)| a.guid == guid)
                    || failed(handle, guid)
                    || !room
                    || asked.get().is_some()
                    || dresser.busy();
                if !held {
                    asked.set(Some((handle, guid)));
                }
                held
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
        for input in inputs.values() {
            input.check()?;
        }
        self.current = inputs.keys().copied().collect();
        self.failed.retain(|handle, _| inputs.contains_key(handle));
        self.actors
            .retain(|handle, (actor, _)| inputs.contains_key(handle) && !open(*handle, actor.guid));
        let wanted: BTreeMap<u32, u64> = inputs.iter().map(|(&id, i)| (id, i.guid)).collect();
        self.dresser
            .retain(|handle, guid| wanted.get(&handle) == Some(&guid));
        let pipelines = Pipelines::get(&mut self.pipelines, gpu.0)?;
        for (handle, input) in inputs {
            if let Some(model) = input.model {
                let model = model.context(BadModel)?;
                let ready = model.outfit().and_then(|(key, bytes, materials)| {
                    tcc::lookup((key, bytes, &materials), [u32::MAX; 2])
                });
                self.dresser.start(
                    (handle, input.guid),
                    Work::New(Box::new(model), ready.map(|colors| (colors, true))),
                    assets.shared_vfs(),
                    gpu,
                    &pipelines.colors,
                )?;
            }
        }
        // A frame does not wait for the model, but a test does.
        #[cfg(test)]
        self.dresser.wait();
        while let Some(((handle, guid), dressed)) = self.dresser.take() {
            if wanted.get(&handle) != Some(&guid) {
                continue;
            }
            // The Sim that failed may not be the one asked for in this frame.
            asked.set(Some((handle, guid)));
            let dressed = dressed.context(BadModel)?;
            let model = dressed.model.context("missing dressed model")?;
            let (actor, mesh, _) = pipelines
                .bind(guid, model, &dressed.colors, gpu, preview)
                .context(BadModel)?;
            self.actors.insert(handle, (actor, mesh));
            self.failed.remove(&handle);
            if let Some(flaw) = dressed.flaw {
                // The Sim is drawn without the map, and the log names it once.
                return Err(flaw.context(format!("a map of Sim {guid:016X} is missing")));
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
