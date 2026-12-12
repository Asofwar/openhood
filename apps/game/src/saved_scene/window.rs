//! Present live saved-world frames without a second renderer or a CPU readback.

use std::sync::{Arc, Mutex, MutexGuard};

use anyhow::{ensure, Context, Result};
use eframe::{egui, egui_wgpu};
use glam::Vec3;
use oh_render::preview::{CameraView, RenderTarget};
use oh_ui::{
    lot_data::{
        structures::BuildingView,
        viewer::{LotCamera, OpenLot},
    },
    native::{ensure_viewport, lot_camera_input, paint_viewport},
};

use super::{
    hud, sims::Focus, CompletedSavedFrame, SavedCameraView, SavedSceneRenderer, Status,
    WgpuSetupExisting,
};

/// Shared only by the window and the saved-lot render worker. Detail requests
/// for other lots must never overwrite the displayed household frame.
#[derive(Clone)]
pub(super) struct Surface {
    pub(super) lot: u64,
    viewport: Arc<Mutex<Viewport>>,
}

impl Surface {
    pub(super) fn new(lot: u64) -> Self {
        Self {
            lot,
            viewport: Arc::default(),
        }
    }

    pub(super) fn lock(&self) -> Result<MutexGuard<'_, Viewport>> {
        self.viewport
            .lock()
            .map_err(|_| anyhow::anyhow!("live viewport lock poisoned"))
    }
}

#[derive(Default)]
struct Follow {
    selected: Option<u64>,
    active: Option<(u64, u32)>,
}

#[derive(Default)]
pub(super) struct Viewport {
    image: Option<(RenderTarget, egui::TextureId)>,
    camera: Option<LotCamera>,
    pose: Option<SavedCameraView>,
    free_camera: bool,
    follow: Option<Follow>,
    floors_below_roof: usize,
    levels: usize,
    completed_seconds: Option<f32>,
    last_progress: Option<(bool, bool, usize, Status, Status)>,
}

impl Viewport {
    pub(super) fn selected_actor(&self) -> Option<u64> {
        self.follow.as_ref()?.selected
    }

    pub(super) fn prepare(
        &mut self,
        lot: &OpenLot,
        pose: Option<SavedCameraView>,
        focus: Option<Focus>,
    ) -> Result<(&RenderTarget, CameraView, BuildingView)> {
        let (target, _) = self
            .image
            .as_ref()
            .context("live viewport has no render target")?;
        let tracking = self.follow.as_ref().is_some_and(|f| f.active.is_some());
        if self.camera.is_none()
            || (!tracking && self.pose != pose)
            || (tracking && focus.is_none())
        {
            let mut camera = lot.start;
            if let Some(pose) = pose {
                let local = |point| {
                    lot.particle_position(point, false)
                        .map(Vec3::from_array)
                        .context("cannot transform the saved camera into the active lot")
                };
                camera.aim_at(local(pose.eye)?, local(pose.target)?);
            }
            self.camera = Some(camera);
            self.free_camera = false;
            if tracking {
                self.floors_below_roof = 0;
            }
        }
        self.pose = pose;
        self.levels = lot.levels.len();
        let view = if let Some((guid, focus)) = self.selected_actor().zip(focus) {
            let camera = self.camera.as_mut().context("active lot has no camera")?;
            focus_camera(camera, focus.center)?;
            self.free_camera = true;
            self.floors_below_roof = 1 + lot
                .levels
                .iter()
                .rev()
                .position(|level| level.id == focus.level)
                .context("selected Sim has no rendered level")?;
            let follow = self.follow.as_mut().context("missing Sim camera request")?;
            if follow.active.replace((guid, focus.level)) != Some((guid, focus.level)) {
                println!(
                    "BOOT_STAGE\tLive camera following selected Sim {guid:016X} on level {}",
                    focus.level
                );
            }
            BuildingView::WallsDown(focus.level)
        } else {
            if let Some(follow) = &mut self.follow {
                if follow.active.take().is_some() {
                    println!(
                        "BOOT_STAGE\tLive camera waiting for the selected Sim on the active lot"
                    );
                }
            }
            match self
                .levels
                .checked_sub(self.floors_below_roof)
                .and_then(|i| lot.levels.get(i))
            {
                Some(level) => BuildingView::Cutaway(level.id),
                None => BuildingView::Exterior,
            }
        };
        let camera = match (pose, self.free_camera) {
            // Preserve the game's complete view, including near-vertical poses
            // outside the range of the interactive free camera.
            (Some(pose), false) => lot.view_from_world_pose(pose.eye, pose.target, target.size)?,
            _ => self
                .camera
                .context("active lot has no camera")?
                .view(target.size)?,
        };
        Ok((target, camera, view))
    }

