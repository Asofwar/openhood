//! Present live saved-world frames without a second renderer or a CPU readback.
//!
//! The window runs on its own thread at the display rate. The thread that
//! owns Mono runs one simulation step at a time, and the window shows the
//! scene and HUD of the last completed step meanwhile. A window that nobody
//! sees draws nothing, and the steps go on without it.

use std::sync::{
    atomic::{AtomicBool, Ordering},
    mpsc::Sender,
    Arc, Mutex, MutexGuard,
};

use anyhow::{ensure, Context, Result};
use eframe::{egui, egui_wgpu};
use glam::Vec3;
use oh_render::preview::{CameraView, RenderTarget};
use oh_scriptcore::{
    lot_focus::{LiveViewV1, ShownLevel, WallMode},
    saved_camera::{
        ManualCameraView, ScreenCameraPlanes, SetManualCameraV2, SET_MANUAL_CAMERA_SYMBOL_V2,
    },
};
use oh_ui::{
    lot_data::{
        structures::BuildingView,
        viewer::{LotCamera, OpenLot},
    },
    native::{ensure_viewport, lot_camera_input, paint_viewport},
};

use super::{
    hud, sims::Focus, CompletedSavedFrame, SavedCameraProjection, SavedCameraView,
    SavedSceneRenderer, SceneRequest, Status, WgpuSetupExisting,
};

mod death;
mod follow;
mod speed;
mod step;
mod weather;

pub(crate) use death::{interventions, requested as requested_death, LiveDeath};
pub(crate) use follow::{requested as requested_follow, LiveFollow};
pub(crate) use speed::requested as requested_speed;
pub(crate) use weather::{requested as requested_weather, LiveWeather};

/// Shared only by the window and the saved-lot render worker. Detail requests
/// for other lots must never overwrite the displayed household frame.
#[derive(Clone)]
pub(super) struct Surface {
    pub(super) lot: u64,
    set_display: super::SetDisplayModeV1,
    viewport: Arc<Mutex<Viewport>>,
    redraw_queued: Arc<AtomicBool>,
}

impl Surface {
    pub(super) fn new(lot: u64, set_display: super::SetDisplayModeV1) -> Self {
        Self {
            lot,
            set_display,
            viewport: Arc::default(),
            redraw_queued: Arc::default(),
        }
    }

    /// Asks the render worker for one camera-only redraw unless one is queued.
    fn request_redraw(&self, worker: &Sender<SceneRequest>) -> Result<()> {
        if !self.redraw_queued.swap(true, Ordering::AcqRel) {
            worker
                .send(SceneRequest::Redraw)
                .context("the saved-lot render worker stopped")?;
        }
        Ok(())
    }

    /// Called by the render worker before it reads the view to redraw.
    pub(super) fn take_redraw(&self) {
        self.redraw_queued.store(false, Ordering::Release);
    }

    fn publish_display(&self, [width, height]: [u32; 2], info: &egui::ViewportInfo) {
        let refresh = info
            .monitor_refresh_rate
            .filter(|hz| hz.is_finite() && *hz > 0.)
            .map_or(0, |hz| hz.round() as u32);
        (self.set_display)(
            width,
            height,
            refresh,
            u8::from(info.fullscreen == Some(true)),
        );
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
    /// The last frame looked at the Sim, with or without its model.
    held: bool,
}

/// Only the interactive window may replace the current controller view.
pub(super) struct ManualCamera {
    setter: SetManualCameraV2,
    last: Option<ManualCameraView>,
    // Keep the setter mapped until the window has released its last view.
    _library: Option<Arc<libloading::Library>>,
}

impl ManualCamera {
    pub(super) fn load(library: Arc<libloading::Library>) -> Result<Self> {
        // SAFETY: the versioned setter's ABI is shared with ScriptCore.
        let setter = *unsafe { library.get::<SetManualCameraV2>(SET_MANUAL_CAMERA_SYMBOL_V2) }
            .context("find the live screen camera setter")?;
        Ok(Self {
            setter,
            last: None,
            _library: Some(library),
        })
    }

    fn publish(&mut self, view: Option<ManualCameraView>) -> Result<()> {
        if self.last == view {
            return Ok(());
        }
        let ptr = view.as_ref().map_or(std::ptr::null(), std::ptr::from_ref);
        // SAFETY: ScriptCore copies the whole view synchronously. Null releases it.
        ensure!(
            unsafe { (self.setter)(ptr) } == 1,
            "live screen camera was rejected"
        );
        self.last = view;
        Ok(())
    }
}

impl Drop for ManualCamera {
    fn drop(&mut self) {
        let _ = self.publish(None);
    }
}

#[derive(Default)]
pub(super) struct Viewport {
    pub(super) scene_hidden: bool,
    pub(super) portrait_models: Vec<super::sims::portrait::ModelId>,
    /// The Sims whose portraits the HUD renders from their models.
    pub(super) portrait_subjects: Vec<u64>,
    pub(super) heads: super::sims::private::Images,
    pub(super) image: Option<(RenderTarget, egui::TextureId)>,
    pub(super) camera: Option<LotCamera>,
    pose: Option<SavedCameraView>,
    pub(super) free_camera: bool,
    manual: Option<ManualCamera>,
    follow: Option<Follow>,
    /// The world position of the followed Sim, on whichever lot it is.
    pub(super) sim_place: Option<[f32; 3]>,
    floors_below_roof: usize,
    levels: usize,
    /// The last wall tool and level the game reported for this lot.
    game_view: Option<(u32, u32, i32)>,
    /// A floor key overrides the game's view until the game changes it.
    keyboard_floors: bool,
    completed_seconds: Option<f32>,
    last_progress: Option<(bool, bool, usize, Status, Status)>,
    /// Changes whenever the window's own view input changes the picture.
    view_revision: u64,
    /// The view revision of the image currently in the render target.
    pub(super) drawn_revision: u64,
}

pub(super) fn cas_camera(
    lot: &OpenLot,
    frame: SavedCameraProjection,
    size: [u32; 2],
) -> Result<CameraView> {
    let pose = frame.optics.pose;
    let Some(fov) = frame.optics.lens().filter(|_| frame.depths[0] > 0.) else {
        return lot.view_from_world_lens(pose.eye, pose.target, size, frame.optics.lens());
    };
    let local = |p| {
        lot.particle_position(p, false)
            .context("invalid CAS camera origin")
    };
    let up = lot.world_vector_to_lot(Vec3::from_array(frame.up));
    CameraView::look_at_with_horizontal_fov(
        local(pose.eye)?,
        local(pose.target)?,
        size[0] as f32 / size[1] as f32,
        frame.depths,
        fov,
    )?
    .with_up_axis(up.to_array())
}

impl Viewport {
    fn attach_camera(&mut self, camera: Option<ManualCamera>, profile_target: Option<i64>) {
        self.manual = camera.filter(|_| profile_target.is_none());
    }

    pub(super) fn view_revision(&self) -> u64 {
        self.view_revision
    }

    pub(super) fn interactive(&self) -> bool {
        self.manual.is_some()
    }

    /// Where the window's own camera is in the world, if it has replaced the
    /// camera of the scripts.
    pub(super) fn own_pose(&self) -> Option<SavedCameraView> {
        Some(self.manual.as_ref()?.last?.pose)
    }

    /// Follows a Sim that the shown lot has no model of.
    #[cfg(test)]
    pub(super) fn follow_away(&mut self, sim: u64, place: [f32; 3]) {
        self.follow = Some(Follow {
            selected: Some(sim),
            ..Default::default()
        });
        self.sim_place = Some(place);
    }

    /// The world position of the Sim that the window's own camera is on. It is
    /// the same whether the shown lot has the Sim's model or not, while the
    /// camera looks at the middle of a model. The lot to show depends on it.
    pub(super) fn on_sim(&self) -> Option<[f32; 3]> {
        self.sim_place
            .filter(|_| self.follow.as_ref().is_some_and(|follow| follow.held))
    }

    /// Shows another lot from the same place. Each lot is drawn in its own
    /// coordinates, so the window's camera is carried over through the world.
    /// The floor keys counted the floors of the old lot.
    pub(super) fn change_lot(&mut self, old: Option<&OpenLot>, new: &OpenLot) -> Result<()> {
        let camera = self.camera.take().zip(old).filter(|_| self.free_camera);
        if let Some((camera, old)) = camera {
            let (eye, target) = old
                .camera_world_pose(&camera.view([16, 9])?)
                .context("cannot place the window camera in the saved world")?;
            let local = |point| {
                new.particle_position(point, false)
                    .map(Vec3::from_array)
                    .context("cannot place the window camera on the next lot")
            };
            let mut camera = new.start;
            camera.aim_at(local(eye)?, local(target)?);
            self.camera = Some(camera);
        }
        self.floors_below_roof = 0;
        self.keyboard_floors = false;
        self.game_view = None;
        self.last_progress = None;
        Ok(())
    }

    pub(super) fn selected_actor(&self) -> Option<u64> {
        self.follow.as_ref()?.selected
    }

