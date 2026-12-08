use std::{collections::BTreeMap, path::PathBuf, time::Duration};

use anyhow::{Context, Result};
use eframe::{egui, egui_wgpu};
use glam::{Mat4, Vec3};
use oh_render::preview::{
    CascadeSettings, PreviewRenderer, RenderTarget, SceneLight, SceneRenderer, Skinning,
    SkinningPipeline,
};
use oh_sim::{
    clock::GameSpeed,
    social::{SocialAction, SocialOutcome},
};
use oh_ui::{
    character_demo::{self, OutfitColor},
    lot_data::{
        character_demo::capture_actor,
        demo::actions,
        household_demo::HouseholdSession,
        output::LotAudio,
        structures::{BuildingView, RoofVisibility},
        viewer::{open_courtyard, LotCamera, LotFrameOptions, OpenLot},
    },
    native::{ensure_viewport, lot_camera_input, paint_viewport},
    viewer,
};
use oh_vfs::Vfs;

#[path = "interface.rs"]
mod interface;

enum Command {
    Select(u32),
    Speed(GameSpeed),
    Autonomy(bool),
    Rest,
    Water,
    Social(u32, SocialAction),
    Cancel(u64),
    Stop,
    New,
    Save,
    Load,
    Focus,
    ResetCamera,
}

struct ActorGraphics {
    pipeline: SkinningPipeline,
    skin: Skinning,
    palette: Vec<Mat4>,
}

pub(super) struct GameApp {
    gpu: egui_wgpu::RenderState,
    preview: PreviewRenderer,
    renderer: SceneRenderer,
    target: Option<(RenderTarget, egui::TextureId)>,
    lot: OpenLot,
    actors: BTreeMap<u32, ActorGraphics>,
    camera: LotCamera,
    view: BuildingView,
    session: HouseholdSession,
    tuning: Option<Vfs>,
    slot: String,
    show_slot: bool,
    feedback: Option<(String, bool)>,
    last_time: Option<f64>,
    audio: LotAudio,
}

impl GameApp {
    pub(super) fn new(
        context: &eframe::CreationContext<'_>,
        session: HouseholdSession,
        tuning: Option<Vfs>,
        slot: PathBuf,
    ) -> Result<Self> {
        let gpu = context
            .wgpu_render_state
            .clone()
            .context("wgpu is unavailable")?;
        let preview = PreviewRenderer::new(&gpu.device, &gpu.queue);
        let renderer = SceneRenderer::new(&gpu.device, &preview, CascadeSettings::default())?;
        let (lot, actors) = Self::graphics(&gpu, &preview, &session)?;
        interface::style(&context.egui_ctx);
        let camera = lot.start;
        let audio = LotAudio::new();
        audio.volume(0.65);
        Ok(Self {
            gpu,
            preview,
            renderer,
            target: None,
            lot,
            actors,
            camera,
            view: BuildingView::Cutaway(1),
            session,
            tuning,
            slot: slot.to_string_lossy().into_owned(),
            show_slot: false,
            feedback: None,
            last_time: None,
            audio,
        })
    }

    fn graphics(
        gpu: &egui_wgpu::RenderState,
        preview: &PreviewRenderer,
        session: &HouseholdSession,
    ) -> Result<(OpenLot, BTreeMap<u32, ActorGraphics>)> {
        let device = (&gpu.device, &gpu.queue);
        let mut lot = open_courtyard(session.lot().clone(), device, preview)?;
        let rig = oh_anim::demo::skeleton()?;
        let mut actors = BTreeMap::new();
        for id in session.household.members() {
            let outfit = if id == actions::ACTOR {
                OutfitColor::Blue
            } else {
                OutfitColor::Ochre
            };
            let (mesh, pipeline, skin) =
                character_demo::for_lot_with_outfit(device, preview, &rig, outfit)?;
            lot.set_actor_mesh(id, mesh);
            actors.insert(
                id,
                ActorGraphics {
                    pipeline,
                    skin,
                    palette: Vec::new(),
                },
            );
        }
        Ok((lot, actors))
    }

    fn replace_session(&mut self, session: HouseholdSession) -> Result<()> {
        let (lot, actors) = Self::graphics(&self.gpu, &self.preview, &session)?;
        self.camera = lot.start;
        self.view = BuildingView::Cutaway(1);
        self.lot = lot;
        self.actors = actors;
        self.session = session;
        self.last_time = None;
        self.audio.reset();
        self.audio.volume(0.65);
        Ok(())
    }

