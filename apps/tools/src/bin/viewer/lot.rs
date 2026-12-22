use std::{
    path::PathBuf,
    sync::{mpsc, Arc},
    thread,
    time::Duration,
};

use anyhow::{Context, Result};
use eframe::{egui, egui_wgpu};
use glam::{Mat4, Vec3};
use oh_render::preview::{
    wgpu, CascadeSettings, PreviewRenderer, RenderTarget, SceneLight, SceneRenderer, Skinning,
    SkinningPipeline,
};
use oh_sim::{
    interactions::{Event, EventKind, Outcome, Phase},
    locomotion::{WalkState, Walker},
    needs::{Decision, Need, NeedEventKind},
};
use oh_tools::lot_data::{
    character_demo::{AudioCounts, CourtyardSession},
    demo,
    structures::{BuildingView, RoofVisibility},
    viewer::{open_lot_with_install, LotCamera, LotFrameOptions, LotFrameStatus, OpenLot},
};
use oh_ui::viewer;

use super::{ensure_viewport, paint_viewport};
use demo::actions::{ACTOR, REST, WATER};

use oh_ui::{lot_data::output::LotAudio, native::lot_camera_input};

type OpenRequest = (u64, String);
type OpenResult = (u64, Result<OpenedLot>);

struct OpenedLot {
    lot: OpenLot,
    clear_noon_direction: Option<[f32; 3]>,
}

#[derive(Default)]
struct LatestOpen {
    issued: u64,
    pending: Option<u64>,
}

impl LatestOpen {
    fn issue(&mut self) -> u64 {
        self.issued += 1;
        self.pending = Some(self.issued);
        self.issued
    }

    fn accept(&mut self, result: u64) -> bool {
        if self.pending == Some(result) {
            self.pending = None;
            true
        } else {
            false
        }
    }
}

pub(super) struct LotApp {
    source: String,
    request_name: String,
    requests: mpsc::Sender<OpenRequest>,
    results: mpsc::Receiver<OpenResult>,
    latest: LatestOpen,
    open_error: Option<String>,
    render_error: Option<String>,
    loaded: Option<OpenLot>,
    frame_status: LotFrameStatus,
    camera: Option<LotCamera>,
    options: LotFrameOptions,
    gpu: egui_wgpu::RenderState,
    preview: Arc<PreviewRenderer>,
    renderer: SceneRenderer,
    target: Option<(RenderTarget, egui::TextureId)>,
    walker: Option<WalkDemo>,
    follow_walker: bool,
    autonomy: bool,
    volume: f32,
    start_character: bool,
    clear_noon: bool,
}

struct WalkDemo {
    session: CourtyardSession,
    pipeline: SkinningPipeline,
    skin: Skinning,
    palette: Vec<Mat4>,
    last_frame: f64,
    last_result: Option<Event>,
    decision: Option<Decision>,
    audio: LotAudio,
    audio_counts: AudioCounts,
}

impl WalkDemo {
    fn new(
        lot: &mut OpenLot,
        gpu: (&wgpu::Device, &wgpu::Queue),
        preview: &PreviewRenderer,
        now: f64,
        autonomous: bool,
    ) -> Result<Self> {
        let courtyard = lot.simulation_lot().context("missing ECS lot")?;
        let session = CourtyardSession::new(&courtyard, autonomous)?;
        let rig = session
            .interactions
            .walker(ACTOR)
            .context("Courtyard actor is missing")?
            .skeleton();
        let (mesh, pipeline, skin) = oh_ui::character_demo::for_lot(gpu, preview, rig)?;
        let mut demo = Self {
            session,
            pipeline,
            skin,
            palette: Vec::new(),
            last_frame: now,
            last_result: None,
            decision: None,
            audio: LotAudio::new(),
            audio_counts: AudioCounts::default(),
        };
        demo.update(lot, gpu, now)?;
        lot.set_character(mesh);
        Ok(demo)
    }

    fn replay(&mut self, now: f64) -> Result<()> {
        let [start, target] = demo::NAVIGATION_ROUTE;
        let actor = Walker::courtyard(&self.session.nav, start)?;
        self.session.interactions.reset_walker(ACTOR, actor)?;
        self.session
            .interactions
            .walk_to(&self.session.nav, ACTOR, &[target])?;
        self.last_result = None;
        self.last_frame = now;
        Ok(())
    }