    /// Returns the target, the camera, the building view and whether walls
    /// in front of the cutaway point may be cut. `live` is the game's view of
    /// this lot; without it the keyboard floor shortcuts choose the view.
    /// `publish` hands the manual view to ScriptCore. Only a frame produced by
    /// the simulation step publishes; a camera-only redraw never does.
    pub(super) fn prepare(
        &mut self,
        lot: &OpenLot,
        frame: Option<SavedCameraProjection>,
        focus: Option<Focus>,
        live: Option<LiveViewV1>,
        publish: bool,
    ) -> Result<(&RenderTarget, CameraView, BuildingView, bool)> {
        let game = self
            .follow_game(live)
            .and_then(|live| game_view(live, |level| lot.level_id(level)));
        self.drawn_revision = self.view_revision;
        // An optical displacement alone must not reset a user's free camera.
        let (target, _) = self
            .image
            .as_ref()
            .context("live viewport has no render target")?;
        if let Some(cas) = frame.filter(|f| f.cas != 0) {
            if let Some(manual) = self.manual.as_mut().filter(|_| publish) {
                manual.publish(None)?;
            }
            return Ok((
                target,
                cas_camera(lot, cas, target.size)?,
                BuildingView::Exterior,
                false,
            ));
        }
        let frame = frame.map(|frame| frame.optics);
        let pose = frame.map(|frame| frame.pose);
        // The Sim is on another lot, on its way there or still loading.
        let away = self
            .sim_place
            .filter(|_| focus.is_none() && self.selected_actor().is_some());
        let held = self.follow.as_ref().is_some_and(|follow| follow.held);
        if self.camera.is_none()
            || (away.is_none() && (!held && self.pose != pose || held && focus.is_none()))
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
            if held {
                self.floors_below_roof = 0;
            }
        }
        self.pose = pose;
        self.levels = lot.levels.len();
        let on_sim = away.is_some() || focus.is_some() && self.selected_actor().is_some();
        if let Some(follow) = &mut self.follow {
            follow.held = on_sim;
        }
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
            game.unwrap_or((BuildingView::WallsDown(focus.level), false))
        } else if let Some(away) = away {
            // The window goes after the Sim. The camera's place then chooses
            // the lot to show, which brings the Sim's model back.
            let camera = self.camera.as_mut().context("active lot has no camera")?;
            let feet = lot
                .particle_position(away, false)
                .context("cannot place the followed Sim on the shown lot")?;
            focus_camera(camera, Vec3::from_array(feet) + Vec3::Y * BODY_MIDDLE)?;
            self.free_camera = true;
            self.floors_below_roof = 0;
            if let Some(follow) = &mut self.follow {
                if let Some((guid, _)) = follow.active.take() {
                    println!("BOOT_STAGE\tLive camera going after selected Sim {guid:016X}");
                }
            }
            game.unwrap_or((BuildingView::Exterior, true))
        } else {
            if let Some(follow) = &mut self.follow {
                if follow.active.take().is_some() {
                    println!(
                        "BOOT_STAGE\tLive camera waiting for the selected Sim on the active lot"
                    );
                }
            }
            game.unwrap_or_else(|| {
                match self
                    .levels
                    .checked_sub(self.floors_below_roof)
                    .and_then(|i| lot.levels.get(i))
                {
                    Some(level) => (BuildingView::Cutaway(level.id), true),
                    None => (BuildingView::Exterior, true),
                }
            })
        };
        let (view, cut) = view;
        let camera = match (pose, self.free_camera) {
            // Preserve the game's complete view, including near-vertical poses
            // outside the range of the interactive free camera.
            (Some(pose), false) => lot.view_from_world_lens(
                pose.eye,
                pose.target,
                target.size,
                frame.and_then(|f| f.lens()),
            )?,
            _ => self
                .camera
                .context("active lot has no camera")?
                .view(target.size)?,
        };
        let camera =
            camera.with_projection_offset(frame.map_or([0.; 2], |f| f.projection_offset))?;
        if let Some(manual) = self.manual.as_mut().filter(|_| publish) {
            let view = if self.free_camera {
                let (eye, target) = lot
                    .camera_world_pose(&camera)
                    .context("cannot place the manual camera in the saved world")?;
                Some(ManualCameraView {
                    pose: SavedCameraView { eye, target },
                    frustum: ScreenCameraPlanes {
                        planes: lot
                            .camera_world_planes(&camera)
                            .context("cannot place the manual frustum in the saved world")?,
                    },
                })
            } else {
                None
            };
            manual.publish(view)?;
        }
        Ok((target, camera, view, cut))
    }

    /// The game's view unless a floor key has overridden it since the game
    /// last changed its wall tool or level.
    fn follow_game(&mut self, live: Option<LiveViewV1>) -> Option<LiveViewV1> {
        let live = live?;
        let key = (live.tool, live.has_levels, live.current);
        if self.game_view.replace(key) != Some(key) {
            self.keyboard_floors = false;
        }
        (!self.keyboard_floors).then_some(live)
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

    /// The window's own camera, floor and speed input. Input the game owns
    /// (`hud`, `hud_drag`) does not reach it. Returns the speed commands in
    /// the order of their presses.
    fn controls(
        &mut self,
        ui: &egui::Ui,
        response: &egui::Response,
        hud: &mut hud::Layer,
        hud_drag: bool,
    ) -> Vec<i32> {
        let owned = hud.hide_owned(ui);
        if let Some(camera) = self.camera.as_mut().filter(|_| !hud_drag) {
            let eye = camera.eye;
            lot_camera_input(ui, response, camera);
            if response.dragged() || camera.eye != eye {
                self.follow = None;
                self.free_camera = true;
                self.view_revision += 1;
            }
        }
        ui.input_mut(|input| {
            input.keys_down.extend(owned);
            if input.key_pressed(egui::Key::Home) {
                self.follow = None;
                self.camera = None;
                self.floors_below_roof = 0;
                self.keyboard_floors = false;
                self.view_revision += 1;
            } else if input.key_pressed(egui::Key::PageDown) {
                self.follow = None;
                self.keyboard_floors = true;
                self.floors_below_roof = (self.floors_below_roof + 1).min(self.levels);
                self.view_revision += 1;
            } else if input.key_pressed(egui::Key::PageUp) {
                self.follow = None;
                self.keyboard_floors = true;
                self.floors_below_roof = self.floors_below_roof.saturating_sub(1);
                self.view_revision += 1;
            } else if input.key_pressed(egui::Key::F) && self.follow.is_none() {
                self.follow = Some(Follow::default());
                println!("BOOT_STAGE\tLive camera requested the selected Sim");
            }
            // Pause toggles in Gameflow. A held key must not toggle every repeat.
            let speed = |event: &egui::Event| match event {
                egui::Event::Key {
                    key,
                    pressed: true,
                    repeat: false,
                    ..
                } => match key {
                    egui::Key::Num0 => Some(0),
                    egui::Key::Num1 => Some(1),
                    egui::Key::Num2 => Some(2),
                    egui::Key::Num3 => Some(3),
                    _ => None,
                },
                _ => None,
            };
            input.events.iter().filter_map(speed).collect()
        })
    }
}

/// The building view for the game's wall mode and shown level, and whether
/// walls may be cut at the cutaway point. `level_id` maps a signed lot level
/// to a rendered level. `None` when the game's state does not name a view.
fn game_view(
    live: LiveViewV1,
    level_id: impl Fn(i32) -> Option<u32>,
) -> Option<(BuildingView, bool)> {
    let mode = live.wall_mode()?;
    Some(match (live.shown_level()?, mode) {
        // Lowered walls hide the roof; other modes show the whole building.
        (ShownLevel::Roof, WallMode::Down) => (BuildingView::WallsDown(level_id(live.max)?), false),
        (ShownLevel::Roof, WallMode::Up | WallMode::Cutaway) => (BuildingView::Exterior, false),
        (ShownLevel::Floor(level), WallMode::Up) => {
            (BuildingView::WallsUp(level_id(level)?), false)
        }
        (ShownLevel::Floor(level), WallMode::Cutaway) => {
            (BuildingView::Cutaway(level_id(level)?), true)
        }
        (ShownLevel::Floor(level), WallMode::Down) => {
            (BuildingView::WallsDown(level_id(level)?), false)
        }
    })
}

/// Height of the point the camera looks at above the feet of a Sim without a model.
pub(super) const BODY_MIDDLE: f32 = 0.9;

fn focus_camera(camera: &mut LotCamera, center: Vec3) -> Result<()> {
    ensure!(center.is_finite(), "invalid selected Sim model center");
    // Keep the user's heading without changing the simulation camera.
    let back = camera.right().cross(Vec3::Y);
    camera.aim_at(center + back * 4.5 + Vec3::Y * 2.75, center);
    Ok(())
}

pub(crate) trait WindowDriver {
    fn advance(&mut self, speed: i32) -> Result<i64>;
    /// The game's current speed: 0 is a pause, 1 to 4 are Normal to Skip.
    fn current_speed(&mut self) -> Result<i32>;
    fn selected_actor(&mut self) -> Result<Option<u64>>;
    /// Whether the last step found that the game has left the live scene.
    fn ended(&mut self) -> Result<bool> {
        Ok(false)
    }
}

pub(crate) struct LiveWindow {
    setup: WgpuSetupExisting,
    surface: Surface,
    source: hud::Source,
    manual: Option<ManualCamera>,
    pub(super) native_profile: Option<NativeProfile>,
    /// The render worker's queue, for camera-only redraws during a step.
    pub(super) worker: Option<Sender<SceneRequest>>,
    /// The speed an unattended session keeps, from `OPENHOOD_LIVE_SPEED`.
    pub(crate) keep_speed: Option<i32>,
}

/// Latches the loss of the GPU device that the window shares with the render
/// worker. egui's renderer panics on its next buffer upload to a lost device,
/// so the window must stop painting as soon as the latch is set.
#[derive(Clone, Default)]
struct DeviceLoss(Arc<AtomicBool>);

impl DeviceLoss {
    /// Takes the device's only loss callback and logs the loss once.
    fn watch(device: &super::wgpu::Device) -> Self {
        let loss = Self::default();
        let lost = loss.0.clone();
        device.set_device_lost_callback(move |reason, message| {
            if !lost.swap(true, Ordering::AcqRel) {
                eprintln!("LIVE_WINDOW_DEVICE_LOST reason={reason:?} message={message}");
            }
        });
        loss
    }

    fn is_lost(&self) -> bool {
        self.0.load(Ordering::Acquire)
    }
}

/// How a session goes on once its window thread has ended.
#[derive(Debug, PartialEq, Eq)]
enum AfterWindow {
    /// The window closed in order, or with the session's own failure.
    Done,
    /// The window was lost; a session with a target runs on without it.
    Continue,
    /// The window was lost and nothing else can drive an interactive session.
    Fail,
}

impl AfterWindow {
    /// `closed` is the window's own result, absent when its thread panicked.
    fn decide(closed: Option<&Result<i64>>, lost: bool, target: Option<i64>) -> Self {
        match (closed, target) {
            (Some(Err(_)), _) => Self::Done,
            (Some(Ok(_)), _) if !lost => Self::Done,
            (_, Some(_)) => Self::Continue,
            (_, None) => Self::Fail,
        }
    }
}

/// The script library's `OPENHOOD_NATIVE_PROFILE` frame hooks. The binding
/// keeps the library mapped for the window's lifetime.
#[derive(Clone, Copy)]
pub(super) struct NativeProfile {
    frame: oh_scriptcore::ui_frame::NativeProfileFrameV1,
    flush: oh_scriptcore::ui_frame::NativeProfileFlushV1,
}

impl NativeProfile {
    /// `None` for a library built before the profile existed.
    pub(super) fn load(library: &libloading::Library) -> Option<Self> {
        use oh_scriptcore::ui_frame::{
            NativeProfileFlushV1, NativeProfileFrameV1, NATIVE_PROFILE_FLUSH_SYMBOL_V1,
            NATIVE_PROFILE_FRAME_SYMBOL_V1,
        };
        // SAFETY: both exports are defined with these types by oh-scriptcore.
        unsafe {
            Some(Self {
                frame: *library
                    .get::<NativeProfileFrameV1>(NATIVE_PROFILE_FRAME_SYMBOL_V1)
                    .ok()?,
                flush: *library
                    .get::<NativeProfileFlushV1>(NATIVE_PROFILE_FLUSH_SYMBOL_V1)
                    .ok()?,
            })
        }
    }
}

/// winit refuses an event loop off the main thread unless asked. The main
/// thread owns Mono, so the window gets a thread of its own.
fn event_loop_on_any_thread(builder: &mut eframe::EventLoopBuilder<eframe::UserEvent>) {
    #[cfg(windows)]
    winit::platform::windows::EventLoopBuilderExtWindows::with_any_thread(builder, true);
    #[cfg(any(
        target_os = "linux",
        target_os = "freebsd",
        target_os = "dragonfly",
        target_os = "netbsd",
        target_os = "openbsd"
    ))]
    {
        winit::platform::x11::EventLoopBuilderExtX11::with_any_thread(builder, true);
        winit::platform::wayland::EventLoopBuilderExtWayland::with_any_thread(builder, true);
    }
    #[cfg(not(any(
        windows,
        target_os = "linux",
        target_os = "freebsd",
        target_os = "dragonfly",
        target_os = "netbsd",
        target_os = "openbsd"
    )))]
    let _ = builder;
}