    pub(super) fn report(&mut self, frame: &CompletedSavedFrame, seconds: Option<f32>) {
        use std::io::Write;
        self.completed_seconds = seconds;
        let status = &frame.status;
        let progress = (
            status.loading == 0,
            status.pending_resources == 0,
            status.detail_load_failures,
            frame.wall_geometry,
            frame.room_lighting,
        );
        if self.last_progress.replace(progress) != Some(progress) {
            let _ = writeln!(std::io::stdout().lock(),
                "BOOT_STAGE\tLive lot {:016X} frame {} ({} placements, {} drawn, {} loading, {} pending, {} load failures, {} issues, walls {:?}, lighting {:?}, saved camera {})",
                frame.lot_id, frame.number, status.placed, status.drawn, status.loading,
                status.pending_resources, status.detail_load_failures, status.issues.len(),
                frame.wall_geometry, frame.room_lighting, self.pose.is_some());
        }
    }

    fn controls(&mut self, ui: &egui::Ui, response: &egui::Response) -> i32 {
        if let Some(camera) = &mut self.camera {
            let eye = camera.eye;
            lot_camera_input(ui, response, camera);
            if response.dragged() || camera.eye != eye {
                self.follow = None;
                self.free_camera = true;
            }
        }
        ui.input(|input| {
            if input.key_pressed(egui::Key::Home) {
                self.follow = None;
                self.camera = None;
                self.floors_below_roof = 0;
            } else if input.key_pressed(egui::Key::PageDown) {
                self.follow = None;
                self.floors_below_roof = (self.floors_below_roof + 1).min(self.levels);
            } else if input.key_pressed(egui::Key::PageUp) {
                self.follow = None;
                self.floors_below_roof = self.floors_below_roof.saturating_sub(1);
            } else if input.key_pressed(egui::Key::F) && self.follow.is_none() {
                self.follow = Some(Follow::default());
                println!("BOOT_STAGE\tLive camera requested the selected Sim");
            }
            [
                egui::Key::Num0,
                egui::Key::Num1,
                egui::Key::Num2,
                egui::Key::Num3,
            ]
            .into_iter()
            .position(|key| input.key_pressed(key))
            .map_or(-1, |index| index as i32)
        })
    }
}

fn focus_camera(camera: &mut LotCamera, center: Vec3) -> Result<()> {
    ensure!(center.is_finite(), "invalid selected Sim model center");
    // Keep the user's heading. This view belongs solely to the live window.
    let back = camera.right().cross(Vec3::Y);
    camera.aim_at(center + back * 4.5 + Vec3::Y * 2.75, center);
    Ok(())
}

pub(crate) trait WindowDriver {
    fn advance(&mut self, speed: i32) -> Result<i64>;
    fn selected_actor(&mut self) -> Result<Option<u64>>;
}

pub(crate) struct LiveWindow {
    setup: WgpuSetupExisting,
    surface: Surface,
    source: hud::Source,
}

impl LiveWindow {
    pub(super) fn new(
        renderer: &SavedSceneRenderer,
        surface: &Surface,
        source: hud::Source,
    ) -> Self {
        Self {
            setup: WgpuSetupExisting {
                instance: renderer.instance.clone(),
                adapter: renderer.adapter.clone(),
                device: renderer.device.clone(),
                queue: renderer.queue.clone(),
            },
            surface: surface.clone(),
            source,
        }
    }

