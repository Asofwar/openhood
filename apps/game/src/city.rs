use std::{path::Path, time::Duration};

use anyhow::{Context, Result};
use eframe::{egui, egui_wgpu};
use glam::Vec3;
use oh_render::preview::{CascadeSettings, PreviewRenderer, RenderTarget, SceneRenderer};
use oh_ui::{
    lot_data::{household_demo::HouseholdSession, viewer::LotCamera},
    native::{ensure_viewport, lot_camera_input, paint_viewport},
    neighborhood::{
        demo,
        render::{CityGraphics, CityGraphicsStatus},
        CityStream, StreamSettings,
    },
};

const SETTINGS: StreamSettings = StreamSettings {
    radius: 1,
    workers: 2,
    budget_bytes: 4 * 1024 * 1024,
};
const LAWN_COLORS: [[u8; 4]; 2] = [[137, 125, 78, 255], [92, 126, 87, 255]];

pub(super) struct CityApp {
    gpu: egui_wgpu::RenderState,
    preview: PreviewRenderer,
    renderer: SceneRenderer,
    target: Option<(RenderTarget, egui::TextureId)>,
    camera: LotCamera,
    household: HouseholdSession,
    stream: CityStream,
    graphics: CityGraphics,
    frame: CityGraphicsStatus,
    last_time: Option<f64>,
    notice: Option<String>,
}

impl CityApp {
    pub(super) fn new(
        context: &eframe::CreationContext<'_>,
        household: HouseholdSession,
        edits: &Path,
    ) -> Result<Self> {
        let gpu = context
            .wgpu_render_state
            .clone()
            .context("wgpu is unavailable")?;
        let preview = PreviewRenderer::new(&gpu.device, &gpu.queue);
        let renderer = SceneRenderer::new(&gpu.device, &preview, CascadeSettings::default())?;
        super::app::interface::style(&context.egui_ctx);
        let graphics = CityGraphics::new(&gpu.device)?;
        let home = household.lot().clone();
        let stream = CityStream::new(demo::cedar_landing()?, edits, SETTINGS, move |placement| {
            if placement.id == demo::HOME_LOT {
                Ok(home.clone())
            } else {
                demo::load_lot(placement)
            }
        })?;
        let camera = camera_for(&stream, demo::DISTRICTS[0].1);
        Ok(Self {
            gpu,
            preview,
            renderer,
            target: None,
            camera,
            household,
            graphics,
            stream,
            frame: CityGraphicsStatus::default(),
            last_time: None,
            notice: None,
        })
    }

    fn camera_position(&self) -> [f64; 2] {
        [f64::from(self.camera.eye.x), f64::from(self.camera.eye.z)]
    }

    fn update(&mut self, ui: &egui::Ui) -> Result<()> {
        let now = ui.input(|input| input.time);
        let previous = self.last_time.replace(now).unwrap_or(now);
        self.household
            .advance(Duration::from_secs_f64((now - previous).clamp(0., 1.)))?;
        let scene = self.household.household.scene_mut();
        scene.take_events();
        scene.take_need_events();
        scene.take_social_events();
        scene.take_skill_events();
        scene.take_attendance_events();
        scene.take_audio_events().for_each(drop);
        if let Some(clock) = scene.calendar_mut() {
            clock.take_events().for_each(drop);
        }
        if scene.needs_ticks() {
            ui.ctx().request_repaint_after(Duration::from_millis(16));
        }
        let active = if self.home_is_active() {
            &[demo::HOME_LOT][..]
        } else {
            &[]
        };
        self.stream.update(self.camera_position(), active)
    }

    fn home_is_active(&self) -> bool {
        let household = &self.household.household;
        household
            .members()
            .any(|id| household.scene().walker(id).is_some())
    }