impl LiveWindow {
    pub(super) fn new(
        renderer: &SavedSceneRenderer,
        surface: &Surface,
        source: hud::Source,
        manual: Option<ManualCamera>,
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
            manual,
            native_profile: None,
            worker: None,
            keep_speed: None,
        }
    }

    /// Runs the window on a new thread and serves its simulation steps on
    /// the calling thread, which must be the thread that owns Mono.
    pub(crate) fn run(self, target: Option<i64>, driver: &mut dyn WindowDriver) -> Result<i64> {
        let surface = self.surface.clone();
        let native_profile = self.native_profile;
        let recording = self
            .manual
            .as_ref()
            .and_then(|camera| camera._library.clone())
            .map(super::recording::Viewport::load)
            .transpose()?;
        surface.lock()?.attach_camera(self.manual, target);
        let (link, server) = step::pair();
        let kept = speed::KeptSpeed::new(self.keep_speed);
        let loss = DeviceLoss::watch(&self.setup.device);
        let window_loss = loss.clone();
        let (setup, window_surface, source, worker) =
            (self.setup, self.surface, self.source, self.worker);
        let run = std::thread::scope(|scope| {
            let window = std::thread::Builder::new()
                .name("live-window".to_owned())
                .spawn_scoped(scope, move || {
                    let options = eframe::NativeOptions {
                        renderer: eframe::Renderer::Wgpu,
                        viewport: egui::ViewportBuilder::default().with_inner_size([1280., 720.]),
                        wgpu_options: egui_wgpu::WgpuConfiguration {
                            wgpu_setup: setup.into(),
                            ..Default::default()
                        },
                        event_loop_builder: Some(Box::new(event_loop_on_any_thread)),
                        ..Default::default()
                    };
                    let mut result = Ok(0);
                    let run = eframe::run_native(
                        "OpenHood · Live",
                        options,
                        Box::new(|cc| {
                            let gpu = cc
                                .wgpu_render_state
                                .clone()
                                .context("live window requires wgpu")?;
                            let mut app = LiveApp::new(
                                gpu,
                                window_surface,
                                hud::Layer::for_window(source, target.is_none()),
                                link,
                                target,
                                &mut result,
                            );
                            app.recording = recording;
                            app.worker = worker;
                            app.steps.link.speeds().kept = kept;
                            app.device = window_loss;
                            app.samples = std::env::var_os("OPENHOOD_LIVE_INTERVALS")
                                .map(|path| {
                                    let requests = interventions(|name| std::env::var_os(name));
                                    create_samples(path.as_ref(), &requests)
                                })
                                .transpose()?;
                            Ok(Box::new(app))
                        }),
                    )
                    .map_err(|error| anyhow::anyhow!("open the live window: {error}"));
                    run.and(result)
                })
                .context("start the live window thread")?;
            let served = server.serve(driver, &surface, native_profile);
            // A panic of the window thread ends the window, never the process.
            let closed = window.join().ok();
            let (lost, panicked) = (loss.is_lost(), closed.is_none());
            match AfterWindow::decide(closed.as_ref(), lost, target) {
                // A step failure that the window did not report is still one.
                AfterWindow::Done => closed
                    .context("the live window thread panicked")?
                    .and_then(|ticks| served.map(|_| ticks)),
                AfterWindow::Continue => {
                    let (ticks, limit) = (served?, target.unwrap_or(0));
                    let line = format!(
                        "LIVE_WINDOW_LOST device_lost={lost} panicked={panicked} ticks={ticks} target={limit} continue=headless"
                    );
                    eprintln!("{line}");
                    println!("BOOT_STAGE\t{line}");
                    step::finish_without_window(driver, &surface, native_profile, ticks, limit)
                }
                AfterWindow::Fail => {
                    served?;
                    if panicked {
                        anyhow::bail!("the live window thread panicked")
                    }
                    anyhow::bail!("the GPU device was lost and the live window closed")
                }
            }
        });
        (surface.set_display)(super::FRAME_SIZE[0], super::FRAME_SIZE[1], 0, 0);
        surface.lock()?.manual.take();
        if let Some(profile) = native_profile {
            (profile.flush)();
        }
        run
    }
}

/// The window's side of the simulation steps: which speed command each step
/// carries, and what the window learns from its input and the step's result.
struct Steps {
    link: step::Link,
}

/// What the window finds when it asks for the running step.
enum Polled {
    Waiting,
    Done(step::Completed),
    /// The game left the live scene at this tick. The step may have no frame.
    Ended(i64),
}

impl Steps {
    fn poll(&mut self) -> Result<Polled> {
        let Some(done) = self.link.poll()? else {
            return Ok(Polled::Waiting);
        };
        if done.ended {
            return Ok(Polled::Ended(done.ticks));
        }
        // A step that the Mono thread followed up has been observed there.
        if let Some(speed) = done.speed.filter(|_| !done.goes_on) {
            self.link.speeds().kept.observe(speed);
        }
        Ok(Polled::Done(done))
    }

    /// Applies the input that `hud` has just dispatched or left to the window.
    fn input(
        &mut self,
        viewport: &mut Viewport,
        hud: &mut hud::Layer,
        ui: &egui::Ui,
        response: &egui::Response,
        hud_drag: bool,
    ) {
        if hud.take_speed_input() {
            self.link.speeds().kept.input();
        }
        for speed in viewport.controls(ui, response, hud, hud_drag) {
            self.link.speeds().press(speed);
        }
    }

    /// Starts the next step and returns its speed command, or -1.
    fn launch(&mut self, follow: bool) -> Result<i32> {
        let (speed, kept) = {
            let mut speeds = self.link.speeds();
            (speeds.next(), speeds.kept.is_active())
        };
        self.link.launch(speed, follow, kept)?;
        Ok(speed)
    }
}

struct LiveApp<'a> {
    gpu: egui_wgpu::RenderState,
    surface: Surface,
    hud: hud::Layer,
    recording: Option<super::recording::Viewport>,
    steps: Steps,
    worker: Option<Sender<SceneRequest>>,
    target: Option<i64>,
    /// The ticks of the last completed step, or the session's failure.
    result: &'a mut Result<i64>,
    /// The last completed step's game clock and scene visibility.
    shown: Option<(f32, bool)>,
    /// The last completed step's start and end on `clock`, in microseconds.
    step_times: (u128, u128),
    last_minute: Option<u32>,
    clock: std::time::Instant,
    samples: Option<std::io::BufWriter<std::fs::File>>,
    device: DeviceLoss,
    /// The last call of the app logic was not followed by a drawn pass.
    undrawn: bool,
    /// The last finished step ran while nobody saw the window.
    returning: bool,
}

impl<'a> LiveApp<'a> {
    fn new(
        gpu: egui_wgpu::RenderState,
        surface: Surface,
        hud: hud::Layer,
        link: step::Link,
        target: Option<i64>,
        result: &'a mut Result<i64>,
    ) -> Self {
        link.set_limit(target.unwrap_or(i64::MAX));
        Self {
            gpu,
            surface,
            hud,
            recording: None,
            steps: Steps { link },
            worker: None,
            target,
            result,
            shown: None,
            step_times: (0, 0),
            last_minute: None,
            clock: std::time::Instant::now(),
            samples: None,
            device: DeviceLoss::default(),
            undrawn: false,
            returning: false,
        }
    }

    fn micros(&self, at: std::time::Instant) -> u128 {
        at.saturating_duration_since(self.clock).as_micros()
    }

    /// Sizes the render target for this frame. A new target is blank until
    /// the next frame or redraw fills it.
    fn target(&mut self, ui: &egui::Ui, rect: egui::Rect) -> Result<egui::TextureId> {
        let mut viewport = self.surface.lock()?;
        let render_rect = self.hud.render_rect(ui, rect);
        let before = viewport.image.as_ref().map(|(t, id)| (t.size, *id));
        ensure_viewport(ui, &self.gpu, &mut viewport.image, render_rect);
        let (target, id) = viewport
            .image
            .as_ref()
            .context("allocate a live render target")?;
        let (size, id) = (target.size, *id);
        if before != Some((size, id)) {
            viewport.view_revision += 1;
        }
        Ok(id)
    }