    fn update(
        &mut self,
        lot: &mut OpenLot,
        (device, queue): (&wgpu::Device, &wgpu::Queue),
        now: f64,
    ) -> Result<Vec3> {
        let elapsed = Duration::from_secs_f64((now - self.last_frame).clamp(0., 0.25));
        self.last_frame = now;
        self.session.advance(elapsed)?;
        let counts = &mut self.audio_counts;
        self.audio.publish(
            self.session
                .interactions
                .take_audio_events()
                .inspect(|event| counts.observe(*event)),
        );
        for event in self.session.interactions.take_need_events() {
            if let NeedEventKind::Decision(decision) = event.kind {
                self.decision = Some(decision);
            }
        }
        for event in self.session.interactions.take_events() {
            if matches!(event.kind, EventKind::Finished(_)) {
                self.last_result = Some(event);
            }
        }
        let frame = lot.publish_character(self.session.capture()?)?;
        self.palette.clear();
        self.palette
            .extend(frame.palette.iter().map(Mat4::from_cols_array));
        self.pipeline
            .dispatch(device, queue, &self.skin, &self.palette)?;
        Ok(Vec3::from_array(frame.position))
    }
}

impl LotApp {
    pub(super) fn new(
        cc: &eframe::CreationContext<'_>,
        preset: String,
        (sources, game_dir, user_dir): (Vec<PathBuf>, Option<PathBuf>, Option<PathBuf>),
        locale: u8,
        cache_mib: usize,
        start_character: bool,
        clear_noon: bool,
    ) -> Result<Self> {
        let gpu = cc
            .wgpu_render_state
            .clone()
            .context("wgpu is unavailable")?;
        let preview = Arc::new(PreviewRenderer::new(&gpu.device, &gpu.queue));
        let renderer = SceneRenderer::new(&gpu.device, &preview, CascadeSettings::default())?;
        let budget = cache_mib
            .checked_mul(1024 * 1024)
            .context("lot cache budget is too large")?;
        let (requests, incoming) = mpsc::channel::<OpenRequest>();
        let (outgoing, results) = mpsc::channel();
        let (device, queue) = (gpu.device.clone(), gpu.queue.clone());
        let worker_preview = Arc::clone(&preview);
        let context = cc.egui_ctx.clone();
        thread::Builder::new()
            .name("openhood-lot-open".into())
            .spawn(move || {
                while let Ok(first) = incoming.recv() {
                    let (id, source) = incoming.try_iter().last().unwrap_or(first);
                    let result = open_lot_with_install(
                        &source,
                        &sources,
                        (game_dir.as_deref(), user_dir.as_deref()),
                        locale,
                        budget,
                        (&device, &queue),
                        &worker_preview,
                    )
                    .and_then(|mut lot| {
                        let clear_noon_direction = clear_noon
                            .then(|| lot.configure_clear_noon_lighting())
                            .transpose()
                            .context("Cannot use clear-noon lighting")?;
                        Ok(OpenedLot {
                            lot,
                            clear_noon_direction,
                        })
                    });
                    if outgoing.send((id, result)).is_err() {
                        break;
                    }
                    context.request_repaint();
                }
            })?;
        let mut app = Self {
            source: preset,
            request_name: String::new(),
            requests,
            results,
            latest: LatestOpen::default(),
            open_error: None,
            render_error: None,
            loaded: None,
            frame_status: LotFrameStatus::default(),
            camera: None,
            options: LotFrameOptions {
                view: BuildingView::Exterior,
                roofs: RoofVisibility::ExteriorOnly,
                light: SceneLight::default(),
            },
            gpu,
            preview,
            renderer,
            target: None,
            walker: None,
            follow_walker: true,
            autonomy: false,
            volume: 0.65,
            start_character,
            clear_noon,
        };
        app.request();
        Ok(app)
    }