    fn header(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.label(
                egui::RichText::new(self.stream.neighborhood().name())
                    .size(22.)
                    .strong(),
            );
            ui.separator();
            for (label, coord) in demo::DISTRICTS {
                if ui.button(label).clicked() {
                    self.camera = camera_for(&self.stream, coord);
                    ui.ctx().request_repaint();
                }
            }
            if ui.button("Courtyard home").clicked() {
                self.camera = camera_for(&self.stream, [0, 0]);
                ui.ctx().request_repaint();
            }
        });
    }

    fn inspector(&mut self, ui: &mut egui::Ui) {
        let metrics = self.stream.metrics();
        ui.heading("Neighborhood");
        ui.label(format!(
            "Cells  {} ready / {} requested",
            metrics.ready_cells, metrics.requested_cells
        ));
        ui.label(format!(
            "Drawn  {} · Decoding {}",
            self.frame.rendered_cells, metrics.pending_decodes
        ));
        ui.label(format!(
            "Cell memory  {:.2} / {:.0} MiB",
            mib(metrics.resident_bytes as u64),
            mib(metrics.budget_bytes as u64)
        ));
        ui.label(format!(
            "GPU scenery  {:.2} / {:.0} MiB",
            mib(self.frame.gpu_bytes),
            mib(self.frame.gpu_budget as u64)
        ));
        if let Some(wait) = self.frame.last_visible_wait {
            ui.label(format!(
                "Latest surface wait  {:.1} ms",
                wait.as_secs_f64() * 1_000.
            ));
        }
        if self.home_is_active() {
            ui.label("Courtyard home held · household on site");
        }
        if let Some(coord) = self.stream.neighborhood().cell_at(self.camera_position()) {
            ui.separator();
            ui.heading(format!("Cell {}, {}", coord[0], coord[1]));
            self.active_cell(ui, coord);
        }
        if let Some((coord, reason)) = self.graphics.failures().next() {
            ui.label(format!("Cell {}, {} · {reason}", coord[0], coord[1]));
        }
        if let Some(notice) = &self.notice {
            ui.separator();
            ui.label(notice);
        }
    }

    fn active_cell(&mut self, ui: &mut egui::Ui, coord: [i32; 2]) {
        if let Some(cell) = self.stream.ready(coord) {
            let mut edit = None;
            for lot in &cell.lots {
                ui.horizontal(|ui| {
                    ui.label(format!("Lot {}", lot.placement.id));
                    if ui.button("Repaint lawn").clicked() {
                        edit = Some((lot.placement.id, lot.spec.clone()));
                    }
                });
            }
            if let Some((id, mut lot)) = edit {
                drop(cell);
                let material = lot
                    .materials
                    .iter_mut()
                    .find(|material| material.id == lot.terrain.material);
                if let Some(material) = material {
                    material.color = LAWN_COLORS[usize::from(material.color == LAWN_COLORS[0])];
                }
                self.notice = Some(match self.stream.save_lot(id, lot) {
                    Ok(()) => format!("Lot {id} edit saved"),
                    Err(error) => format!("Could not save lot {id}: {error:#}"),
                });
                ui.ctx().request_repaint();
            }
        } else if let Some(error) = self.stream.failure(coord) {
            ui.label(error.as_ref());
            if ui.button("Retry cell").clicked() {
                self.stream.retry(coord);
                ui.ctx().request_repaint();
            }
        }
    }

    fn viewport(&mut self, ui: &mut egui::Ui) -> Result<()> {
        let (rect, response) = ui.allocate_exact_size(
            ui.available_size().max(egui::Vec2::splat(1.)),
            egui::Sense::click_and_drag(),
        );
        lot_camera_input(ui, &response, &mut self.camera);
        ensure_viewport(ui, &self.gpu, &mut self.target, rect);
        let Some((target, texture)) = &self.target else {
            return Ok(());
        };
        self.frame = self.graphics.draw(
            (&self.gpu.device, &self.gpu.queue),
            &self.preview,
            &self.renderer,
            target,
            &self.camera.view(target.size)?,
            &self.stream,
        )?;
        let stream = self.stream.metrics();
        let shown =
            self.frame.rendered_cells + stream.failed_cells + self.graphics.failures().count();
        if stream.requested_cells > shown || self.frame.pending_objects > 0 {
            ui.ctx().request_repaint_after(Duration::from_millis(16));
        }
        paint_viewport(ui, rect, *texture);
        Ok(())
    }
}

impl eframe::App for CityApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        if let Err(error) = self.update(ui) {
            self.notice = Some(format!("Neighborhood update: {error:#}"));
        }
        egui::Panel::top("city-header")
            .frame(city_panel(16, 9))
            .show(ui, |ui| self.header(ui));
        egui::Panel::left("city-inspector")
            .resizable(false)
            .default_size(260.)
            .frame(city_panel(16, 12))
            .show(ui, |ui| self.inspector(ui));
        egui::Panel::bottom("city-controls")
            .frame(city_panel(16, 6))
            .show(ui, |ui| {
                ui.label("Drag to look · Scroll to zoom · WASD move · Q/E height");
            });
        egui::CentralPanel::default()
            .frame(egui::Frame::NONE)
            .show(ui, |ui| {
                if let Err(error) = self.viewport(ui) {
                    ui.label(format!("Cannot draw the neighborhood: {error:#}"));
                }
            });
    }
}

fn camera_for(stream: &CityStream, coord: [i32; 2]) -> LotCamera {
    let [left, top] = stream.neighborhood().cell_origin(coord);
    let center = Vec3::new(left as f32 + 19., 0., top as f32 + 19.);
    let interior = if coord[0] < 2 { 1. } else { -1. };
    LotCamera::facing(
        center + Vec3::new(-10. * interior, 55., 10.),
        center + Vec3::new(14. * interior, 0., -2.),
    )
}

fn city_panel(horizontal: i8, vertical: i8) -> egui::Frame {
    egui::Frame::new()
        .fill(egui::Color32::from_rgb(25, 37, 35))
        .inner_margin(egui::Margin::symmetric(horizontal, vertical))
}

fn mib(bytes: u64) -> f64 {
    bytes as f64 / (1024. * 1024.)
}