    /// Applies a completed step: the same checks and HUD inputs that used to
    /// follow `advance` in the same window frame.
    fn complete(&mut self, ctx: &egui::Context, done: &step::Completed) -> Result<()> {
        {
            let mut viewport = self.surface.lock()?;
            viewport.portrait_subjects.clear();
            viewport
                .portrait_subjects
                .extend(self.hud.portrait_subjects());
            self.hud.set_portrait_models(&viewport.portrait_models);
            self.hud.set_heads(&self.gpu, &viewport.heads);
        }
        let seconds = done
            .seconds
            .context("the active lot did not deliver a timed live frame")?;
        ensure!(seconds.is_finite(), "invalid saved game clock");
        *self.result = Ok(done.ticks);
        self.shown = Some((seconds, done.scene_hidden));
        self.step_times = (self.micros(done.started), self.micros(done.finished));
        let minute = (seconds.rem_euclid(86_400.) / 60.) as u32;
        if self.last_minute != Some(minute) {
            self.last_minute = Some(minute);
            let mode = if self.target.is_some() { "P01" } else { "Live" };
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(format!(
                "OpenHood · {mode} · {:02}:{:02}",
                minute / 60,
                minute % 60
            )));
        }
        Ok(())
    }

    fn at_target(&self) -> bool {
        self.target
            .is_some_and(|limit| self.result.as_ref().is_ok_and(|ticks| *ticks >= limit))
    }

    /// Starts the next step and returns its speed command, or -1.
    fn start_step(&mut self) -> Result<i32> {
        let follow = {
            let mut viewport = self.surface.lock()?;
            viewport.completed_seconds = None;
            self.target.is_none() && viewport.follow.is_some()
        };
        // The step calls back into the render worker. Never wait for Mono
        // while holding the surface it needs to draw the frame.
        self.steps.launch(follow)
    }

    /// The table's line of a step that no window frame shows. Its size is zero.
    fn sample_unseen(&mut self, ctx: &egui::Context, done: &step::Completed) -> Result<()> {
        use std::io::Write;
        let now = self.clock.elapsed().as_micros();
        let Some(file) = self.samples.as_mut() else {
            return Ok(());
        };
        let frame = ctx.cumulative_frame_nr();
        let hidden = u8::from(done.scene_hidden);
        let seconds = done.seconds.unwrap_or(f32::NAN);
        let (ticks, speed) = (done.ticks, done.command);
        let (before, after) = self.step_times;
        writeln!(
            file,
            "{frame},0,0,{hidden},0,0,{ticks},{seconds},{speed},{now},{before},{after},{now},{now}"
        )?;
        Ok(())
    }

    /// The part of a window frame that needs no picture: it takes the finished
    /// steps and starts the next one if the Mono thread has not done so.
    /// Returns `true` when the session should close.
    fn unseen_frame(&mut self, ctx: &egui::Context) -> Result<bool> {
        let mut taken = false;
        loop {
            match self.steps.poll()? {
                Polled::Waiting => break,
                Polled::Done(done) => {
                    self.complete(ctx, &done)?;
                    self.sample_unseen(ctx, &done)?;
                    taken = true;
                }
                Polled::Ended(ticks) => {
                    *self.result = Ok(ticks);
                    return Ok(true);
                }
            }
        }
        if let Some(file) = self.samples.as_mut().filter(|_| taken) {
            std::io::Write::flush(file)?;
        }
        // The finished steps are taken first, so that none of them is lost.
        if self.hud.quits_unseen() {
            return Ok(true);
        }
        if self.steps.link.in_flight() {
            return Ok(false);
        }
        if self.at_target() {
            return Ok(true);
        }
        // The first step needs the render target of the first window frame.
        if self.surface.lock()?.image.is_some() {
            self.start_step()?;
        }
        Ok(false)
    }

    /// One window frame. Returns `true` when the session should close.
    ///
    /// On a frame that completes a step (and on the first frame) the native
    /// calls keep the order of the former one-step-per-frame loop:
    /// HUD paint, control request, display mode, resize, input, then the
    /// next step. Other frames show the last completed scene and HUD, queue
    /// input for the next step and redraw the scene only for camera changes.
    fn frame(&mut self, ui: &mut egui::Ui) -> Result<bool> {
        let start = self.clock.elapsed().as_micros();
        let (rect, response) = ui.allocate_exact_size(
            ui.available_size().max(egui::vec2(1., 1.)),
            egui::Sense::click_and_drag(),
        );
        let mut completed = false;
        loop {
            match self.steps.poll()? {
                Polled::Waiting => break,
                Polled::Done(done) => {
                    self.complete(ui.ctx(), &done)?;
                    if done.goes_on {
                        // Left over from the time nobody saw the window. The
                        // HUD is read from the game only between two steps.
                        self.sample_unseen(ui.ctx(), &done)?;
                    } else {
                        completed = true;
                    }
                }
                Polled::Ended(ticks) => {
                    *self.result = Ok(ticks);
                    return Ok(true);
                }
            }
        }
        let boundary = !self.steps.link.in_flight();
        let id = self.target(ui, rect)?;
        if let Some((_, false)) = self.shown {
            paint_viewport(ui, rect, id);
        }
        if completed {
            if std::mem::take(&mut self.returning) {
                self.hud.drop_cursor_request();
            }
            self.hud.paint(ui, rect)?;
            if let Some(recording) = &self.recording {
                recording.request(ui.ctx());
            }
        } else if self.shown.is_some() {
            self.hud.repaint(ui, rect)?;
        }
        let prepared = self.clock.elapsed().as_micros();
        let mut speed = -1;
        if boundary {
            if self.hud.apply_control(ui) || self.at_target() {
                return Ok(true);
            }
            self.target(ui, rect)?;
            {
                let viewport = self.surface.lock()?;
                let (target, _) = viewport
                    .image
                    .as_ref()
                    .context("allocate a live render target")?;
                ui.input(|input| self.surface.publish_display(target.size, input.viewport()));
            }
            // Resizing the UI can synchronously re-enter the managed scripts,
            // so the Mono thread applies it before this frame's input.
            let link = &self.steps.link;
            let hud_drag = self
                .hud
                .begin_frame(ui, rect, |resize, size| link.resize(resize, size))?;
            if self.target.is_none() {
                let mut viewport = self.surface.lock()?;
                self.steps
                    .input(&mut viewport, &mut self.hud, ui, &response, hud_drag);
            }
            speed = self.start_step()?;
        } else {
            let hud_drag = self.hud.queue_input_during_step(ui, rect)?;
            let redraw = {
                let mut viewport = self.surface.lock()?;
                if self.target.is_none() {
                    self.steps
                        .input(&mut viewport, &mut self.hud, ui, &response, hud_drag);
                }
                self.shown.is_some() && viewport.view_revision != viewport.drawn_revision
            };
            if let Some(worker) = self.worker.as_ref().filter(|_| redraw) {
                self.surface.request_redraw(worker)?;
            }
        }
        let end = self.clock.elapsed().as_micros();
        if let Some(file) = self.samples.as_mut() {
            use std::io::Write;
            let ctx = ui.ctx();
            let frame = ctx.cumulative_frame_nr();
            let pass = ctx.current_pass_index();
            let discard = u8::from(ctx.will_discard());
            let (seconds, hidden) = self.shown.unwrap_or((f32::NAN, false));
            let hidden = u8::from(hidden);
            let ticks = self.result.as_ref().copied().unwrap_or(-1);
            let width = rect.width() * ctx.pixels_per_point();
            let height = rect.height() * ctx.pixels_per_point();
            let (before, after) = self.step_times;
            writeln!(file, "{frame},{pass},{discard},{hidden},{width},{height},{ticks},{seconds},{speed},{start},{before},{after},{prepared},{end}")?;
            if frame % 32 == 0 {
                file.flush()?;
            }
        }
        Ok(false)
    }
}

impl LiveApp<'_> {
    /// Runs before every pass, and alone when eframe draws nothing: for a
    /// minimised window, and when a requested redraw is overdue. eframe then
    /// calls it only on request, ten times a second at most.
    fn logic_pass(&mut self, ctx: &egui::Context) {
        if !std::mem::replace(&mut self.undrawn, true) {
            // Only the next call can tell whether this pass was drawn.
            ctx.request_repaint();
            return;
        }
        self.steps.link.set_unseen(true);
        self.returning = true;
        if self.result.is_err() || self.device.is_lost() {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        } else {
            match self.unseen_frame(ctx) {
                Ok(false) => {}
                Ok(true) => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
                Err(error) => *self.result = Err(error),
            }
        }
        ctx.request_repaint();
    }

    /// One egui pass of the window.
    fn pass(&mut self, ui: &mut egui::Ui) {
        self.undrawn = false;
        self.steps.link.set_unseen(false);
        // After a device loss this pass adds no shape, so egui's renderer has
        // nothing to upload, and the window closes. `LiveWindow::run` decides
        // whether the session goes on without it.
        if self.result.is_err() || self.device.is_lost() {
            ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
            return;
        }
        let close = egui::CentralPanel::default()
            .frame(egui::Frame::NONE)
            .show(ui, |ui| self.frame(ui))
            .inner;
        match close {
            Ok(false) => {}
            Ok(true) => ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close),
            Err(error) => *self.result = Err(error),
        }
        ui.ctx().request_repaint();
    }
}

impl eframe::App for LiveApp<'_> {
    fn raw_input_hook(&mut self, ctx: &egui::Context, raw: &mut egui::RawInput) {
        self.hud.prepare_input(ctx, raw);
    }

    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.logic_pass(ctx);
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.pass(ui);
    }
}

/// Creates the table of frame times. It has no header, but a session that a
/// developer request changed starts with one comment line for each request.
fn create_samples(
    path: &std::path::Path,
    requests: &[String],
) -> std::io::Result<std::io::BufWriter<std::fs::File>> {
    use std::io::Write;
    let mut file = std::io::BufWriter::new(std::fs::File::create_new(path)?);
    for request in requests {
        writeln!(file, "# {request}")?;
    }
    Ok(file)
}

#[cfg(test)]
mod tests {
    use super::{speed::tests::Game, *};
    use oh_render::preview::SceneLight;
    use oh_scriptcore::ui_frame::UiMouseV1;
    use oh_ui::lot_data::{
        demo,
        structures::RoofVisibility,
        viewer::{open_courtyard, LotFrameOptions},
    };

    #[test]
    fn a_changed_session_marks_its_frame_times() -> Result<()> {
        let directory = tempfile::tempdir()?;
        for (name, requests, expected) in [
            ("plain", vec![], ""),
            ("death", vec!["A=kill:5".to_owned()], "# A=kill:5\n"),
        ] {
            let path = directory.path().join(name);
            drop(create_samples(&path, &requests)?);
            assert_eq!(std::fs::read_to_string(&path)?, expected);
            assert!(create_samples(&path, &requests).is_err(), "never overwrite");
        }
        Ok(())
    }

    #[test]
    fn display_tracks_target_pixels_monitor_refresh_and_fullscreen_independently() {
        static MODES: Mutex<Vec<[u32; 4]>> = Mutex::new(Vec::new());
        extern "system" fn record(w: u32, h: u32, refresh: u32, fullscreen: u8) {
            MODES
                .lock()
                .unwrap()
                .push([w, h, refresh, fullscreen.into()]);
        }
        let surface = Surface::new(7, record);
        let mut info = egui::ViewportInfo {
            monitor_refresh_rate: Some(59.94),
            fullscreen: Some(false),
            maximized: Some(true),
            ..Default::default()
        };
        surface.publish_display([1632, 918], &info);
        info.fullscreen = Some(true);
        info.monitor_refresh_rate = Some(143.97);
        surface.publish_display([1920, 1080], &info);
        surface.publish_display([800, 600], &egui::ViewportInfo::default());
        assert_eq!(
            *MODES.lock().unwrap(),
            [[1632, 918, 60, 0], [1920, 1080, 144, 1], [800, 600, 0, 0]]
        );
    }

    #[test]
    fn a_lost_window_continues_only_a_session_with_a_target() {
        use AfterWindow::{Continue, Done, Fail};
        let (closed, failed) = (Ok(50), Err(anyhow::anyhow!("step failed")));
        // An orderly close and the session's own failure end the session.
        assert_eq!(AfterWindow::decide(Some(&closed), false, Some(100)), Done);
        assert_eq!(AfterWindow::decide(Some(&closed), false, None), Done);
        assert_eq!(AfterWindow::decide(Some(&failed), true, Some(100)), Done);
        // A lost device or a window panic leaves a P01 run to finish headless.
        assert_eq!(
            AfterWindow::decide(Some(&closed), true, Some(100)),
            Continue
        );
        assert_eq!(AfterWindow::decide(None, false, Some(100)), Continue);
        assert_eq!(AfterWindow::decide(None, true, Some(100)), Continue);
        // Nothing can drive an interactive session without its window.
        assert_eq!(AfterWindow::decide(Some(&closed), true, None), Fail);
        assert_eq!(AfterWindow::decide(None, false, None), Fail);
    }