    fn command(&mut self, command: Command) -> Result<Option<&'static str>> {
        let household = &mut self.session.household;
        let id = household.selected();
        match command {
            Command::Select(id) => household.select(id)?,
            Command::Speed(speed) => household
                .scene_mut()
                .calendar_mut()
                .context("missing calendar")?
                .set_speed(speed),
            Command::Autonomy(enabled) => household.set_selected_autonomy(enabled)?,
            Command::Rest => {
                household.enqueue_selected(actions::REST.0, actions::REST.1)?;
            }
            Command::Water => {
                household.enqueue_selected(actions::WATER.0, actions::WATER.1)?;
            }
            Command::Social(peer, action) => {
                household.enqueue_social_selected(peer, action)?;
            }
            Command::Cancel(ticket) => {
                household.scene_mut().cancel(id, ticket);
            }
            Command::Stop => household.stop_selected(),
            Command::Focus => {
                if let Some(walker) = household.scene().walker(id) {
                    let target = walker.current().position + Vec3::Y;
                    self.camera = LotCamera::facing(target + Vec3::new(4.5, 3.2, 5.5), target);
                    self.view = BuildingView::Cutaway(walker.current().level);
                }
            }
            Command::ResetCamera => self.camera = self.lot.start,
            Command::New => {
                self.replace_session(HouseholdSession::new_at(
                    self.tuning.as_ref(),
                    super::MORNING_MINUTE,
                )?)?;
                return Ok(Some("New game started"));
            }
            Command::Save => {
                self.session
                    .save(PathBuf::from(self.slot.trim()).as_path())?;
                return Ok(Some("Household saved"));
            }
            Command::Load => {
                self.replace_session(HouseholdSession::load(
                    PathBuf::from(self.slot.trim()).as_path(),
                )?)?;
                return Ok(Some("Household loaded"));
            }
        }
        Ok(None)
    }

    fn tick(&mut self, ui: &egui::Ui) -> Result<()> {
        let now = ui.input(|input| input.time);
        let previous = self.last_time.replace(now).unwrap_or(now);
        self.session
            .advance(Duration::from_secs_f64((now - previous).clamp(0., 1.)))?;
        let scene = self.session.household.scene_mut();
        self.audio.publish(scene.take_audio_events());
        scene.take_events();
        scene.take_need_events();
        scene.take_skill_events();
        if let Some(event) = scene.take_social_events().last() {
            self.feedback = Some((
                interface::social_feedback(*event),
                event.outcome != SocialOutcome::Completed,
            ));
        }
        if let Some(event) = scene.take_attendance_events().last() {
            self.feedback = Some((interface::attendance_feedback(*event), false));
        }
        if let Some(clock) = scene.calendar_mut() {
            clock.take_events().for_each(drop);
        }
        if scene.needs_ticks() {
            ui.ctx().request_repaint();
        }
        Ok(())
    }

    fn draw(&mut self, ui: &mut egui::Ui) {
        let (rect, response) = ui.allocate_exact_size(
            ui.available_size().max(egui::vec2(1., 1.)),
            egui::Sense::click_and_drag(),
        );
        lot_camera_input(ui, &response, &mut self.camera);
        ensure_viewport(ui, &self.gpu, &mut self.target, rect);
        self.audio.listener(&self.camera);
        let Some((target, texture)) = &self.target else {
            return;
        };
        let scene = self.session.household.scene();
        let device = (&self.gpu.device, &self.gpu.queue);
        let result = (|| -> Result<_> {
            for (&id, graphics) in &mut self.actors {
                let present = scene.walker(id).is_some();
                self.lot.set_actor_visible(id, present);
                if present {
                    let scale = if id == actions::ACTOR { 1. } else { 0.86 };
                    let frame = self
                        .lot
                        .publish_character(capture_actor(scene, id, scale)?)?;
                    graphics.palette.clear();
                    graphics
                        .palette
                        .extend(frame.palette.iter().map(Mat4::from_cols_array));
                    graphics.pipeline.dispatch(
                        device.0,
                        device.1,
                        &graphics.skin,
                        &graphics.palette,
                    )?;
                }
            }
            self.lot.draw(
                device,
                &self.preview,
                &self.renderer,
                target,
                &self.camera.view(target.size)?,
                &LotFrameOptions {
                    view: self.view,
                    roofs: if self.view == BuildingView::Exterior {
                        RoofVisibility::ExteriorOnly
                    } else {
                        RoofVisibility::Hidden
                    },
                    light: SceneLight::default(),
                    submission: Default::default(),
                },
            )
        })();
        match result {
            Ok((status, _)) => {
                if status.pending_resources > 0 || status.loading > 0 {
                    ui.ctx().request_repaint_after(Duration::from_millis(32));
                }
                paint_viewport(ui, rect, *texture);
            }
            Err(error) => viewer::viewport_message(
                ui,
                &format!("Cannot draw the courtyard: {error:#}"),
                false,
            ),
        }
    }
}

impl eframe::App for GameApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        if let Err(error) = self.tick(ui) {
            let _ = self.command(Command::Speed(GameSpeed::Paused));
            self.feedback = Some((format!("Simulation paused: {error:#}"), true));
        }
        interface::show(self, ui);
    }
}