    fn request(&mut self) {
        let source = self.source.trim();
        let id = self.latest.issue();
        if source.is_empty() {
            self.latest.accept(id);
            self.open_error = Some("Enter a preset or a path to a lot JSON file.".into());
            return;
        }
        self.request_name = source.to_owned();
        self.open_error = None;
        if self.requests.send((id, self.request_name.clone())).is_err() {
            self.latest.accept(id);
            self.open_error = Some("The lot loader is unavailable.".into());
        }
    }

    fn receive(&mut self, now: f64) {
        for (id, result) in self.results.try_iter() {
            if !self.latest.accept(id) {
                continue;
            }
            match result {
                Ok(OpenedLot {
                    mut lot,
                    clear_noon_direction,
                }) => {
                    self.walker = None;
                    self.autonomy = self.start_character && lot.is_demo;
                    self.open_error = None;
                    if self.autonomy {
                        match WalkDemo::new(
                            &mut lot,
                            (&self.gpu.device, &self.gpu.queue),
                            &self.preview,
                            now,
                            true,
                        ) {
                            Ok(walker) => self.walker = Some(walker),
                            Err(error) => self.open_error = Some(format!("{error:#}")),
                        }
                    }
                    self.camera = Some(lot.start);
                    self.options.view = if lot.has_saved_exterior() {
                        BuildingView::SavedExterior
                    } else {
                        BuildingView::Exterior
                    };
                    self.loaded = Some(lot);
                    self.frame_status = LotFrameStatus::default();
                    self.options.light.toward_light =
                        clear_noon_direction.unwrap_or_else(|| SceneLight::default().toward_light);
                    self.render_error = None;
                }
                Err(error) => self.open_error = Some(format!("{error:#}")),
            }
        }
    }