    #[test]
    #[ignore = "requires a wgpu adapter, destroys only its own device"]
    fn a_lost_device_closes_the_window_before_egui_can_panic() -> Result<()> {
        use crate::saved_scene::wgpu;
        use std::panic::{catch_unwind, AssertUnwindSafe};
        let renderer = SavedSceneRenderer::open()?;
        let loss = DeviceLoss::watch(&renderer.device);
        extern "system" fn display(_: u32, _: u32, _: u32, _: u8) {}
        let surface = Surface::new(7, display);
        let window = LiveWindow::new(&renderer, &surface, hud::Source::empty_fixture(), None);
        let gpu = pollster::block_on(egui_wgpu::RenderState::create(
            &egui_wgpu::WgpuConfiguration {
                wgpu_setup: window.setup.into(),
                ..Default::default()
            },
            &renderer.instance,
            None,
            Default::default(),
        ))?;
        let ctx = egui::Context::default();
        let screen = egui_wgpu::ScreenDescriptor {
            size_in_pixels: [320, 180],
            pixels_per_point: 1.,
        };
        // Uploads one pass the way eframe does after `App::ui`.
        let upload = |mut output: egui::FullOutput| {
            output.textures_delta.clear();
            let jobs = ctx.tessellate(output.shapes, output.pixels_per_point);
            let indices: usize = jobs
                .iter()
                .map(|job| match &job.primitive {
                    egui::epaint::Primitive::Mesh(mesh) => mesh.indices.len(),
                    _ => 0,
                })
                .sum();
            let mut encoder = gpu.device.create_command_encoder(&Default::default());
            let upload = catch_unwind(AssertUnwindSafe(|| {
                gpu.renderer.write().update_buffers(
                    &gpu.device,
                    &gpu.queue,
                    &mut encoder,
                    &jobs,
                    &screen,
                );
            }));
            (indices, upload.is_ok())
        };
        let painted = |ui: &mut egui::Ui| {
            ui.painter()
                .rect_filled(ui.max_rect(), 0., egui::Color32::WHITE);
        };
        assert!(upload(ctx.run_ui(Default::default(), painted)).1);
        assert!(!loss.is_lost());

        renderer.device.destroy();
        let _ = renderer.device.poll(wgpu::PollType::Poll);
        assert!(loss.is_lost(), "the loss callback did not run");
        // The live incident: any painted pass panics inside egui's renderer.
        let (indices, uploaded) = upload(ctx.run_ui(Default::default(), painted));
        assert!(indices > 0 && !uploaded, "egui uploaded to a lost device");

        // The window's own pass paints nothing, uploads nothing and closes.
        let (link, _server) = step::pair();
        let mut result = Ok(0);
        let mut app = LiveApp::new(
            gpu.clone(),
            window.surface,
            hud::Layer::new(window.source),
            link,
            Some(100),
            &mut result,
        );
        app.device = loss.clone();
        let output = ctx.run_ui(Default::default(), |ui| app.pass(ui));
        let closes = output
            .viewport_output
            .values()
            .any(|viewport| viewport.commands.contains(&egui::ViewportCommand::Close));
        assert!(closes, "the window stays open on a lost device");
        assert_eq!(upload(output), (0, true));
        assert!(!app.steps.link.in_flight());
        Ok(())
    }

    #[test]
    fn manual_screen_is_interactive_only_and_cleared_on_release() -> Result<()> {
        static PUBLISHED: Mutex<Vec<Option<ManualCameraView>>> = Mutex::new(Vec::new());
        unsafe extern "C" fn record(view: *const ManualCameraView) -> i32 {
            let Ok(mut calls) = PUBLISHED.lock() else {
                return 0;
            };
            // SAFETY: the caller supplies a borrowed view or a null reset.
            calls.push(unsafe { view.as_ref() }.copied());
            1
        }
        let camera = || {
            Some(ManualCamera {
                setter: record,
                last: None,
                _library: None,
            })
        };
        let mut viewport = Viewport::default();
        assert!(!viewport.interactive());
        viewport.attach_camera(camera(), Some(2400));
        assert!(!viewport.interactive());
        assert!(PUBLISHED.lock().unwrap().is_empty());
        viewport.attach_camera(camera(), None);
        assert!(viewport.interactive());
        let manual = viewport.manual.as_mut().unwrap();
        let view = CameraView::look_at([0., 2., 8.], [0., 2., 0.], 1., [0.25, 40.])?;
        let frame = ManualCameraView {
            pose: SavedCameraView {
                eye: view.eye(),
                target: view.target(),
            },
            frustum: ScreenCameraPlanes {
                planes: view.world_planes([0.; 3], 0.).unwrap(),
            },
        };
        let mut further = frame;
        further.pose.target[2] -= 10.;
        manual.publish(None)?;
        manual.publish(Some(frame))?;
        manual.publish(Some(frame))?;
        manual.publish(Some(further))?;
        manual.publish(None)?;
        manual.publish(Some(frame))?;
        viewport.manual.take();
        assert_eq!(
            *PUBLISHED.lock().unwrap(),
            [Some(frame), Some(further), None, Some(frame), None]
        );
        Ok(())
    }

    struct ProfileDriver<F>(F);

    impl<F: FnMut(i32) -> Result<i64>> WindowDriver for ProfileDriver<F> {
        fn advance(&mut self, speed: i32) -> Result<i64> {
            (self.0)(speed)
        }

