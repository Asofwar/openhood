//! Present live saved-world frames without a second renderer or a CPU readback.
//!
//! The window runs on its own thread at the display rate. The thread that
//! owns Mono runs one simulation step at a time, and the window shows the
//! scene and HUD of the last completed step meanwhile. A window that nobody
//! sees draws nothing, and the steps go on without it.

use std::{
    collections::BTreeSet,
    panic::{catch_unwind, AssertUnwindSafe},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Sender},
        Arc, Mutex, MutexGuard, PoisonError,
    },
};

use anyhow::{ensure, Context, Result};
use eframe::{egui, egui_wgpu};
use glam::Vec3;
use oh_render::preview::{CameraView, RenderTarget};
use oh_scriptcore::{
    lot_focus::{LiveViewV1, ShownLevel, WallMode},
    saved_camera::{
        CameraBoundsV5, CameraRaise, GetCameraBoundsV5, ManualCameraView, ScreenCameraPlanes,
        SetManualCameraV3, WalkCameraV1, CAMERA_STAYS, CAMERA_TRAVELS, GET_CAMERA_BOUNDS_SYMBOL_V5,
        SET_MANUAL_CAMERA_SYMBOL_V3, WALK_CAMERA_SYMBOL_V1,
    },
};
use oh_ui::{
    lot_data::{
        structures::BuildingView,
        viewer::{LotCamera, OpenLot, OrbitLimits},
    },
    native::{paint_viewport, show_target, turn_and_zoom, viewport_size, walk_keys, walk_seconds},
};

use crate::session_chain::Notes;

use super::{
    device::DeviceLoss,
    event_loop, hud,
    surface_setup::{self, Repair},
    wgpu, CompletedSavedFrame, SavedCameraProjection, SavedCameraScene, SavedCameraView,
    SavedSceneRenderer, SceneRequest, Status, WgpuSetupExisting,
};

mod chain;
mod death;
mod event;
mod follow;
mod hold;
mod input;
#[cfg(any(windows, test))]
mod place;
mod save;
mod speed;
mod step;
mod weather;

pub(crate) use chain::{Linked, Scripts};
pub(crate) use death::{interventions, requested as requested_death, LiveDeath};
pub(crate) use event::requested as requested_events;
pub(crate) use follow::{requested as requested_follow, LiveFollow};
pub(crate) use input::{requested as requested_input, LiveInput};
pub(crate) use save::requested as requested_save;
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
    pub(super) doors: super::doors::Doors,
}