    fn header(&mut self, ui: &mut egui::Ui) {
        if viewer::header_for(ui, "Lot viewer", self.loaded.is_some()) {
            self.camera = self.loaded.as_ref().map(|lot| lot.start);
        }
        ui.add_space(8.);
        ui.horizontal(|ui| {
            let source_label = ui.label("Preset or lot file");
            let width = (ui.available_width() - 148.).max(180.);
            let source = ui
                .add(egui::TextEdit::singleline(&mut self.source).desired_width(width))
                .labelled_by(source_label.id);
            let enter =
                source.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter));
            if ui.button("Open").clicked() || enter {
                self.request();
            }
            if !self.clear_noon && ui.button("Open demo").clicked() {
                self.source = demo::PRESET.into();
                self.request();
            }
        });
    }

    fn inspector(&mut self, ui: &mut egui::Ui) {
        if let Some(lot) = &self.loaded {
            ui.heading(&lot.title);
            ui.add_space(12.);
            egui::ComboBox::from_label("View")
                .selected_text(match self.options.view {
                    BuildingView::SavedExterior => "Saved exterior".into(),
                    BuildingView::Exterior => "Exterior".into(),
                    BuildingView::WallsUp(id) => format!("Level {id}, walls up"),
                    BuildingView::Cutaway(id) => format!("Level {id}"),
                    BuildingView::WallsDown(id) => format!("Level {id}, walls down"),
                })
                .show_ui(ui, |ui| {
                    if lot.has_saved_exterior() {
                        ui.selectable_value(
                            &mut self.options.view,
                            BuildingView::SavedExterior,
                            "Saved exterior",
                        );
                    }
                    ui.selectable_value(&mut self.options.view, BuildingView::Exterior, "Exterior");
                    for level in &lot.levels {
                        ui.selectable_value(
                            &mut self.options.view,
                            BuildingView::Cutaway(level.id),
                            format!("Level {}", level.id),
                        );
                        ui.selectable_value(
                            &mut self.options.view,
                            BuildingView::WallsUp(level.id),
                            format!("Level {}, walls up", level.id),
                        );
                        ui.selectable_value(
                            &mut self.options.view,
                            BuildingView::WallsDown(level.id),
                            format!("Level {}, walls down", level.id),
                        );
                    }
                });
            if self.options.view != BuildingView::SavedExterior {
                egui::ComboBox::from_label("Roof")
                    .selected_text(roof_label(self.options.roofs))
                    .show_ui(ui, |ui| {
                        for mode in [
                            RoofVisibility::ExteriorOnly,
                            RoofVisibility::Always,
                            RoofVisibility::Hidden,
                        ] {
                            ui.selectable_value(&mut self.options.roofs, mode, roof_label(mode));
                        }
                    });
            }
            ui.checkbox(&mut self.options.light.shadows, "Shadows");
            if self.clear_noon {
                ui.label("Clear noon");
            }
            if lot.is_demo {
                self.walk_controls(ui);
            }
            ui.add_space(12.);
            ui.separator();
            ui.add_space(10.);
            if self.options.view != BuildingView::SavedExterior {
                ui.strong("Objects");
                ui.label(format!(
                    "{} visible of {}",
                    self.frame_status.drawn, self.frame_status.placed
                ));
                if self.frame_status.loading != 0 {
                    ui.label(format!("{} loading", self.frame_status.loading));
                }
                if self.frame_status.over_budget != 0 {
                    ui.label(format!(
                        "{} skipped by GPU budget",
                        self.frame_status.over_budget
                    ));
                }
            }
            if !self.frame_status.issues.is_empty() {
                let count = self.frame_status.issues.len();
                let heading = match (count, self.frame_status.expected_omissions) {
                    (1, 1) => "1 expected omission".into(),
                    (1, 0) => "1 resource issue".into(),
                    _ => format!("{count} resource issues"),
                };
                egui::CollapsingHeader::new(heading).show(ui, |ui| {
                    for issue in &self.frame_status.issues {
                        ui.label(issue);
                    }
                });
            }
        }
        if self.latest.pending.is_some() {
            ui.add_space(10.);
            ui.label(format!("Opening {}…", self.request_name));
        }
        if let Some(error) = self.open_error.as_ref().or(self.render_error.as_ref()) {
            ui.add_space(8.);
            ui.colored_label(ui.visuals().error_fg_color, error);
        }
        if let Some(camera) = &self.camera {
            ui.add_space(12.);
            ui.separator();
            ui.add_space(10.);
            ui.strong("Camera");
            ui.label("Drag to look · Scroll to fly");
            ui.label("WASD move · Q / E down / up");
            ui.label("Hold Shift to move faster");
            ui.add_space(5.);
            ui.monospace(format!(
                "X {:.1}  Y {:.1}  Z {:.1}",
                camera.eye.x, camera.eye.y, camera.eye.z
            ));
        }
    }

    fn walk_controls(&mut self, ui: &mut egui::Ui) {
        let now = ui.input(|input| input.time);
        let busy = self.walker.as_ref().is_some_and(|walk| {
            let scene = &walk.session.interactions;
            scene.phase(ACTOR).is_some() || scene.queued(ACTOR) > 0
        });
        let action = ui
            .horizontal(|ui| {
                let rest = ui.button("Rest on bench").clicked();
                let water = ui.button("Water plants").clicked();
                if rest {
                    Some(REST)
                } else if water {
                    Some(WATER)
                } else {
                    None
                }
            })
            .inner;
        let (replay, stop) = ui
            .horizontal(|ui| {
                let label = if self.walker.is_some() {
                    "Replay walk"
                } else {
                    "Walk Courtyard"
                };
                let available = self
                    .walker
                    .as_ref()
                    .is_some_and(|walk| walk.session.interactions.needs_ticks());
                (
                    ui.add_enabled(!busy, egui::Button::new(label)).clicked(),
                    ui.add_enabled(available, egui::Button::new("Stop"))
                        .clicked(),
                )
            })
            .inner;
        let autonomy_changed = ui.checkbox(&mut self.autonomy, "Autonomy").changed();
        if (replay || action.is_some() || self.autonomy) && self.walker.is_none() {
            if let Some(lot) = &mut self.loaded {
                match WalkDemo::new(
                    lot,
                    (&self.gpu.device, &self.gpu.queue),
                    &self.preview,
                    now,
                    self.autonomy,
                ) {
                    Ok(walk) => self.walker = Some(walk),
                    Err(error) => self.open_error = Some(format!("{error:#}")),
                }
            }
        }
        if let Some(walk) = &mut self.walker {
            if !walk.audio.available() {
                ui.label("Audio output unavailable");
            }
            ui.add(egui::Slider::new(&mut self.volume, 0. ..=1.).text("Volume"));
            if autonomy_changed {
                if let Err(error) = walk.session.interactions.set_autonomy(ACTOR, self.autonomy) {
                    self.open_error = Some(format!("{error:#}"));
                }
                walk.decision = None;
            }
            let result = if replay {
                walk.replay(now)
            } else if let Some((action, target)) = action {
                walk.last_result = None;
                walk.session
                    .interactions
                    .enqueue(ACTOR, action, target)
                    .map(|_| ())
            } else {
                Ok(())
            };
            if let Err(error) = result {
                self.open_error = Some(format!("{error:#}"));
            }
            let scene = &mut walk.session.interactions;
            if stop {
                scene.stop(ACTOR);
            }
            ui.checkbox(&mut self.follow_walker, "Follow walker");
            if let Some(actor) = scene.walker(ACTOR) {
                let sample = actor.current();
                let label = match scene.phase(ACTOR) {
                    Some((_, Phase::Approaching)) => "Approaching",
                    Some((_, Phase::Executing)) => "Interacting",
                    None => match sample.state {
                        WalkState::Idle => "Standing",
                        WalkState::Starting => "Starting",
                        WalkState::Walking => "Walking",
                        WalkState::Stopping => "Stopping",
                        WalkState::Blocked => "Route blocked",
                    },
                };
                ui.label(format!("{label} · Level {}", sample.level));
                if let Some(route) = actor.route_progress() {
                    ui.label(format!(
                        "Route {}/{} · {:.1} m remaining",
                        route.segment, route.segments, route.remaining_m
                    ));
                }
            }
            let pending = scene.queued(ACTOR);
            if pending > 0 {
                ui.label(format!("{pending} queued"));
            }
            if let Some(Event {
                kind: EventKind::Finished(outcome),
                action,
                detail,
                ..
            }) = &walk.last_result
            {
                let name = action_name(*action);
                let result = match outcome {
                    Outcome::Completed => "completed",
                    Outcome::Cancelled => "cancelled",
                    _ => "failed",
                };
                ui.label(format!("{name} · {result}"));
                if let Some(detail) = detail {
                    ui.label(detail);
                }
            }
            if let Some(values) = scene.need_values(ACTOR) {
                ui.label(format!(
                    "Energy {:.1} · Engagement {:.1}",
                    f64::from(values.energy_milli) / 1000.,
                    f64::from(values.engagement_milli) / 1000.
                ));
            }
            ui.label(format!(
                "Plant care {}",
                scene.care(WATER.1).unwrap_or_default()
            ));
            if let Some(decision) = walk.decision {
                ui.label(decision_label(decision));
            }
            let sound = walk.audio_counts;
            ui.collapsing("Simulation diagnostics", |ui| {
                ui.label(format!("Tick {}", scene.tick_index()));
                ui.label(format!("Queue {pending} waiting"));
                if let Some((ticket, phase)) = scene.phase(ACTOR) {
                    ui.label(format!("Request {ticket} · {phase:?}"));
                }
                ui.label(format!("{} footfalls · {} bench", sound.steps, sound.bench));
                ui.label(format!("{} watering · {} stops", sound.water, sound.stops));
            });
        }
    }

    fn viewport(&mut self, ui: &mut egui::Ui) {
        let (Some(lot), Some(camera)) = (&mut self.loaded, &mut self.camera) else {
            let pending = self.latest.pending.is_some();
            let message = if pending {
                "Opening lot…"
            } else {
                "Open a preset or a lot JSON file to begin."
            };
            viewer::viewport_message(ui, message, pending);
            return;
        };
        let (rect, response) = ui.allocate_exact_size(
            ui.available_size().max(egui::vec2(1., 1.)),
            egui::Sense::click_and_drag(),
        );
        lot_camera_input(ui, &response, camera);
        if let Some(walk) = &mut self.walker {
            walk.audio.volume(self.volume);
            match walk.update(
                lot,
                (&self.gpu.device, &self.gpu.queue),
                ui.input(|input| input.time),
            ) {
                Ok(position) => {
                    if walk.session.interactions.needs_ticks() {
                        ui.ctx().request_repaint();
                    } else {
                        ui.ctx().request_repaint_after(Duration::from_millis(100));
                    }
                    if let Some(actor) = walk
                        .session
                        .interactions
                        .walker(ACTOR)
                        .filter(|_| self.follow_walker)
                    {
                        *camera = LotCamera::facing(
                            position + Vec3::new(3.2, 2.4, 3.4),
                            position + Vec3::Y,
                        );
                        self.options.view = BuildingView::Cutaway(actor.current().level);
                        self.options.roofs = RoofVisibility::Hidden;
                    }
                    walk.audio.listener(camera);
                }
                Err(error) => {
                    viewer::viewport_message(ui, &format!("{error:#}"), false);
                    return;
                }
            }
        }
        ensure_viewport(ui, &self.gpu, &mut self.target, rect);
        let Some((target, id)) = &self.target else {
            return;
        };
        let drawn = camera.view(target.size).and_then(|view| {
            lot.draw(
                (&self.gpu.device, &self.gpu.queue),
                &self.preview,
                &self.renderer,
                target,
                &view,
                &self.options,
            )
        });
        match drawn {
            Ok((status, _)) => {
                if status.pending_resources > 0 || status.loading > 0 {
                    ui.ctx().request_repaint_after(Duration::from_millis(32));
                } else if status.drawn != self.frame_status.drawn
                    || status.issues != self.frame_status.issues
                    || self.render_error.is_some()
                {
                    ui.ctx().request_repaint();
                }
                if let Some(delay) = status.next_animation_frame {
                    ui.ctx().request_repaint_after(delay);
                }
                self.frame_status = status;
                self.render_error = None;
                paint_viewport(ui, rect, *id);
            }
            Err(error) => {
                let error = format!("{error:#}");
                viewer::viewport_message(ui, &error, false);
                if self.render_error.as_deref() != Some(&error) {
                    ui.ctx().request_repaint();
                }
                self.render_error = Some(error);
            }
        }
    }
}