        fn current_speed(&mut self) -> Result<i32> {
            anyhow::bail!("profiling must never read the interactive speed")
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

    fn send_key(ctx: &egui::Context, viewport: &mut Viewport, event: egui::Event) -> i32 {
        let input = egui::RawInput {
            events: vec![event],
            ..Default::default()
        };
        let mut hud = hud::Layer::new(hud::Source::empty_fixture());
        let mut speeds = Vec::new();
        let mut output = ctx.run_ui(input, |ui| {
            let (_, response) =
                ui.allocate_exact_size(egui::vec2(320., 180.), egui::Sense::click_and_drag());
            response.request_focus();
            speeds = viewport.controls(ui, &response, &mut hud, false);
        });
        output.textures_delta.clear();
        speeds.first().copied().unwrap_or(-1)
    }

    fn command(viewport: &mut Viewport, key: egui::Key) {
        assert_eq!(
            send_key(&egui::Context::default(), viewport, press(key)),
            -1
        );
    }

    #[test]
    fn speed_commands_fire_once_per_press_including_a_second_pause() {
        let ctx = egui::Context::default();
        let mut viewport = Viewport::default();
        let mut send = |event| send_key(&ctx, &mut viewport, event);
        use egui::Key::{Num0, Num1, Num2, Num3};
        for (key, speed) in [(Num0, 0), (Num0, 0), (Num1, 1), (Num2, 2), (Num3, 3)] {
            assert_eq!(send(press(key)), speed);
            assert_eq!(send(press(key)), -1, "held {key:?}");
            let mut release = press(key);
            if let egui::Event::Key { pressed, .. } = &mut release {
                *pressed = false;
            }
            assert_eq!(send(release), -1);
        }
    }

    /// A live window without a GPU: the input half of `LiveApp::frame`.
    struct InputRig {
        ctx: egui::Context,
        hud: hud::Layer,
        viewport: Viewport,
        width: f32,
    }

    impl InputRig {
        /// The game owns presses and scrolling on the left half, and keys
        /// while `owns_key` answers two.
        fn new(owns_key: extern "C" fn(i32, i32, u8) -> i32) -> Self {
            extern "C" fn mouse(packet: UiMouseV1) -> i32 {
                let on_hud = matches!(packet.kind, UiMouseV1::DOWN | UiMouseV1::WHEEL)
                    && packet.position[0] < 0.5;
                1 + i32::from(on_hud)
            }
            let camera = LotCamera::facing(Vec3::new(0., 2., 8.), Vec3::new(0., 2., 0.));
            let mut rig = Self {
                ctx: egui::Context::default(),
                hud: hud::Layer::new(hud::Source::input_fixture(mouse, owns_key)),
                viewport: Viewport {
                    camera: Some(camera),
                    ..Default::default()
                },
                width: 400.,
            };
            // egui hit-tests against the previous frame, so lay out once first.
            rig.frame(true, Vec::new());
            // Clicking the scene focuses it; the click itself moves nothing.
            rig.frame(true, vec![button(300., true)]);
            rig.frame(true, vec![button(300., false)]);
            assert!(!rig.moved(true, Vec::new()));
            rig
        }

        fn frame(&mut self, boundary: bool, events: Vec<egui::Event>) -> Vec<i32> {
            let mut speeds = Vec::new();
            self.frame_with(boundary, events, |viewport, hud, ui, response, drag| {
                speeds = viewport.controls(ui, response, hud, drag);
            });
            speeds
        }

        fn frame_with(
            &mut self,
            boundary: bool,
            events: Vec<egui::Event>,
            mut input: impl FnMut(&mut Viewport, &mut hud::Layer, &egui::Ui, &egui::Response, bool),
        ) {
            let mut raw = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1000., 600.),
                )),
                events,
                ..Default::default()
            };
            self.hud.prepare_input(&self.ctx, &mut raw);
            let mut output = self.ctx.run_ui(raw, |ui| {
                let rect =
                    egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(self.width, 200.));
                let response = ui.allocate_rect(rect, egui::Sense::click_and_drag());
                let hud_drag = if boundary {
                    self.hud.begin_frame(ui, rect, hud::resize_directly)
                } else {
                    self.hud.queue_input_during_step(ui, rect)
                }
                .unwrap();
                input(&mut self.viewport, &mut self.hud, ui, &response, hud_drag);
            });
            output.textures_delta.clear();
        }

        fn moved(&mut self, boundary: bool, events: Vec<egui::Event>) -> bool {
            let revision = self.viewport.view_revision;
            self.frame(boundary, events);
            self.viewport.view_revision != revision
        }
    }

    fn button(x: f32, pressed: bool) -> egui::Event {
        egui::Event::PointerButton {
            pos: egui::pos2(x, 100.),
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        }
    }

    fn pointer(x: f32) -> egui::Event {
        egui::Event::PointerMoved(egui::pos2(x, 120.))
    }

    fn release(key: egui::Key) -> egui::Event {
        let mut event = press(key);
        if let egui::Event::Key { pressed, .. } = &mut event {
            *pressed = false;
        }
        event
    }

    extern "C" fn no_keys(_: i32, _: i32, _: u8) -> i32 {
        1
    }

    extern "C" fn all_keys(_: i32, _: i32, pressed: u8) -> i32 {
        1 + i32::from(pressed)
    }

    #[test]
    fn a_held_key_the_game_owns_never_walks_the_camera() {
        use egui::Key::W;
        let mut free = InputRig::new(no_keys);
        assert!(free.moved(true, vec![press(W)]));
        assert!(free.moved(false, Vec::new()), "the key is still held");
        assert!(!free.moved(false, vec![release(W)]));

        let mut owned = InputRig::new(all_keys);
        assert!(!owned.moved(true, vec![press(W)]));
        assert!(!owned.moved(false, Vec::new()), "the key is still held");
        assert!(!owned.moved(true, vec![press(W)]), "auto-repeat");
        assert!(!owned.moved(true, vec![egui::Event::PointerGone]));
        assert!(!owned.moved(true, vec![release(W)]));
    }

    #[test]
    fn a_hud_drag_that_leaves_the_window_never_turns_the_camera() {
        let mut rig = InputRig::new(no_keys);
        assert!(!rig.moved(true, vec![button(100., true)]));
        assert!(!rig.moved(false, vec![pointer(140.)]));
        assert!(!rig.moved(false, vec![egui::Event::PointerGone, pointer(-20.)]));
        assert!(!rig.moved(false, vec![pointer(300.)]));
        assert!(!rig.moved(true, vec![button(300., false)]));
        // The release ended the claim: a scene drag turns the camera again.
        rig.frame(true, vec![button(300., true)]);
        assert!(rig.moved(true, vec![pointer(340.)]));
    }

    #[test]
    fn a_button_released_after_the_focus_left_does_not_keep_dragging() {
        for start in [100., 300.] {
            let mut rig = InputRig::new(no_keys);
            rig.frame(true, vec![button(start, true)]);
            rig.frame(true, vec![pointer(start + 20.)]);
            // Another window receives the release.
            rig.frame(true, vec![egui::Event::WindowFocused(false)]);
            assert!(!rig.ctx.input(|input| input.pointer.any_down()));
            rig.frame(true, vec![egui::Event::WindowFocused(true)]);
            assert!(!rig.moved(true, vec![pointer(200.)]));
            assert!(!rig.moved(true, vec![pointer(350.)]));
        }
    }

    fn wheel(x: f32, y: f32) -> egui::Event {
        egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Line,
            delta: egui::vec2(x, y),
            modifiers: egui::Modifiers::NONE,
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Unknown,
        }
    }

    #[test]
    fn scrolling_a_hud_list_does_not_move_the_camera() {
        let mut rig = InputRig::new(no_keys);
        assert!(!rig.moved(true, vec![pointer(100.), wheel(0., 1.)]));
        // egui spreads one notch over several frames.
        for _ in 0..4 {
            assert!(!rig.moved(false, Vec::new()));
        }
        assert!(!rig.moved(true, vec![pointer(300.)]));
        let scene = rig.moved(true, vec![wheel(0., 1.)]) | rig.moved(true, Vec::new());
        assert!(scene, "scene scrolling still moves the camera");
    }

    #[test]
    fn every_wheel_notch_keeps_its_own_owner() {
        let scroll = |first: Vec<egui::Event>, second: Vec<egui::Event>| {
            let mut rig = InputRig::new(no_keys);
            rig.frame(true, first);
            rig.frame(true, second);
            for _ in 0..60 {
                rig.frame(true, Vec::new());
            }
            rig.viewport.camera.unwrap().eye
        };
        let rest = scroll(Vec::new(), Vec::new());
        // Neither a scene notch nor a horizontal one releases the HUD's rest.
        let scene = scroll(vec![pointer(100.)], vec![pointer(300.), wheel(0., 1.)]);
        let both = scroll(
            vec![pointer(100.), wheel(0., 1.)],
            vec![pointer(300.), wheel(0., 1.)],
        );
        assert!(scene.distance(rest) > 0.1);
        assert!(both.distance(scene) < 0.0001, "{both} {scene}");
        let sideways = scroll(
            vec![pointer(100.), wheel(0., 1.)],
            vec![pointer(300.), wheel(1., 0.)],
        );
        assert!(sideways.distance(rest) < 0.0001);
        // After a focus loss the pointer's place is unknown until it moves.
        let unknown = scroll(
            vec![pointer(100.), egui::Event::WindowFocused(false)],
            vec![egui::Event::WindowFocused(true), wheel(0., 1.)],
        );
        assert!(unknown.distance(rest) < 0.0001);
    }

    #[test]
    fn a_repeat_under_another_name_is_the_same_press() {
        use egui::Key::{Exclamationmark, Num1};
        static SENT: Mutex<Vec<(i32, u8)>> = Mutex::new(Vec::new());
        extern "C" fn record(code: i32, _: i32, pressed: u8) -> i32 {
            SENT.lock().unwrap().push((code, pressed));
            1
        }
        let shifted = || {
            let mut event = press(Exclamationmark);
            if let egui::Event::Key { physical_key, .. } = &mut event {
                *physical_key = Some(Num1);
            }
            event
        };
        let mut rig = InputRig::new(record);
        // Shift+1, then Shift is released and 1 repeats under its own name.
        assert!(rig.frame(true, vec![shifted()]).is_empty());
        assert!(rig.frame(true, vec![press(Num1)]).is_empty());
        rig.frame(true, vec![release(Num1)]);
        assert!(rig.ctx.input(|input| input.keys_down.is_empty()));
        rig.frame(true, vec![shifted()]);
        assert_eq!(*SENT.lock().unwrap(), [(49, 1), (49, 0), (49, 1)]);
    }

    #[test]
    fn a_press_that_waited_for_a_resize_precedes_newer_ones() {
        use egui::Key::{Num0, Num3};
        let mut rig = InputRig::new(no_keys);
        rig.width = 500.;
        rig.frame(false, vec![press(Num3), release(Num3)]);
        assert_eq!(rig.frame(true, vec![press(Num0)]), [3, 0]);
    }

    /// `LiveApp` at step boundaries, without its GPU: the same input and step
    /// code with a real HUD layer, link and server around a fake game.
    struct SessionRig {
        input: InputRig,
        steps: Steps,
        game: Arc<Mutex<Game>>,
    }

    impl SessionRig {
        fn run(owns_key: extern "C" fn(i32, i32, u8) -> i32, test: impl FnOnce(&mut Self)) {
            extern "system" fn display(_: u32, _: u32, _: u32, _: u8) {}
            let surface = Surface::new(7, display);
            let (link, server) = step::pair();
            let game = Arc::new(Mutex::new(Game::new()));
            let mut driver = game.clone();
            std::thread::scope(|scope| {
                scope.spawn(move || server.serve(&mut driver, &surface, None).unwrap());
                link.speeds().kept = speed::KeptSpeed::new(Some(3));
                test(&mut Self {
                    input: InputRig::new(owns_key),
                    steps: Steps { link },
                    game,
                });
            });
        }

        /// One window frame at a boundary and the step it starts. The game
        /// itself changes to `then` during that step.
        fn step(&mut self, events: Vec<egui::Event>, then: Option<i32>) {
            self.game.lock().unwrap().then = then;
            let steps = &mut self.steps;
            self.input
                .frame_with(true, events, |viewport, hud, ui, response, drag| {
                    steps.input(viewport, hud, ui, response, drag);
                });
            steps.launch(false).unwrap();
            while matches!(steps.poll().unwrap(), Polled::Waiting) {
                std::thread::yield_now();
            }
        }

        fn idle(&mut self) -> i32 {
            for _ in 0..4 {
                self.step(Vec::new(), None);
            }
            self.game.lock().unwrap().speed
        }

        fn kept(&self) -> bool {
            self.steps.link.speeds().kept.is_active()
        }
    }

    #[test]
    fn a_step_in_which_the_game_left_is_the_last_one() {
        SessionRig::run(no_keys, |rig| {
            rig.step(Vec::new(), None);
            rig.game.lock().unwrap().leaves = true;
            rig.steps.launch(false).unwrap();
            let last = loop {
                match rig.steps.poll().unwrap() {
                    Polled::Waiting => std::thread::yield_now(),
                    last => break last,
                }
            };
            assert!(matches!(last, Polled::Ended(2)));
        });
    }

    #[test]
    #[ignore = "requires a wgpu adapter, draws no scene"]
    fn the_window_closes_in_order_when_the_game_leaves_the_scene() -> Result<()> {
        let renderer = SavedSceneRenderer::open()?;
        extern "system" fn display(_: u32, _: u32, _: u32, _: u8) {}
        let surface = Surface::new(7, display);
        let window = LiveWindow::new(&renderer, &surface, hud::Source::empty_fixture(), None);
        let gpu = pollster::block_on(egui_wgpu::RenderState::create(
            &egui_wgpu::WgpuConfiguration {
                wgpu_setup: window.setup.into(),
                ..Default::default()
            },
            &renderer.instance,
            None,
            Default::default(),
        ))?;
        let (link, server) = step::pair();
        let (source, window_surface) = (window.source, window.surface);
        // The only step has no frame, as when the game leaves during it.
        let mut game = Game::new();
        game.leaves = true;
        let (result, served) = std::thread::scope(|scope| {
            let window = scope.spawn(move || {
                let ctx = egui::Context::default();
                let mut result = Ok(0);
                let mut app = LiveApp::new(
                    gpu,
                    window_surface,
                    hud::Layer::new(source),
                    link,
                    None,
                    &mut result,
                );
                loop {
                    let mut output = ctx.run_ui(Default::default(), |ui| app.pass(ui));
                    output.textures_delta.clear();
                    let closes = output
                        .viewport_output
                        .values()
                        .any(|viewport| viewport.commands.contains(&egui::ViewportCommand::Close));
                    if closes {
                        break;
                    }
                    std::thread::yield_now();
                }
                drop(app);
                result
            });
            let served = server.serve(&mut game, &surface, None);
            (window.join().unwrap(), served)
        });
        assert_eq!((result?, served?), (1, 1));
        Ok(())
    }

    #[test]
    #[ignore = "requires a wgpu adapter, draws no scene"]
    fn steps_go_on_while_eframe_runs_only_the_logic_of_the_window() -> Result<()> {
        let renderer = SavedSceneRenderer::open()?;
        extern "system" fn display(_: u32, _: u32, _: u32, _: u8) {}
        let surface = Surface::new(7, display);
        let window = LiveWindow::new(&renderer, &surface, hud::Source::empty_fixture(), None);
        let gpu = pollster::block_on(egui_wgpu::RenderState::create(
            &egui_wgpu::WgpuConfiguration {
                wgpu_setup: window.setup.into(),
                ..Default::default()
            },
            &renderer.instance,
            None,
            Default::default(),
        ))?;
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("frames.csv");
        let samples = create_samples(&path, &[])?;
        let (link, server) = step::pair();
        let (source, window_surface, timed) =
            (window.source, window.surface.clone(), window.surface);
        let mut count = 0;
        let mut game = ProfileDriver(|_| {
            std::thread::sleep(std::time::Duration::from_millis(5));
            count += 1;
            timed.lock()?.completed_seconds = Some(count as f32);
            Ok(count)
        });
        std::thread::scope(|scope| {
            let window = scope.spawn(move || -> Result<()> {
                let ctx = egui::Context::default();
                let mut result = Ok(0);
                let mut app = LiveApp::new(
                    gpu,
                    window_surface,
                    hud::Layer::new(source),
                    link,
                    None,
                    &mut result,
                );
                app.samples = Some(samples);
                // What eframe calls for a window that is seen, and for one that is not.
                let drawn = |app: &mut LiveApp| {
                    let mut output = ctx.run_ui(Default::default(), |ui| {
                        app.logic_pass(ui.ctx());
                        app.pass(ui);
                    });
                    output.textures_delta.clear();
                };
                let undrawn = |app: &mut LiveApp| {
                    let _ = ctx.run_logic(&Default::default(), |ctx| app.logic_pass(ctx));
                    assert!(ctx.has_requested_repaint(), "nobody calls the window again");
                    std::thread::sleep(std::time::Duration::from_millis(100));
                };
                // Minimised before its first frame: no target, so no step.
                undrawn(&mut app);
                undrawn(&mut app);
                assert!(!app.steps.link.in_flight());
                drawn(&mut app);
                assert!(app.steps.link.in_flight());
                for _ in 0..6 {
                    undrawn(&mut app);
                }
                let unseen = *app.result.as_ref().unwrap();
                // Far more than one step for each of the six calls.
                assert!(unseen > 15, "only {unseen} steps in 600 ms");
                // Seen again: the first two frames take what is left of the
                // unseen steps, then every frame starts one step.
                for _ in 0..2 {
                    drawn(&mut app);
                    std::thread::sleep(std::time::Duration::from_millis(100));
                }
                let before = *app.result.as_ref().unwrap();
                for _ in 0..3 {
                    drawn(&mut app);
                    std::thread::sleep(std::time::Duration::from_millis(100));
                }
                assert_eq!(*app.result.as_ref().unwrap(), before + 3);
                assert!(!app.undrawn);
                app.samples.take();
                let rows = std::fs::read_to_string(&path)?;
                let ticks = |row: &&str| -> i64 { row.split(',').nth(6).unwrap().parse().unwrap() };
                let rows: Vec<&str> = rows.lines().filter(|row| ticks(row) > 0).collect();
                assert!(rows.iter().all(|row| row.split(',').count() == 14));
                let mut steps: Vec<i64> = rows.iter().map(ticks).collect();
                steps.dedup();
                assert_eq!(steps, (1..=*steps.last().unwrap()).collect::<Vec<_>>());
                let blank = rows.iter().filter(|row| row.split(',').nth(4) == Some("0"));
                assert!(blank.count() as i64 >= unseen);
                Ok(())
            });
            server.serve(&mut game, &surface, None).unwrap();
            window.join().unwrap()
        })
    }

    /// A game with a frame for each step but the one that fails or leaves.
    struct Unseen {
        game: Arc<Mutex<Game>>,
        surface: Surface,
        fails: i64,
        leaves: i64,
    }

    impl WindowDriver for Unseen {
        fn advance(&mut self, speed: i32) -> Result<i64> {
            let ticks = self.game.advance(speed)?;
            ensure!(ticks != self.fails, "the step failed");
            self.game.lock().unwrap().leaves = ticks == self.leaves;
            let seconds = (ticks != self.leaves).then_some(ticks as f32);
            self.surface.lock()?.completed_seconds = seconds;
            Ok(ticks)
        }

        fn current_speed(&mut self) -> Result<i32> {
            self.game.current_speed()
        }

        fn selected_actor(&mut self) -> Result<Option<u64>> {
            Ok(None)
        }

        fn ended(&mut self) -> Result<bool> {
            self.game.ended()
        }
    }

    /// A window that eframe draws or not, with the game it runs.
    struct UnseenRig<'a, 'b> {
        app: &'a mut LiveApp<'b>,
        ctx: egui::Context,
        game: Arc<Mutex<Game>>,
    }

    impl UnseenRig<'_, '_> {
        fn drawn(&mut self) -> Vec<egui::ViewportCommand> {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(320., 180.),
                )),
                ..Default::default()
            };
            let mut output = self.ctx.run_ui(input, |ui| {
                self.app.logic_pass(ui.ctx());
                self.app.pass(ui);
            });
            output.textures_delta.clear();
            let viewports = output.viewport_output.into_values();
            viewports.flat_map(|viewport| viewport.commands).collect()
        }

        fn undrawn(&mut self) -> Vec<egui::ViewportCommand> {
            let output = self
                .ctx
                .run_logic(&Default::default(), |ctx| self.app.logic_pass(ctx));
            std::thread::sleep(std::time::Duration::from_millis(20));
            output.viewport_commands.into_values().flatten().collect()
        }

        fn closes_unseen(&mut self) -> bool {
            (0..100).any(|_| self.undrawn().contains(&egui::ViewportCommand::Close))
        }

        /// Hides the window until the game has made `steps` more steps.
        fn hide(&mut self, steps: usize) -> Vec<egui::ViewportCommand> {
            let count = |rig: &Self| rig.game.lock().unwrap().commands.len();
            let until = count(self) + steps;
            let mut commands = self.undrawn();
            while count(self) < until {
                commands.extend(self.undrawn());
            }
            commands
        }
    }

    /// Runs `test` and returns the results of the window and of the server.
    fn unseen_session(
        source: hud::Source,
        target: Option<i64>,
        [fails, leaves]: [i64; 2],
        test: impl FnOnce(&mut UnseenRig) + Send,
    ) -> Result<(Result<i64>, Result<i64>)> {
        extern "system" fn display(_: u32, _: u32, _: u32, _: u8) {}
        let renderer = SavedSceneRenderer::open()?;
        let surface = Surface::new(7, display);
        let window = LiveWindow::new(&renderer, &surface, source, None);
        let gpu = pollster::block_on(egui_wgpu::RenderState::create(
            &egui_wgpu::WgpuConfiguration {
                wgpu_setup: window.setup.into(),
                ..Default::default()
            },
            &renderer.instance,
            None,
            Default::default(),
        ))?;
        let (link, server) = step::pair();
        let (source, window_surface) = (window.source, window.surface);
        let game = Arc::new(Mutex::new(Game::new()));
        let mut driver = Unseen {
            game: game.clone(),
            surface: surface.clone(),
            fails,
            leaves,
        };
        Ok(std::thread::scope(|scope| {
            let window = scope.spawn(move || {
                let mut result = Ok(0);
                let hud = hud::Layer::new(source);
                let mut app = LiveApp::new(gpu, window_surface, hud, link, target, &mut result);
                test(&mut UnseenRig {
                    app: &mut app,
                    ctx: egui::Context::default(),
                    game,
                });
                drop(app);
                result
            });
            let served = server.serve(&mut driver, &surface, None);
            (window.join().unwrap(), served)
        }))
    }

    #[test]
    #[ignore = "requires a wgpu adapter, draws no scene"]
    fn an_unseen_window_closes_at_the_target_after_the_game_and_after_an_error() -> Result<()> {
        for (target, ends) in [(Some(5), [0, 0]), (None, [0, 5]), (None, [5, 0])] {
            let (window, served) =
                unseen_session(hud::Source::empty_fixture(), target, ends, |rig| {
                    rig.drawn();
                    assert!(rig.closes_unseen(), "{target:?} {ends:?}");
                    assert_eq!(rig.game.lock().unwrap().commands.len(), 5);
                })?;
            if ends[0] == 0 {
                assert_eq!((window?, served?), (5, 5));
            } else {
                for result in [window, served] {
                    assert_eq!(result.unwrap_err().to_string(), "the step failed");
                }
            }
        }
        Ok(())
    }

    #[test]
    #[ignore = "requires a wgpu adapter, draws no scene"]
    fn an_unseen_window_keeps_the_requested_speed() -> Result<()> {
        let source = hud::Source::empty_fixture();
        let (window, _) = unseen_session(source, None, [0, 0], |rig| {
            rig.app.steps.link.speeds().kept = speed::KeptSpeed::new(Some(3));
            rig.drawn();
            rig.hide(4);
            assert_eq!(rig.game.lock().unwrap().speed, 3);
            rig.game.lock().unwrap().then = Some(1);
            rig.hide(4);
            let game = rig.game.lock().unwrap();
            assert_eq!(game.speed, 3);
            let sent = game.commands.iter().filter(|&&speed| speed == 3);
            assert_eq!(sent.count(), 2);
        })?;
        window.map(drop)
    }

    #[test]
    #[ignore = "requires a wgpu adapter, draws no scene"]
    fn an_unseen_window_quits_at_once_and_moves_neither_itself_nor_the_cursor() -> Result<()> {
        use oh_scriptcore::ui_frame::UiControlV1;
        static CONTROL: Mutex<Option<UiControlV1>> = Mutex::new(None);
        static CURSOR: Mutex<Option<[i32; 2]>> = Mutex::new(None);
        extern "system" fn control() -> UiControlV1 {
            CONTROL.lock().unwrap().take().unwrap_or_default()
        }
        extern "system" fn quits() -> u32 {
            CONTROL.lock().unwrap().map_or(0, |control| control.quit)
        }
        unsafe extern "C" fn cursor(point: *mut [i32; 2]) -> i32 {
            let Some(place) = CURSOR.lock().unwrap().take() else {
                return 0;
            };
            // SAFETY: the window passes a pair of its own.
            unsafe { *point = place };
            1
        }
        let moves = |commands: &[egui::ViewportCommand]| {
            commands
                .iter()
                .any(|command| matches!(command, egui::ViewportCommand::CursorPosition(_)))
        };
        let size = egui::ViewportCommand::InnerSize(egui::vec2(640., 480.));
        let source = hud::Source::request_fixture(control, quits, cursor);
        let (window, _) = unseen_session(source, None, [0, 0], |rig| {
            rig.drawn();
            rig.hide(3);
            *CURSOR.lock().unwrap() = Some([10, 20]);
            *CONTROL.lock().unwrap() = Some(UiControlV1 {
                width: 640,
                height: 480,
                ..Default::default()
            });
            let hidden = rig.hide(8);
            assert!(CONTROL.lock().unwrap().is_some());
            assert!(!hidden.contains(&size) && !moves(&hidden));
            // Seen again: the size is applied once, the old move is forgotten.
            let mut seen = Vec::new();
            for _ in 0..5 {
                seen.extend(rig.drawn());
                std::thread::sleep(std::time::Duration::from_millis(30));
            }
            assert_eq!(seen.iter().filter(|&command| *command == size).count(), 1);
            assert!(!moves(&seen) && CURSOR.lock().unwrap().is_none());
            // A move that the script asks for now still works.
            *CURSOR.lock().unwrap() = Some([10, 20]);
            assert!(moves(&rig.drawn()));

            rig.hide(3);
            *CONTROL.lock().unwrap() = Some(UiControlV1 {
                quit: 1,
                ..Default::default()
            });
            // Steps finish before the call that closes the window.
            let before = *rig.app.result.as_ref().unwrap();
            std::thread::sleep(std::time::Duration::from_millis(100));
            let closing = rig.undrawn();
            assert!(closing.contains(&egui::ViewportCommand::Close));
            let after = *rig.app.result.as_ref().unwrap();
            assert!(after > before, "the last steps are lost: {before}");
        })?;
        window.map(drop)
    }

    const HUD: f32 = 100.;
    const SCENE: f32 = 300.;

    fn click(x: f32) -> Vec<egui::Event> {
        vec![button(x, true), button(x, false)]
    }

    #[test]
    fn leaving_a_pause_keeps_the_requested_speed() {
        // A paused start that key 0 ends.
        SessionRig::run(no_keys, |rig| {
            rig.step(Vec::new(), Some(0));
            assert_eq!(rig.idle(), 0);
            rig.step(vec![press(egui::Key::Num0)], None);
            assert!(rig.kept());
            assert_eq!(rig.idle(), 3);
        });
        // A dialog that opened before the first command; OK restores Normal.
        SessionRig::run(no_keys, |rig| {
            rig.step(Vec::new(), Some(0));
            assert_eq!(rig.idle(), 0);
            rig.step(click(HUD), Some(1));
            assert!(rig.kept());
            assert_eq!(rig.idle(), 3);
            // The same after the speed was reached and then lowered.
            rig.step(Vec::new(), Some(0));
            rig.step(click(HUD), Some(1));
            assert_eq!(rig.idle(), 3);
        });
    }

    #[test]
    fn input_that_cannot_choose_a_speed_keeps_the_setting() {
        use egui::Key::{Home, Num5, W};
        SessionRig::run(no_keys, |rig| {
            assert_eq!(rig.idle(), 3);
            for events in [
                vec![press(W)],
                vec![press(W)],
                vec![press(Home)],
                click(SCENE),
            ] {
                rig.step(events, Some(1));
                assert_eq!(rig.idle(), 3);
            }
        });
        SessionRig::run(all_keys, |rig| {
            assert_eq!(rig.idle(), 3);
            rig.step(vec![press(Num5)], Some(1));
            assert_eq!(rig.idle(), 3);
        });
    }

    #[test]
    fn an_explicit_speed_choice_ends_the_setting() {
        use egui::Key::{Num1, Num2};
        // The window's key, the game's own key and a button of its interface.
        SessionRig::run(no_keys, |rig| {
            assert_eq!(rig.idle(), 3);
            rig.step(vec![press(Num2)], None);
            assert_eq!((rig.idle(), rig.kept()), (2, false));
        });
        for (owns, events) in [
            (all_keys as extern "C" fn(_, _, _) -> _, vec![press(Num1)]),
            (no_keys, click(HUD)),
        ] {
            SessionRig::run(owns, |rig| {
                assert_eq!(rig.idle(), 3);
                rig.step(events, Some(1));
                assert_eq!((rig.idle(), rig.kept()), (1, false));
            });
        }
    }

    #[test]
    fn a_key_released_under_another_name_is_not_stuck() {
        use egui::Key::{Exclamationmark, Num1};
        let mut rig = InputRig::new(no_keys);
        assert_eq!(rig.frame(true, vec![press(Num1)]), [1]);
        // Shift renames the key before its release.
        let mut renamed = release(Exclamationmark);
        if let egui::Event::Key { physical_key, .. } = &mut renamed {
            *physical_key = Some(Num1);
        }
        rig.frame(true, vec![renamed]);
        assert!(!rig.ctx.input(|input| input.key_down(Num1)));
        assert_eq!(rig.frame(true, vec![press(Num1)]), [1]);
    }

    #[test]
    fn input_waiting_for_a_resize_reaches_the_window_only_if_the_game_leaves_it() {
        use egui::Key::{Num0, Num3, W};
        for (owns, speeds) in [
            (no_keys as extern "C" fn(_, _, _) -> _, true),
            (all_keys, false),
        ] {
            let mut rig = InputRig::new(owns);
            // The window grew during the step, so nothing is dispatched yet.
            rig.width = 500.;
            let keys = vec![press(Num3), release(Num3), press(Num0), press(W)];
            assert!(rig.frame(false, keys).is_empty());
            assert!(!rig.moved(false, vec![button(100., true)]));
            assert!(!rig.moved(false, vec![pointer(140.)]));
            let expected: &[i32] = if speeds { &[3, 0] } else { &[] };
            assert_eq!(rig.frame(true, Vec::new()), expected);
            assert!(!rig.moved(true, vec![pointer(180.)]), "a HUD drag");
            rig.frame(true, vec![button(180., false)]);
            assert_eq!(rig.moved(true, Vec::new()), speeds, "W is still held");
            assert!(!rig.moved(true, vec![release(W)]));
        }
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

    fn live(tool: u32, current: i32) -> LiveViewV1 {
        LiveViewV1 {
            lot: 7,
            tool,
            has_levels: 1,
            current,
            min: -1,
            max: 1,
        }
    }

    #[test]
    fn the_game_wall_mode_and_level_choose_the_building_view() {
        // Rendered ids of the signed levels -1, 0 and 1.
        let id = |level: i32| (-1..=1).contains(&level).then_some((level + 11) as u32);
        let view = |tool, current| game_view(live(tool, current), id);
        assert_eq!(view(300, 0), Some((BuildingView::WallsUp(11), false)));
        assert_eq!(view(302, 0), Some((BuildingView::Cutaway(11), true)));
        assert_eq!(view(301, 0), Some((BuildingView::WallsDown(11), false)));
        assert_eq!(view(302, -1), Some((BuildingView::Cutaway(10), true)));
        assert_eq!(view(300, 1), Some((BuildingView::WallsUp(12), false)));
        // One above the highest level shows the roof unless walls are lowered.
        assert_eq!(view(300, 2), Some((BuildingView::Exterior, false)));
        assert_eq!(view(302, 2), Some((BuildingView::Exterior, false)));
        assert_eq!(view(301, 2), Some((BuildingView::WallsDown(12), false)));
        // Another tool or an unknown level leaves the view to the window.
        assert_eq!(view(51, 0), None);
        assert_eq!(game_view(live(300, 0), |_| None), None);
        let unknown = LiveViewV1 {
            has_levels: 0,
            ..live(300, 0)
        };
        assert_eq!(game_view(unknown, id), None);
    }

    #[test]
    fn floor_keys_override_the_game_view_until_the_game_changes_it() {
        let mut viewport = Viewport {
            levels: 3,
            ..Default::default()
        };
        assert_eq!(viewport.follow_game(None), None);
        assert_eq!(viewport.follow_game(Some(live(302, 0))), Some(live(302, 0)));
        command(&mut viewport, egui::Key::PageDown);
        assert_eq!(viewport.follow_game(Some(live(302, 0))), None);
        assert_eq!(viewport.floors_below_roof, 1);
        // A new wall mode from the HUD takes the view back.
        assert_eq!(viewport.follow_game(Some(live(301, 0))), Some(live(301, 0)));
        command(&mut viewport, egui::Key::PageUp);
        assert_eq!(viewport.follow_game(Some(live(301, 0))), None);
        // So does a floor change.
        assert_eq!(viewport.follow_game(Some(live(301, 1))), Some(live(301, 1)));
        command(&mut viewport, egui::Key::PageDown);
        assert_eq!(viewport.follow_game(Some(live(301, 1))), None);
        command(&mut viewport, egui::Key::Home);
        assert_eq!(viewport.follow_game(Some(live(301, 1))), Some(live(301, 1)));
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
        let (_, saved, view, _) = viewport.prepare(&lot, None, None, None, true)?;
        assert_eq!(view, BuildingView::Exterior);
        command(&mut viewport, egui::Key::F);
        viewport.follow.as_mut().unwrap().selected = Some(42);
        let (_, waiting, view, _) = viewport.prepare(&lot, None, None, None, true)?;
        assert_eq!(waiting.eye(), saved.eye());
        assert_eq!(view, BuildingView::Exterior);
        let point = Focus {
            center: Vec3::new(3., 1., 4.),
            level: lot.levels[0].id,
        };
        let (_, followed, view, _) = viewport.prepare(&lot, None, Some(point), None, true)?;
        assert_eq!(view, BuildingView::WallsDown(point.level));
        assert!(Vec3::from_array(followed.target()).distance(point.center) < 0.0001);
        let (_, missing, view, _) = viewport.prepare(&lot, None, None, None, true)?;
        assert_eq!(missing.eye(), saved.eye());
        assert_eq!(view, BuildingView::Exterior);
        assert_eq!(viewport.selected_actor(), Some(42));
        let (_, _, view, _) = viewport.prepare(&lot, None, Some(point), None, true)?;
        assert_eq!(view, BuildingView::WallsDown(point.level));
        command(&mut viewport, egui::Key::Home);
        let (_, restored, view, _) = viewport.prepare(&lot, None, None, None, true)?;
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
        extern "system" fn display(width: u32, height: u32, refresh: u32, fullscreen: u8) {
            DISPLAY
                .lock()
                .unwrap()
                .replace((width, height, refresh, fullscreen));
        }
        static DISPLAY: Mutex<Option<(u32, u32, u32, u8)>> = Mutex::new(None);
        let surface = Surface::new(7, display);
        let window = LiveWindow::new(&renderer, &surface, hud::Source::empty_fixture(), None);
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
            assert_eq!(*DISPLAY.lock().unwrap(), Some((320, 180, 0, 0)));
            count += 1;
            if count == 1 {
                // A slow step: the window must keep producing frames meanwhile.
                std::thread::sleep(std::time::Duration::from_millis(300));
                let mut viewport = surface.lock()?;
                let (target, camera, view, _) = viewport.prepare(&lot, None, None, None, true)?;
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
                        pending_nodes: crate::saved_scene::pending_nodes(&status, false),
                        status,
                        wall_geometry: lot.wall_geometry_readiness(),
                        room_lighting: lot.lot_lighting_readiness(),
                    },
                    Some(7200.),
                );
            }
            Ok(count)
        });
        let (link, server) = step::pair();
        let (source, window_surface) = (window.source, window.surface);
        let (frames, completed, error, minute) = std::thread::scope(|scope| {
            let window = scope.spawn(move || {
                let ctx = egui::Context::default();
                let mut result = Ok(0);
                let mut app = LiveApp::new(
                    gpu,
                    window_surface,
                    hud::Layer::new(source),
                    link,
                    Some(112_500),
                    &mut result,
                );
                let mut frames = 0;
                let mut completed = Vec::new();
                let error = loop {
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
                    frames += 1;
                    match status.unwrap() {
                        Ok(close) => assert!(!close),
                        Err(error) => break error,
                    }
                    if let Some(ticks) = app.result.as_ref().ok().copied() {
                        if completed.last() != Some(&ticks) {
                            completed.push(ticks);
                        }
                    }
                    std::thread::sleep(std::time::Duration::from_millis(2));
                };
                (frames, completed, error, app.last_minute)
            });
            server.serve(&mut render, &surface, None).unwrap();
            window.join().unwrap()
        });
        assert!(
            frames >= 20,
            "only {frames} window frames around a 300 ms step"
        );
        assert_eq!(completed, [0, 1]);
        assert!(error.to_string().contains("timed live frame"));
        assert_eq!(minute, Some(120));
        Ok(())
    }

    #[test]
    #[ignore = "requires a wgpu adapter, uses only an offscreen synthetic lot"]
    fn a_camera_redraw_uses_only_the_last_live_frame() -> Result<()> {
        use crate::saved_scene::{sims, sims::portrait::readback, LastView};
        extern "system" fn display(_: u32, _: u32, _: u32, _: u8) {}
        let mut renderer = SavedSceneRenderer::open()?;
        let surface = Surface::new(7, display);
        renderer.window = Some(surface.clone());
        assert!(!renderer.redraw()?, "no live frame to redraw yet");
        let lot = open_courtyard(
            demo::courtyard(),
            (&renderer.device, &renderer.queue),
            &renderer.preview,
        )?;
        renderer
            .lots
            .insert(7, (Default::default(), lot, sims::Scene::default()));
        surface.lock()?.image = Some((
            RenderTarget::new(&renderer.device, [160, 90]),
            egui::TextureId::default(),
        ));
        renderer.last_view = Some(LastView {
            lot: 7,
            camera: None,
            focus: None,
            // The wall mode cached from the live frame, not read from the DLL.
            live_view: Some(live(302, 0)),
            roofs: RoofVisibility::ExteriorOnly,
            light: SceneLight::default(),
            settings: Default::default(),
        });
        let pixels = |renderer: &SavedSceneRenderer| -> Result<Vec<u8>> {
            let viewport = surface.lock()?;
            let (target, _) = viewport.image.as_ref().unwrap();
            readback((&renderer.device, &renderer.queue), target)
        };
        assert!(renderer.redraw()?);
        assert_eq!(surface.lock()?.game_view, Some((302, 1, 0)));
        let first = pixels(&renderer)?;
        {
            let mut viewport = surface.lock()?;
            let camera = viewport.camera.as_mut().unwrap();
            camera.walk(1., 0., 2., 1.5);
            camera.look(60., 0.);
            viewport.free_camera = true;
            viewport.view_revision += 1;
            assert_ne!(viewport.view_revision, viewport.drawn_revision);
        }
        assert!(renderer.redraw()?);
        let viewport = surface.lock()?;
        assert_eq!(viewport.view_revision, viewport.drawn_revision);
        drop(viewport);
        assert_ne!(pixels(&renderer)?, first, "the moved camera was not drawn");
        Ok(())
    }
}