    pub(crate) fn run(self, target: Option<i64>, driver: &mut dyn WindowDriver) -> Result<i64> {
        let options = eframe::NativeOptions {
            renderer: eframe::Renderer::Wgpu,
            viewport: egui::ViewportBuilder::default().with_inner_size([1280., 720.]),
            wgpu_options: egui_wgpu::WgpuConfiguration {
                wgpu_setup: self.setup.into(),
                ..Default::default()
            },
            ..Default::default()
        };
        let mut result = Ok(0);
        eframe::run_native(
            "OpenHood · Live",
            options,
            Box::new(|cc| {
                let gpu = cc
                    .wgpu_render_state
                    .clone()
                    .context("live window requires wgpu")?;
                Ok(Box::new(LiveApp {
                    gpu,
                    surface: self.surface,
                    hud: hud::Layer::new(self.source),
                    driver,
                    target,
                    result: &mut result,
                    last_minute: None,
                }))
            }),
        )
        .map_err(|error| anyhow::anyhow!("open the live window: {error}"))?;
        result
    }
}

struct LiveApp<'a> {
    gpu: egui_wgpu::RenderState,
    surface: Surface,
    hud: hud::Layer,
    driver: &'a mut dyn WindowDriver,
    target: Option<i64>,
    result: &'a mut Result<i64>,
    last_minute: Option<u32>,
}

impl LiveApp<'_> {
    fn frame(&mut self, ui: &mut egui::Ui) -> Result<i64> {
        let (rect, response) = ui.allocate_exact_size(
            ui.available_size().max(egui::vec2(1., 1.)),
            egui::Sense::click_and_drag(),
        );
        let (id, speed, follow) = {
            let mut viewport = self.surface.lock()?;
            ensure_viewport(ui, &self.gpu, &mut viewport.image, rect);
            let speed = if self.target.is_some() {
                -1
            } else {
                viewport.controls(ui, &response)
            };
            viewport.completed_seconds = None;
            (
                viewport
                    .image
                    .as_ref()
                    .context("allocate a live render target")?
                    .1,
                speed,
                self.target.is_none() && viewport.follow.is_some(),
            )
        };

        // The managed frame calls back into our worker. Never wait for Mono
        // while holding the surface it needs to draw the frame.
        if follow {
            let selected = self.driver.selected_actor()?;
            if let Some(follow) = &mut self.surface.lock()?.follow {
                follow.selected = selected;
            }
        }
        let ticks = self.driver.advance(speed)?;
        let seconds = self
            .surface
            .lock()?
            .completed_seconds
            .context("the active lot did not deliver a timed live frame")?;
        ensure!(seconds.is_finite(), "invalid saved game clock");
        let minute = (seconds.rem_euclid(86_400.) / 60.) as u32;
        if self.last_minute != Some(minute) {
            self.last_minute = Some(minute);
            let mode = if self.target.is_some() { "P01" } else { "Live" };
            ui.ctx()
                .send_viewport_cmd(egui::ViewportCommand::Title(format!(
                    "OpenHood · {mode} · {:02}:{:02}",
                    minute / 60,
                    minute % 60
                )));
        }
        paint_viewport(ui, rect, id);
        self.hud.paint(ui, rect)?;
        Ok(ticks)
    }
}

