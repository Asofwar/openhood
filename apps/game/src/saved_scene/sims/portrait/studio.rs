//! Paints the maps of an exported portrait on the thread that asked for it.
//! The renderer only lends what that needs, and later draws the finished model.
use super::*;
use crate::saved_scene::sims::{dresser::settle, materials::Colors};
use oh_scriptcore::thumbnail_frame::PortraitV1;

/// What the renderer has for one portrait.
pub(in crate::saved_scene) struct Studio {
    vfs: oh_assets::SharedVfs,
    device: wgpu::Device,
    queue: wgpu::Queue,
    compositor: Arc<Compositor>,
    /// Maps that someone has composed already.
    ready: Option<Colors>,
    /// Only for an outfit that came without a model.
    model: Option<model::Model>,
}

/// A model in its colors. Both belong to the device of the studio.
pub(in crate::saved_scene) struct Painted {
    pub(super) model: model::Model,
    pub(super) colors: Colors,
}

impl Studio {
    pub(in crate::saved_scene) fn paint(self, packed: Option<&Packed>) -> Result<Painted> {
        let model = match self.model {
            Some(model) => model,
            None => packed
                .context("missing portrait model")?
                .unpack(&self.vfs)?,
        };
        if let Some(colors) = self.ready {
            return Ok(Painted { model, colors });
        }
        let gpu = (&self.device, &self.queue);
        // Error scopes belong to a thread, so the frame does not see this one.
        let validation = self.device.push_error_scope(wgpu::ErrorFilter::Validation);
        let colors =
            model
                .appearance
                .compose_each(&self.vfs, gpu, &self.compositor, &mut |outcome| {
                    outcome?;
                    // Frees the sources of this map before the next one.
                    settle(gpu)
                });
        if let Some(error) = pollster::block_on(validation.pop()) {
            return Err(error).context("validate the maps of a portrait");
        }
        let colors = colors.context("materials of a portrait")?;
        Ok(Painted { model, colors })
    }
}

impl Scene {
    pub(in crate::saved_scene) fn studio(
        &mut self,
        request: PortraitV1,
        bytes: &[u8],
        packed: Option<&Packed>,
        server: &oh_assets::AssetServer,
        gpu: Gpu<'_>,
    ) -> Result<Studio> {
        let key = request.outfit.key().context("missing portrait outfit")?;
        let vfs = server.vfs();
        let (model, ready) = if let Some(packed) = packed {
            let ready = packed.outfit().and_then(|(key, bytes, materials)| {
                tcc::lookup((key, bytes, &materials), request.extent)
            });
            (None, ready)
        } else {
            let outfit = oh_formats::sim_presets::parse_simo(bytes)?;
            let character = oh_assets::game_character::from_outfit(vfs, key, outfit)?;
            let selected =
                oh_assets::character_assembly::request_installed(server, &character.spec)?;
            while selected.is_pending() {
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
            let scene = selected.scene().context("outfit assembly did not finish")?;
            let model =
                abi::with_model(&character, bytes, &scene, request.rig.key(), vfs, |data| {
                    // SAFETY: The local model visitor owns all borrowed components for this call.
                    unsafe { model::Model::copy(data, vfs) }
                })??;
            let ready = tcc::lookup(model.appearance.outfit(), request.extent);
            (Some(model), ready)
        };
        let pipelines = Pipelines::get(&mut self.pipelines, gpu.0)?;
        Ok(Studio {
            vfs: server.shared_vfs(),
            device: gpu.0.clone(),
            queue: gpu.1.clone(),
            compositor: Arc::clone(&pipelines.colors),
            ready,
            model,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::saved_scene::{finish_gpu_work, SavedSceneRenderer, ASSET_BUDGET};
    use oh_assets::{character_assembly, game_character, AssetServer};
    use std::time::{Duration, Instant};

    /// The renderer has only the first and the last of the three times to spend.
    #[test]
    #[ignore = "requires OPENHOOD_GAME_DIR and an offscreen GPU"]
    fn the_time_of_a_portrait_on_the_render_thread() -> Result<()> {
        let root = std::env::var_os("OPENHOOD_GAME_DIR").context("set OPENHOOD_GAME_DIR")?;
        let cache = tempfile::tempdir()?;
        let install = oh_vfs::GameInstall::discover(std::path::Path::new(&root))?;
        let vfs = Vfs::with_cache(install.sources().to_vec(), &cache.path().join("index"))?;
        let mut server = AssetServer::new(vfs, 2, ASSET_BUDGET)?;
        character_assembly::register(&mut server)?;
        let render = SavedSceneRenderer::open()?;
        let gpu = (&render.device, &render.queue);
        let validation = render
            .device
            .push_error_scope(wgpu::ErrorFilter::Validation);
        let mut scene = Scene::default();
        let vfs = server.vfs();
        let adults = vfs
            .iter_type(types::SIMO)
            .filter_map(|entry| Some((entry.tgi(), game_character::load(vfs, entry.tgi()).ok()?)))
            .filter(|(_, character)| {
                let flags = character.outfit.appearance.age_gender_species();
                matches!(flags & 0xcf00, 0 | 0x100) && flags & 0x7f >= 0x10
            })
            .take(8);
        for (outfit, character) in adults {
            let assembly = character_assembly::request_installed(&server, &character.spec)?;
            while assembly.is_pending() {
                std::thread::sleep(Duration::from_millis(1));
            }
            let parts = assembly.scene().context("the outfit was not assembled")?;
            let bytes = read(vfs, outfit)?;
            let rig = character.rig_key();
            let packed = abi::with_model(&character, &bytes, &parts, rig, vfs, |data| {
                // SAFETY: The visitor lends all arrays for this call.
                unsafe { Packed::capture(data) }
            })??;
            let request = PortraitV1 {
                outfit: outfit.into(),
                rig: rig.map(Into::into).unwrap_or_default(),
                age_gender: character.outfit.appearance.age_gender_species(),
                extent: [256; 2],
                ..Default::default()
            };
            let mut last = Instant::now();
            let mut lap = || std::mem::replace(&mut last, Instant::now()).elapsed();
            let studio = scene.studio(request, &bytes, Some(&packed), &server, gpu)?;
            let lent = lap();
            let painted = studio.paint(Some(&packed))?;
            let paint = lap();
            let pixels = scene.export_portrait(request, painted, vfs, gpu, &render.preview)?;
            println!(
                "{outfit}: lent in {lent:?}, painted in {paint:?}, drawn in {:?}",
                lap()
            );
            assert!(pixels.chunks_exact(4).any(|pixel| pixel[3] == 255));
        }
        finish_gpu_work(&render.device, validation)
    }
}