impl Surface {
    pub(super) fn new(lot: u64, set_display: super::SetDisplayModeV1) -> Self {
        Self {
            lot,
            set_display,
            viewport: Arc::default(),
            redraw_queued: Arc::default(),
            doors: Default::default(),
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

    /// A frame that panics on a lost GPU device leaves the lock behind. No
    /// field of the viewport relies on another, and the next frame sets them.
    pub(super) fn lock(&self) -> MutexGuard<'_, Viewport> {
        self.viewport.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Only the interactive window may replace the current controller view.
pub(super) struct ManualCamera {
    setter: SetManualCameraV3,
    bounds: GetCameraBoundsV5,
    walk: WalkCameraV1,
    last: Option<ManualCameraView>,
    // Keep the setter mapped until the window has released its last view.
    _library: Option<Arc<libloading::Library>>,
}

impl ManualCamera {
    pub(super) fn load(library: Arc<libloading::Library>) -> Result<Self> {
        // SAFETY: the versioned setter's ABI is shared with ScriptCore.
        let setter = *unsafe { library.get::<SetManualCameraV3>(SET_MANUAL_CAMERA_SYMBOL_V3) }
            .context("find the live screen camera setter")?;
        // SAFETY: as above.
        let bounds = *unsafe { library.get::<GetCameraBoundsV5>(GET_CAMERA_BOUNDS_SYMBOL_V5) }
            .context("find the bounds of the camera")?;
        // SAFETY: as above.
        let walk = *unsafe { library.get::<WalkCameraV1>(WALK_CAMERA_SYMBOL_V1) }
            .context("find the walk of the camera")?;
        Ok(Self {
            setter,
            bounds,
            walk,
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

/// What the render target of the window holds.
#[derive(Clone, Copy, Default, PartialEq)]
enum Fill {
    /// Nothing yet, or a picture of another lot.
    #[default]
    Blank,
    /// Nothing yet, and the window shows the last picture until it is drawn.
    Waiting,
    /// A complete picture.
    Drawn,
}

#[derive(Default)]
pub(super) struct Viewport {
    pub(super) scene_hidden: bool,
    pub(super) portrait_models: Vec<super::sims::portrait::ModelId>,
    /// The Sims whose portraits the HUD renders from their models.
    pub(super) portrait_subjects: Vec<u64>,
    pub(super) heads: super::sims::private::Images,
    pub(super) image: Option<(RenderTarget, egui::TextureId)>,
    fill: Fill,
    /// egui still shows, and alone holds, the last picture instead of `image`.
    kept: bool,
    /// The device of `image`, `heads` and the models in `portrait_models`.
    device: Option<DeviceLoss>,
    pub(super) camera: Option<LotCamera>,
    pose: Option<SavedCameraView>,
    /// The scripts' camera requests when `pose` was read.
    camera_requests: Option<u32>,
    /// The object that the scripts' camera followed when `pose` was read.
    pub(super) followed: Option<u64>,
    pub(super) free_camera: bool,
    /// What the scripts' camera did beside the player when `pose` was read.
    travel: u32,
    /// The player turned the camera since the scripts last had it.
    turned: bool,
    /// The player changed the distance since then.
    zoomed: bool,
    /// The bounds of the camera at the last frame of the simulation.
    bounds: CameraBoundsV5,
    /// How fast the player walks the camera, on the axes of the lot and before
    /// the growth with the distance. It fades after the last input.
    walking: Vec3,
    /// How far the ground raised the last view above `camera`.
    lift: f32,
    /// How far a shown roof did. A walk does not take this height along.
    roof: CameraRaise,
    /// When `roof` last went on.
    stepped: Option<std::time::Instant>,
    manual: Option<ManualCamera>,
    /// The player asked for the played Sim. The next step tells the scripts.
    find_sim: bool,
    floors_below_roof: usize,
    levels: usize,
    /// The last wall tool and level the game reported for this lot.
    game_view: Option<(u32, u32, i32)>,
    /// A floor key overrides the game's view until the game changes it.
    keyboard_floors: bool,
    pub(super) completed_seconds: Option<f32>,
    last_progress: Option<(bool, bool, usize, Status, Status)>,
    /// What the log has told about the lots that could not be shown in full.
    told_issues: BTreeSet<(u64, String)>,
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

    fn is_on(&self, device: &DeviceLoss) -> bool {
        self.device
            .as_ref()
            .is_some_and(|own| own.same_device(device))
    }

    /// Leaves the images of a lost device behind. The window that opens on
    /// `device` then registers its own image, at first of the same size.
    pub(super) fn move_to(&mut self, device: &wgpu::Device, loss: &DeviceLoss) {
        if self.is_on(loss) {
            return;
        }
        if self.device.replace(loss.clone()).is_some() {
            self.heads.clear();
            self.portrait_models.clear();
            if let Some((target, _)) = &mut self.image {
                *target = RenderTarget::new(device, target.size);
            }
            (self.fill, self.kept) = (Fill::Blank, false);
        }
    }

    /// Called by the render worker when the target holds a complete picture.
    pub(super) fn picture_done(&mut self) {
        self.fill = Fill::Drawn;
    }

    /// Gives the target the size of this window frame. Until the first picture
    /// of a new size is complete, the window goes on showing the last one,
    /// unless it is `hidden` or has no area.
    fn fit(
        &mut self,
        gpu: &egui_wgpu::RenderState,
        size: [u32; 2],
        hidden: bool,
    ) -> egui::TextureId {
        let keep = !hidden && !size.contains(&1);
        if self.fill == Fill::Waiting && !keep {
            self.fill = Fill::Blank;
        }
        if let Some((target, id)) = &self.image {
            if self.kept && self.fill != Fill::Waiting {
                show_target(gpu, target, Some(*id));
                self.kept = false;
            }
            if target.size == size {
                return *id;
            }
        }
        let old = self.image.take();
        let target = RenderTarget::new(&gpu.device, size);
        let id = match old {
            Some((old, id)) if keep && self.fill != Fill::Blank && !old.size.contains(&1) => {
                (self.fill, self.kept) = (Fill::Waiting, true);
                id
            }
            old => {
                (self.fill, self.kept) = (Fill::Blank, false);
                show_target(gpu, &target, old.map(|(_, id)| id))
            }
        };
        self.image = Some((target, id));
        self.view_revision += 1;
        id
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

    /// Whether the player has turned the camera at an object that the scripts
    /// follow. The camera then looks at the object, and so does the lot to show.
    pub(super) fn turned_at_followed(&self) -> bool {
        self.free_camera && self.followed.is_some()
    }

    /// Shows another lot from the same place. Each lot is drawn in its own
    /// coordinates, so the window's camera is carried over through the world.
    /// The floor keys counted the floors of the old lot.
    pub(super) fn change_lot(&mut self, old: Option<&OpenLot>, new: &OpenLot) -> Result<()> {
        // A picture of the old lot is not kept for another size.
        self.fill = Fill::Blank;
        let camera = self.camera.take().zip(old).filter(|_| self.free_camera);
        let walking = std::mem::take(&mut self.walking);
        if let Some((camera, old)) = camera {
            let turned = LotCamera::facing(camera.eye, camera.target()).view([16, 9])?;
            let (eye, target) = old
                .camera_world_pose(&turned)
                .context("cannot place the window camera in the saved world")?;
            let local = |point| {
                new.particle_position(point, false)
                    .map(Vec3::from_array)
                    .context("cannot place the window camera on the next lot")
            };
            let mut next = new.start;
            next.continue_from(&camera, local(eye)?, local(target)?);
            self.camera = Some(next);
            self.walking = new.world_vector_to_lot(old.lot_vector_to_world(walking));
        }
        self.floors_below_roof = 0;
        self.keyboard_floors = false;
        self.game_view = None;
        self.last_progress = None;
        Ok(())
    }

    /// Returns the target, the camera, the building view and whether walls
    /// in front of the cutaway point may be cut. `live` is the game's view of
    /// this lot; without it the keyboard floor shortcuts choose the view.
    /// `publish` hands the manual view to ScriptCore. Only a frame produced by
    /// the simulation step publishes; a camera-only redraw never does.
    pub(super) fn prepare(
        &mut self,
        lot: &OpenLot,
        scene: Option<SavedCameraScene>,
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
        let requests = scene.map(|scene| scene.requests);
        self.followed = scene.map(|scene| scene.followed).filter(|&id| id != 0);
        let frame = scene.map(|scene| scene.view);
        if let Some(cas) = frame.filter(|f| f.cas != 0) {
            if let Some(manual) = self.manual.as_mut().filter(|_| publish) {
                manual.publish(None)?;
            }
            // The edge of the screen must not move the hidden view of the lot.
            self.bounds.edge = [0.; 2];
            self.walking = Vec3::ZERO;
            return Ok((
                target,
                cas_camera(lot, cas, target.size)?,
                BuildingView::Exterior,
                false,
            ));
        }
        let frame = frame.map(|frame| frame.optics);
        // The camera of the window starts below the height for a roof, which it
        // adds itself, so that the height ends together with the roof.
        let pose = scene.map(|scene| rest_pose(&scene));
        let local = |point| {
            lot.particle_position(point, false)
                .map(Vec3::from_array)
                .context("cannot transform the saved camera into the active lot")
        };
        // The last step of a travel comes with the news that it is over.
        let travel = scene.map_or(CAMERA_STAYS, |scene| scene.travel);
        let travelled = match travel {
            CAMERA_STAYS => self.travel,
            _ => travel,
        };
        self.travel = travel;
        // The game's camera goes along with the object it follows, and the
        // player's turn and distance stay. They also stay on a travel, which
        // goes on to its target and changes only what the player did not.
        if let Some((camera, (old, new))) = self
            .camera
            .as_mut()
            .filter(|_| self.free_camera && self.camera_requests == requests)
            .zip(self.pose.zip(pose))
            .filter(|(_, (old, new))| old != new)
            .filter(|(_, (old, new))| travelled != CAMERA_STAYS || shifted(old, new))
        {
            let [target, eye] = [local(new.target)?, local(new.eye)?];
            camera.eye += target - local(old.target)?;
            if travelled == CAMERA_TRAVELS && !shifted(&old, &new) {
                travel_on(camera, eye - target, self.turned, self.zoomed);
            }
            self.pose = pose;
        }
        // A click on the portrait of a Sim that has not moved asks for the
        // pose the scripts' camera has. The player still expects to see it.
        let asked = self.pose != pose || self.camera_requests != requests;
        if self.camera.is_none() || asked {
            let mut camera = lot.start;
            if let Some(pose) = pose {
                camera.aim_at(local(pose.eye)?, local(pose.target)?);
            }
            self.camera = Some(camera);
            self.free_camera = false;
            self.walking = Vec3::ZERO;
            (self.turned, self.zoomed) = (false, false);
        }
        self.pose = pose;
        self.camera_requests = requests;
        self.levels = lot.levels.len();
        let view = game.unwrap_or_else(|| {
            match self
                .levels
                .checked_sub(self.floors_below_roof)
                .and_then(|i| lot.levels.get(i))
            {
                Some(level) => (BuildingView::Cutaway(level.id), true),
                None => (BuildingView::Exterior, true),
            }
        });
        let (view, cut) = view;
        let camera = match (frame, self.free_camera) {
            // Preserve the game's complete view, including near-vertical poses
            // outside the range of the interactive free camera.
            (Some(shown), false) => lot.view_from_world_lens(
                shown.pose.eye,
                shown.pose.target,
                target.size,
                shown.lens(),
            )?,
            _ => self
                .camera
                .context("active lot has no camera")?
                .view(target.size)?,
        };
        let world = lot.camera_world_pose(&camera);
        if let Some((manual, (eye, target))) = self.manual.as_ref().filter(|_| publish).zip(world) {
            let mut bounds = CameraBoundsV5::default();
            let pose = SavedCameraView { eye, target };
            if (manual.bounds)(Some(&pose), Some(&mut bounds)) == 1 {
                self.bounds = bounds;
            }
        }
        let own = world.filter(|_| self.free_camera || pose.is_none());
        self.lift = own.map_or(0., |(eye, _)| (self.bounds.lowest - eye[1]).max(0.));
        if publish {
            let last = self.stepped.replace(std::time::Instant::now());
            if own.is_some() {
                let seconds = last.map_or(0., |last| last.elapsed().as_secs_f32());
                self.roof = self
                    .roof
                    .toward(self.bounds.roof, self.bounds.spring, seconds);
            }
        }
        if let Some(scene) = scene.filter(|_| own.is_none()) {
            self.roof = scene.raised;
        }
        let up = own.map_or(0., |_| self.lift.max(self.roof.height));
        let camera = match self.camera.filter(|_| up > 0.) {
            // As in the game, the target goes up with the eye. The next turn
            // of the wheel still starts from the place below.
            Some(mut raised) => {
                raised.eye.y += up;
                raised.view(target.size)?
            }
            None => camera,
        };
        if let Some(camera) = &mut self.camera {
            let [down, up, horizon] = self.bounds.pitch;
            let [inward, outward, growth] = self.bounds.wheel;
            camera.keep_target(OrbitLimits {
                distances: self.bounds.distances,
                pitch: [down, up],
                horizon,
                click: [inward, outward],
                growth,
            });
        }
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
                    raised: above_ground(self.roof, self.lift),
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
            for issue in &status.issues {
                if self.told_issues.insert((frame.lot_id, issue.clone())) {
                    let _ = writeln!(
                        std::io::stdout().lock(),
                        "BOOT_STAGE\tLive lot {:016X} issue: {issue}",
                        frame.lot_id
                    );
                }
            }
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
        // The scene is the only control of the window. A press that a tool or
        // the interface took gives it no focus, and Escape takes it away.
        if ui.memory(|memory| memory.focused()).is_none() {
            response.request_focus();
        }
        if let Some(camera) = self.camera.as_mut() {
            let eye = camera.eye;
            let (mut keys, mut edge) = ([0.; 3], [0.; 2]);
            if !hud_drag {
                turn_and_zoom(ui, response, camera);
                keys = walk_keys(ui, response);
            }
            // As in the original, the interface at the edge does not stop it.
            // A mouse that rests there must not move a view that nobody sees.
            if !self.scene_hidden {
                edge = screen_edge(ui, response.rect);
            }
            let rolls_on = !self.scene_hidden && ui.input(|input| input.focused);
            if walk(
                ui,
                camera,
                &mut self.walking,
                (keys, edge),
                &self.bounds,
                rolls_on,
            ) {
                // A walk goes on from where the player sees the camera, and
                // away from a Sim that the scripts follow.
                let ground = std::mem::take(&mut self.lift);
                camera.eye.y += ground;
                self.roof = above_ground(self.roof, ground);
                if let Some(manual) = &self.manual {
                    (manual.walk)();
                }
            }
            let dragged = !hud_drag && response.dragged();
            self.turned |= dragged && response.drag_delta() != egui::Vec2::ZERO;
            self.zoomed |= !hud_drag
                && response.hovered()
                && ui.input(|input| input.smooth_scroll_delta.y != 0.);
            if dragged || camera.eye != eye {
                self.free_camera = true;
                self.view_revision += 1;
            }
        }
        ui.input_mut(|input| {
            input.keys_down.extend(owned);
            if input.key_pressed(egui::Key::Home) {
                self.camera = None;
                self.walking = Vec3::ZERO;
                self.floors_below_roof = 0;
                self.keyboard_floors = false;
                self.view_revision += 1;
            } else if input.key_pressed(egui::Key::PageDown) {
                self.keyboard_floors = true;
                self.floors_below_roof = (self.floors_below_roof + 1).min(self.levels);
                self.view_revision += 1;
            } else if input.key_pressed(egui::Key::PageUp) {
                self.keyboard_floors = true;
                self.floors_below_roof = self.floors_below_roof.saturating_sub(1);
                self.view_revision += 1;
            } else if input.events.iter().any(|event| {
                // A held key must not begin the follow again and again.
                matches!(
                    event,
                    egui::Event::Key {
                        key: egui::Key::F,
                        pressed: true,
                        repeat: false,
                        ..
                    }
                )
            }) {
                // The scripts move the camera and choose the storey.
                self.find_sim = true;
                self.walking = Vec3::ZERO;
                self.floors_below_roof = 0;
                self.keyboard_floors = false;
                self.view_revision += 1;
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

/// Walks the camera for one frame by the rule of the bounds and returns whether
/// the player asked for it. As in the original, an input has its whole speed at
/// once, each axis of the keys and of the edge of the screen adds its own, and
/// the speed fades after the last one.
/// Without the rule of the main camera a diagonal stays as fast as one axis.
fn walk(
    ui: &egui::Ui,
    camera: &mut LotCamera,
    speed: &mut Vec3,
    (keys, [right, forward]): ([f32; 3], [f32; 2]),
    bounds: &CameraBoundsV5,
    rolls_on: bool,
) -> bool {
    let (seconds, fast) = ui.input(|input| (walk_seconds(input), input.modifiers.shift));
    let [alone, shift, growth, left] = bounds.walk;
    let mut way = camera.way(keys);
    if bounds.main == 0 {
        way = way.normalize_or_zero();
    }
    let input = way * if fast { shift } else { alone }
        + camera.way([right, 0., forward]) * bounds.edge[usize::from(fast)];
    let asked = input != Vec3::ZERO;
    *speed = if asked {
        input
    } else if rolls_on && left > 0. && speed.length() > 0.1 {
        *speed * left.powf(seconds)
    } else {
        Vec3::ZERO
    };
    if *speed != Vec3::ZERO {
        camera.eye += *speed * growth * seconds;
        ui.ctx().request_repaint();
    }
    asked
}

/// Where the mouse walks, right and forward, while it rests at the edge of a
/// full screen: the two outer pixels at the left and top and the last one at
/// the right and bottom, as in the original.
fn screen_edge(ui: &egui::Ui, screen: egui::Rect) -> [f32; 2] {
    ui.input(|input| {
        // The original does not ask for the focus, but it also keeps the mouse
        // inside its window.
        let on = input.focused && input.viewport().fullscreen == Some(true);
        let Some(mouse) = input.pointer.latest_pos().filter(|_| on) else {
            return [0.; 2];
        };
        let scale = input.pixels_per_point();
        let axis = |mouse: f32, size: f32| {
            let (pixel, last) = ((mouse * scale).round(), (size * scale).round() - 1.);
            f32::from(pixel == last) - f32::from(pixel.abs() <= 1.)
        };
        let at = mouse - screen.min;
        [axis(at.x, screen.width()), -axis(at.y, screen.height())]
    })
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

/// The pose of the scripts without the height that a shown roof added.
fn rest_pose(scene: &SavedCameraScene) -> SavedCameraView {
    let mut pose = scene.view.optics.pose;
    pose.eye[1] -= scene.raised.height;
    pose.target[1] -= scene.raised.height;
    pose
}

/// What a roof adds to a view that the ground has raised already.
fn above_ground(roof: CameraRaise, ground: f32) -> CameraRaise {
    CameraRaise {
        height: (roof.height - ground).max(0.),
        ..roof
    }
}

/// Takes the turn and the distance of the scripts' camera, whose eye is at
/// `offset` from its target, unless the player has changed them.
fn travel_on(camera: &mut LotCamera, offset: Vec3, turned: bool, zoomed: bool) {
    let old = *camera;
    let target = old.target();
    let own = old.eye - target;
    let distance = if zoomed { own } else { offset }.length();
    let way = if turned { own } else { offset }.normalize_or_zero();
    let eye = target + way * distance;
    if turned {
        camera.continue_from(&old, eye, target);
    } else {
        camera.aim_at(eye, target);
    }
    // The slopes belong to the distance.
    camera.look(0., 0.);
}

/// Whether the camera of the scripts only moved, without a turn or a zoom.
fn shifted(old: &SavedCameraView, new: &SavedCameraView) -> bool {
    let shift = |a: [f32; 3], b: [f32; 3]| Vec3::from_array(b) - Vec3::from_array(a);
    let turn = shift(old.eye, new.eye) - shift(old.target, new.target);
    // Rounding of world coordinates.
    turn.length() < 2e-3
}

pub(crate) trait WindowDriver {
    fn advance(&mut self, speed: i32) -> Result<i64>;
    /// The game's current speed: 0 is a pause, 1 to 4 are Normal to Skip.
    fn current_speed(&mut self) -> Result<i32>;
    /// Has the game's scripts move their camera to the played Sim.
    fn show_played_sim(&mut self) -> Result<()>;
    /// Tells the game that the player closes the window. The game asks about
    /// the unsaved progress and leaves the scene, or it stays.
    fn ask_to_quit(&mut self) -> Result<()> {
        Ok(())
    }
    /// Whether the last step found that the game has left the live scene.
    fn ended(&mut self) -> Result<bool> {
        Ok(false)
    }
    /// What keeps the game from being played: 1 is a loading screen, 2 a
    /// missing active household, 0 nothing.
    fn play_obstacle(&mut self) -> Result<i64> {
        Ok(0)
    }
}

impl<D: WindowDriver + ?Sized> WindowDriver for &mut D {
    fn advance(&mut self, speed: i32) -> Result<i64> {
        (**self).advance(speed)
    }

    fn current_speed(&mut self) -> Result<i32> {
        (**self).current_speed()
    }

    fn show_played_sim(&mut self) -> Result<()> {
        (**self).show_played_sim()
    }

    fn ask_to_quit(&mut self) -> Result<()> {
        (**self).ask_to_quit()
    }

    fn ended(&mut self) -> Result<bool> {
        (**self).ended()
    }

    fn play_obstacle(&mut self) -> Result<i64> {
        (**self).play_obstacle()
    }
}

/// The device that the render worker shares with one window.
pub(super) struct Gpu {
    setup: WgpuSetupExisting,
    loss: DeviceLoss,
}

impl Gpu {
    pub(super) fn of(renderer: &SavedSceneRenderer) -> Self {
        Self {
            setup: WgpuSetupExisting {
                instance: renderer.instance.clone(),
                adapter: renderer.adapter.clone(),
                device: renderer.device.clone(),
                queue: renderer.queue.clone(),
            },
            loss: renderer.loss.clone(),
        }
    }
}

pub(crate) struct LiveWindow {
    gpu: Gpu,
    surface: Surface,
    source: hud::Source,
    manual: Option<ManualCamera>,
    pub(super) native_profile: Option<NativeProfile>,
    /// The render worker's queue, for camera-only redraws during a step.
    pub(super) worker: Option<Sender<SceneRequest>>,
    /// The speed an unattended session keeps, from `OPENHOOD_LIVE_SPEED`.
    pub(crate) keep_speed: Option<i32>,
    /// The input an unattended session gets, from `OPENHOOD_LIVE_INPUT`.
    pub(crate) input: Option<LiveInput>,
    /// Somebody can answer the game when the window is closed. Otherwise the
    /// session ends at once, as every measured one does.
    pub(crate) attended: bool,
    /// Where the window opens, or the default place.
    placement: Option<egui::ViewportInfo>,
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
pub(super) fn event_loop_on_any_thread(builder: &mut eframe::EventLoopBuilder<eframe::UserEvent>) {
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
            gpu: Gpu::of(renderer),
            surface: surface.clone(),
            source,
            manual,
            native_profile: None,
            worker: None,
            keep_speed: None,
            input: None,
            attended: false,
            placement: None,
        }
    }

    /// Lets `scripts` lead the player to the window of the next process.
    pub(crate) fn link<S: Scripts>(&self, scripts: S, notes: Notes) -> Linked<S> {
        Linked::new(scripts, notes, self.surface.clone())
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
        surface.lock().attach_camera(self.manual, target);
        let (link, server) = step::pair();
        let kept = speed::KeptSpeed::new(self.keep_speed);
        let start = self.source.start;
        let size = (start.width != 0).then_some([start.width, start.height]);
        let session = Session {
            recording,
            input: self.input.map(input::Player::new),
            attended: self.attended && target.is_none(),
            worker: self.worker,
            placement: self.placement,
            full_screen: size.filter(|_| start.fullscreen != 0),
            window_size: size.filter(|_| start.fullscreen == 0),
            ..Session::new(self.surface, link, target)
        };
        let (gpu, source) = (self.gpu, self.source);
        let run = std::thread::scope(|scope| {
            let window = std::thread::Builder::new()
                .name("live-window".to_owned())
                .spawn_scoped(scope, move || {
                    session.steps.link.speeds().kept = kept;
                    session.present(gpu, &source)
                })
                .context("start the live window thread")?;
            let served = server.serve(driver, &surface, native_profile);
            // A panic of the window thread ends the window, never the process.
            let (closed, lost) = window.join().unwrap_or_else(|_| (None, false));
            let panicked = closed.is_none();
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
        surface.lock().manual.take();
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
    fn launch(&mut self, find_sim: bool) -> Result<i32> {
        let (speed, kept) = {
            let mut speeds = self.link.speeds();
            (speeds.next(), speeds.kept.is_active())
        };
        self.link.launch(speed, find_sim, kept)?;
        Ok(speed)
    }
}

/// How often a session without a window looks for a finished step.
const STEP_POLL: std::time::Duration = std::time::Duration::from_millis(5);
/// How often it asks for a GPU device while none can be built.
const GPU_POLL: std::time::Duration = std::time::Duration::from_millis(250);

/// The session as its window sees it. It outlives a window whose GPU device
/// was lost: the next one takes over, with the step that may be running.
struct Session {
    surface: Surface,
    recording: Option<super::recording::Viewport>,
    /// Plays instead of the user from the first shown step on.
    input: Option<input::Player>,
    /// What the script knows of the last completed step.
    progress: input::Progress,
    steps: Steps,
    worker: Option<Sender<SceneRequest>>,
    target: Option<i64>,
    /// The ticks of the last completed step, or the session's failure.
    result: Result<i64>,
    /// The last completed step's game clock and scene visibility.
    shown: Option<(f32, bool)>,
    /// The last completed step's start and end on `clock`, in microseconds.
    step_times: (u128, u128),
    last_minute: Option<u32>,
    clock: std::time::Instant,
    samples: Option<std::io::BufWriter<std::fs::File>>,
    /// The window closes in order, not because of its device.
    closing: bool,
    /// The game decides whether a window that the player closes may go.
    attended: bool,
    /// The window heard of a close request in its last pass. An unseen window
    /// hears of the same one again until it is drawn.
    close_heard: bool,
    /// Where the window last was, for the one that follows it.
    placement: Option<egui::ViewportInfo>,
    /// The full screen size of the profile or of the last script request, for
    /// this window and the one that follows it.
    full_screen: Option<[u32; 2]>,
    /// The client size in pixels that the profile gives the first window.
    window_size: Option<[u32; 2]>,
    /// How many windows ended in a panic of egui's renderer.
    panics: u64,
    /// The last finished step ran while nobody saw the window.
    returning: bool,
}

impl Session {
    fn new(surface: Surface, link: step::Link, target: Option<i64>) -> Self {
        link.set_limit(target.unwrap_or(i64::MAX));
        Self {
            surface,
            recording: None,
            input: None,
            progress: Default::default(),
            steps: Steps { link },
            worker: None,
            target,
            result: Ok(0),
            shown: None,
            step_times: (0, 0),
            last_minute: None,
            clock: std::time::Instant::now(),
            samples: None,
            closing: false,
            attended: false,
            close_heard: false,
            placement: None,
            full_screen: None,
            window_size: None,
            panics: 0,
            returning: false,
        }
    }

    /// Shows the session until it ends. Returns its result, or `None` after a
    /// panic, and whether the window closed because its device was lost.
    fn present(mut self, mut gpu: Gpu, source: &hud::Source) -> (Option<Result<i64>>, bool) {
        if let Some(path) = std::env::var_os("OPENHOOD_LIVE_INTERVALS") {
            let requests = interventions(|name| std::env::var_os(name));
            match create_samples(path.as_ref(), &requests) {
                Ok(samples) => self.samples = Some(samples),
                Err(error) => return (Some(Err(error.into())), false),
            }
        }
        let mut reopened = false;
        loop {
            let loss = gpu.loss.clone();
            // egui may still upload to a device that is lost after its pass.
            let run = catch_unwind(AssertUnwindSafe(|| self.open(gpu.setup, &loss, source)));
            self.panics += u64::from(run.is_err());
            let lost = loss.is_lost() && !self.closing;
            let failed = matches!(run, Ok(Err(_))) && !self.closing;
            if lost && self.result.is_ok() {
                match self.next_gpu(source) {
                    Ok(Some(next)) => {
                        (gpu, reopened) = (next, true);
                        continue;
                    }
                    Ok(None) => return (Some(self.result), false),
                    Err(error) => eprintln!("LIVE_WINDOW_NOT_REOPENED {error:#}"),
                }
            }
            return Self::end(run, self.result, lost || reopened && failed);
        }
    }

    /// The end of the last window, see [`AfterWindow::decide`]. Only the first
    /// window's own failure is the session's: `gone` means that the session had
    /// a window and that no other one followed.
    fn end(
        run: std::thread::Result<Result<()>>,
        result: Result<i64>,
        gone: bool,
    ) -> (Option<Result<i64>>, bool) {
        let run = run.ok().map(|run| match run {
            Err(error) if gone => {
                eprintln!("LIVE_WINDOW_NOT_REOPENED {error:#}");
                result
            }
            run => run.and(result),
        });
        (run, gone)
    }

    /// Waits for the device that the render worker builds after a loss, and
    /// runs the simulation meanwhile. `None` when the session ended first.
    fn next_gpu(&mut self, source: &hud::Source) -> Result<Option<Gpu>> {
        let worker = self.worker.clone().context("no render worker")?;
        self.steps.link.set_unseen(true);
        self.returning = true;
        loop {
            let (reply, gpu) = mpsc::channel();
            worker
                .send(SceneRequest::Gpu(reply))
                .context("the saved-lot render worker stopped")?;
            let answer = loop {
                match gpu.recv_timeout(STEP_POLL) {
                    Ok(answer) => break answer?,
                    Err(mpsc::RecvTimeoutError::Timeout) => {}
                    Err(error) => return Err(error).context("the saved-lot render worker stopped"),
                }
                if self.step_unseen(source) {
                    return Ok(None);
                }
            };
            if answer.is_some() {
                return Ok(answer);
            }
            let asked = std::time::Instant::now();
            while asked.elapsed() < GPU_POLL {
                if self.step_unseen(source) {
                    return Ok(None);
                }
                std::thread::sleep(STEP_POLL);
            }
        }
    }

    /// Takes the finished steps and starts the next one, if the Mono thread has
    /// not done so, without a window. Returns whether the session ended.
    fn step_unseen(&mut self, source: &hud::Source) -> bool {
        let stepped = (|| -> Result<bool> {
            loop {
                match self.steps.poll()? {
                    Polled::Waiting => break,
                    Polled::Done(done) => {
                        self.finish_step(&done)?;
                        self.sample_unseen(0, &done)?;
                    }
                    Polled::Ended(ticks) => {
                        self.result = Ok(ticks);
                        return Ok(true);
                    }
                }
            }
            // As in `LiveApp::unseen_frame`, after the finished steps.
            if source.quits_unseen() {
                return Ok(true);
            }
            if self.steps.link.in_flight() {
                return Ok(false);
            }
            if self.reached_target() {
                return Ok(true);
            }
            // The first step needs the render target of the first window frame.
            if self.surface.lock().image.is_some() {
                self.start_step()?;
            }
            Ok(false)
        })();
        self.closing = stepped.unwrap_or_else(|error| {
            self.result = Err(error);
            true
        });
        self.closing
    }

    /// Notes a completed step and returns its game clock.
    fn finish_step(&mut self, done: &step::Completed) -> Result<f32> {
        let seconds = done
            .seconds
            .context("the active lot did not deliver a timed live frame")?;
        ensure!(seconds.is_finite(), "invalid saved game clock");
        self.result = Ok(done.ticks);
        self.progress = input::Progress {
            ticks: done.ticks,
            obstacle: done.obstacle,
        };
        self.shown = Some((seconds, done.scene_hidden));
        self.step_times = (self.micros(done.started), self.micros(done.finished));
        Ok(seconds)
    }

    /// Starts the next step and returns its speed command, or -1.
    fn start_step(&mut self) -> Result<i32> {
        let find_sim = {
            let mut viewport = self.surface.lock();
            viewport.completed_seconds = None;
            self.target.is_none() && std::mem::take(&mut viewport.find_sim)
        };
        // The step calls back into the render worker. Never wait for Mono
        // while holding the surface it needs to draw the frame.
        self.steps.launch(find_sim)
    }

    /// The table's line of a step that no window frame shows. Its size is zero.
    fn sample_unseen(&mut self, frame: u64, done: &step::Completed) -> Result<()> {
        use std::io::Write;
        let now = self.clock.elapsed().as_micros();
        let Some(file) = self.samples.as_mut() else {
            return Ok(());
        };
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

    /// Learns what the next window must take over. A minimised window has no
    /// place of its own, so the last visible one is kept.
    fn note_window(&mut self, window: &egui::ViewportInfo) {
        if window.minimized == Some(true) {
            self.placement
                .get_or_insert_with(Default::default)
                .minimized = Some(true);
        } else {
            self.placement = Some(window.clone());
        }
    }

    /// Takes a request to close the window. Returns whether the window stays,
    /// because the game has to ask its player first.
    fn hear_close(&mut self, requested: bool) -> bool {
        let known = std::mem::replace(&mut self.close_heard, requested);
        if !requested || self.closing {
            return false;
        }
        if !self.attended {
            self.closing = true;
            return false;
        }
        if !known {
            println!("BOOT_STAGE\tthe window was closed, the game asks its player");
            self.steps.link.ask_game_to_quit();
        }
        true
    }

    fn reached_target(&self) -> bool {
        let ticks = self.result.as_ref().ok();
        self.target
            .zip(ticks)
            .is_some_and(|(limit, &ticks)| ticks >= limit)
    }

    fn micros(&self, at: std::time::Instant) -> u128 {
        at.saturating_duration_since(self.clock).as_micros()
    }

    /// Opens one window and returns when it has closed.
    fn open(
        &mut self,
        setup: WgpuSetupExisting,
        loss: &DeviceLoss,
        source: &hud::Source,
    ) -> Result<()> {
        let options = eframe::NativeOptions {
            renderer: eframe::Renderer::Wgpu,
            viewport: self.viewport(),
            wgpu_options: egui_wgpu::WgpuConfiguration {
                wgpu_setup: setup.into(),
                ..loss.refused().configuration()
            },
            event_loop_builder: Some(Box::new(event_loop_on_any_thread)),
            ..Default::default()
        };
        let title = if self.surface.lot == 0 {
            "OpenHood"
        } else {
            "OpenHood · Live"
        };
        event_loop::run(
            title,
            options,
            Box::new(|cc| {
                let gpu = cc
                    .wgpu_render_state
                    .clone()
                    .context("live window requires wgpu")?;
                let hud = self.hud(source);
                if let Some(window) = cc.winit_window().filter(|_| self.minimized()) {
                    // In this order: winit hides a window that it minimises
                    // before it is visible, and the taskbar loses it.
                    window.set_visible(true);
                    window.set_minimized(true);
                }
                let mut app = LiveApp::new(gpu, hud, loss.clone(), self);
                app.ghost.hide = cc.winit_window().cloned().map(|window| {
                    let hide: Box<dyn Fn()> = Box::new(move || window.set_visible(false));
                    hide
                });
                #[cfg(windows)]
                {
                    app.hold.clip = cc.winit_window().cloned().map(hold::on_monitor_of);
                    app.hud.place = cc.winit_window().cloned().map(place::in_work_area);
                    if let (Some(place), Some(size)) = (&app.hud.place, app.session.first_size()) {
                        place(size);
                    }
                }
                app.redraw = cc.winit_window().cloned().map(|window| {
                    let redraw: Box<dyn Fn()> = Box::new(move || window.request_redraw());
                    redraw
                });
                Ok(Box::new(app))
            }),
        )
        .map_err(|error| anyhow::anyhow!("open the live window: {error}"))
    }

    fn minimized(&self) -> bool {
        let last = self.placement.as_ref();
        last.is_some_and(|window| window.minimized == Some(true))
    }

    fn hud(&self, source: &hud::Source) -> hud::Layer {
        let mut hud = hud::Layer::for_window(source.clone(), self.target.is_none());
        hud.fullscreen_extent = self.full_screen;
        hud
    }

    /// The size of the profile, for a window that follows no other one.
    #[cfg(any(windows, test))]
    fn first_size(&self) -> Option<[u32; 2]> {
        self.window_size.filter(|_| self.placement.is_none())
    }

    fn viewport(&self) -> egui::ViewportBuilder {
        let [width, height] = self.window_size.unwrap_or([1280, 720]);
        let window =
            egui::ViewportBuilder::default().with_inner_size([width as f32, height as f32]);
        let chosen = self.full_screen.is_some();
        let Some(last) = &self.placement else {
            return if chosen {
                window.with_fullscreen(true)
            } else {
                window
            };
        };
        let maximized = last.maximized == Some(true);
        let fullscreen = last.fullscreen.unwrap_or(chosen);
        let window = window
            .with_maximized(maximized)
            .with_fullscreen(fullscreen)
            // A hidden session must not take the focus from another program.
            .with_active(!self.minimized());
        match (last.outer_rect, last.inner_rect) {
            (Some(outer), Some(inner)) if !maximized && !fullscreen => window
                .with_position(outer.min)
                .with_inner_size(inner.size()),
            _ => window,
        }
    }
}

/// Takes the window off the screen with its app. After a panic, which may also
/// come from closing on a lost device, winit destroys the window only when its
/// event loop runs again, for the next one. Until then it would stand there dead.
#[derive(Default)]
struct Ghost {
    hide: Option<Box<dyn Fn()>>,
}

impl Drop for Ghost {
    fn drop(&mut self) {
        if let Some(hide) = &self.hide {
            hide();
        }
    }
}

struct LiveApp<'a> {
    gpu: egui_wgpu::RenderState,
    hud: hud::Layer,
    device: DeviceLoss,
    repair: Repair,
    /// Whether the shared image is registered with this window's egui.
    owns_image: bool,
    /// The last call of the app logic was not followed by a drawn pass.
    undrawn: bool,
    /// The window asked to be closed because of its device or a failure.
    leaving: bool,
    /// Asks the window itself for the next frame.
    redraw: Option<Box<dyn Fn()>>,
    ghost: Ghost,
    hold: hold::Hold,
    session: &'a mut Session,
}

impl<'a> LiveApp<'a> {
    fn new(
        gpu: egui_wgpu::RenderState,
        hud: hud::Layer,
        device: DeviceLoss,
        session: &'a mut Session,
    ) -> Self {
        Self {
            gpu,
            hud,
            device,
            repair: Repair::default(),
            owns_image: false,
            undrawn: false,
            leaving: false,
            redraw: None,
            ghost: Ghost::default(),
            hold: hold::Hold::default(),
            session,
        }
    }

    /// Sizes the render target for this frame and returns the image to show.
    fn target(&mut self, ui: &egui::Ui, rect: egui::Rect) -> egui::TextureId {
        let mut viewport = self.session.surface.lock();
        let render_rect = self.hud.render_rect(ui, rect);
        if !std::mem::replace(&mut self.owns_image, true) {
            // The egui of an earlier window named this image.
            viewport.image = None;
            viewport.move_to(&self.gpu.device, &self.device);
        }
        let hidden = matches!(self.session.shown, Some((_, true)));
        let size = viewport_size(ui, &self.gpu, render_rect);
        viewport.fit(&self.gpu, size, hidden)
    }

    /// Applies a completed step: the same checks and HUD inputs that used to
    /// follow `advance` in the same window frame.
    fn complete(&mut self, ctx: &egui::Context, done: &step::Completed) -> Result<()> {
        {
            let mut viewport = self.session.surface.lock();
            viewport.portrait_subjects.clear();
            viewport
                .portrait_subjects
                .extend(self.hud.portrait_subjects());
            if viewport.is_on(&self.device) {
                self.hud.set_portrait_models(&viewport.portrait_models);
                self.hud.set_heads(&self.gpu, &viewport.heads);
            }
        }
        let seconds = self.session.finish_step(done)?;
        let minute = (seconds.rem_euclid(86_400.) / 60.) as u32;
        // A main menu has no clock.
        if self.session.surface.lot != 0 && self.session.last_minute != Some(minute) {
            self.session.last_minute = Some(minute);
            let mode = if self.session.target.is_some() {
                "P01"
            } else {
                "Live"
            };
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(format!(
                "OpenHood · {mode} · {:02}:{:02}",
                minute / 60,
                minute % 60
            )));
        }
        Ok(())
    }

    /// The part of a window frame that needs no picture: it takes the finished
    /// steps and starts the next one if the Mono thread has not done so.
    /// Returns `true` when the session should close.
    fn unseen_frame(&mut self, ctx: &egui::Context) -> Result<bool> {
        let mut taken = false;
        loop {
            match self.session.steps.poll()? {
                Polled::Waiting => break,
                Polled::Done(done) => {
                    self.complete(ctx, &done)?;
                    self.session
                        .sample_unseen(ctx.cumulative_frame_nr(), &done)?;
                    taken = true;
                }
                Polled::Ended(ticks) => {
                    self.session.result = Ok(ticks);
                    return Ok(true);
                }
            }
        }
        if let Some(file) = self.session.samples.as_mut().filter(|_| taken) {
            std::io::Write::flush(file)?;
        }
        // The finished steps are taken first, so that none of them is lost.
        if self.hud.quits_unseen() {
            return Ok(true);
        }
        if self.session.steps.link.in_flight() {
            return Ok(false);
        }
        if self.session.reached_target() {
            return Ok(true);
        }
        // The first step needs the render target of the first window frame.
        if self.session.surface.lock().image.is_some() {
            self.session.start_step()?;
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
        let start = self.session.clock.elapsed().as_micros();
        let (rect, response) = ui.allocate_exact_size(
            ui.available_size().max(egui::vec2(1., 1.)),
            egui::Sense::click_and_drag(),
        );
        let mut completed = false;
        loop {
            match self.session.steps.poll()? {
                Polled::Waiting => break,
                Polled::Done(done) => {
                    self.complete(ui.ctx(), &done)?;
                    if done.goes_on {
                        // Left over from the time nobody saw the window. The
                        // HUD is read from the game only between two steps.
                        self.session
                            .sample_unseen(ui.ctx().cumulative_frame_nr(), &done)?;
                    } else {
                        completed = true;
                    }
                }
                Polled::Ended(ticks) => {
                    self.session.result = Ok(ticks);
                    return Ok(true);
                }
            }
        }
        let boundary = !self.session.steps.link.in_flight();
        let id = self.target(ui, rect);
        if let Some((_, false)) = self.session.shown {
            paint_viewport(ui, rect, id);
        }
        if completed {
            if std::mem::take(&mut self.session.returning) {
                self.hud.drop_cursor_request();
            }
            self.hud.paint(ui, rect)?;
            if let Some(recording) = &self.session.recording {
                recording.request(ui.ctx());
            }
        } else if self.session.shown.is_some() {
            self.hud.repaint(ui, rect)?;
        }
        let prepared = self.session.clock.elapsed().as_micros();
        let mut speed = -1;
        if boundary {
            if self.hud.apply_control(ui) || self.session.reached_target() {
                return Ok(true);
            }
            self.session.full_screen = self.hud.fullscreen_extent;
            self.target(ui, rect);
            {
                let viewport = self.session.surface.lock();
                let (target, _) = viewport
                    .image
                    .as_ref()
                    .context("allocate a live render target")?;
                ui.input(|input| {
                    self.session
                        .surface
                        .publish_display(target.size, input.viewport())
                });
            }
            // Resizing the UI can synchronously re-enter the managed scripts,
            // so the Mono thread applies it before this frame's input.
            let link = &self.session.steps.link;
            let hud_drag = self
                .hud
                .begin_frame(ui, rect, |resize, size| link.resize(resize, size))?;
            if self.session.target.is_none() {
                let mut viewport = self.session.surface.lock();
                self.session
                    .steps
                    .input(&mut viewport, &mut self.hud, ui, &response, hud_drag);
            }
            speed = self.session.start_step()?;
        } else {
            let hud_drag = self.hud.queue_input_during_step(ui, rect)?;
            let redraw = {
                let mut viewport = self.session.surface.lock();
                if self.session.target.is_none() {
                    self.session
                        .steps
                        .input(&mut viewport, &mut self.hud, ui, &response, hud_drag);
                }
                self.session.shown.is_some() && viewport.view_revision != viewport.drawn_revision
            };
            if let Some(worker) = self.session.worker.as_ref().filter(|_| redraw) {
                self.session.surface.request_redraw(worker)?;
            }
        }
        let end = self.session.clock.elapsed().as_micros();
        if let Some(file) = self.session.samples.as_mut() {
            use std::io::Write;
            let ctx = ui.ctx();
            let frame = ctx.cumulative_frame_nr();
            let pass = ctx.current_pass_index();
            let discard = u8::from(ctx.will_discard());
            let (seconds, hidden) = self.session.shown.unwrap_or((f32::NAN, false));
            let hidden = u8::from(hidden);
            let ticks = self.session.result.as_ref().copied().unwrap_or(-1);
            let width = rect.width() * ctx.pixels_per_point();
            let height = rect.height() * ctx.pixels_per_point();
            let (before, after) = self.session.step_times;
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
        // Also before a pass that is not drawn: eframe closes the window after
        // any call that does not refuse the request.
        self.hear_close(ctx);
        self.hold_mouse(ctx);
        if !std::mem::replace(&mut self.undrawn, true) {
            // Only the next call can tell whether this pass was drawn.
            self.request_frame(ctx);
            return;
        }
        self.session.steps.link.set_unseen(true);
        self.session.returning = true;
        if self.ends() {
            self.leave(ctx);
        } else {
            ctx.input(|input| self.session.note_window(input.viewport()));
            match self.unseen_frame(ctx) {
                Ok(false) => {}
                Ok(true) => {
                    self.session.closing = true;
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
                Err(error) => self.session.result = Err(error),
            }
        }
        self.request_frame(ctx);
    }

    /// Keeps a window open that the player closes until the game has asked.
    fn hear_close(&mut self, ctx: &egui::Context) {
        if self.ends() {
            return;
        }
        let requested = ctx.input(|input| input.viewport().close_requested());
        if self.session.hear_close(requested) {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
        }
    }

    /// Keeps the mouse on the full screen of a player, so that the camera
    /// scrolls at every edge beside a second monitor too.
    fn hold_mouse(&mut self, ctx: &egui::Context) {
        // A script with the input may also answer the game as a player.
        let played = self.session.attended && self.session.input.is_none();
        let on = played && !self.ends() && ctx.input(|input| hold::in_use(input.viewport()));
        self.hold.set(on);
    }

    /// Asks eframe for the next frame.
    ///
    /// A panic in eframe makes winit lose the wake-up of an event that stays
    /// in its queue. All later events then arrive one place late, in the next
    /// windows too, and eframe drops a request that names an old pass: the
    /// window would stand still. So the window is asked as well, and a hidden
    /// one, which Windows does not paint, gets a request for each lost place.
    fn request_frame(&self, ctx: &egui::Context) {
        if self.session.panics == 0 {
            return ctx.request_repaint();
        }
        // egui passes on a request only if it is due before the last one, and
        // only a delay leaves the next pass free to ask again.
        for late in (1..=self.session.panics + 2).rev() {
            ctx.request_repaint_after(std::time::Duration::from_micros(late));
        }
        if let Some(redraw) = &self.redraw {
            redraw();
        }
    }

    /// Lets the script of `OPENHOOD_LIVE_INPUT` take the place of the user.
    fn play_input(&mut self, ctx: &egui::Context, raw: &mut egui::RawInput) {
        let Some(player) = &mut self.session.input else {
            return;
        };
        if self.session.shown.is_none() {
            return;
        }
        let now = self.session.clock.elapsed();
        let orders = player.feed(now, self.session.progress, ctx.pixels_per_point(), raw);
        self.session.steps.link.watch_play(player.waits());
        for order in orders {
            match order {
                input::Order::Picture(path) => input::save_picture(ctx, path),
                input::Order::CloseButton => {
                    // The script answers the game from here on.
                    self.session.attended = true;
                    let window = raw.viewports.entry(raw.viewport_id).or_default();
                    window.events.push(egui::ViewportEvent::Close);
                }
                input::Order::Close => {
                    self.session.closing = true;
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
                input::Order::Fail(reason) => {
                    self.session.result = Err(anyhow::anyhow!(reason));
                    self.session.closing = true;
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
            }
        }
    }

    /// Whether the window only waits to be closed, so that no step starts.
    fn ends(&self) -> bool {
        self.session.closing || self.session.result.is_err() || self.device.is_lost()
    }

    /// Closes a window that cannot go on. If the player had asked for it
    /// before, no other window follows, or the game asks in the next one.
    fn leave(&mut self, ctx: &egui::Context) {
        if !std::mem::replace(&mut self.leaving, true) {
            let requested = ctx.input(|input| input.viewport().close_requested());
            self.session.hear_close(requested);
        }
        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        self.request_frame(ctx);
    }

    /// One egui pass of the window.
    fn pass(&mut self, ui: &mut egui::Ui) {
        self.undrawn = false;
        self.session.steps.link.set_unseen(false);
        self.hear_close(ui.ctx());
        // After a device loss this pass adds no shape, so egui's renderer has
        // nothing to upload, and the window closes. `Session::present` decides
        // whether the session goes on in a new window or without one.
        if self.ends() {
            self.leave(ui.ctx());
            return;
        }
        ui.input(|input| self.session.note_window(input.viewport()));
        let close = egui::CentralPanel::default()
            .frame(egui::Frame::NONE)
            .show(ui, |ui| self.frame(ui))
            .inner;
        match close {
            Ok(false) => {}
            Ok(true) => {
                self.session.closing = true;
                ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
            }
            Err(error) => self.session.result = Err(error),
        }
        self.request_frame(ui.ctx());
    }
}

impl eframe::App for LiveApp<'_> {
    fn raw_input_hook(&mut self, ctx: &egui::Context, raw: &mut egui::RawInput) {
        self.repair.begin_frame();
        self.play_input(ctx, raw);
        self.hud.prepare_input(ctx, raw);
    }

    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        surface_setup::lift();
        self.logic_pass(ctx);
    }

    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        surface_setup::lift();
        self.pass(ui);
        if !self.device.is_lost() {
            let current = frame.wgpu_surface_config();
            let again = self.repair.end_pass(self.device.refused(), current);
            if let Some(config) = again {
                frame.set_wgpu_surface_config(config);
            }
        }
    }

    fn on_exit(&mut self) {
        surface_setup::close();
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
pub(super) mod tests {
    use super::{super::device::Rebuild, speed::tests::Game, *};
    use oh_render::preview::SceneLight;
    use oh_scriptcore::{saved_camera::CAMERA_CARRIES_EYE, ui_frame::UiMouseV1};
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
        // The first window that does not open is a failure, a later one is not.
        for (gone, after) in [(false, Done), (true, Continue)] {
            let run = Ok(Err(anyhow::anyhow!("no surface for the window")));
            let (closed, lost) = Session::end(run, Ok(50), gone);
            assert_eq!(AfterWindow::decide(closed.as_ref(), lost, Some(100)), after);
            assert_eq!(closed.unwrap().is_ok(), gone);
        }
        let (closed, lost) = Session::end(Ok(Ok(())), Err(anyhow::anyhow!("step failed")), true);
        assert_eq!(AfterWindow::decide(closed.as_ref(), lost, Some(100)), Done);
    }

    #[test]
    fn a_minimised_window_is_remembered_with_its_last_visible_place() {
        let (link, _server) = step::pair();
        let mut session = Session::new(Surface::new(7, no_display), link, None);
        let rect = |x| {
            Some(egui::Rect::from_min_size(
                egui::pos2(x, 5.),
                egui::vec2(9., 8.),
            ))
        };
        let mut window = egui::ViewportInfo {
            minimized: Some(false),
            outer_rect: rect(40.),
            inner_rect: rect(41.),
            ..Default::default()
        };
        session.note_window(&window);
        assert!(!session.minimized());
        window.minimized = Some(true);
        // Where Windows puts a minimised window.
        window.outer_rect = rect(-32000.);
        session.note_window(&window);
        assert!(session.minimized());
        assert_eq!(session.viewport().position, Some(egui::pos2(40., 5.)));
        assert_eq!(session.viewport().active, Some(false));
        window.minimized = Some(false);
        window.outer_rect = rect(60.);
        session.note_window(&window);
        assert!(!session.minimized());
        assert_eq!(session.viewport().position, Some(egui::pos2(60., 5.)));
        assert!(!session.closing);
    }

    /// The first window and one that replaces it, with the layout of the HUD.
    #[test]
    fn a_window_starts_in_the_full_screen_mode_of_the_session() -> Result<()> {
        thread_local! {
            static SIZE: std::cell::Cell<[u32; 2]> = const { std::cell::Cell::new([0; 2]) };
        }
        let (link, _server) = step::pair();
        let mut session = Session::new(Surface::new(7, no_display), link, None);
        let source = hud::Source::empty_fixture();
        assert_eq!(session.viewport().fullscreen, None);
        assert_eq!(session.hud(&source).fullscreen_extent, None);

        session.full_screen = Some([1280, 720]);
        assert_eq!(session.viewport().fullscreen, Some(true));
        session.note_window(&egui::ViewportInfo {
            fullscreen: Some(true),
            ..Default::default()
        });
        assert_eq!(session.viewport().fullscreen, Some(true));
        let mut hud = session.hud(&source);
        let monitor = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(2560., 1440.));
        let mut frame = Ok(());
        let mut output = egui::Context::default().run_ui(egui::RawInput::default(), |ui| {
            let resize = |_, size| {
                SIZE.set(size);
                Ok(())
            };
            frame = hud.begin_frame(ui, monitor, resize).map(|_| ());
        });
        output.textures_delta.clear();
        frame?;
        assert_eq!(SIZE.get(), [1280, 720]);

        // The player left full screen.
        session.note_window(&egui::ViewportInfo {
            fullscreen: Some(false),
            ..Default::default()
        });
        assert_eq!(session.viewport().fullscreen, Some(false));
        Ok(())
    }

    /// Only the first window takes the size of the profile, and none of them
    /// is full screen.
    #[test]
    fn a_window_starts_with_the_size_of_the_profile_or_at_the_last_place() {
        let (link, _server) = step::pair();
        let mut session = Session::new(Surface::new(7, no_display), link, None);
        assert_eq!(session.first_size(), None);
        let size = |session: &Session| session.viewport().inner_size;
        assert_eq!(size(&session), Some(egui::vec2(1280., 720.)));
        session.window_size = Some([1280, 800]);
        assert_eq!(size(&session), Some(egui::vec2(1280., 800.)));
        assert_eq!(session.first_size(), Some([1280, 800]));
        assert_ne!(session.viewport().fullscreen, Some(true));
        let place = egui::Rect::from_min_size(egui::pos2(60., 5.), egui::vec2(900., 700.));
        session.note_window(&egui::ViewportInfo {
            outer_rect: Some(place),
            inner_rect: Some(place),
            ..Default::default()
        });
        assert_eq!(session.first_size(), None);
        assert_eq!(size(&session), Some(place.size()));
    }

    /// The game of an attended session is told of each press of the close
    /// button, and the window stays. Nobody could answer in another session.
    #[test]
    fn a_closed_window_stays_only_while_a_player_can_answer_the_game() {
        for attended in [false, true] {
            let (link, _server) = step::pair();
            let mut session = Session::new(Surface::new(7, no_display), link, None);
            session.attended = attended;
            assert!(!session.hear_close(false) && !session.closing);
            assert_eq!(session.hear_close(true), attended);
            assert_eq!(session.closing, !attended);
            assert_eq!(session.steps.link.game_is_asked(), attended);
            // An unseen window hears of the same press again.
            session.steps.link.forget_question();
            assert_eq!(session.hear_close(true), attended);
            assert!(!session.steps.link.game_is_asked());
            session.hear_close(false);
            session.hear_close(true);
            assert_eq!(session.steps.link.game_is_asked(), attended);
            // The game left: its own request to close is not a new question.
            session.closing = true;
            assert!(!session.hear_close(true));
        }
    }

    #[test]
    #[ignore = "requires a wgpu adapter, draws no scene"]
    fn eframe_keeps_an_attended_window_open_seen_or_not() -> Result<()> {
        let source = hud::Source::empty_fixture();
        let (window, _) = unseen_session(source, None, [0, 0], |rig| {
            rig.app.session.attended = true;
            rig.drawn();
            let mut asked = egui::RawInput::default();
            let root = asked.viewports.entry(egui::ViewportId::ROOT).or_default();
            root.events.push(egui::ViewportEvent::Close);
            let stays = egui::ViewportCommand::CancelClose;
            // Also the first call after a drawn pass, which may be a hidden one.
            for _ in 0..3 {
                let output = rig.ctx.run_logic(&asked, |ctx| rig.app.logic_pass(ctx));
                let commands: Vec<_> = output.viewport_commands.into_values().flatten().collect();
                assert!(commands.contains(&stays), "{commands:?}");
                assert!(!commands.contains(&egui::ViewportCommand::Close));
            }
            assert!(!rig.app.session.closing);
            rig.hide(3);
            assert_eq!(rig.game.lock().unwrap().quits, 1);
        })?;
        window.map(drop)
    }

    #[test]
    #[ignore = "requires a wgpu adapter, destroys only its own device"]
    fn a_lost_device_closes_the_window_before_egui_can_panic() -> Result<()> {
        let renderer = SavedSceneRenderer::open()?;
        let loss = renderer.loss.clone();
        extern "system" fn display(_: u32, _: u32, _: u32, _: u8) {}
        let surface = Surface::new(7, display);
        let window = LiveWindow::new(&renderer, &surface, hud::Source::empty_fixture(), None);
        let gpu = pollster::block_on(egui_wgpu::RenderState::create(
            &egui_wgpu::WgpuConfiguration {
                wgpu_setup: window.gpu.setup.clone().into(),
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
        let mut session = Session::new(window.surface, link, Some(100));
        let mut app = LiveApp::new(
            gpu.clone(),
            hud::Layer::new(window.source),
            loss.clone(),
            &mut session,
        );
        let output = ctx.run_ui(Default::default(), |ui| app.pass(ui));
        let closes = output
            .viewport_output
            .values()
            .any(|viewport| viewport.commands.contains(&egui::ViewportCommand::Close));
        assert!(closes, "the window stays open on a lost device");
        assert_eq!(upload(output), (0, true));
        assert!(!app.session.steps.link.in_flight());

        // Its own request comes back to it. Only the player's ends the session.
        let mut asked = egui::RawInput::default();
        let root = asked.viewports.entry(egui::ViewportId::ROOT).or_default();
        root.events.push(egui::ViewportEvent::Close);
        let _ = ctx.run_ui(asked.clone(), |ui| app.pass(ui));
        assert!(!app.session.closing, "no window would follow the lost one");
        app.leaving = false;
        let _ = ctx.run_ui(asked, |ui| app.pass(ui));
        assert!(app.session.closing, "a closed window would come back");
        Ok(())
    }

    extern "system" fn no_display(_: u32, _: u32, _: u32, _: u8) {}

    impl Gpu {
        pub(in crate::saved_scene) fn destroy(&self) {
            self.setup.device.destroy();
            let _ = self.setup.device.poll(wgpu::PollType::Poll);
        }

        pub(in crate::saved_scene) fn is_lost(&self) -> bool {
            self.loss.is_lost()
        }
    }

    /// The device the render worker draws with now.
    pub(in crate::saved_scene) fn worker_gpu(worker: &Sender<SceneRequest>) -> Result<Gpu> {
        let (reply, gpu) = mpsc::channel();
        worker.send(SceneRequest::Gpu(reply))?;
        gpu.recv()??.context("no device yet")
    }

    pub(in crate::saved_scene) fn lose_device(worker: &Sender<SceneRequest>) -> Result<()> {
        let gpu = worker_gpu(worker)?;
        gpu.destroy();
        ensure!(gpu.loss.is_lost(), "the loss callback did not run");
        Ok(())
    }

    #[test]
    #[ignore = "requires a wgpu adapter, destroys only its own devices"]
    fn a_lost_device_is_replaced_and_the_next_loss_waits() -> Result<()> {
        use crate::saved_scene::{device::driver_state, sims::portrait::readback, Next};
        let mut renderer = SavedSceneRenderer::open()?;
        eprintln!("{:?}", renderer.adapter.get_info());
        assert_eq!(renderer.restore(), Next::Now);
        assert_eq!(renderer.devices, 0, "nothing was lost");
        let surface = Surface::new(7, no_display);
        renderer.window = Some(surface.clone());
        renderer.frames = 41;
        {
            let mut viewport = surface.lock();
            viewport.move_to(&renderer.device, &renderer.loss);
            let target = RenderTarget::new(&renderer.device, [160, 90]);
            viewport.image = Some((target, egui::TextureId::default()));
        }
        assert_eq!(driver_state(&renderer.device), "alive");
        for devices in 1..=2 {
            let old = renderer.loss.clone();
            Gpu::of(&renderer).destroy();
            if devices == 2 {
                // Without a device a step still gets its frame and its time.
                assert_eq!(renderer.restore(), Next::Later);
                let frame = renderer.undrawn_frame(7, Some(7200.));
                assert_eq!((frame.number, frame.lot_id), (42, 7));
                assert_eq!(surface.lock().completed_seconds, Some(7200.));
                std::thread::sleep(std::time::Duration::from_millis(1100));
            }
            assert_eq!(renderer.restore(), Next::Now);
            assert!(!renderer.loss.same_device(&old));
            assert_eq!(
                (renderer.devices, renderer.frames),
                (devices, 40 + u64::from(devices))
            );
            // The window of the old device is gone, its image is not drawn to.
            let mut viewport = surface.lock();
            viewport.move_to(&renderer.device, &renderer.loss);
            let (target, _) = viewport.image.as_ref().unwrap();
            assert_eq!(target.size, [160, 90]);
            readback((&renderer.device, &renderer.queue), target)?;
        }
        Ok(())
    }

    #[test]
    #[ignore = "requires a wgpu adapter, a desktop and a process of its own, opens a window outside the screen"]
    fn a_session_goes_on_in_a_new_window_after_a_device_loss() -> Result<()> {
        lose_the_window_twice(false)
    }

    #[test]
    #[ignore = "requires a wgpu adapter, a desktop and a process of its own, opens a minimised window"]
    fn a_minimised_session_loses_two_devices_and_stays_minimised() -> Result<()> {
        lose_the_window_twice(true)
    }

    /// Steps 20 and 22 of 150 lose the device. A minimised session draws no
    /// frame at all and has no target, so it fails unless a window follows.
    fn lose_the_window_twice(minimized: bool) -> Result<()> {
        use crate::saved_scene::SavedSceneWorker;
        extern "system" fn ready(_: u64) -> i32 {
            Status::Complete as i32
        }
        struct Losing {
            surface: Surface,
            worker: Sender<SceneRequest>,
            speeds: Vec<i32>,
            unseen: usize,
        }
        impl WindowDriver for Losing {
            fn advance(&mut self, speed: i32) -> Result<i64> {
                self.speeds.push(speed);
                let ticks = self.speeds.len() as i64;
                // Long enough for a few window frames in each step.
                std::thread::sleep(std::time::Duration::from_millis(30));
                match worker_gpu(&self.worker) {
                    Ok(gpu) => {
                        self.surface.lock().move_to(&gpu.setup.device, &gpu.loss);
                        // The second loss follows while the window is new.
                        if [20, 22].contains(&ticks) {
                            gpu.destroy();
                        }
                    }
                    Err(_) => self.unseen += 1,
                }
                self.surface.lock().completed_seconds = Some(7200.);
                Ok(ticks)
            }
            fn ended(&mut self) -> Result<bool> {
                Ok(self.speeds.len() == 150)
            }
            fn current_speed(&mut self) -> Result<i32> {
                anyhow::bail!("a measured session keeps no speed")
            }
            fn show_played_sim(&mut self) -> Result<()> {
                Ok(())
            }
        }
        let lots = Default::default();
        let game = std::path::Path::new("");
        let worker = SavedSceneWorker::start_with_lots(game, None, ready, 7, lots)?;
        let sender = worker.requests.as_ref().unwrap().sender.clone();
        static DRAWN: AtomicBool = AtomicBool::new(false);
        extern "system" fn drawn(_: u32, _: u32, refresh: u32, _: u8) {
            // The end of the session reports a display without a refresh rate.
            DRAWN.fetch_or(refresh != 0, Ordering::Relaxed);
        }
        DRAWN.store(false, Ordering::Relaxed);
        let surface = Surface::new(7, drawn);
        let outside = egui::Rect::from_min_size(egui::pos2(-9000., -9000.), egui::vec2(320., 180.));
        let window = LiveWindow {
            gpu: worker_gpu(&sender)?,
            surface: surface.clone(),
            source: hud::Source::empty_fixture(),
            manual: None,
            native_profile: None,
            worker: Some(sender.clone()),
            keep_speed: None,
            attended: false,
            input: None,
            placement: Some(egui::ViewportInfo {
                outer_rect: Some(outside),
                inner_rect: Some(outside),
                minimized: Some(minimized),
                ..Default::default()
            }),
        };
        let mut driver = Losing {
            surface: surface.clone(),
            worker: sender,
            speeds: Vec::new(),
            unseen: 0,
        };
        if minimized {
            // As after a first window frame, without which no step starts.
            let mut viewport = surface.lock();
            viewport.move_to(&window.gpu.setup.device, &window.gpu.loss);
            let target = RenderTarget::new(&window.gpu.setup.device, [320, 180]);
            viewport.image = Some((target, egui::TextureId::default()));
        }
        let target = (!minimized).then_some(150);
        assert_eq!(window.run(target, &mut driver)?, 150);
        assert_eq!(DRAWN.load(Ordering::Relaxed), !minimized);
        assert_eq!(driver.speeds, [-1; 150], "a step was lost or repeated");
        // The second device came after a second, and the steps did not wait.
        assert!(
            driver.unseen >= 10,
            "{} steps without a device",
            driver.unseen
        );
        // The last window drew into an image of the last device.
        let gpu = worker_gpu(&driver.worker)?;
        let viewport = surface.lock();
        assert!(!gpu.loss.is_lost());
        assert!(viewport.is_on(&gpu.loss));
        assert!(viewport.image.is_some());
        Ok(())
    }

    #[test]
    fn manual_screen_is_interactive_only_and_cleared_on_release() -> Result<()> {
        static PUBLISHED: Mutex<Vec<Option<ManualCameraView>>> = Mutex::new(Vec::new());
        extern "system" fn no_bounds(
            _: Option<&SavedCameraView>,
            _: Option<&mut CameraBoundsV5>,
        ) -> i32 {
            0
        }
        unsafe extern "C" fn record(view: *const ManualCameraView) -> i32 {
            let Ok(mut calls) = PUBLISHED.lock() else {
                return 0;
            };
            // SAFETY: the caller supplies a borrowed view or a null reset.
            calls.push(unsafe { view.as_ref() }.copied());
            1
        }
        extern "system" fn walk() {}
        let camera = || {
            Some(ManualCamera {
                setter: record,
                bounds: no_bounds,
                walk,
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
            raised: CameraRaise::default(),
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

        fn show_played_sim(&mut self) -> Result<()> {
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
    fn the_camera_hears_its_keys_without_a_click_on_the_scene() {
        use egui::Key::{ArrowRight, Escape, D};
        for key in [D, ArrowRight] {
            let mut rig = InputRig::new(no_keys);
            rig.frame(true, vec![press(Escape)]);
            // A tool of the build mode takes this press.
            rig.frame(true, vec![button(100., true)]);
            rig.frame(true, vec![button(100., false)]);
            assert!(rig.moved(true, vec![press(key)]), "{key:?}");
        }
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
                wgpu_setup: window.gpu.setup.clone().into(),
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
                let mut session = Session::new(window_surface, link, None);
                let mut app = LiveApp::new(
                    gpu,
                    hud::Layer::new(source),
                    DeviceLoss::default(),
                    &mut session,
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
                session.result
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
                wgpu_setup: window.gpu.setup.into(),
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
        let loss = renderer.loss.clone();
        let (source, window_surface, timed) =
            (window.source, window.surface.clone(), window.surface);
        let mut count = 0;
        let mut game = ProfileDriver(|_| {
            std::thread::sleep(std::time::Duration::from_millis(5));
            count += 1;
            timed.lock().completed_seconds = Some(count as f32);
            Ok(count)
        });
        std::thread::scope(|scope| {
            let window = scope.spawn(move || -> Result<()> {
                let ctx = egui::Context::default();
                let mut session = Session::new(window_surface, link, None);
                session.samples = Some(samples);
                let mut app = LiveApp::new(gpu, hud::Layer::new(source), loss, &mut session);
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
                assert!(!app.session.steps.link.in_flight());
                drawn(&mut app);
                assert!(app.session.steps.link.in_flight());
                for _ in 0..6 {
                    undrawn(&mut app);
                }
                let unseen = *app.session.result.as_ref().unwrap();
                // Far more than one step for each of the six calls.
                assert!(unseen > 15, "only {unseen} steps in 600 ms");
                // Seen again: the first two frames take what is left of the
                // unseen steps, then every frame starts one step.
                for _ in 0..2 {
                    drawn(&mut app);
                    std::thread::sleep(std::time::Duration::from_millis(100));
                }
                let before = *app.session.result.as_ref().unwrap();
                for _ in 0..3 {
                    drawn(&mut app);
                    std::thread::sleep(std::time::Duration::from_millis(100));
                }
                assert_eq!(*app.session.result.as_ref().unwrap(), before + 3);
                assert!(!app.undrawn);
                app.session.samples.take();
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
            self.surface.lock().completed_seconds = seconds;
            Ok(ticks)
        }

        fn current_speed(&mut self) -> Result<i32> {
            self.game.current_speed()
        }

        fn show_played_sim(&mut self) -> Result<()> {
            Ok(())
        }

        fn ask_to_quit(&mut self) -> Result<()> {
            self.game.ask_to_quit()
        }

        fn ended(&mut self) -> Result<bool> {
            self.game.ended()
        }
    }

    fn cleared(gpu: &egui_wgpu::RenderState, target: &RenderTarget, color: wgpu::Color) {
        let mut encoder = gpu.device.create_command_encoder(&Default::default());
        drop(clearing(&mut encoder, target, color));
        gpu.queue.submit([encoder.finish()]);
    }

    fn clearing<'a>(
        encoder: &'a mut wgpu::CommandEncoder,
        target: &RenderTarget,
        color: wgpu::Color,
    ) -> wgpu::RenderPass<'a> {
        encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &target.color,
                resolve_target: None,
                depth_slice: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(color),
                    store: wgpu::StoreOp::Store,
                },
            })],
            ..Default::default()
        })
    }

    #[test]
    #[ignore = "requires a wgpu adapter, clears small offscreen textures only"]
    fn a_new_size_shows_the_last_picture_until_its_own_is_complete() -> Result<()> {
        use crate::saved_scene::sims::portrait::readback;
        const NOTHING: [u8; 4] = [0, 0, 255, 255];
        const RED: [u8; 4] = [255, 0, 0, 255];
        const GREEN: [u8; 4] = [0, 255, 0, 255];
        let renderer = SavedSceneRenderer::open()?;
        let surface = Surface::new(7, no_display);
        let window = LiveWindow::new(&renderer, &surface, hud::Source::empty_fixture(), None);
        let mut gpu = pollster::block_on(egui_wgpu::RenderState::create(
            &egui_wgpu::WgpuConfiguration {
                wgpu_setup: window.gpu.setup.into(),
                ..Default::default()
            },
            &renderer.instance,
            None,
            Default::default(),
        ))?;
        let screen = RenderTarget::new(&gpu.device, [64, 64]);
        let format = screen.color.texture().format();
        let painter = egui_wgpu::Renderer::new(&gpu.device, format, Default::default());
        gpu.renderer = Arc::new(egui::mutex::RwLock::new(painter));
        let (link, _server) = step::pair();
        let mut session = Session::new(window.surface, link, None);
        let hud = hud::Layer::new(window.source);
        let mut app = LiveApp::new(gpu.clone(), hud, renderer.loss.clone(), &mut session);

        // What the middle of a window of this size shows.
        let show = |app: &mut LiveApp, ctx: &egui::Context, size: [f32; 2]| -> Result<[u8; 4]> {
            let whole = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(64., 64.));
            let place = egui::Rect::from_min_size(egui::Pos2::ZERO, size.into());
            let input = egui::RawInput {
                screen_rect: Some(whole),
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |ui| {
                let id = app.target(ui, place);
                paint_viewport(ui, whole, id);
            });
            let meshes = ctx.tessellate(output.shapes, 1.);
            let mut painter = gpu.renderer.write();
            for (id, deltas) in output.textures_delta.set.drain() {
                for delta in deltas {
                    painter.update_texture(&gpu.device, &gpu.queue, id, &delta);
                }
            }
            output.textures_delta.clear();
            let area = egui_wgpu::ScreenDescriptor {
                size_in_pixels: screen.size,
                pixels_per_point: 1.,
            };
            let mut encoder = gpu.device.create_command_encoder(&Default::default());
            let commands =
                painter.update_buffers(&gpu.device, &gpu.queue, &mut encoder, &meshes, &area);
            let pass = clearing(&mut encoder, &screen, wgpu::Color::BLUE);
            painter.render(&mut pass.forget_lifetime(), &meshes, &area);
            gpu.queue
                .submit(commands.into_iter().chain([encoder.finish()]));
            let pixels = readback((&gpu.device, &gpu.queue), &screen)?;
            Ok(pixels[(32 * 64 + 32) * 4..][..4].try_into()?)
        };
        let draw = |color| {
            let mut viewport = surface.lock();
            cleared(&gpu, &viewport.image.as_ref().unwrap().0, color);
            viewport.picture_done();
        };
        let size = || surface.lock().image.as_ref().unwrap().0.size;
        let (red, green) = (wgpu::Color::RED, wgpu::Color::GREEN);
        let ctx = egui::Context::default();

        // The first picture has nothing before it.
        assert_eq!(show(&mut app, &ctx, [300., 200.])?, NOTHING);
        assert_eq!(show(&mut app, &ctx, [310., 200.])?, NOTHING);
        draw(red);
        assert_eq!(show(&mut app, &ctx, [310., 200.])?, RED);
        // Several sizes before one picture. The renderer gets the new size.
        for width in [320, 330, 340] {
            let revision = surface.lock().view_revision();
            assert_eq!(show(&mut app, &ctx, [width as f32, 200.])?, RED);
            assert_eq!(size(), [width, 200]);
            assert_eq!(surface.lock().view_revision(), revision + 1);
        }
        draw(green);
        // Complete, and resized again before the window has shown it.
        assert_eq!(show(&mut app, &ctx, [350., 200.])?, GREEN);
        draw(red);
        assert_eq!(show(&mut app, &ctx, [350., 200.])?, RED);

        // Old targets are freed, whether they were drawn or not.
        let used = |app: &mut LiveApp| -> Result<u64> {
            show(app, &ctx, [1000., 1000.])?;
            draw(red);
            show(app, &ctx, [1000., 1000.])?;
            gpu.device.poll(wgpu::PollType::wait_indefinitely())?;
            let report = gpu.device.generate_allocator_report();
            Ok(report.context("no allocator report")?.total_allocated_bytes)
        };
        let before = used(&mut app)?;
        for width in 1001..1013 {
            assert_eq!(show(&mut app, &ctx, [width as f32, 1000.])?, RED);
            if width % 3 == 0 {
                draw(red);
            }
        }
        let after = used(&mut app)?;
        // One target has 8 MB.
        assert!(after < before + 4_000_000, "{before} grew to {after} bytes");

        // A hidden scene and a window without an area keep nothing.
        app.session.shown = Some((0., true));
        assert_eq!(show(&mut app, &ctx, [300., 200.])?, NOTHING);
        app.session.shown = Some((0., false));
        draw(red);
        assert_eq!(show(&mut app, &ctx, [310., 200.])?, RED);
        assert_eq!(show(&mut app, &ctx, [0., 0.])?, NOTHING);
        draw(red);
        assert_eq!(show(&mut app, &ctx, [300., 200.])?, NOTHING);

        // Neither does another lot, before or after the change of size.
        let lot = open_courtyard(
            demo::courtyard(),
            (&renderer.device, &renderer.queue),
            &renderer.preview,
        )?;
        draw(red);
        assert_eq!(show(&mut app, &ctx, [310., 200.])?, RED);
        surface.lock().change_lot(None, &lot)?;
        assert_eq!(show(&mut app, &ctx, [310., 200.])?, NOTHING);
        draw(green);
        assert_eq!(show(&mut app, &ctx, [310., 200.])?, GREEN);
        surface.lock().change_lot(None, &lot)?;
        assert_eq!(show(&mut app, &ctx, [300., 200.])?, NOTHING);

        // Another window has an egui of its own.
        draw(red);
        app.owns_image = false;
        assert_eq!(show(&mut app, &ctx, [310., 200.])?, NOTHING);
        Ok(())
    }

    /// A window that eframe draws or not, with the game it runs.
    struct UnseenRig<'a, 'b> {
        app: &'a mut LiveApp<'b>,
        ctx: egui::Context,
        game: Arc<Mutex<Game>>,
    }

    impl UnseenRig<'_, '_> {
        fn drawn(&mut self) -> Vec<egui::ViewportCommand> {
            self.drawn_in(Default::default())
        }

        fn drawn_in(&mut self, window: egui::ViewportInfo) -> Vec<egui::ViewportCommand> {
            let input = egui::RawInput {
                viewports: [(egui::ViewportId::ROOT, window)].into_iter().collect(),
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

    #[test]
    #[ignore = "requires a wgpu adapter, draws no scene"]
    fn the_mouse_is_held_only_in_a_full_screen_with_the_focus() -> Result<()> {
        let state = |fullscreen, focused, minimized| egui::ViewportInfo {
            fullscreen,
            focused,
            minimized,
            ..Default::default()
        };
        let (yes, no) = (Some(true), Some(false));
        let played = || state(yes, yes, no);
        let held = Arc::new(Mutex::new(false));
        // The last way out is the end of the window itself.
        for end in ["closing", "error", "device", "window"] {
            let mouse = held.clone();
            let (_window, _served) =
                unseen_session(hud::Source::empty_fixture(), None, [0, 0], |rig| {
                    let clip = mouse.clone();
                    // Never the real one: it would take the mouse of the user.
                    rig.app.hold.clip = Some(Box::new(move |on| *clip.lock().unwrap() = on));
                    let holds = |rig: &mut UnseenRig, window| {
                        rig.drawn_in(window);
                        *mouse.lock().unwrap()
                    };
                    assert!(!holds(rig, played()), "nobody plays");
                    rig.app.session.attended = true;
                    for window in [
                        state(yes, no, no),
                        state(yes, None, no),
                        state(no, yes, no),
                        state(None, yes, no),
                        state(yes, yes, yes),
                    ] {
                        assert!(holds(rig, played()));
                        // winit frees the mouse now and then.
                        *mouse.lock().unwrap() = false;
                        assert!(holds(rig, played()));
                        assert!(!holds(rig, window.clone()), "{window:?}");
                    }
                    rig.app.session.input = Some(input::Player::new(Default::default()));
                    assert!(!holds(rig, played()), "a script has the input");
                    rig.app.session.input = None;
                    assert!(holds(rig, played()));
                    match end {
                        "closing" => rig.app.session.closing = true,
                        "error" => rig.app.session.result = Err(anyhow::anyhow!("a script")),
                        "device" => rig.app.device.lose(),
                        _ => return,
                    }
                    assert!(!holds(rig, played()), "{end}");
                })?;
            assert!(!*held.lock().unwrap(), "{end}");
        }
        Ok(())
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
                wgpu_setup: window.gpu.setup.into(),
                ..Default::default()
            },
            &renderer.instance,
            None,
            Default::default(),
        ))?;
        let (link, server) = step::pair();
        let (source, window_surface) = (window.source, window.surface);
        let loss = renderer.loss.clone();
        let game = Arc::new(Mutex::new(Game::new()));
        let mut driver = Unseen {
            game: game.clone(),
            surface: surface.clone(),
            fails,
            leaves,
        };
        Ok(std::thread::scope(|scope| {
            let window = scope.spawn(move || {
                let mut session = Session::new(window_surface, link, target);
                let hud = hud::Layer::new(source);
                let mut app = LiveApp::new(gpu, hud, loss, &mut session);
                test(&mut UnseenRig {
                    app: &mut app,
                    ctx: egui::Context::default(),
                    game,
                });
                drop(app);
                session.result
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
    fn a_script_that_waits_in_vain_for_the_game_ends_the_session_with_an_error() -> Result<()> {
        let (window, served) = unseen_session(hud::Source::empty_fixture(), None, [0, 0], |rig| {
            let folder = tempfile::tempdir().unwrap();
            let path = folder.path().join("input.txt");
            std::fs::write(&path, "0 play").unwrap();
            let (input, _) = input::requested(Some(path.as_os_str()), false).unwrap();
            rig.app.session.input = input.map(input::Player::new);
            while rig.app.session.shown.is_none() {
                rig.drawn();
            }
            let ctx = rig.ctx.clone();
            rig.app.play_input(&ctx, &mut Default::default());
            assert!(!rig.app.ends());
            let limit = std::time::Duration::from_secs(300);
            rig.app.session.clock = rig.app.session.clock.checked_sub(limit).unwrap();
            rig.app.play_input(&ctx, &mut Default::default());
            // A step that still runs must not replace the error.
            for _ in 0..3 {
                assert!(rig.drawn().contains(&egui::ViewportCommand::Close));
            }
        })?;
        let error = window.unwrap_err().to_string();
        assert!(error.contains("play waited 300 s in vain"), "{error}");
        served?;
        Ok(())
    }

    #[test]
    #[ignore = "requires a wgpu adapter, destroys only its own device"]
    fn an_unseen_window_leaves_a_lost_device_and_the_game_goes_on() -> Result<()> {
        extern "system" fn control() -> oh_scriptcore::ui_frame::UiControlV1 {
            panic!("each call counts as a window frame")
        }
        extern "system" fn quits() -> u32 {
            1
        }
        unsafe extern "C" fn cursor(_: *mut [i32; 2]) -> i32 {
            0
        }
        let source = hud::Source::empty_fixture();
        let (window, served) = unseen_session(source.clone(), None, [0, 0], |rig| {
            rig.drawn();
            rig.hide(3);
            rig.app.gpu.device.destroy();
            let _ = rig.app.gpu.device.poll(wgpu::PollType::Poll);
            assert!(rig.app.device.is_lost());
            assert!(rig.closes_unseen(), "a hidden window keeps a lost device");
            assert!(!rig.app.session.closing, "no window would follow");
            // While no window is open.
            let steps = |rig: &UnseenRig| rig.game.lock().unwrap().commands.len();
            let until = steps(rig) + 5;
            while steps(rig) < until {
                assert!(!rig.app.session.step_unseen(&source));
                std::thread::sleep(STEP_POLL);
            }
            assert!(rig.app.session.returning);
            let quitting = hud::Source::request_fixture(control, quits, cursor);
            let before = *rig.app.session.result.as_ref().unwrap();
            std::thread::sleep(std::time::Duration::from_millis(100));
            assert!(rig.app.session.step_unseen(&quitting));
            let after = *rig.app.session.result.as_ref().unwrap();
            assert!(after > before, "the last steps are lost: {before}");
        })?;
        assert!(window? >= 8);
        served.map(drop)
    }

    #[test]
    #[ignore = "requires a wgpu adapter, draws no scene"]
    fn an_unseen_window_keeps_the_requested_speed() -> Result<()> {
        let source = hud::Source::empty_fixture();
        let (window, _) = unseen_session(source, None, [0, 0], |rig| {
            rig.app.session.steps.link.speeds().kept = speed::KeptSpeed::new(Some(3));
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
            let before = *rig.app.session.result.as_ref().unwrap();
            std::thread::sleep(std::time::Duration::from_millis(100));
            let closing = rig.undrawn();
            assert!(closing.contains(&egui::ViewportCommand::Close));
            let after = *rig.app.session.result.as_ref().unwrap();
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

    /// The scripts have the camera and choose the storey, whatever the player did before.
    #[test]
    fn the_key_of_the_played_sim_asks_the_scripts_once() {
        let mut viewport = Viewport {
            camera: Some(LotCamera::facing(Vec3::Z, Vec3::ZERO)),
            levels: 3,
            ..Default::default()
        };
        assert_eq!(viewport.follow_game(Some(live(302, 0))), Some(live(302, 0)));
        for _ in 0..2 {
            command(&mut viewport, egui::Key::PageDown);
            assert_eq!(viewport.follow_game(Some(live(302, 0))), None);
            assert!(!viewport.find_sim);
            let camera = viewport.camera.unwrap().eye;
            command(&mut viewport, egui::Key::F);
            assert!(std::mem::take(&mut viewport.find_sim));
            // The camera waits for the scripts, the storey is theirs again.
            assert_eq!(viewport.camera.unwrap().eye, camera);
            assert_eq!(viewport.floors_below_roof, 0);
            assert_eq!(viewport.follow_game(Some(live(302, 0))), Some(live(302, 0)));
        }
    }

    #[test]
    fn a_held_key_of_the_played_sim_asks_once() {
        let ctx = egui::Context::default();
        let mut viewport = Viewport::default();
        send_key(&ctx, &mut viewport, press(egui::Key::F));
        assert!(std::mem::take(&mut viewport.find_sim));
        send_key(&ctx, &mut viewport, press(egui::Key::F));
        assert!(!viewport.find_sim);
    }

    #[test]
    fn a_walk_of_the_camera_tells_the_game_and_a_turn_or_a_floor_does_not() {
        thread_local!(static WALKS: std::cell::Cell<u32> = const { std::cell::Cell::new(0) });
        unsafe extern "C" fn accept(_: *const ManualCameraView) -> i32 {
            1
        }
        extern "system" fn bounds(
            _: Option<&SavedCameraView>,
            _: Option<&mut CameraBoundsV5>,
        ) -> i32 {
            0
        }
        extern "system" fn walk() {
            WALKS.set(WALKS.get() + 1);
        }
        let mut viewport = Viewport {
            camera: Some(LotCamera::facing(Vec3::Z, Vec3::ZERO)),
            manual: Some(ManualCamera {
                setter: accept,
                bounds,
                walk,
                last: None,
                _library: None,
            }),
            levels: 3,
            ..Default::default()
        };
        for (key, walks) in [
            (egui::Key::F, 0),
            (egui::Key::PageDown, 0),
            (egui::Key::W, 1),
            (egui::Key::Home, 1),
        ] {
            command(&mut viewport, key);
            assert_eq!(WALKS.get(), walks, "{key:?}");
        }
    }

    #[test]
    fn the_mouse_at_the_edge_of_a_full_screen_walks() {
        thread_local!(static WALKS: std::cell::Cell<u32> = const { std::cell::Cell::new(0) });
        unsafe extern "C" fn accept(_: *const ManualCameraView) -> i32 {
            1
        }
        extern "system" fn bounds(
            _: Option<&SavedCameraView>,
            _: Option<&mut CameraBoundsV5>,
        ) -> i32 {
            0
        }
        extern "system" fn walk() {
            WALKS.set(WALKS.get() + 1);
        }
        /// A screen of 640x360 pixels at a scale of two.
        struct Screen {
            full: bool,
            focused: bool,
            hud_drag: bool,
            hidden: bool,
            shift: bool,
            edge: [f32; 2],
        }
        // The way right and ahead after one frame with the mouse at a pixel.
        let way = |screen: Screen, mouse: Option<[f32; 2]>| {
            let ctx = egui::Context::default();
            let mut viewport = Viewport {
                camera: Some(LotCamera::facing(Vec3::Z, Vec3::ZERO)),
                manual: Some(ManualCamera {
                    setter: accept,
                    bounds,
                    walk,
                    last: None,
                    _library: None,
                }),
                ..Default::default()
            };
            viewport.bounds.walk = [1., 2., 1., 0.015];
            viewport.bounds.main = 1;
            viewport.bounds.edge = screen.edge;
            viewport.scene_hidden = screen.hidden;
            let mut hud = hud::Layer::new(hud::Source::empty_fixture());
            let size = egui::vec2(320., 180.);
            let mut raw = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
                focused: screen.focused,
                events: vec![
                    egui::Event::ModifiersChanged(egui::Modifiers {
                        shift: screen.shift,
                        ..Default::default()
                    }),
                    egui::Event::PointerMoved(egui::pos2(0., 0.)),
                ],
                ..Default::default()
            };
            raw.events.push(match mouse {
                Some([x, y]) => egui::Event::PointerMoved(egui::pos2(x / 2., y / 2.)),
                None => egui::Event::PointerGone,
            });
            let info = raw.viewports.entry(egui::ViewportId::ROOT).or_default();
            info.native_pixels_per_point = Some(2.);
            info.fullscreen = Some(screen.full);
            WALKS.set(0);
            let mut output = ctx.run_ui(raw, |ui| {
                let rect = egui::Rect::from_min_size(egui::Pos2::ZERO, size);
                let response = ui.allocate_rect(rect, egui::Sense::click_and_drag());
                viewport.controls(ui, &response, &mut hud, screen.hud_drag);
            });
            output.textures_delta.clear();
            let moved = viewport.camera.unwrap().eye - Vec3::Z;
            let walked = moved != Vec3::ZERO;
            assert_eq!(WALKS.get(), u32::from(walked));
            assert_eq!(viewport.free_camera, walked);
            assert_eq!(viewport.view_revision, u64::from(walked));
            assert_eq!(moved.y, 0.);
            [moved.x, -moved.z]
        };
        let full = || Screen {
            full: true,
            focused: true,
            hud_drag: false,
            hidden: false,
            shift: false,
            edge: [6., 18.],
        };
        let [step, _] = way(full(), Some([639., 180.]));
        assert!(step > 0.);
        for (mouse, [right, ahead]) in [
            ([639., 180.], [1., 0.]),
            ([638., 180.], [0., 0.]),
            ([0., 180.], [-1., 0.]),
            ([1., 180.], [-1., 0.]),
            ([2., 180.], [0., 0.]),
            ([320., 0.], [0., 1.]),
            ([320., 1.], [0., 1.]),
            ([320., 2.], [0., 0.]),
            ([320., 359.], [0., -1.]),
            ([320., 358.], [0., 0.]),
            ([639., 0.], [1., 1.]),
            ([-300., 180.], [0., 0.]),
            ([900., 180.], [0., 0.]),
        ] {
            let [x, z] = way(full(), Some(mouse));
            let near = (x - right * step).abs() < 1e-5 && (z - ahead * step).abs() < 1e-5;
            assert!(near, "{mouse:?}: {x} {z}");
        }
        let left = Some([0., 180.]);
        let [fast, _] = way(
            Screen {
                shift: true,
                ..full()
            },
            left,
        );
        assert!((fast + 3. * step).abs() < 1e-5, "{fast}");
        let [dragged, _] = way(
            Screen {
                hud_drag: true,
                ..full()
            },
            left,
        );
        assert!((dragged + step).abs() < 1e-5, "{dragged}");
        for (screen, mouse) in [
            (
                Screen {
                    full: false,
                    ..full()
                },
                left,
            ),
            (
                Screen {
                    focused: false,
                    ..full()
                },
                left,
            ),
            (
                Screen {
                    hidden: true,
                    ..full()
                },
                left,
            ),
            (
                Screen {
                    edge: [0.; 2],
                    ..full()
                },
                left,
            ),
            (full(), None),
        ] {
            assert_eq!(way(screen, mouse), [0.; 2]);
        }
    }

    #[test]
    fn the_keys_and_the_edge_of_the_screen_walk_by_one_rule() {
        use egui::Key;
        thread_local!(static WALKS: std::cell::Cell<u32> = const { std::cell::Cell::new(0) });
        unsafe extern "C" fn accept(_: *const ManualCameraView) -> i32 {
            1
        }
        extern "system" fn bounds(
            _: Option<&SavedCameraView>,
            _: Option<&mut CameraBoundsV5>,
        ) -> i32 {
            0
        }
        extern "system" fn walk() {
            WALKS.set(WALKS.get() + 1);
        }
        const DT: f32 = 1. / 60.;
        let main = CameraBoundsV5 {
            walk: [3.5, 10., 2., 0.015],
            main: 1,
            edge: [2.5, 5.],
            ..Default::default()
        };
        struct Rig {
            ctx: egui::Context,
            viewport: Viewport,
        }
        impl Rig {
            fn new(rule: CameraBoundsV5) -> Self {
                let mut viewport = Viewport {
                    camera: Some(LotCamera::facing(Vec3::Z, Vec3::ZERO)),
                    manual: Some(ManualCamera {
                        setter: accept,
                        bounds,
                        walk,
                        last: None,
                        _library: None,
                    }),
                    ..Default::default()
                };
                viewport.bounds = rule;
                WALKS.set(0);
                Self {
                    ctx: egui::Context::default(),
                    viewport,
                }
            }

            /// The way right and ahead in one frame, with the mouse at the
            /// right edge of a full screen or away from all edges.
            fn frame(&mut self, keys: &[(Key, bool)], shift: bool, edge: bool) -> [f32; 2] {
                let size = egui::vec2(320., 180.);
                let x = if edge { 319. } else { 160. };
                let mut raw = egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
                    events: vec![
                        egui::Event::ModifiersChanged(egui::Modifiers {
                            shift,
                            ..Default::default()
                        }),
                        egui::Event::PointerMoved(egui::pos2(x, 90.)),
                    ],
                    ..Default::default()
                };
                raw.events.extend(keys.iter().map(|&(key, down)| {
                    let mut event = press(key);
                    if let egui::Event::Key { pressed, .. } = &mut event {
                        *pressed = down;
                    }
                    event
                }));
                let info = raw.viewports.entry(egui::ViewportId::ROOT).or_default();
                info.fullscreen = Some(true);
                let mut hud = hud::Layer::new(hud::Source::empty_fixture());
                let viewport = &mut self.viewport;
                let from = viewport.camera.unwrap().eye;
                let mut eye = from;
                let mut output = self.ctx.run_ui(raw, |ui| {
                    let rect = egui::Rect::from_min_size(egui::Pos2::ZERO, size);
                    let response = ui.allocate_rect(rect, egui::Sense::click_and_drag());
                    viewport.controls(ui, &response, &mut hud, false);
                    eye = viewport.camera.map_or(from, |camera| camera.eye);
                });
                output.textures_delta.clear();
                [eye.x - from.x, from.z - eye.z]
            }
        }
        let near = |way: [f32; 2], right: f32, ahead: f32| {
            let same = (way[0] - right).abs() < 1e-5 && (way[1] - ahead).abs() < 1e-5;
            assert!(same, "{way:?} is not {right} {ahead}");
        };
        let step = 3.5 * 2. * DT;
        let edge = 2.5 * 2. * DT;
        near(Rig::new(main).frame(&[], false, true), edge, 0.);
        near(Rig::new(main).frame(&[], true, true), 2. * edge, 0.);
        // The keys and the edge add up, each with the speed of its own.
        let right = [(Key::D, true)];
        near(Rig::new(main).frame(&right, false, true), step + edge, 0.);
        let ahead = [(Key::W, true)];
        near(Rig::new(main).frame(&ahead, false, true), edge, step);
        near(
            Rig::new(main).frame(&[(Key::D, true)], false, false),
            step,
            0.,
        );
        let fast = Rig::new(main).frame(&[(Key::W, true)], true, false);
        near(fast, 0., 10. * 2. * DT);
        let corner = [(Key::W, true), (Key::D, true)];
        near(Rig::new(main).frame(&corner, false, false), step, step);

        // The speed fades after the key and then stops. Only the key is a walk
        // that ends the follow.
        let mut rig = Rig::new(main);
        near(rig.frame(&[(Key::W, true)], false, false), 0., step);
        let mut left = step * 0.015_f32.powf(DT);
        near(rig.frame(&[(Key::W, false)], false, false), 0., left);
        let mut frames = 1;
        while rig.viewport.walking != Vec3::ZERO {
            let way = rig.frame(&[], false, false);
            left *= 0.015_f32.powf(DT);
            if rig.viewport.walking != Vec3::ZERO {
                near(way, 0., left);
            }
            frames += 1;
            assert!(frames < 100);
        }
        // From 3.5 to 0.1 m/s.
        assert!((50..54).contains(&frames), "{frames}");
        near(rig.frame(&[], false, false), 0., 0.);
        assert_eq!(WALKS.get(), 1);

        for key in [Key::F, Key::Home] {
            let mut rig = Rig::new(main);
            rig.frame(&[(Key::W, true)], false, false);
            rig.frame(&[(Key::W, false), (key, true)], false, false);
            assert_eq!(rig.viewport.walking, Vec3::ZERO, "{key:?}");
        }
        let mut rig = Rig::new(main);
        rig.frame(&[(Key::W, true)], false, false);
        rig.viewport.scene_hidden = true;
        near(rig.frame(&[(Key::W, false)], false, false), 0., 0.);

        // A speed that does not roll on is still the one of the main camera.
        let mut stops = main;
        stops.walk[3] = 0.;
        let mut rig = Rig::new(stops);
        near(rig.frame(&corner, false, false), step, step);
        near(
            rig.frame(&[(Key::W, false), (Key::D, false)], false, false),
            0.,
            0.,
        );

        // Without the rule of the main camera the keys stay as they were.
        let ours = CameraBoundsV5::default();
        let mut rig = Rig::new(ours);
        near(rig.frame(&[(Key::W, true)], false, false), 0., 6. * DT);
        near(rig.frame(&[(Key::W, false)], false, false), 0., 0.);
        let side = 6. * DT * std::f32::consts::FRAC_1_SQRT_2;
        near(Rig::new(ours).frame(&corner, false, false), side, side);
    }

    #[test]
    fn a_walk_covers_the_same_way_at_any_frame_rate() {
        // The way of a walk right over frames of this length, near the house
        // and on the map. The first frame after a rest has no time of its own.
        let way = |frames: u32, seconds: f64, growth: f32| {
            let ctx = egui::Context::default();
            let bounds = CameraBoundsV5 {
                walk: [3.5, 10., growth, 0.015],
                main: 1,
                ..Default::default()
            };
            let mut camera = LotCamera::facing(Vec3::Z, Vec3::ZERO);
            let (mut speed, mut from) = (Vec3::ZERO, camera.eye);
            for frame in 0..=frames {
                let raw = egui::RawInput {
                    time: Some(f64::from(frame) * seconds),
                    ..Default::default()
                };
                let mut output = ctx.run_ui(raw, |ui| {
                    let keys = ([1., 0., 0.], [0.; 2]);
                    assert!(walk(ui, &mut camera, &mut speed, keys, &bounds, true));
                });
                output.textures_delta.clear();
                if frame == 0 {
                    from = camera.eye;
                }
            }
            camera.eye.distance(from)
        };
        for growth in [1., 50.] {
            let second = 3.5 * growth;
            for rate in [10, 30, 120, 144, 240, 2500] {
                let way = way(rate, 1. / f64::from(rate), growth);
                let same = (way / second - 1.).abs() < 0.01;
                assert!(same, "{rate} frames a second: {way} m, not {second}");
            }
            // The original drops the rest of a frame longer than half a second.
            let long = way(1, 2., growth);
            assert!((long / second - 0.5).abs() < 0.01, "{long}");
        }
    }

    #[test]
    fn a_walk_takes_the_height_of_the_ground_along_but_not_the_one_of_a_roof() {
        let roof = CameraRaise {
            height: 12.,
            speed: 1.,
        };
        let mut viewport = Viewport {
            camera: Some(LotCamera::facing(Vec3::Z, Vec3::ZERO)),
            roof,
            lift: 2.,
            ..Default::default()
        };
        command(&mut viewport, egui::Key::W);
        assert!(viewport.free_camera);
        let eye = viewport.camera.unwrap().eye;
        assert!((eye.y - 2.).abs() < 1e-3, "{eye}");
        assert_eq!((viewport.roof.height, viewport.lift), (10., 0.));

        let mut scene = SavedCameraScene::default();
        scene.view.optics.pose = SavedCameraView {
            eye: [8., 22., 12.],
            target: [0., 12., 0.],
        };
        scene.raised = roof;
        let rest = rest_pose(&scene);
        assert_eq!((rest.eye, rest.target), ([8., 10., 12.], [0.; 3]));
    }

    #[test]
    #[ignore = "requires a wgpu adapter, uses only a synthetic lot"]
    fn the_window_camera_comes_down_when_the_roof_below_it_is_hidden() -> Result<()> {
        thread_local!(static ROOF: std::cell::Cell<f32> = const { std::cell::Cell::new(12.) });
        extern "system" fn bounds(
            _: Option<&SavedCameraView>,
            out: Option<&mut CameraBoundsV5>,
        ) -> i32 {
            *out.unwrap() = CameraBoundsV5 {
                roof: ROOF.get(),
                ..Default::default()
            };
            1
        }
        unsafe extern "C" fn accept(_: *const ManualCameraView) -> i32 {
            1
        }
        extern "system" fn walk() {}
        let renderer = SavedSceneRenderer::open()?;
        let mut lot = open_courtyard(
            demo::courtyard(),
            (&renderer.device, &renderer.queue),
            &renderer.preview,
        )?;
        lot.place_in_world([0.; 3]);
        let mut viewport = Viewport {
            image: Some((
                RenderTarget::new(&renderer.device, [320, 180]),
                egui::TextureId::default(),
            )),
            manual: Some(ManualCamera {
                setter: accept,
                bounds,
                walk,
                last: None,
                _library: None,
            }),
            ..Default::default()
        };
        let mut scene = SavedCameraScene::default();
        scene.view.optics.pose = SavedCameraView {
            eye: [8., 22., 12.],
            target: [0., 12., 0.],
        };
        scene.raised.height = 12.;
        let eye = |view: CameraView| Vec3::from_array(view.eye());
        let shown = eye(viewport.prepare(&lot, Some(scene), None, true)?.1);
        // The player takes the camera, and nothing jumps.
        viewport.free_camera = true;
        let taken = eye(viewport.prepare(&lot, Some(scene), None, true)?.1);
        assert!(taken.distance(shown) < 1e-3, "{taken} {shown}");
        let raised = viewport.manual.as_ref().unwrap().last.unwrap().raised;
        assert_eq!(raised.height, 12.);
        // A houseboat takes the camera along, and the height is not added again.
        for point in [
            &mut scene.view.optics.pose.eye,
            &mut scene.view.optics.pose.target,
        ] {
            point[0] += 3.;
        }
        let moved = eye(viewport.prepare(&lot, Some(scene), None, true)?.1);
        let along = moved - taken;
        assert!(along.distance(Vec3::X * 3.) < 1e-3, "{moved} {taken}");
        ROOF.set(0.);
        while viewport.roof.height > 0. {
            viewport.prepare(&lot, Some(scene), None, true)?;
        }
        let low = eye(viewport.prepare(&lot, Some(scene), None, true)?.1);
        assert!(low.distance(Vec3::new(11., 10., 12.)) < 1e-3, "{low}");
        Ok(())
    }

    #[test]
    #[ignore = "requires a wgpu adapter, uses only a synthetic lot"]
    fn the_edge_of_the_screen_leaves_the_lot_alone_behind_create_a_sim() -> Result<()> {
        let renderer = SavedSceneRenderer::open()?;
        let mut lot = open_courtyard(
            demo::courtyard(),
            (&renderer.device, &renderer.queue),
            &renderer.preview,
        )?;
        lot.place_in_world([0.; 3]);
        let mut viewport = Viewport {
            image: Some((
                RenderTarget::new(&renderer.device, [320, 180]),
                egui::TextureId::default(),
            )),
            ..Default::default()
        };
        viewport.bounds.edge = [1.; 2];
        viewport.walking = Vec3::X;
        let mut scene = SavedCameraScene::default();
        scene.view.optics.pose = SavedCameraView {
            eye: [8., 10., 12.],
            target: [0.; 3],
        };
        viewport.prepare(&lot, Some(scene), None, true)?;
        assert_eq!(viewport.bounds.edge, [1.; 2]);
        viewport.walking = Vec3::X;
        scene.view.cas = 1;
        viewport.prepare(&lot, Some(scene), None, true)?;
        assert_eq!(viewport.bounds.edge, [0.; 2]);
        assert_eq!(viewport.walking, Vec3::ZERO);
        Ok(())
    }

    #[test]
    #[ignore = "requires a wgpu adapter, uses only a synthetic lot"]
    fn a_request_of_the_scripts_ends_the_window_camera_although_their_view_stays() -> Result<()> {
        let renderer = SavedSceneRenderer::open()?;
        let mut lot = open_courtyard(
            demo::courtyard(),
            (&renderer.device, &renderer.queue),
            &renderer.preview,
        )?;
        lot.place_in_world([0.; 3]);
        let mut viewport = Viewport {
            image: Some((
                RenderTarget::new(&renderer.device, [320, 180]),
                egui::TextureId::default(),
            )),
            ..Default::default()
        };
        let mut scene = SavedCameraScene::default();
        scene.view.optics.pose = SavedCameraView {
            eye: [8., 10., 12.],
            target: [0., 0., 0.],
        };
        let sim = viewport.prepare(&lot, Some(scene), None, true)?.1;
        // Forty clicks of the wheel end in front of the Sim.
        for _ in 0..40 {
            viewport.camera.as_mut().unwrap().wheel(1.);
        }
        viewport.free_camera = true;
        let away = viewport.prepare(&lot, Some(scene), None, true)?.1;
        let eye = Vec3::from_array(away.eye());
        assert!((eye.length() - 2.5).abs() < 1e-3, "{eye}");
        assert!(eye.y > 0. && Vec3::from_array(away.target()).length() < 1e-3);
        // Forty clicks back end at the farthest distance.
        for _ in 0..40 {
            viewport.camera.as_mut().unwrap().wheel(-1.);
        }
        let far = Vec3::from_array(viewport.prepare(&lot, Some(scene), None, true)?.1.eye());
        assert!((far.length() - 30.).abs() < 1e-3, "{far}");
        // A hill raises the eye together with the target, and leaves no trace.
        viewport.bounds.lowest = far.y + 2.;
        let hill = viewport.prepare(&lot, Some(scene), None, true)?.1;
        assert!((hill.eye()[1] - far.y - 2.).abs() < 1e-3);
        assert!((hill.target()[1] - 2.).abs() < 1e-3);
        viewport.bounds.lowest = f32::NEG_INFINITY;
        let flat = viewport.prepare(&lot, Some(scene), None, true)?.1;
        assert!(Vec3::from_array(flat.eye()).distance(far) < 1e-3);
        scene.requests += 1;
        let back = viewport.prepare(&lot, Some(scene), None, true)?.1;
        assert_eq!((back.eye(), back.target()), (sim.eye(), sim.target()));
        assert!(!viewport.free_camera);
        Ok(())
    }

    /// The player's view at a third of a move of the scripts, after the input
    /// that follows it, and at the end of the move. Each is a target and the
    /// offset of the eye from it. `eyes` are the offsets of the scripts.
    fn input_on_a_travel(
        travel: u32,
        eyes: [Vec3; 4],
        input: impl FnOnce(&mut InputRig),
    ) -> Result<[[Vec3; 2]; 3]> {
        let renderer = SavedSceneRenderer::open()?;
        let mut lot = open_courtyard(
            demo::courtyard(),
            (&renderer.device, &renderer.queue),
            &renderer.preview,
        )?;
        lot.place_in_world([0.; 3]);
        let mut rig = InputRig::new(no_keys);
        rig.viewport = Viewport {
            image: Some((
                RenderTarget::new(&renderer.device, [320, 180]),
                egui::TextureId::default(),
            )),
            ..Default::default()
        };
        let show = |rig: &mut InputRig, step: usize| -> Result<[Vec3; 2]> {
            let target = Vec3::X * 4. * step as f32;
            let mut scene = SavedCameraScene::default();
            scene.view.optics.pose = SavedCameraView {
                eye: (target + eyes[step]).to_array(),
                target: target.to_array(),
            };
            // The step that arrives is no longer on the way.
            scene.travel = if step < 3 { travel } else { CAMERA_STAYS };
            let view = rig.viewport.prepare(&lot, Some(scene), None, true)?.1;
            let target = Vec3::from_array(view.target());
            Ok([target, Vec3::from_array(view.eye()) - target])
        };
        show(&mut rig, 0)?;
        let before = show(&mut rig, 1)?;
        input(&mut rig);
        let after = show(&mut rig, 1)?;
        show(&mut rig, 2)?;
        Ok([before, after, show(&mut rig, 3)?])
    }

    const LIFTED: [Vec3; 4] = [
        Vec3::new(0., 6., 8.),
        Vec3::new(-2., 12., 8.),
        Vec3::new(-2., 12., 9.),
        Vec3::new(0., 6., 8.),
    ];
    const TURNED: [Vec3; 4] = [
        Vec3::new(0., 6., 8.),
        Vec3::new(4.8, 6., 6.4),
        Vec3::new(6.4, 6., 4.8),
        Vec3::new(8., 6., 0.),
    ];
    const ZOOMED: [Vec3; 4] = [
        Vec3::new(0., 6., 8.),
        Vec3::new(0., 7.5, 10.),
        Vec3::new(0., 9., 12.),
        Vec3::new(0., 12., 16.),
    ];

    fn near(a: Vec3, b: Vec3) {
        assert!(a.distance(b) < 1e-3, "{a} is not {b}");
    }

    #[test]
    #[ignore = "requires a wgpu adapter, uses only a synthetic lot"]
    fn a_wheel_on_a_travel_takes_the_distance_and_the_target_goes_on() -> Result<()> {
        let click = |rig: &mut InputRig| {
            rig.frame(true, vec![pointer(300.), wheel(0., 1.)]);
            for _ in 0..40 {
                rig.frame(true, Vec::new());
            }
        };
        let [before, after, end] = input_on_a_travel(CAMERA_CARRIES_EYE, LIFTED, click)?;
        assert!(after[1].length() < before[1].length() - 0.1);
        near(end[0], Vec3::X * 12.);
        near(end[1], after[1]);
        // The scripts go on with their turn at the distance of the player.
        let [_, after, end] = input_on_a_travel(CAMERA_TRAVELS, TURNED, click)?;
        assert!(after[1].length() < 9.9);
        near(end[0], Vec3::X * 12.);
        near(end[1], TURNED[3].normalize() * after[1].length());
        // The way to the map does not give way.
        let [_, _, end] = input_on_a_travel(CAMERA_STAYS, LIFTED, click)?;
        near(end[1], LIFTED[3]);
        Ok(())
    }

    #[test]
    #[ignore = "requires a wgpu adapter, uses only a synthetic lot"]
    fn a_drag_on_a_travel_takes_the_turn_and_the_target_goes_on() -> Result<()> {
        let drag = |rig: &mut InputRig| {
            rig.frame(true, vec![pointer(300.)]);
            rig.frame(true, vec![button(300., true)]);
            rig.frame(true, vec![pointer(340.)]);
            rig.frame(true, vec![button(340., false)]);
        };
        let [before, after, end] = input_on_a_travel(CAMERA_CARRIES_EYE, LIFTED, drag)?;
        assert!(after[1].distance(before[1]) > 0.5);
        near(end[0], Vec3::X * 12.);
        near(end[1], after[1]);
        // The scripts go on to their distance at the turn of the player.
        let [_, after, end] = input_on_a_travel(CAMERA_TRAVELS, ZOOMED, drag)?;
        near(end[0], Vec3::X * 12.);
        near(end[1], after[1].normalize() * ZOOMED[3].length());
        Ok(())
    }

    /// An edge scroll of the original is such a walk. The simulation ends the
    /// move of the target when it hears of it, which takes a frame or two.
    #[test]
    #[ignore = "requires a wgpu adapter, uses only a synthetic lot"]
    fn a_walk_on_a_travel_is_not_lost() -> Result<()> {
        let walk = |rig: &mut InputRig| {
            rig.frame(true, vec![press(egui::Key::D)]);
        };
        for (travel, eyes) in [(CAMERA_CARRIES_EYE, LIFTED), (CAMERA_TRAVELS, TURNED)] {
            let [before, after, end] = input_on_a_travel(travel, eyes, walk)?;
            let step = after[0] - before[0];
            assert!(step.length() > 0.01);
            near(end[0], Vec3::X * 12. + step);
            let kept = travel == CAMERA_CARRIES_EYE;
            near(end[1], if kept { after[1] } else { eyes[3] });
        }
        Ok(())
    }

    #[test]
    fn only_a_camera_that_moves_as_a_whole_is_a_followed_one() {
        let pose = |eye, target| SavedCameraView { eye, target };
        let old = pose([1008., 60., 1012.], [1000., 50., 1000.]);
        assert!(shifted(
            &old,
            &pose([1008.4, 60.1, 1011.8], [1000.4, 50.1, 999.8])
        ));
        assert!(!shifted(&old, &pose([1008.4, 60., 1012.], old.target)));
        assert!(!shifted(&old, &pose(old.eye, [1000., 50., 1000.1])));
    }

    #[test]
    #[ignore = "requires a wgpu adapter, uses only a synthetic lot"]
    fn a_turn_goes_on_while_the_game_follows_a_sim_and_beside_a_slope() -> Result<()> {
        /// Ground that rises by half a metre a metre along X, and 0.5 m of air.
        extern "system" fn slope(
            view: Option<&SavedCameraView>,
            out: Option<&mut CameraBoundsV5>,
        ) -> i32 {
            *out.unwrap() = CameraBoundsV5 {
                pitch: [-1.4, 0., -0.1],
                lowest: view.unwrap().eye[0] / 2. + 0.5,
                ..Default::default()
            };
            1
        }
        unsafe extern "C" fn accept(_: *const ManualCameraView) -> i32 {
            1
        }
        extern "system" fn stay() {}
        let renderer = SavedSceneRenderer::open()?;
        let mut lot = open_courtyard(
            demo::courtyard(),
            (&renderer.device, &renderer.queue),
            &renderer.preview,
        )?;
        lot.place_in_world([0.; 3]);
        let mut viewport = Viewport {
            image: Some((
                RenderTarget::new(&renderer.device, [320, 180]),
                egui::TextureId::default(),
            )),
            manual: Some(ManualCamera {
                setter: accept,
                bounds: slope,
                walk: stay,
                last: None,
                _library: None,
            }),
            ..Default::default()
        };
        let mut scene = SavedCameraScene::default();
        scene.view.optics.pose = SavedCameraView {
            eye: [0., 3., 12.],
            target: [0., 1., 0.],
        };
        scene.followed = 42;
        viewport.prepare(&lot, Some(scene), None, true)?;
        assert!(!viewport.turned_at_followed());
        viewport.free_camera = true;
        let distance = Vec3::new(0., 2., 12.).length();
        let mut raised = 0;
        for step in 0..80 {
            // The Sim walks, and the player turns the camera all the time.
            let pose = &mut scene.view.optics.pose;
            pose.eye[2] += 0.1;
            pose.target[2] += 0.1;
            let sim = Vec3::from_array(pose.target);
            viewport.camera.as_mut().unwrap().look(-10., 0.);
            let view = viewport.prepare(&lot, Some(scene), None, true)?.1;
            assert!(viewport.turned_at_followed(), "step {step}");
            let (eye, target) = (Vec3::from_array(view.eye()), view.target());
            assert!(eye.y >= eye.x / 2. + 0.499, "step {step}: {eye}");
            assert!((eye.distance(target.into()) - distance).abs() < 1e-3);
            // Over the slope the target goes up with the eye.
            let lift = Vec3::from_array(target) - sim;
            assert!(lift.y > -1e-3 && lift.with_y(0.).length() < 1e-3, "{lift}");
            raised += i32::from(lift.y > 0.1);
        }
        assert!((5..75).contains(&raised), "{raised}");
        let camera = viewport.camera.unwrap();
        let sim = Vec3::from_array(scene.view.optics.pose.target);
        assert!(camera.target().distance(sim) < 1e-3, "{}", camera.target());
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
                wgpu_setup: window.gpu.setup.clone().into(),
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
                let mut viewport = surface.lock();
                let (target, camera, view, _) = viewport.prepare(&lot, None, None, true)?;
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
                let mut session = Session::new(window_surface, link, Some(112_500));
                let mut app = LiveApp::new(
                    gpu,
                    hud::Layer::new(source),
                    DeviceLoss::default(),
                    &mut session,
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
                    if let Some(ticks) = app.session.result.as_ref().ok().copied() {
                        if completed.last() != Some(&ticks) {
                            completed.push(ticks);
                        }
                    }
                    std::thread::sleep(std::time::Duration::from_millis(2));
                };
                (frames, completed, error, app.session.last_minute)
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
        surface.lock().image = Some((
            RenderTarget::new(&renderer.device, [160, 90]),
            egui::TextureId::default(),
        ));
        renderer.last_view = Some(LastView {
            lot: 7,
            door_rule: 0,
            camera: None,
            // The wall mode cached from the live frame, not read from the DLL.
            live_view: Some(live(302, 0)),
            roofs: RoofVisibility::ExteriorOnly,
            light: SceneLight::default(),
            settings: Default::default(),
        });
        let pixels = |renderer: &SavedSceneRenderer| -> Result<Vec<u8>> {
            let viewport = surface.lock();
            let (target, _) = viewport.image.as_ref().unwrap();
            readback((&renderer.device, &renderer.queue), target)
        };
        assert!(surface.lock().fill == Fill::Blank);
        assert!(renderer.redraw()?);
        assert_eq!(surface.lock().game_view, Some((302, 1, 0)));
        assert!(surface.lock().fill == Fill::Drawn);
        let first = pixels(&renderer)?;
        {
            let mut viewport = surface.lock();
            let camera = viewport.camera.as_mut().unwrap();
            camera.walk(1., 0., 2., 1.5);
            camera.look(60., 0.);
            viewport.free_camera = true;
            viewport.view_revision += 1;
            assert_ne!(viewport.view_revision, viewport.drawn_revision);
        }
        assert!(renderer.redraw()?);
        let viewport = surface.lock();
        assert_eq!(viewport.view_revision, viewport.drawn_revision);
        drop(viewport);
        assert_ne!(pixels(&renderer)?, first, "the moved camera was not drawn");
        Ok(())
    }
}