impl eframe::App for LiveApp<'_> {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        if self.result.is_err()
            || self
                .target
                .is_some_and(|limit| self.result.as_ref().is_ok_and(|ticks| *ticks >= limit))
        {
            ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
            return;
        }
        *self.result = egui::CentralPanel::default()
            .frame(egui::Frame::NONE)
            .show(ui, |ui| self.frame(ui))
            .inner;
        ui.ctx().request_repaint();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use oh_render::preview::SceneLight;
    use oh_ui::lot_data::{
        demo,
        structures::RoofVisibility,
        viewer::{open_courtyard, LotFrameOptions},
    };

    struct ProfileDriver<F>(F);

    impl<F: FnMut(i32) -> Result<i64>> WindowDriver for ProfileDriver<F> {
        fn advance(&mut self, speed: i32) -> Result<i64> {
            (self.0)(speed)
        }

        fn selected_actor(&mut self) -> Result<Option<u64>> {
            anyhow::bail!("profiling must never request the interactive camera")
        }
    }

    fn press(key: egui::Key) -> egui::Event {
        egui::Event::Key {
            key,
            physical_key: Some(key),
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }
    }

    fn command(viewport: &mut Viewport, key: egui::Key) {
        let input = egui::RawInput {
            events: vec![press(key)],
            ..Default::default()
        };
        let mut output = egui::Context::default().run_ui(input, |ui| {
            let (_, response) =
                ui.allocate_exact_size(egui::vec2(320., 180.), egui::Sense::click_and_drag());
            response.request_focus();
            assert_eq!(viewport.controls(ui, &response), -1);
        });
        output.textures_delta.clear();
    }

    #[test]
    fn heading_and_offset_are_preserved_as_the_selected_sim_moves() -> Result<()> {
        let mut camera = LotCamera::facing(Vec3::new(1., 10., 7.), Vec3::new(5., 3., 2.));
        let heading = camera.right();
        let start = Vec3::new(8., 0.8, 4.);
        focus_camera(&mut camera, start)?;
        let eye = camera.eye;
        for delta in [Vec3::ZERO, Vec3::new(-1., 3., 2.), Vec3::new(8., -1., -5.)] {
            let center = start + delta;
            focus_camera(&mut camera, center)?;
            let view = camera.view([1280, 720])?;
            assert!(Vec3::from_array(view.target()).distance(center) < 0.0001);
            assert!(camera.right().distance(heading) < 0.0001);
            assert!(camera.eye.distance(eye + delta) < 0.0001);
        }
        assert!(focus_camera(&mut camera, Vec3::NAN).is_err());
        Ok(())
    }

    #[test]
    fn focus_is_opt_in_and_movement_floor_and_home_cancel_it() {
        let mut viewport = Viewport {
            camera: Some(LotCamera::facing(Vec3::Z, Vec3::ZERO)),
            levels: 3,
            ..Default::default()
        };
        assert!(viewport.follow.is_none());
        for key in [
            egui::Key::W,
            egui::Key::PageDown,
            egui::Key::PageUp,
            egui::Key::Home,
        ] {
            command(&mut viewport, egui::Key::F);
            assert_eq!(viewport.selected_actor(), None);
            viewport.follow.as_mut().unwrap().selected = Some(0xf000_0000_0000_0021);
            assert_eq!(viewport.selected_actor(), Some(0xf000_0000_0000_0021));
            command(&mut viewport, key);
            assert!(viewport.follow.is_none(), "{key:?}");
        }
        assert!(viewport.camera.is_none());
        assert_eq!(viewport.floors_below_roof, 0);
    }

    #[test]
    #[ignore = "requires a wgpu adapter, uses only a synthetic lot and selection"]
    fn focus_waits_for_a_ready_model_and_returns_to_the_lot_view_on_loss() -> Result<()> {
        let renderer = SavedSceneRenderer::open()?;
        let lot = open_courtyard(
            demo::courtyard(),
            (&renderer.device, &renderer.queue),
            &renderer.preview,
        )?;
        let mut viewport = Viewport {
            image: Some((
                RenderTarget::new(&renderer.device, [320, 180]),
                egui::TextureId::default(),
            )),
            ..Default::default()
        };
        let (_, saved, view) = viewport.prepare(&lot, None, None)?;
        assert_eq!(view, BuildingView::Exterior);
        command(&mut viewport, egui::Key::F);
        viewport.follow.as_mut().unwrap().selected = Some(42);
        let (_, waiting, view) = viewport.prepare(&lot, None, None)?;
        assert_eq!(waiting.eye(), saved.eye());
        assert_eq!(view, BuildingView::Exterior);
        let point = Focus {
            center: Vec3::new(3., 1., 4.),
            level: lot.levels[0].id,
        };
        let (_, followed, view) = viewport.prepare(&lot, None, Some(point))?;
        assert_eq!(view, BuildingView::WallsDown(point.level));
        assert!(Vec3::from_array(followed.target()).distance(point.center) < 0.0001);
        let (_, missing, view) = viewport.prepare(&lot, None, None)?;
        assert_eq!(missing.eye(), saved.eye());
        assert_eq!(view, BuildingView::Exterior);
        assert_eq!(viewport.selected_actor(), Some(42));
        let (_, _, view) = viewport.prepare(&lot, None, Some(point))?;
        assert_eq!(view, BuildingView::WallsDown(point.level));
        command(&mut viewport, egui::Key::Home);
        let (_, restored, view) = viewport.prepare(&lot, None, None)?;
        assert_eq!(restored.target(), saved.target());
        assert_eq!(restored.eye(), saved.eye());
        assert_eq!(view, BuildingView::Exterior);
        assert!(viewport.follow.is_none());
        Ok(())
    }

    #[test]
    #[ignore = "requires a wgpu adapter, uses only an offscreen synthetic lot"]
    fn paints_a_fresh_frame_from_the_same_device_and_rejects_a_stale_image() -> Result<()> {
        let renderer = SavedSceneRenderer::open()?;
        let mut lot = open_courtyard(
            demo::courtyard(),
            (&renderer.device, &renderer.queue),
            &renderer.preview,
        )?;
        let surface = Surface::new(7);
        let window = LiveWindow::new(&renderer, &surface, hud::Source::empty_fixture());
        let gpu = pollster::block_on(egui_wgpu::RenderState::create(
            &egui_wgpu::WgpuConfiguration {
                wgpu_setup: window.setup.into(),
                ..Default::default()
            },
            &renderer.instance,
            None,
            Default::default(),
        ))?;
        assert_eq!(gpu.device, renderer.device);
        let mut count = 0;
        let mut render = ProfileDriver(|speed| {
            assert_eq!(speed, -1);
            count += 1;
            if count == 1 {
                let mut viewport = surface.lock()?;
                let (target, camera, view) = viewport.prepare(&lot, None, None)?;
                assert_eq!(view, BuildingView::Exterior);
                assert_eq!(target.size, [320, 180]);
                let (status, _) = lot.draw(
                    (&renderer.device, &renderer.queue),
                    &renderer.preview,
                    &renderer.renderer,
                    target,
                    &camera,
                    &LotFrameOptions {
                        view,
                        roofs: RoofVisibility::ExteriorOnly,
                        light: SceneLight::default(),
                    },
                )?;
                viewport.report(
                    &CompletedSavedFrame {
                        number: 1,
                        lot_id: 7,
                        status,
                        wall_geometry: lot.wall_geometry_readiness(),
                        room_lighting: lot.lot_lighting_readiness(),
                    },
                    Some(7200.),
                );
            }
            Ok(count)
        });
        let ctx = egui::Context::default();
        let mut result = Ok(0);
        let mut app = LiveApp {
            gpu,
            surface: window.surface,
            hud: hud::Layer::new(window.source),
            driver: &mut render,
            target: Some(112_500),
            result: &mut result,
            last_minute: None,
        };
        let mut step = || {
            let mut status = None;
            let input = egui::RawInput {
                events: vec![press(egui::Key::F), press(egui::Key::Num3)],
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(320., 180.),
                )),
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |ui| status = Some(app.frame(ui)));
            output.textures_delta.clear();
            status.unwrap()
        };
        assert_eq!(step()?, 1);
        let error = step().unwrap_err();
        assert!(error.to_string().contains("timed live frame"));
        assert_eq!(app.last_minute, Some(120));
        Ok(())
    }
}