impl eframe::App for LotApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.receive(ui.input(|input| input.time));
        egui::Panel::top("lot-title")
            .resizable(false)
            .frame(viewer::panel_frame())
            .show(ui, |ui| self.header(ui));
        egui::Panel::left("lot-inspector")
            .resizable(false)
            .exact_size(240.)
            .frame(viewer::panel_frame())
            .show(ui, |ui| {
                egui::ScrollArea::vertical().show(ui, |ui| self.inspector(ui));
            });
        egui::CentralPanel::default()
            .frame(egui::Frame::NONE)
            .show(ui, |ui| self.viewport(ui));
    }
}

fn action_name(action: u32) -> &'static str {
    if action == REST.0 {
        "Rest on bench"
    } else {
        "Water plants"
    }
}

fn decision_label(decision: Decision) -> String {
    match decision {
        Decision::Selected(choice) => {
            let need = match choice.need {
                Need::Energy => "Low energy",
                Need::Engagement => "Low engagement",
            };
            format!(
                "{need} · {} ({:.1} m)",
                action_name(choice.action),
                f64::from(choice.distance_mm) / 1000.
            )
        }
        Decision::Satisfied => "Needs satisfied".into(),
        Decision::Unavailable(counts) => {
            let reasons: Vec<_> = [
                (counts.missing > 0, "missing"),
                (counts.busy > 0, "busy"),
                (counts.unreachable > 0, "unreachable"),
                (counts.too_far > 0, "too far"),
            ]
            .into_iter()
            .filter_map(|(present, label)| present.then_some(label))
            .collect();
            format!("Waiting · {}", reasons.join(", "))
        }
        Decision::Player { action, .. } => format!("Player command · {}", action_name(action)),
    }
}

fn roof_label(mode: RoofVisibility) -> &'static str {
    match mode {
        RoofVisibility::ExteriorOnly => "Exterior only",
        RoofVisibility::Always => "Always visible",
        RoofVisibility::Hidden => "Hidden",
    }
}

#[cfg(test)]
mod tests {
    use super::LatestOpen;

    #[test]
    fn stale_open_results_never_replace_the_latest_request() {
        let mut latest = LatestOpen::default();
        let first = latest.issue();
        let second = latest.issue();
        let third = latest.issue();
        assert!(!latest.accept(second));
        assert!(latest.accept(third));
        assert!(!latest.accept(first));
        assert!(!latest.accept(third));
    }
}
