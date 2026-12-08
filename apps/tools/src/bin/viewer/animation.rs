use std::{path::PathBuf, time::Duration};

use anyhow::{Context, Result};
use eframe::{egui, egui_wgpu::RenderState};
use oh_anim::{Clip, Playback, Skeleton};
use oh_assets::{character_assembly as assembly, AssetServer};
use oh_render::preview::{
    GpuMesh, OrbitCamera, PreviewRenderer, RenderTarget, Skinning, SkinningPipeline,
};
use oh_tools::animation_data;
use oh_vfs::{GameInstall, Vfs};

use super::{draw_viewport, Args};

pub(super) struct AnimationApp {
    gpu: RenderState,
    renderer: PreviewRenderer,
    pipeline: SkinningPipeline,
    _assets: AssetServer,
    request: Option<assembly::CharacterRequest>,
    mesh: Option<(GpuMesh, Skinning)>,
    viewport: Option<(RenderTarget, egui::TextureId)>,
    camera: OrbitCamera,
    clip_name: String,
    skeleton: Skeleton,
    clip: Clip,
    clock: f32,
    playing: bool,
    error: Option<String>,
}

impl AnimationApp {
    pub(super) fn new(cc: &eframe::CreationContext<'_>, args: &Args, name: &str) -> Result<Self> {
        let gpu = cc
            .wgpu_render_state
            .clone()
            .context("animation viewer needs wgpu")?;
        let renderer = PreviewRenderer::new(&gpu.device, &gpu.queue);
        let pipeline = SkinningPipeline::new(&gpu.device)?;
        let root = args
            .game_dir
            .clone()
            .or_else(|| std::env::var_os("OPENHOOD_GAME_DIR").map(PathBuf::from))
            .context("provide GAME_DIR or set OPENHOOD_GAME_DIR")?;
        let mut install = GameInstall::discover(&root)?;
        if let Some(user_dir) = &args.user_dir {
            install = install.with_user_content(user_dir)?;
        }
        let vfs = Vfs::new(install.sources().to_vec())?;
        let skeleton = animation_data::adult_skeleton(&vfs)?;
        let (_, clip) = animation_data::load_clip(&vfs, &skeleton, name)?;
        let outfit = animation_data::adult_outfit(&vfs)?;
        let budget = args
            .cache_mib
            .checked_mul(1024 * 1024)
            .context("cache budget too large")?;
        let mut assets = AssetServer::new(vfs, 2, budget)?;
        assembly::register(&mut assets)?;
        let request = Some(assembly::request(&assets, &outfit, 0)?);
        Ok(Self {
            gpu,
            renderer,
            pipeline,
            _assets: assets,
            request,
            mesh: None,
            viewport: None,
            camera: OrbitCamera::default(),
            clip_name: name.to_owned(),
            skeleton,
            clip,
            clock: 0.,
            playing: true,
            error: None,
        })
    }

    fn prepare_mesh(&self, scene: &assembly::CharacterScene) -> Result<(GpuMesh, Skinning)> {
        let (mesh, weights) = animation_data::prepare_skin(scene, &self.skeleton)?;
        let materials = self.renderer.bind_images(&[]);
        let draws = vec![None; mesh.parts.len()];
        self.pipeline.upload(
            &self.gpu.device,
            &self.renderer,
            &mesh,
            (&materials, &draws),
            &weights,
            self.skeleton.joints().len(),
        )
    }
}

impl eframe::App for AnimationApp {
    fn ui(&mut self, ui: &mut egui::Ui, _: &mut eframe::Frame) {
        if let Some(scene) = self
            .request
            .as_ref()
            .and_then(assembly::CharacterRequest::scene)
        {
            match self.prepare_mesh(&scene) {
                Ok(mesh) => self.mesh = Some(mesh),
                Err(error) => self.error = Some(format!("{error:#}")),
            }
            self.request = None;
        }
        egui::Panel::top("animation-controls").show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(&self.clip_name);
                if ui
                    .button(if self.playing { "Pause" } else { "Play" })
                    .clicked()
                {
                    self.playing = !self.playing;
                }
                if ui
                    .add(
                        egui::Slider::new(&mut self.clock, 0. ..=self.clip.duration()).suffix(" s"),
                    )
                    .changed()
                {
                    self.playing = false;
                }
            });
        });
        egui::CentralPanel::default()
            .frame(egui::Frame::NONE)
            .show(ui, |ui| {
                if let Some(error) = &self.error {
                    ui.label(error);
                    return;
                }
                let Some((mesh, skin)) = &self.mesh else {
                    ui.spinner();
                    ui.ctx().request_repaint_after(Duration::from_millis(30));
                    return;
                };
                if self.playing {
                    let delta = ui.input(|input| input.stable_dt).min(0.1);
                    self.clock = (self.clock + delta).rem_euclid(self.clip.duration());
                    ui.ctx().request_repaint();
                }
                let posed = self
                    .clip
                    .sample(&self.skeleton, self.clock, Playback::Clamp)
                    .and_then(|pose| {
                        self.pipeline.dispatch(
                            &self.gpu.device,
                            &self.gpu.queue,
                            skin,
                            pose.skinning(),
                        )
                    });
                if let Err(error) = posed {
                    self.error = Some(format!("{error:#}"));
                    ui.ctx().request_repaint();
                    return;
                }
                draw_viewport(
                    ui,
                    &self.gpu,
                    &self.renderer,
                    &mut self.viewport,
                    &mut self.camera,
                    mesh,
                    false,
                );
            });
    }
}
