use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    io::{self, Write},
    panic::{catch_unwind, AssertUnwindSafe},
    path::Path,
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc::{self, RecvTimeoutError, Sender},
        Arc, Mutex, OnceLock,
    },
    thread::{self, JoinHandle, ThreadId},
    time::{Duration, Instant},
};

use anyhow::{ensure, Context, Result};
use eframe::egui_wgpu::WgpuSetupExisting;
use oh_render::character_material::Compositor;
use oh_render::preview::{
    supported_samples, wgpu, CascadeSettings, PreviewRenderer, RenderTarget, SceneLight,
    SceneRenderer,
};
use oh_scriptcore::{
    floor_marks::{VisitFloorMarksV1, VISIT_FLOOR_MARKS_V1},
    lot_focus::{
        BuildModeV1, CopyRoofRisesV1, DoorRuleV1, DoorStaysV1, DrawLotRoofV1, GetDarkLotV1,
        GetEditedLotV1, GetLiveViewV1, GetLotFocusV1, LiveViewV1, LotFocusV1, LotsFrozenV1,
        PointOnHouseboatV1, RoofBuffersV1, BUILD_MODE_SYMBOL_V1, COPY_ROOF_RISES_SYMBOL_V1,
        DARK_LOT_SYMBOL_V1, DOOR_RULE_SYMBOL_V1, DOOR_STAYS_SYMBOL_V1, DRAW_LOT_ROOF_SYMBOL_V1,
        GET_EDITED_LOT_SYMBOL_V1, GET_LIVE_VIEW_SYMBOL_V1, GET_LOT_FOCUS_SYMBOL_V1,
        LOTS_FROZEN_SYMBOL_V1, POINT_ON_HOUSEBOAT_SYMBOL_V1,
    },
    lot_terrain::{CopyLotTerrainV1, COPY_LOT_TERRAIN_SYMBOL_V1},
    lot_weather::{VisitLotWeatherV1, VISIT_LOT_WEATHER_V1},
    photo_frame::{
        PhotosWithoutPictureV1, SetPhotoProducerV2, PHOTOS_WITHOUT_PICTURE_V1,
        SET_PHOTO_PRODUCER_V2,
    },
    saved_camera::{
        GetGroundInViewV1, GetSavedCameraV10, GetWallCutawayFocusV1, SavedCameraProjection,
        SavedCameraScene, SavedCameraView, GET_GROUND_IN_VIEW_SYMBOL_V1,
        GET_SAVED_CAMERA_SYMBOL_V10, GET_WALL_CUTAWAY_FOCUS_SYMBOL_V1,
    },
    ui_frame::{SetDisplayModeV1, SET_DISPLAY_MODE_SYMBOL_V1},
    InstalledWorldPathV1, SavedLotSelection, INSTALLED_WORLD_PATH_V1,
};
use oh_ui::lot_data::{
    structures::{BuildingView, RoofVisibility},
    viewer::{open_lot_until, LotFrameOptions, LotFrameStatus, LotParticles, OpenLot},
};
use oh_world::lot_detail::{
    Components, Poll, Registry as LotDetails, Request as DetailRequest, Status, OBJECT, SIM,
};

const FRAME_SIZE: [u32; 2] = [640, 360];
const ASSET_BUDGET: usize = 256 * 1024 * 1024;

mod clocks;
mod created_models;
mod debug_lines;
mod device;
mod doors;
mod event_loop;
mod export_portrait;
mod floor_marks;
mod hud;
mod land;
mod lot_build;
mod lot_edits;
mod lot_loader;
mod lot_rebuild;
mod lot_thumbnail;
mod materials;
mod media;
pub(super) mod menu;
mod particles;
mod photo;
mod photo_queue;
mod pick;
mod recording;
mod screen_effect;
mod sims;
pub(super) mod startup_thumbnails;
mod surface_setup;
mod view_lot;
mod weather;
mod window;

use device::{Next, Patient, Rebuild, Retry};
use sims::portrait::elsewhere::Elsewhere;

pub(super) use window::{
    interventions, requested_death, requested_events, requested_follow, requested_input,
    requested_save, requested_speed, requested_weather, LiveDeath, LiveFollow, LiveInput,
    LiveWeather, LiveWindow, Scripts, WindowDriver,
};

type SubmissionMarker = extern "system" fn(u8);

struct Submission(SubmissionMarker);

impl Submission {
    fn begin(mark: SubmissionMarker) -> Self {
        mark(1);
        Self(mark)
    }
}

impl Drop for Submission {
    fn drop(&mut self) {
        (self.0)(0);
    }
}

#[cfg(all(test, windows))]
pub(crate) fn synthetic_submissions(library: &Path, count: usize) -> Result<()> {
    // SAFETY: the synthetic test uses the same trusted DLL mapped by ScriptHost.
    let library = unsafe { libloading::Library::new(library) }?;
    let marker = LiveSceneSources::load(&library)?
        .submission
        .context("missing submission marker")?;
    thread::spawn(move || {
        for _ in 0..count {
            let _submission = Submission::begin(marker);
            thread::yield_now();
        }
    })
    .join()
    .map_err(|_| anyhow::anyhow!("synthetic render thread panicked"))
}

#[derive(Clone, Copy)]
struct LiveSceneSources {
    media: oh_scriptcore::model_frame::media::VisitSceneMediaV1,
    compositor_revision: extern "system" fn(u64) -> u64,
    coverage_epoch: extern "system" fn() -> u64,
    publish_coverage: unsafe extern "system" fn(u64, *const u64, usize),
    scene_draw: extern "system" fn() -> i32,
    debug_lines: oh_scriptcore::debug_frame::VisitDebugFrameV1,
    present_recording: oh_scriptcore::recording_frame::PresentSceneV1,
    scene_settings: oh_scriptcore::ui_frame::GetSceneSettingsV1,
    mirror_reflections: oh_scriptcore::ui_frame::MirrorReflectionsV1,
    scene_shadows: oh_scriptcore::ui_frame::SceneShadowsV1,
    scene_samples: oh_scriptcore::ui_frame::SceneSamplesV1,
    scene_detail: oh_scriptcore::ui_frame::GetSceneDetailV1,
    sims: sims::Source,
    pool_surface: oh_scriptcore::sim_frame::GetPoolSurfaceV1,
    heads: sims::private::Source,
    created_models: oh_scriptcore::model_frame::VisitModelFrameV4,
    tool_model: extern "system" fn() -> u64,
    slot_models: oh_scriptcore::model_frame::VisitSlotModelsV1,
    lot_lights: oh_scriptcore::model_frame::VisitLotLightsV1,
    near_lights: oh_scriptcore::model_frame::VisitLotLightsV1,
    ground_lights: oh_scriptcore::model_frame::VisitLotLightsV1,
    particle_jet: oh_scriptcore::model_frame::GetParticleJetV1,
    floor_marks: VisitFloorMarksV1,
    particles: particles::Source,
    pick: pick::Source,
    focus: GetLotFocusV1,
    live_view: GetLiveViewV1,
    edited_lot: GetEditedLotV1,
    build_mode: BuildModeV1,
    door_rule: DoorRuleV1,
    door_stays: DoorStaysV1,
    lots_frozen: LotsFrozenV1,
    point_on_houseboat: PointOnHouseboatV1,
    ground_in_view: GetGroundInViewV1,
    portrait_sims: oh_scriptcore::sim_frame::VisitPortraitSimsV1,
    lot_edits: oh_scriptcore::lot_terrain::VisitLotEditsV1,
    dark_lot: GetDarkLotV1,
    draw_roof: DrawLotRoofV1,
    roof_rises: CopyRoofRisesV1,
    weather: VisitLotWeatherV1,
    terrain: CopyLotTerrainV1,
    build: oh_scriptcore::lot_build::VisitBuildV2,
    clocks: oh_scriptcore::clock_frame::VisitClockFrameV1,
    positions: oh_scriptcore::clock_frame::VisitPositionFrameV1,
    materials: materials::Source,
    camera: GetSavedCameraV10,
    photo_trace: oh_scriptcore::photo_frame::TracePhotoV1,
    wall_focus: GetWallCutawayFocusV1,
    submission: Option<SubmissionMarker>,
}

impl LiveSceneSources {
    /// Apply the same live structural revisions to the viewport and to a
    /// temporary lot used for all views of a thumbnail request.
    fn refresh_structure(
        &self,
        lot: &mut OpenLot,
        lot_id: u64,
        (device, queue, preview): (&wgpu::Device, &wgpu::Queue, &PreviewRenderer),
    ) -> Result<()> {
        lot.refresh_build(device, queue, preview, |previous| {
            lot_build::read(self.build, lot_id, previous)
        })?;
        lot.refresh_finishes(
            (device, queue, preview),
            |previous| self.materials.surfaces(lot_id, previous),
            |key| self.materials.design_image(key),
        )?;
        lot.refresh_rugs(|previous| self.materials.rugs(previous));
        lot.refresh_roofs(device, |previous, ids, rises, curve, tiles, erased| {
            let target = RoofBuffersV1 {
                count: ids.len(),
                ids: ids.as_ptr(),
                rises: rises.as_mut_ptr(),
                curve,
                floor_count: tiles.len(),
                floor_tiles: tiles.as_ptr(),
                erased: erased.as_mut_ptr(),
            };
            // SAFETY: each pair of slices has the same length and
            // remains borrowed while the matching live DLL is loaded.
            unsafe { (self.roof_rises)(lot_id, previous, &target) }
        })?;
        lot.refresh_terrain(device, |previous, [width, depth], vertices| {
            // SAFETY: the renderer supplies one float per vertex, including
            // the far row and column, and keeps the DLL loaded for the call.
            unsafe { (self.terrain)(lot_id, previous, width, depth, vertices.as_mut_ptr()) }
        })?;
        Ok(())
    }

    fn load(library: &libloading::Library) -> Result<Self> {
        let particles = particles::Source::load(library)?;
        // SAFETY: the versioned export returns one ParticleJetFrameV1 by value.
        let particle_jet = *unsafe {
            library.get::<oh_scriptcore::model_frame::GetParticleJetV1>(b"oh_saved_particle_jet_v1")
        }
        .context("find the live particle jet rate")?;
        // SAFETY: the loaded symbol visits the lot's borrowed floor tile slice synchronously.
        let floor_marks = *unsafe { library.get::<VisitFloorMarksV1>(VISIT_FLOOR_MARKS_V1) }
            .context("find the live floor marks visitor")?;
        // SAFETY: this versioned export takes no pointers and returns a Win32 Boolean.
        let scene_draw =
            *unsafe { library.get::<extern "system" fn() -> i32>(b"oh_scene_draw_begin_v1") }
                .context("find the scene draw command consumer")?;
        // SAFETY: the versioned getter writes one LotFocusV1 synchronously.
        let focus = *unsafe { library.get::<GetLotFocusV1>(GET_LOT_FOCUS_SYMBOL_V1) }
            .context("find the active and focused lot getter")?;
        // SAFETY: the versioned getter writes one LiveViewV1 synchronously.
        let live_view = *unsafe { library.get::<GetLiveViewV1>(GET_LIVE_VIEW_SYMBOL_V1) }
            .context("find the live wall mode and display level")?;
        // SAFETY: this versioned export takes nothing and returns one lot GUID.
        let edited_lot = *unsafe { library.get::<GetEditedLotV1>(GET_EDITED_LOT_SYMBOL_V1) }
            .context("find the lot that an editing mode holds")?;
        // SAFETY: the versioned exporter synchronously fills one lot grid.
        let terrain = *unsafe { library.get::<CopyLotTerrainV1>(COPY_LOT_TERRAIN_SYMBOL_V1) }
            .context("find the live lot terrain getter")?;
        // SAFETY: ScriptCore exports the versioned clock visitor with this ABI.
        let clocks = *unsafe {
            library.get::<oh_scriptcore::clock_frame::VisitClockFrameV1>(
                b"oh_saved_visit_clock_frame_v1",
            )
        }
        .context("find the live clock frame visitor")?;
        // SAFETY: This is the corresponding synchronous position visitor.
        let positions = *unsafe {
            library.get::<oh_scriptcore::clock_frame::VisitPositionFrameV1>(
                b"oh_saved_visit_position_frame_v1",
            )
        }
        .context("find the live bone position visitor")?;
        // SAFETY: the DLL's versioned camera export writes one SavedCameraScene.
        let camera = *unsafe { library.get::<GetSavedCameraV10>(GET_SAVED_CAMERA_SYMBOL_V10) }
            .context("find the active world camera")?;
        // SAFETY: the versioned export traces a borrowed batch in the active reader.
        let photo_trace = *unsafe {
            library.get::<oh_scriptcore::photo_frame::TracePhotoV1>(
                oh_scriptcore::photo_frame::TRACE_PHOTO_V1,
            )
        }
        .context("find photo obstacle tracing")?;
        // SAFETY: ScriptCore returns a snapshot by value for this versioned export.
        let wall_focus =
            *unsafe { library.get::<GetWallCutawayFocusV1>(GET_WALL_CUTAWAY_FOCUS_SYMBOL_V1) }
                .context("find the wall cutaway focus")?;
        let submission = if std::env::var_os("OPENHOOD_BOOT_PROFILE").is_some_and(|v| v == "1") {
            // SAFETY: the local native bridge brackets submissions with 1 and 0.
            Some(
                *unsafe { library.get::<SubmissionMarker>(b"oh_profile_saved_lot_submission") }
                    .context("find the saved frame profiling export")?,
            )
        } else {
            None
        };
        Ok(Self {
            scene_draw,
            debug_lines: debug_lines::load(library)?,
            // SAFETY: the getter and publisher are versioned exports of the same DLL.
            coverage_epoch: *unsafe { library.get(b"oh_coverage_epoch_v1\0") }?,
            publish_coverage: *unsafe { library.get(b"oh_publish_coverage_v1\0") }?,
            present_recording: recording::load_present(library)?,
            // SAFETY: this export returns a fixed-size C struct by value.
            scene_settings: *unsafe {
                library.get::<oh_scriptcore::ui_frame::GetSceneSettingsV1>(b"oh_scene_settings_v1")
            }
            .context("find the live scene settings")?,
            // SAFETY: this versioned export takes nothing and returns a flag.
            mirror_reflections: *unsafe {
                library.get::<oh_scriptcore::ui_frame::MirrorReflectionsV1>(
                    oh_scriptcore::ui_frame::MIRROR_REFLECTIONS_SYMBOL_V1,
                )
            }
            .context("find the reflections option")?,
            // SAFETY: this versioned export takes nothing and returns a flag.
            scene_shadows: *unsafe {
                library.get::<oh_scriptcore::ui_frame::SceneShadowsV1>(
                    oh_scriptcore::ui_frame::SCENE_SHADOWS_SYMBOL_V1,
                )
            }
            .context("find the shadows option")?,
            // SAFETY: this versioned export takes nothing and returns a number.
            scene_samples: *unsafe {
                library.get::<oh_scriptcore::ui_frame::SceneSamplesV1>(
                    oh_scriptcore::ui_frame::SCENE_SAMPLES_SYMBOL_V1,
                )
            }
            .context("find the edge smoothing option")?,
            // SAFETY: this versioned export takes nothing and returns its structure.
            scene_detail: *unsafe {
                library.get::<oh_scriptcore::ui_frame::GetSceneDetailV1>(
                    oh_scriptcore::ui_frame::SCENE_DETAIL_SYMBOL_V1,
                )
            }
            .context("find the options of the open lot")?,
            sims: sims::load(library)?,
            // SAFETY: the versioned symbol takes the node GUID and returns one float.
            pool_surface: *unsafe {
                library.get::<oh_scriptcore::sim_frame::GetPoolSurfaceV1>(
                    oh_scriptcore::sim_frame::GET_POOL_SURFACE_V1,
                )
            }
            .context("find the Sim pool clip plane")?,
            heads: sims::private::load(library)?,
            // SAFETY: the scene library exposes a synchronous scalar query.
            dark_lot: *unsafe { library.get::<GetDarkLotV1>(DARK_LOT_SYMBOL_V1) }
                .context("find the lot ambient switch")?,
            // SAFETY: the script host owns this synchronous per-lot query.
            draw_roof: *unsafe { library.get::<DrawLotRoofV1>(DRAW_LOT_ROOF_SYMBOL_V1) }
                .context("find the lot roof visibility switch")?,
            roof_rises: *unsafe { library.get::<CopyRoofRisesV1>(COPY_ROOF_RISES_SYMBOL_V1) }
                .context("find the live roof pitch getter")?,
            // SAFETY: the weather visitor borrows plain records only during the callback.
            weather: *unsafe { library.get::<VisitLotWeatherV1>(VISIT_LOT_WEATHER_V1) }
                .context("find the live lot weather visitor")?,
            created_models: created_models::load(library)?,
            // SAFETY: both versioned exports belong to the loaded world runtime.
            media: *unsafe { library.get(b"oh_saved_visit_scene_media_v1\0") }?,
            compositor_revision: *unsafe { library.get(b"oh_saved_lot_compositor_revision_v1\0") }?,
            // SAFETY: the synchronous query returns the held model's GUID or zero.
            tool_model: *unsafe { library.get(b"oh_saved_tool_model_v1") }
                .context("find the held object query")?,
            slot_models: created_models::load_slots(library)?,
            lot_lights: created_models::load_lights(library)?,
            near_lights: created_models::load_near_lights(library)?,
            ground_lights: created_models::load_ground_lights(library)?,
            particle_jet,
            floor_marks,
            particles,
            pick: pick::Source::load(library)?,
            focus,
            live_view,
            edited_lot,
            // SAFETY: this versioned export takes nothing and returns a flag.
            build_mode: *unsafe { library.get::<BuildModeV1>(BUILD_MODE_SYMBOL_V1) }
                .context("find the build mode flag")?,
            // SAFETY: this versioned export takes a lot ID and returns a number.
            door_rule: *unsafe { library.get::<DoorRuleV1>(DOOR_RULE_SYMBOL_V1) }
                .context("find the door rule")?,
            // SAFETY: this versioned export takes an object GUID and returns a flag.
            door_stays: *unsafe { library.get::<DoorStaysV1>(DOOR_STAYS_SYMBOL_V1) }
                .context("find the door question")?,
            // SAFETY: this versioned export takes nothing and returns a flag.
            lots_frozen: *unsafe { library.get::<LotsFrozenV1>(LOTS_FROZEN_SYMBOL_V1) }
                .context("find the hold on the detailed lots")?,
            // SAFETY: the versioned export moves one point synchronously.
            point_on_houseboat: *unsafe {
                library.get::<PointOnHouseboatV1>(POINT_ON_HOUSEBOAT_SYMBOL_V1)
            }
            .context("find the frame of a houseboat")?,
            // SAFETY: the versioned export reads one view and writes one point.
            ground_in_view: *unsafe {
                library.get::<GetGroundInViewV1>(GET_GROUND_IN_VIEW_SYMBOL_V1)
            }
            .context("find the ground in a view")?,
            // SAFETY: the versioned visitor reads the list of Sims synchronously.
            portrait_sims: *unsafe {
                library.get::<oh_scriptcore::sim_frame::VisitPortraitSimsV1>(
                    oh_scriptcore::sim_frame::PORTRAIT_SIMS_SYMBOL_V1,
                )
            }
            .context("find the Sims of the portraits")?,
            // SAFETY: this versioned export visits borrowed lot resources synchronously.
            lot_edits: *unsafe { library.get(oh_scriptcore::lot_terrain::VISIT_LOT_EDITS_V1) }
                .context("find the live lot resource visitor")?,
            terrain,
            // SAFETY: the synchronous callback copies the versioned opening rows.
            build: *unsafe {
                library.get::<oh_scriptcore::lot_build::VisitBuildV2>(
                    oh_scriptcore::lot_build::VISIT_BUILD_V2,
                )
            }
            .context("find the live lot geometry visitor")?,
            clocks,
            positions,
            materials: materials::load(library)?,
            camera,
            photo_trace,
            wall_focus,
            submission,
        })
    }

    fn lot_focus(self) -> Result<Option<LotFocusV1>> {
        let mut state = LotFocusV1::default();
        // SAFETY: this worker keeps the DLL loaded throughout the call.
        match unsafe { (self.focus)(&mut state) } {
            0 => Ok(None),
            1 => Ok(Some(state)),
            status => anyhow::bail!("cannot read the live lot selection (status {status})"),
        }
    }

    fn live_view(self) -> Result<Option<LiveViewV1>> {
        let mut state = LiveViewV1::default();
        // SAFETY: this worker keeps the DLL loaded throughout the call.
        match unsafe { (self.live_view)(&mut state) } {
            0 => Ok(None),
            1 => Ok(Some(state)),
            status => anyhow::bail!("cannot read the live view (status {status})"),
        }
    }

    fn applied_camera(self) -> Result<Option<SavedCameraScene>> {
        let mut frame = SavedCameraScene::default();
        // SAFETY: the output lives through this synchronous call and the worker
        // is joined before the library containing the export can be released.
        match unsafe { (self.camera)(&mut frame) } {
            0 => Ok(None),
            1 => Ok(Some(frame)),
            status => anyhow::bail!("cannot read the saved camera (status {status})"),
        }
    }
}

fn cutaway_point(
    view: BuildingView,
    lot: u64,
    rendered_level: impl FnOnce(i32) -> Option<u32>,
    read: GetWallCutawayFocusV1,
) -> Option<[f32; 3]> {
    let BuildingView::Cutaway(level) = view else {
        return None;
    };
    let focus = read();
    (focus.lot != 0 && focus.lot == lot && rendered_level(focus.level) == Some(level))
        .then_some(focus.world)
}

#[cfg(test)]
type ProduceFrame = extern "system" fn(u64) -> u64;
type SetFrameProducer = extern "system" fn(Option<extern "system" fn(u64, f32) -> u64>) -> i32;
type LotDetailCallback = extern "system" fn(u64, u32) -> i32;
type SetLotDetailCallback = extern "system" fn(Option<LotDetailCallback>) -> i32;
type SceneMonitor = extern "system" fn(u64, u32, u64) -> Poll;
type SetSceneMonitor = extern "system" fn(Option<SceneMonitor>) -> i32;
type LotSpatialReadiness = extern "system" fn(u64) -> i32;

static REQUESTS: Mutex<Option<SceneRequests>> = Mutex::new(None);
/// The thread that runs the simulation steps, known from its first frame.
static STEP_THREAD: OnceLock<ThreadId> = OnceLock::new();
/// Steps answered without a picture because there was no GPU device.
static UNDRAWN_FRAMES: AtomicU64 = AtomicU64::new(0);
/// How often waiting work asks for a new device when nothing else does.
const DEVICE_POLL: Duration = Duration::from_millis(250);

/// The live frames that a lost GPU device left without a picture.
pub(super) fn undrawn_frames() -> u64 {
    UNDRAWN_FRAMES.load(Ordering::Relaxed)
}

/// The first lot of the installed world that the scripts will load by `name`.
/// The native library finds the file, as it does for their request.
pub(super) fn new_game_lot(library: &Path, name: &str) -> Result<SavedLotSelection> {
    const LONGEST_PATH: usize = 0x8000;
    // SAFETY: `library` is the trusted OpenHood DLL already selected for Mono.
    let library = unsafe { libloading::Library::new(library) }
        .context("open the library that finds the installed world")?;
    // SAFETY: the shared versioned ABI; the library outlives the call.
    let find = unsafe { library.get::<InstalledWorldPathV1>(INSTALLED_WORLD_PATH_V1) }
        .context("find the installed world export")?;
    let name: Vec<u16> = name.encode_utf16().collect();
    let mut path = vec![0; LONGEST_PATH];
    // SAFETY: both buffers live through the call with the lengths given here.
    let length = unsafe {
        find(
            name.as_ptr(),
            u32::try_from(name.len())?,
            path.as_mut_ptr(),
            LONGEST_PATH as u32,
        )
    };
    let path = path
        .get(..length as usize)
        .filter(|path| !path.is_empty())
        .context("the installed world was not found")?;
    SavedLotSelection::first_lot(String::from_utf16(path)?.into())
}

/// Keeps the producer registered on the same native library that Mono imports.
pub(super) struct SavedSceneBinding {
    _lot_thumbnails: lot_thumbnail::Registration,
    setter: SetFrameProducer,
    set_photo: SetPhotoProducerV2,
    set_tcc: oh_scriptcore::sim_frame::SetCasTexturesV1,
    set_portrait: oh_scriptcore::thumbnail_frame::SetPortraitProducerV1,
    set_group_portrait: oh_scriptcore::thumbnail_frame::SetGroupPortraitProducerV1,
    set_display: SetDisplayModeV1,
    detail_status_setter: SetSceneMonitor,
    detail_priority_setter: SetLotDetailCallback,
    _worker: SavedSceneWorker,
    _recording: recording::Binding,
    // Join the worker before releasing its native function pointers.
    library: Arc<libloading::Library>,
}

impl SavedSceneBinding {
    pub(super) fn live_window(&self) -> Result<LiveWindow> {
        let camera = window::ManualCamera::load(Arc::clone(&self.library))?;
        let (reply, received) = mpsc::channel();
        self._worker
            .requests
            .as_ref()
            .context("saved scene stopped")?
            .sender
            .send(SceneRequest::Window(
                hud::Source::load(Arc::clone(&self.library))?,
                camera,
                self.set_display,
                reply,
            ))
            .context("request the saved renderer's GPU for the live window")?;
        let mut window = received
            .recv()
            .context("receive the saved renderer's GPU")??;
        window.native_profile = window::NativeProfile::load(&self.library);
        window.worker = self
            ._worker
            .requests
            .as_ref()
            .map(|requests| requests.sender.clone());
        Ok(window)
    }

    /// Memories that got no picture: their Sims were hidden or left the lot, or
    /// OpenHood had no model of a visible subject.
    pub(super) fn photos_without_picture(&self) -> Result<[u64; 2]> {
        // SAFETY: the versioned export takes a selector and returns a count.
        let count = unsafe {
            self.library
                .get::<PhotosWithoutPictureV1>(PHOTOS_WITHOUT_PICTURE_V1)
        }
        .context("find the count of memories without a picture")?;
        Ok([count(0), count(1)])
    }

    /// `start` is the household lot of a save or the first lot of an installed world.
    pub(super) fn attach(library: &Path, game: &Path, start: SavedLotSelection) -> Result<Self> {
        // SAFETY: `library` is the trusted OpenHood DLL already selected for Mono.
        let library = unsafe { libloading::Library::new(library) }
            .context("open the frame producer library mapped into Mono")?;
        // SAFETY: this export is defined as SetFrameProducer by oh-scriptcore.
        let setter =
            *unsafe { library.get::<SetFrameProducer>(b"oh_saved_set_timed_frame_producer") }
                .context("find the saved frame registration export")?;
        // SAFETY: the shared ABI takes four scalars. This binding owns the library.
        let set_display = *unsafe { library.get::<SetDisplayModeV1>(SET_DISPLAY_MODE_SYMBOL_V1) }
            .context("find the active display mode export")?;
        // SAFETY: the V2 callback returns a by-value C Poll and takes a scan number.
        // The priority callback retains its separate lot and priority ABI.
        let detail_status_setter =
            *unsafe { library.get::<SetSceneMonitor>(b"oh_saved_set_lot_detail_status_v2") }
                .context("find the saved lot detail status registration export")?;
        let detail_priority_setter = *unsafe {
            library.get::<SetLotDetailCallback>(b"oh_saved_set_lot_detail_priority_sink")
        }
        .context("find the saved lot detail priority registration export")?;
        let sources = LiveSceneSources::load(&library)?;
        // SAFETY: the saved native reader export accepts one lot GUID and returns a detail status.
        let spatial_readiness =
            *unsafe { library.get::<LotSpatialReadiness>(b"oh_saved_lot_spatial_readiness") }
                .context("find the saved lot spatial readiness export")?;
        // SAFETY: This registration function belongs to the same native library.
        let set_photo = *unsafe { library.get::<SetPhotoProducerV2>(SET_PHOTO_PRODUCER_V2) }
            .context("find the memory photo registration export")?;
        use oh_scriptcore::sim_frame::{SetCasTexturesV1, SET_CAS_TEXTURES_V1};
        // SAFETY: Shared registration ABI. The worker is joined before library unload.
        let set_tcc = *unsafe { library.get::<SetCasTexturesV1>(SET_CAS_TEXTURES_V1) }
            .context("find the CAS texture registration export")?;
        use oh_scriptcore::thumbnail_frame::{SetPortraitProducerV1, SET_PORTRAIT_PRODUCER_V1};
        // SAFETY: Shared registration ABI. The worker is joined before library unload.
        let set_portrait =
            *unsafe { library.get::<SetPortraitProducerV1>(SET_PORTRAIT_PRODUCER_V1) }
                .context("find the outfit portrait registration export")?;
        use oh_scriptcore::thumbnail_frame::{
            SetGroupPortraitProducerV1, SET_GROUP_PORTRAIT_PRODUCER_V1,
        };
        // SAFETY: Both sides use the same versioned request and visitor ABI.
        let set_group_portrait =
            *unsafe { library.get::<SetGroupPortraitProducerV1>(SET_GROUP_PORTRAIT_PRODUCER_V1) }
                .context("find the group portrait registration export")?;
        let recording = recording::Binding::attach(&library)?;
        let lot_thumbnails = lot_thumbnail::Registration::attach(&library)?;
        let worker = SavedSceneWorker::start(game, start, Some(sources), spatial_readiness)?;
        let mut requests = REQUESTS
            .lock()
            .map_err(|_| anyhow::anyhow!("frame lock poisoned"))?;
        ensure!(
            requests.is_none(),
            "saved scene producer is already attached"
        );
        *requests = worker.requests.clone();
        if setter(Some(produce_frame)) != 1 {
            requests.take();
            anyhow::bail!("native library rejected saved scene producer registration");
        }
        if detail_status_setter(Some(lot_detail_status)) != 1 {
            (setter)(None);
            requests.take();
            anyhow::bail!("native library rejected saved lot detail status registration");
        }
        if set_photo(Some(photo_queue::capture)) != 1 {
            (detail_status_setter)(None);
            (setter)(None);
            requests.take();
            anyhow::bail!("native library rejected memory photo registration");
        }
        if set_tcc(Some(sims::tcc::produce)) != 1 {
            set_photo(None);
            (detail_status_setter)(None);
            (setter)(None);
            requests.take();
            anyhow::bail!("native library rejected CAS texture registration");
        }
        if set_portrait(Some(export_portrait::produce)) != 1 {
            set_tcc(None);
            set_photo(None);
            (detail_status_setter)(None);
            (setter)(None);
            requests.take();
            anyhow::bail!("native library rejected outfit portrait registration");
        }
        if set_group_portrait(Some(sims::portrait::group::produce)) != 1 {
            set_portrait(None);
            set_tcc(None);
            set_photo(None);
            (detail_status_setter)(None);
            (setter)(None);
            requests.take();
            anyhow::bail!("native library rejected group portrait registration");
        }
        // The library hands over the earlier priorities at once, and their
        // callback locks the requests.
        drop(requests);
        if detail_priority_setter(Some(set_lot_detail_priority)) != 1 {
            set_group_portrait(None);
            set_portrait(None);
            set_tcc(None);
            set_photo(None);
            (detail_status_setter)(None);
            (setter)(None);
            REQUESTS
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .take();
            anyhow::bail!("native library rejected saved lot detail priority registration");
        }
        // The offscreen texture has no presentation clock or fullscreen surface.
        set_display(FRAME_SIZE[0], FRAME_SIZE[1], 0, 0);
        Ok(Self {
            _lot_thumbnails: lot_thumbnails,
            setter,
            set_photo,
            set_tcc,
            set_portrait,
            set_group_portrait,
            set_display,
            detail_status_setter,
            detail_priority_setter,
            library: Arc::new(library),
            _worker: worker,
            _recording: recording,
        })
    }
}

impl Drop for SavedSceneBinding {
    fn drop(&mut self) {
        // Unregister waits until any native frame callback has returned.
        // A photo waiting for a model, or a thumbnail waiting for a device,
        // holds a producer registration that the calls below wait for, and
        // no frame will release it now.
        if let Some(requests) = REQUESTS
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .as_ref()
        {
            let _ = requests.sender.send(SceneRequest::AbandonWaits);
        }
        (self.set_group_portrait)(None);
        (self.set_portrait)(None);
        (self.set_tcc)(None);
        (self.set_photo)(None);
        (self.setter)(None);
        (self.set_display)(0, 0, 0, 0);
        (self.detail_priority_setter)(None);
        (self.detail_status_setter)(None);
        REQUESTS
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .take();
    }
}

/// The attached scene. The guard is gone when this returns: a caller waits for
/// the renderer without keeping the other script calls from it.
fn active_requests() -> Option<SceneRequests> {
    REQUESTS.lock().ok()?.clone()
}

extern "system" fn produce_frame(lot_id: u64, world_seconds: f32) -> u64 {
    STEP_THREAD.get_or_init(|| thread::current().id());
    catch_unwind(AssertUnwindSafe(|| {
        let result = active_requests()
            .context("saved scene producer is unavailable")
            .and_then(|requests| {
                request_frame(
                    &requests,
                    lot_id,
                    world_seconds.is_finite().then_some(world_seconds),
                )
            });
        match result {
            Ok(frame) => {
                if frame.number == 1 {
                    let _ = writeln!(
                        io::stdout().lock(),
                        "BOOT_STAGE\tCompleted saved-lot frame {} (lot {:016X}, {} placements, {} drawn, {} pending)",
                        frame.number, frame.lot_id, frame.status.placed, frame.status.drawn,
                        frame.status.pending_resources,
                    );
                }
                frame.number
            }
            Err(error) => {
                let _ = writeln!(io::stderr().lock(), "Saved scene render failed: {error:#}");
                0
            }
        }
    }))
    .unwrap_or(0)
}

extern "system" fn lot_detail_status(lot: u64, selector: u32, after: u64) -> Poll {
    catch_unwind(|| {
        let Some(requests) = active_requests() else {
            return Poll::base(Status::Absent);
        };
        let Ok(mut details) = requests.details.lock() else {
            return Poll::base(Status::Failed);
        };
        let result = details.poll(lot, selector, after);
        if result.status == Status::Pending as i32 {
            if result.after == 0 {
                if !requests.queue_detail_frame(&mut details, lot) {
                    return Poll::base(Status::Failed);
                }
            } else if let Some(request) = details.queue_scan(lot) {
                if requests.sender.send(SceneRequest::Nodes(request)).is_err() {
                    details.fail_scan(request);
                    return Poll::base(Status::Failed);
                }
            }
        }
        result
    })
    .unwrap_or(Poll::base(Status::Failed))
}

extern "system" fn set_lot_detail_priority(lot: u64, priority: u32) -> i32 {
    catch_unwind(|| {
        let Some(requests) = active_requests() else {
            return 0;
        };
        let Ok(mut details) = requests.details.lock() else {
            return 0;
        };
        if !details.contains(lot) {
            // TS3W leaves lots its lot manager does not hold untouched.
            return 1;
        }
        if !details.set_priority(lot, priority) {
            return 0;
        }
        if details.requested_revision(lot).is_none() {
            return i32::from(requests.sender.send(SceneRequest::Evict(lot)).is_ok());
        }
        i32::from(requests.queue_detail_frame(&mut details, 0))
    })
    .unwrap_or(0)
}

struct CompletedSavedFrame {
    number: u64,
    lot_id: u64,
    status: LotFrameStatus,
    pending_nodes: u32,
    wall_geometry: Status,
    room_lighting: Status,
}

struct FrameRequest {
    lot_id: u64,
    world_seconds: Option<f32>,
    reply: Sender<Result<CompletedSavedFrame>>,
}

enum SceneRequest {
    Frame(FrameRequest),
    LotThumbnail(
        oh_scriptcore::lot_thumbnail_frame::LotThumbnailV1,
        Sender<Result<Vec<u8>>>,
    ),
    CasTextures(sims::tcc::Request),
    Portrait(sims::portrait::Request, Sender<Result<Vec<u8>>>),
    GroupPortrait(sims::portrait::group::Request, Sender<Result<Vec<u8>>>),
    PortraitStudio(
        Arc<export_portrait::Request>,
        Sender<Result<export_portrait::Bound<sims::portrait::Studio>>>,
    ),
    ExportPortrait(
        Arc<export_portrait::Request>,
        Box<export_portrait::Bound<sims::portrait::Painted>>,
        Sender<Result<Vec<u8>>>,
    ),
    Photo(photo_queue::Request, Sender<Result<Vec<u8>>>),
    Window(
        hud::Source,
        window::ManualCamera,
        SetDisplayModeV1,
        Sender<Result<LiveWindow>>,
    ),
    /// The GPU of a window that reopens after a device loss.
    /// Answers `None` while no device can be built yet.
    Gpu(Sender<Result<Option<window::Gpu>>>),
    Detail(DetailRequest),
    Nodes(DetailRequest),
    Evict(u64),
    /// Redraw the live window's last scene for a new camera, between steps
    /// or while one runs. Reads no native state.
    Redraw,
    /// The scene is being detached: answer everything that waits for a model
    /// or a device, and let nothing wait any more.
    AbandonWaits,
    /// A picture that may wait until a lost GPU device is replaced.
    Patient(Box<SceneRequest>),
}

impl SceneRequest {
    /// A thumbnail is asked for once, so its script worker waits for a device.
    /// The thread that runs the steps must not wait: the game would stand.
    fn patient(self) -> Self {
        if STEP_THREAD.get() == Some(&thread::current().id()) {
            self
        } else {
            Self::Patient(Box::new(self))
        }
    }
}

/// The HUD runs after the scene update and never holds a surface or script
/// lock while waiting for the worker. A cache hit bypasses this queue.
fn render_portrait(request: sims::portrait::Request) -> Result<Vec<u8>> {
    let sender = REQUESTS
        .lock()
        .ok()
        .and_then(|active| active.as_ref().map(|r| r.sender.clone()))
        .context("saved renderer unavailable for a portrait")?;
    let (reply, result) = mpsc::channel();
    sender
        .send(SceneRequest::Portrait(request, reply))
        .context("submit portrait")?;
    result.recv().context("receive portrait")?
}

#[derive(Clone)]
struct SceneRequests {
    sender: Sender<SceneRequest>,
    details: Arc<Mutex<LotDetails>>,
}

impl SceneRequests {
    fn queue_detail_frame(&self, details: &mut LotDetails, lot: u64) -> bool {
        if let Some(request) = details.next_frame(lot) {
            if self.sender.send(SceneRequest::Detail(request)).is_err() {
                details.finish_frame(request, Status::Failed);
                return false;
            }
        }
        true
    }
}

struct SavedSceneWorker {
    requests: Option<SceneRequests>,
    thread: Option<JoinHandle<()>>,
}

impl SavedSceneWorker {
    fn start(
        game: &Path,
        selection: SavedLotSelection,
        live: Option<LiveSceneSources>,
        spatial_readiness: LotSpatialReadiness,
    ) -> Result<Self> {
        let home = selection.key.instance;
        let selections: BTreeMap<_, _> = selection
            .world_lots()?
            .into_iter()
            .map(|key| {
                (
                    key.instance,
                    SavedLotSelection {
                        world: selection.world.clone(),
                        key,
                    },
                )
            })
            .collect();
        Self::start_with_lots(game, live, spatial_readiness, home, selections)
    }

    fn start_with_lots(
        game: &Path,
        live: Option<LiveSceneSources>,
        spatial_readiness: LotSpatialReadiness,
        home: u64,
        selections: BTreeMap<u64, SavedLotSelection>,
    ) -> Result<Self> {
        let details = Arc::new(Mutex::new(LotDetails::new(
            selections.keys().copied(),
            home,
        )));
        let worker_details = Arc::clone(&details);
        let game = game.to_path_buf();
        let (sender, incoming) = mpsc::channel::<SceneRequest>();
        let worker = thread::Builder::new()
            .name("saved-lot-renderer".to_owned())
            .spawn(move || {
                let mut renderer: Option<std::result::Result<SavedSceneRenderer, String>> = None;
                let mut thumbnail = lot_thumbnail::Snapshot::default();
                let mut portrait_filters=export_portrait::Filters::default();
                let mut gallery = startup_thumbnails::Assets::default();
                let mut waiting_photos = photo_queue::Waiting::default();
                let mut begun_photos = photo_queue::Begun::default();
                let mut kept_lot = photo_queue::Kept::default();
                // The lot of the window. The driver asks for the frames of `home`
                // all session long and gets those of the lot the camera looks at.
                let mut shown = home;
                let mut view = None;
                let mut devices = 0;
                let mut patient = Patient::default();
                let mut ready = VecDeque::new();
                loop {
                    let message = if let Some(message) = ready.pop_front() {
                        Some(message)
                    } else if patient.is_empty() {
                        let Ok(message) = incoming.recv() else { break };
                        Some(message)
                    } else {
                        match incoming.recv_timeout(DEVICE_POLL) {
                            Ok(message) => Some(message),
                            Err(RecvTimeoutError::Timeout) => None,
                            Err(RecvTimeoutError::Disconnected) => break,
                        }
                    };
                    let mut device = Next::Now;
                    if let Some(Ok(renderer)) = &mut renderer {
                        device = renderer.restore();
                        if std::mem::replace(&mut devices, renderer.devices) != renderer.devices {
                            thumbnail = Default::default();
                            gallery = Default::default();
                        }
                    }
                    ready.extend(patient.release(device));
                    let message = match message {
                        Some(SceneRequest::Patient(work)) => patient.offer(*work, device),
                        message => message,
                    };
                    let Some(message) = message else { continue };
                    let _permit = surface_setup::work();
                    match message {
                        SceneRequest::Patient(work) => ready.push_back(*work),
                        SceneRequest::Gpu(reply) => {
                            let gpu = saved_renderer(&mut renderer).and_then(|renderer| {
                                match renderer.restore() {
                                    Next::Now => Ok(Some(window::Gpu::of(renderer))),
                                    Next::Later => Ok(None),
                                    Next::Never => Err(anyhow::anyhow!(
                                        "the GPU device was lost too often in a short time"
                                    )),
                                }
                            });
                            let _ = reply.send(gpu);
                        }
                        SceneRequest::Window(source, camera, set_display, reply) => {
                            let result = saved_renderer(&mut renderer).and_then(|renderer| {
                                ensure!(renderer.window.is_none(), "live window already attached");
                                let window = window::Surface::new(shown, set_display);
                                let live = LiveWindow::new(renderer, &window, source, Some(camera));
                                renderer.window = Some(window);
                                Ok(live)
                            });
                            let _ = reply.send(result);
                        }
                        SceneRequest::LotThumbnail(frame, reply) => {
                            let result = catch_unwind(AssertUnwindSafe(|| {
                                let selection = selections.get(&frame.lot).context("unknown thumbnail lot")?;
                                thumbnail.render(saved_renderer(&mut renderer)?, &game, selection, live, frame)
                            })).unwrap_or_else(|_| Err(anyhow::anyhow!("lot thumbnail renderer panicked")));
                            let _ = reply.send(result);
                        }
                        SceneRequest::CasTextures(request) => {
                            request.execute(saved_renderer(&mut renderer), &game, shown);
                        }
                        SceneRequest::Photo(request, reply) => {
                            if !selections.contains_key(&request.lot) {
                                let _ = reply.send(Err(anyhow::anyhow!(
                                    "the scripts' active lot {:016X} is not a lot of the saved world",
                                    request.lot
                                )));
                                continue;
                            }
                            // Without live frames no model can arrive later. Another
                            // lot is drawn for its photo with the next frame.
                            let ready = live.is_none()
                                || photo_queue::cannot_wait(&request)
                                || (device == Next::Now
                                    && request.lot == shown
                                    && has_photo_subject(&renderer, request.lot, &request.subjects));
                            let (lot, subjects) = (request.lot, request.subjects.clone());
                            if let Some(photo) = waiting_photos.offer(request, reply, ready) {
                                let frames = live.is_some()
                                    && device == Next::Now
                                    && lot == shown
                                    && !waiting_photos.is_closed();
                                begun_photos.begin(photo, frames, |request, begun, this| {
                                    capture_photo(&mut renderer, request, live, (begun, this))
                                });
                            } else {
                                let _ = writeln!(io::stderr().lock(), "Photo capture on lot {lot:016X} waits for a model of subjects {subjects:X?}");
                            }
                        }
                        SceneRequest::AbandonWaits => {
                            patient.close();
                            ready.extend(patient.release(device));
                            begun_photos.finish(|request, begun, this| {
                                capture_photo(&mut renderer, request, live, (begun, this))
                            });
                            end_photo_waits(&renderer, waiting_photos.close(), photo_queue::WaitEnded::Aborted);
                        }
                        SceneRequest::GroupPortrait(request, reply) => {
                            let result = catch_unwind(AssertUnwindSafe(|| {
                                let renderer = saved_renderer(&mut renderer)?;
                                let (assets, sims) = gallery.sources(&game, renderer.lots.get_mut(&shown)
                                    .map(|(_, lot, sims)| (lot.character_assets(), sims)))?;
                                let validation = renderer.device.push_error_scope(wgpu::ErrorFilter::Validation);
                                let pixels = sims.group_portrait(request, assets.vfs(), (&renderer.device, &renderer.queue), &renderer.preview);
                                if let Some(error) = pollster::block_on(validation.pop()) {
                                    return Err(error).context("validate group portrait GPU work");
                                }
                                pixels
                            })).unwrap_or_else(|_| Err(anyhow::anyhow!("group portrait renderer panicked")));
                            let _ = reply.send(result);
                        }
                        SceneRequest::PortraitStudio(request, reply) => {
                            let result = catch_unwind(AssertUnwindSafe(|| {
                                let renderer = saved_renderer(&mut renderer)?;
                                let (assets, sims) = gallery.sources(&game, renderer.lots.get_mut(&shown)
                                    .map(|(_, lot, sims)| (lot.character_assets(), sims)))?;
                                let item = sims.studio(request.frame, &request.bytes, request.model.as_ref(), assets, (&renderer.device, &renderer.queue))?;
                                Ok(export_portrait::Bound { devices: renderer.devices, item })
                            })).unwrap_or_else(|_| Err(anyhow::anyhow!("portrait renderer panicked")));
                            let _ = reply.send(result);
                        }
                        SceneRequest::ExportPortrait(request, painted, reply) => {
                            let result = catch_unwind(AssertUnwindSafe(|| {
                                let renderer = saved_renderer(&mut renderer)?;
                                ensure!(painted.devices == renderer.devices, "the portrait was painted on a lost device");
                                let (assets, sims) = gallery.sources(&game, renderer.lots.get_mut(&shown)
                                    .map(|(_, lot, sims)| (lot.character_assets(), sims)))?;
                                let validation = renderer.device.push_error_scope(wgpu::ErrorFilter::Validation);
                                let pixels = sims.export_portrait(request.frame, painted.item, assets.vfs(), (&renderer.device, &renderer.queue), &renderer.preview);
                                if let Some(error) = pollster::block_on(validation.pop()) {
                                    return Err(error).context("validate portrait GPU work");
                                }
                                let mut pixels=pixels?;
                                portrait_filters.apply(&game, request.frame.technique,&mut pixels)?;
                                Ok(pixels)
                            })).unwrap_or_else(|_| Err(anyhow::anyhow!("portrait renderer panicked")));
                            let _ = reply.send(result);
                        }
                        SceneRequest::Portrait(request, reply) => {
                            let result = catch_unwind(AssertUnwindSafe(|| {
                                let renderer = saved_renderer(&mut renderer)?;
                                let validation = renderer.device.push_error_scope(wgpu::ErrorFilter::Validation);
                                let pixels = renderer.portrait(request, shown);
                                if let Some(error) = pollster::block_on(validation.pop()) {
                                    return Err(error).context("validate portrait GPU work");
                                }
                                pixels
                            })).unwrap_or_else(|_| Err(anyhow::anyhow!("portrait renderer panicked")));
                            let _ = reply.send(result);
                        }
                        SceneRequest::Frame(request) => {
                            let window_frame = request.lot_id == home;
                            if let Some(Ok(renderer)) = renderer.as_mut().filter(|_| window_frame) {
                                renderer.advance_loading(&game, &selections, live);
                                if let Some(sources) = live {
                                    let view = view.get_or_insert_with(|| view_lot::View::open(&game, &selections, sources, home));
                                    // A begun photo keeps its lot in the window. Each has
                                    // only a few tries, so the switch is not long in coming.
                                    let seen = if begun_photos.is_empty() {
                                        view.seen(renderer, sources)
                                    } else {
                                        Ok(None)
                                    };
                                    match seen {
                                        Ok(Some(seen)) => shown = view.follow(
                                            renderer,
                                            (seen, shown),
                                            (&worker_details, &kept_lot),
                                            (&game, &selections, live),
                                        ),
                                        Ok(None) => {}
                                        Err(error) => eprintln!("Could not follow the camera to its lot: {error:#}"),
                                    }
                                }
                            }
                            let lot_id = if window_frame { shown } else { request.lot_id };
                            if live.is_some() && window_frame {
                                // Before the window's frame, which then leaves its own
                                // particle view, mosaic and screen coverage as the last.
                                if let Some(Ok(renderer)) = &mut renderer {
                                    renderer.photo_subjects = waiting_photos.subjects();
                                    renderer.photo_subjects.extend(begun_photos.subjects());
                                }
                            }
                            // A begun photo draws its own frame after this one.
                            if let Some(sources) = live.filter(|_| window_frame && begun_photos.is_empty()) {
                                photo_queue::serve_other_lot(
                                    &mut waiting_photos,
                                    &mut kept_lot,
                                    shown,
                                    &mut PhotoLots {
                                        renderer: &mut renderer,
                                        details: &worker_details,
                                        selections: &selections,
                                        game: &game,
                                        sources,
                                    },
                                );
                            }
                            let mut detail_request = None;
                            let result = (|| {
                                let selection = selections
                                    .get(&lot_id)
                                    .context("requested lot does not match the saved world")?;
                                let revision = {
                                    let mut details = worker_details.lock().map_err(|_| {
                                        anyhow::anyhow!("saved lot detail lock poisoned")
                                    })?;
                                    let revision = details
                                        .requested_revision(lot_id)
                                        .context("saved lot detail is not requested")?;
                                    detail_request = details.next_frame(lot_id);
                                    details.start_scan(DetailRequest { lot: lot_id, revision });
                                    revision
                                };
                                let frame = draw_lot(
                                    &mut renderer,
                                    &game,
                                    selection,
                                    live,
                                    live.map(|sources| (sources, request.world_seconds)),
                                    window_frame,
                                )?;
                                worker_details.lock().map_err(|_| {
                                    anyhow::anyhow!("saved lot detail lock poisoned")
                                })?.publish_nodes(
                                    DetailRequest { lot: lot_id, revision },
                                    frame.pending_nodes,
                                );
                                Ok(frame)
                            })();
                            if let Some(detail_request) = detail_request {
                                complete_detail_frame(
                                    &worker_details,
                                    detail_request,
                                    &result,
                                    spatial_readiness,
                                );
                            }
                            let drawn = result.is_ok();
                            let _ = request.reply.send(result);
                            let device = match &mut renderer {
                                Some(Ok(renderer)) => renderer.restore(),
                                _ => Next::Now,
                            };
                            if drawn && device == Next::Later {
                                // The frame has no picture, so no photo was tried in it.
                                continue;
                            }
                            if !drawn || device == Next::Never {
                                // No later frame is promised, and a waiting photo blocks detach.
                                begun_photos.finish(|request, begun, this| {
                                    capture_photo(&mut renderer, request, live, (begun, this))
                                });
                                end_photo_waits(&renderer, waiting_photos.abandon(), photo_queue::WaitEnded::Aborted);
                            } else if live.is_some() && window_frame {
                                let released = waiting_photos.after_frame_at(Instant::now(), shown, photo_queue::Models::Unknown, |subjects| {
                                    photo_subject(&renderer, shown, subjects)
                                });
                                let mut shoot = |request: &_, begun: Option<&_>, this| {
                                    capture_photo(&mut renderer, request, live, (begun, this))
                                };
                                if released.capture.is_empty() {
                                    begun_photos.after_frame(shoot);
                                } else {
                                    // At once, as ever: a subject may leave before the next frame.
                                    for photo in released.capture {
                                        begun_photos.begin(photo, true, &mut shoot);
                                    }
                                }
                                end_photo_waits(&renderer, released.expired, photo_queue::WaitEnded::Expired);
                            }
                        }
                        SceneRequest::Detail(request) => {
                            let current = worker_details
                                .lock()
                                .ok()
                                .and_then(|details| details.requested_revision(request.lot));
                            if left_to_live_frames(view.as_ref(), &worker_details, request, shown) {
                                // It stays pending until such a frame claims it.
                            } else if current == Some(request.revision) {
                                let selection = &selections[&request.lot];
                                let result = if request.lot == shown {
                                    draw_lot(&mut renderer, &game, selection, live, None, false).map(Some)
                                } else {
                                    saved_renderer(&mut renderer).and_then(|renderer| {
                                        renderer.advance_loading(&game, &selections, live);
                                        renderer.draw_other_lot(&game, selection, live, None)
                                    })
                                };
                                match result.transpose() {
                                    Some(result) => complete_detail_frame(
                                        &worker_details,
                                        request,
                                        &result,
                                        spatial_readiness,
                                    ),
                                    // The next poll of the scripts asks again.
                                    None => {
                                        if let Ok(mut details) = worker_details.lock() {
                                            details.finish_frame(request, Status::Pending);
                                        }
                                    }
                                }
                            }
                        }
                        SceneRequest::Nodes(request) => {
                            let Ok(guard) = worker_details.lock() else {
                                break;
                            };
                            if !guard.scan_requested(request) {
                                continue;
                            }
                            // The next interactive frame examines this lot using its real
                            // camera. An offscreen draw would change the requested LOD.
                            if renderer.as_ref().is_some_and(|r| {
                                matches!(r, Ok(renderer) if renderer.window.as_ref().is_some_and(|surface| surface.lot == request.lot))
                            }) {
                                continue;
                            }
                            drop(guard);
                            let selection = &selections[&request.lot];
                            let scan = live.map(|sources| (sources, None));
                            let result = if request.lot == shown {
                                draw_lot(&mut renderer, &game, selection, live, scan, false).map(Some)
                            } else {
                                saved_renderer(&mut renderer).and_then(|renderer| {
                                    renderer.advance_loading(&game, &selections, live);
                                    renderer.draw_other_lot(&game, selection, live, scan)
                                })
                            };
                            if let Ok(mut details) = worker_details.lock() {
                                match result {
                                    // A lot that opens anew has all its nodes to load.
                                    Ok(frame) => details.publish_nodes(
                                        request,
                                        frame.map_or(SIM | OBJECT, |frame| frame.pending_nodes),
                                    ),
                                    Err(error) => {
                                        eprintln!("Could not scan saved lot {:016X}: {error:#}", request.lot);
                                        details.fail_scan(request);
                                    }
                                }
                            }
                        }
                        SceneRequest::Evict(lot) => {
                            // The camera may have asked for the lot since.
                            let unused = !kept_lot.holds(lot)
                                && worker_details.lock().is_ok_and(|details| details.requested_revision(lot).is_none());
                            if let Some(Ok(renderer)) = renderer.as_mut().filter(|_| unused) {
                                renderer.close_lot(lot);
                            }
                        }
                        SceneRequest::Redraw => {
                            if let Some(Ok(renderer)) = &mut renderer {
                                let result = catch_unwind(AssertUnwindSafe(|| renderer.redraw()))
                                    .unwrap_or_else(|_| Err(anyhow::anyhow!("saved scene redraw panicked")));
                                // A failed redraw leaves the last step's image; the next
                                // step's frame reports any persistent renderer failure.
                                if let Err(error) = result {
                                    if !std::mem::replace(&mut renderer.redraw_failed, true) {
                                        let _ = writeln!(io::stderr().lock(), "Saved scene redraw failed: {error:#}");
                                    }
                                }
                            }
                        }
                    }
                }
            })
            .context("start the saved-lot render worker")?;
        Ok(Self {
            requests: Some(SceneRequests { sender, details }),
            thread: Some(worker),
        })
    }
}

impl Drop for SavedSceneWorker {
    fn drop(&mut self) {
        self.requests.take();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn request_frame(
    requests: &SceneRequests,
    lot_id: u64,
    world_seconds: Option<f32>,
) -> Result<CompletedSavedFrame> {
    let (reply, frame) = mpsc::channel();
    requests
        .sender
        .send(SceneRequest::Frame(FrameRequest {
            lot_id,
            world_seconds,
            reply,
        }))
        .context("submit a saved-lot render request")?;
    frame
        .recv()
        .context("receive the completed saved-lot frame")?
}

fn pending_nodes(status: &LotFrameStatus, sim_building: bool) -> u32 {
    let sims = if sim_building { SIM } else { 0 };
    let objects = if status.object_nodes_pending {
        OBJECT
    } else {
        0
    };
    sims | objects
}

/// Gives a claimed lot back when the next live frame draws it anyway, with the
/// live state that this request does not have.
fn left_to_live_frames(
    view: Option<&view_lot::View>,
    details: &Mutex<LotDetails>,
    request: DetailRequest,
    shown: u64,
) -> bool {
    let left = view.is_some_and(|view| view.draws(request.lot, shown));
    if left {
        if let Ok(mut details) = details.lock() {
            details.finish_frame(request, Status::Pending);
        }
    }
    left
}

fn complete_detail_frame(
    details: &Mutex<LotDetails>,
    request: DetailRequest,
    result: &Result<CompletedSavedFrame>,
    spatial_readiness: LotSpatialReadiness,
) {
    let outcome = match result {
        Ok(frame) => {
            let spatial_updates = match spatial_readiness(request.lot) {
                value if value == Status::Complete as i32 => Status::Complete,
                value if value == Status::Pending as i32 => Status::Pending,
                value if value == Status::Failed as i32 => Status::Failed,
                _ => Status::Unknown,
            };
            let components = Components {
                spatial_updates,
                wall_geometry: frame.wall_geometry,
                room_lighting: frame.room_lighting,
            };
            let outcome = components.status();
            if matches!(outcome, Status::Unknown | Status::Failed) {
                let _ = writeln!(
                    io::stderr().lock(),
                    "Saved lot {:016X} detail: {outcome:?} {components:?}",
                    frame.lot_id,
                );
            }
            let walls = frame.status.issues.iter();
            let walls = walls.filter(|text| text.contains(" wall") && !text.contains("identified"));
            let walls: Vec<_> = walls.collect();
            if !walls.is_empty() {
                oh_vfs::log_once(format!(
                    "Saved lot {:016X} walls that differ from the original: {walls:?}",
                    frame.lot_id
                ));
            }
            outcome
        }
        Err(error) => {
            let _ = writeln!(
                io::stderr().lock(),
                "Saved lot {:016X} detail load failed: {error:#}",
                request.lot
            );
            Status::Failed
        }
    };
    if let Ok(mut details) = details.lock() {
        details.finish_frame(request, outcome);
    }
}

fn draw_lot(
    renderer: &mut Option<std::result::Result<SavedSceneRenderer, String>>,
    game: &Path,
    selection: &SavedLotSelection,
    sources: Option<LiveSceneSources>,
    live: Option<(LiveSceneSources, Option<f32>)>,
    // Whether the HUD gets its portrait models with this frame.
    portraits: bool,
) -> Result<CompletedSavedFrame> {
    // The step that asked for this frame must not notice a device loss.
    let result = catch_unwind(AssertUnwindSafe(|| {
        device::draw_past_losses(
            saved_renderer(renderer)?,
            |renderer| {
                renderer.open_now(game, selection, sources)?;
                if live.is_some() {
                    renderer.rest_sims(selection.key.instance);
                }
                let frame = renderer.draw(game, selection, live)?;
                if let Some(sources) = sources.filter(|_| portraits) {
                    renderer.publish_portraits(sources, selection.key.instance)?;
                }
                Ok(frame)
            },
            |renderer| {
                let seconds = live.and_then(|(_, seconds)| seconds);
                Ok(renderer.undrawn_frame(selection.key.instance, seconds))
            },
        )
    }));
    result.unwrap_or_else(|_| {
        *renderer = Some(Err("saved scene renderer panicked".into()));
        Err(anyhow::anyhow!("saved scene renderer panicked"))
    })
}

/// Runs `draw` so that a panic in it costs no more than `forget` drops.
fn draw_or_forget<S, R>(
    scene: &mut S,
    draw: impl FnOnce(&mut S) -> Result<R>,
    forget: impl FnOnce(&mut S),
) -> Result<R> {
    catch_unwind(AssertUnwindSafe(|| draw(scene))).unwrap_or_else(|_| {
        forget(scene);
        Err(anyhow::anyhow!("the lot renderer panicked"))
    })
}

/// Whether the opened renderer holds a model of any photo subject.
fn has_photo_subject(
    renderer: &Option<std::result::Result<SavedSceneRenderer, String>>,
    lot: u64,
    subjects: &[u64],
) -> bool {
    matches!(renderer, Some(Ok(renderer)) if renderer.has_photo_subject(lot, subjects))
}

fn photo_subject(
    renderer: &Option<std::result::Result<SavedSceneRenderer, String>>,
    lot: u64,
    subjects: &[u64],
) -> photo_queue::Arrival {
    match renderer {
        Some(Ok(renderer)) => renderer.photo_subject(lot, subjects),
        _ => photo_queue::Arrival::Absent,
    }
}

fn absent_photo_subjects(
    renderer: &Option<std::result::Result<SavedSceneRenderer, String>>,
    request: &photo_queue::Request,
) -> String {
    match renderer {
        Some(Ok(renderer)) => renderer.absent_photo_subjects(request.lot, &request.subjects),
        _ => "no open renderer".to_owned(),
    }
}

/// Answers photos that left the wait without a capture, naming why each
/// subject could not be framed.
fn end_photo_waits(
    renderer: &Option<std::result::Result<SavedSceneRenderer, String>>,
    photos: Vec<(photo_queue::Request, Sender<Result<Vec<u8>>>)>,
    ended: photo_queue::WaitEnded,
) {
    for (request, reply) in photos {
        let absent = absent_photo_subjects(renderer, &request);
        let _ = reply.send(Err(anyhow::Error::new(ended).context(absent)));
    }
}

/// What the last frame of a lot lacks for a photo.
fn photo_models(unlit: bool, pending_nodes: u32, status: &LotFrameStatus) -> photo_queue::Models {
    if unlit {
        photo_queue::Models::Unlit
    } else if pending_nodes != 0 || status.pending_resources != 0 {
        photo_queue::Models::Loading
    } else if status.waiting_for_memory != 0 || status.loading != 0 {
        // A load that the memory has just refused still counts as loading here.
        photo_queue::Models::Waiting
    } else {
        photo_queue::Models::Settled
    }
}

/// Lots drawn off screen for memory photos only.
struct PhotoLots<'a> {
    renderer: &'a mut Option<std::result::Result<SavedSceneRenderer, String>>,
    details: &'a Mutex<LotDetails>,
    selections: &'a BTreeMap<u64, SavedLotSelection>,
    game: &'a Path,
    sources: LiveSceneSources,
}

impl PhotoLots<'_> {
    fn requested(&self, lot: u64) -> Option<u64> {
        self.details.lock().ok()?.requested_revision(lot)
    }
}

impl photo_queue::OtherLot for PhotoLots<'_> {
    fn draw(&mut self, lot: u64) -> Result<photo_queue::Models> {
        let selection = self.selections.get(&lot).context("unknown photo lot")?;
        let renderer = saved_renderer(self.renderer)?;
        let live = Some((self.sources, None));
        let frame = renderer.draw_other_lot(self.game, selection, Some(self.sources), live)?;
        let Some(frame) = frame else {
            return Ok(photo_queue::Models::Opening);
        };
        let light = renderer
            .lots
            .get(&lot)
            .map(|(_, lot, _)| lot.lot_lighting_readiness());
        let unlit = light == Some(Status::Pending);
        Ok(photo_models(unlit, frame.pending_nodes, &frame.status))
    }

    fn subject(&self, lot: u64, subjects: &[u64]) -> photo_queue::Arrival {
        photo_subject(self.renderer, lot, subjects)
    }

    fn capture(&mut self, request: &photo_queue::Request) -> Result<Vec<u8>> {
        let last = (None, photo_queue::Try::Last);
        capture_photo(self.renderer, request, Some(self.sources), last)?.taken()
    }

    fn absent(&self, request: &photo_queue::Request) -> String {
        absent_photo_subjects(self.renderer, request)
    }

    fn close(&mut self, lot: u64) {
        // The scripts evict a lot they asked for, unless its detail failed.
        let failed = |details: &LotDetails| details.status(lot, 0) == Status::Failed;
        let failed = self.details.lock().is_ok_and(|details| failed(&details));
        if failed || self.requested(lot).is_none() {
            if let Some(Ok(renderer)) = self.renderer {
                renderer.close_lot(lot);
            }
        }
    }
}

fn capture_photo(
    renderer: &mut Option<std::result::Result<SavedSceneRenderer, String>>,
    request: &photo_queue::Request,
    live: Option<LiveSceneSources>,
    tried: (Option<&photo::Unfinished>, photo_queue::Try),
) -> Result<photo_queue::Shot<photo::Unfinished>> {
    catch_unwind(AssertUnwindSafe(|| {
        saved_renderer(renderer)?.capture_photo(
            request.lot,
            request.style,
            &request.subjects,
            live.map(|source| source.photo_trace),
            tried,
        )
    }))
    .unwrap_or_else(|_| Err(anyhow::anyhow!("photo renderer panicked")))
}

fn saved_renderer(
    renderer: &mut Option<std::result::Result<SavedSceneRenderer, String>>,
) -> Result<&mut SavedSceneRenderer> {
    renderer
        .get_or_insert_with(|| SavedSceneRenderer::open().map_err(|error| format!("{error:#}")))
        .as_mut()
        .map_err(|error| anyhow::anyhow!("{error}"))
}

/// Whether the saved graphics options draw the active lot's objects with
/// their most detailed LOD. Without options the game's distance ranges apply.
fn active_lot_high_lod(game: &Path) -> Result<bool> {
    use oh_assets::camera_profile::{active_lot_objects_high_lod, device_defaults, saved_options};
    let options = saved_options().unwrap_or_default();
    Ok(active_lot_objects_high_lod(game, &options, &device_defaults())?.unwrap_or(false))
}

/// The light of a frame. `shadows` is the option of the running game.
fn frame_light(shadows: Option<bool>) -> SceneLight {
    let light = SceneLight::default();
    SceneLight {
        shadows: shadows.unwrap_or(light.shadows),
        ..light
    }
}

/// The step of edge smoothing after a frame that asks for `live`, and whether
/// the frame is drawn with it. Only a timed frame is shown to the player; one
/// without the running game does not know the option and keeps `chosen`.
fn frame_smoothing<S>(
    live: Option<(S, Option<f32>)>,
    chosen: u32,
    option: impl FnOnce(S) -> u32,
) -> (u32, bool) {
    let shown = matches!(live, Some((_, Some(_))));
    (live.map_or(chosen, |(sources, _)| option(sources)), shown)
}

/// The live state that a lot is opened from. Finishes and object recipes
/// share the asset server of their lot, so a change rebinds them together,
/// leaving other lots and their caches untouched.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct LotState {
    /// See `World_RebuildLotCompositorsImpl`.
    compositors: u64,
    /// Generation of the exterior, see [`OpenLot::shell_revision`].
    shell: u64,
}

impl LotState {
    fn read(sources: Option<LiveSceneSources>, lot: u64) -> Result<Self> {
        let Some(sources) = sources else {
            return Ok(Self::default());
        };
        Ok(Self {
            compositors: (sources.compositor_revision)(lot),
            shell: weather::read(sources.weather, lot)?
                .environment
                .shell_revision,
        })
    }
}

struct SavedSceneRenderer {
    /// Opens the lots that the window does not show. First, so that a load
    /// ends before the device goes.
    loader: lot_loader::Loader<LotState, OpenLot>,
    /// Rebuilds the open lots that the player edits.
    rebuilds: lot_rebuild::Rebuilds,
    /// Prepares the sharp land where the camera is away from the lot.
    land: land::Land,
    instance: wgpu::Instance,
    adapter: wgpu::Adapter,
    window: Option<window::Surface>,
    device: wgpu::Device,
    queue: wgpu::Queue,
    loss: device::DeviceLoss,
    retry: Retry,
    /// Devices built after a loss. Caches outside this struct follow it.
    devices: u32,
    preview: Arc<PreviewRenderer>,
    renderer: SceneRenderer,
    screen_effect: Option<Result<screen_effect::ScreenEffect, String>>,
    target: RenderTarget,
    detail_target: Option<RenderTarget>,
    object_budget: u64,
    /// Composes the colors of the Sims on all lots within one budget.
    sim_colors: Arc<Compositor>,
    /// The unreadable design images that the log has named.
    bad_images: BTreeSet<oh_dbpf::Tgi>,
    /// The lot is only being made ready: it loads, but draws no picture.
    unseen: bool,
    lots: BTreeMap<u64, (LotState, OpenLot, sims::Scene)>,
    /// The installed `ForceActiveLotObjectsToHighLOD` choice, read once.
    active_lot_high_lod: Option<bool>,
    particles: particles::SceneParticles,
    portraits: Elsewhere,
    /// The Sims that the waiting memory photos are of.
    photo_subjects: Vec<u64>,
    frames: u64,
    /// The pending nodes, walls and lighting of the last drawn active lot.
    last_answer: Option<(u64, u32, Status, Status)>,
    /// What the last live window frame drew, for camera-only redraws.
    last_view: Option<LastView>,
    /// The step of edge smoothing that the player chose and the one in effect.
    smoothing: [u32; 2],
    /// A redraw failure was reported; cleared by the next live frame.
    redraw_failed: bool,
}

/// The inputs of the last live window frame that came from native state.
#[derive(Clone, Copy)]
struct LastView {
    lot: u64,
    door_rule: u64,
    camera: Option<SavedCameraScene>,
    live_view: Option<LiveViewV1>,
    roofs: RoofVisibility,
    light: SceneLight,
    settings: oh_scriptcore::ui_frame::SceneSettingsV1,
}

impl Rebuild for SavedSceneRenderer {
    fn loss(&self) -> &device::DeviceLoss {
        &self.loss
    }

    fn retry(&mut self) -> &mut Retry {
        &mut self.retry
    }

    /// The next frame that needs a lot uploads it anew.
    fn reopen(&mut self) -> Result<()> {
        // Closing a lot waits for its decoders, and a step may wait for us.
        for lot in self.lots.keys().copied().collect::<Vec<_>>() {
            self.close_lot(lot);
        }
        let started = Instant::now();
        let driver = device::driver_state(&self.device);
        let new = Self::open().with_context(|| format!("driver={driver}"))?;
        let old = std::mem::replace(self, new);
        self.window = old.window;
        self.retry = old.retry;
        self.last_answer = old.last_answer;
        self.devices = old.devices + 1;
        self.object_budget = device::object_budget(&self.adapter, true);
        let budget = device::sim_budget(&self.adapter, true);
        self.sim_colors = Arc::new(Compositor::new(&self.device, budget));
        self.bad_images = old.bad_images;
        self.portraits = Elsewhere::sharing(&self.device, &self.sim_colors)?;
        // It waits for the model that it is preparing.
        lot_loader::discard(old.portraits);
        self.active_lot_high_lod = old.active_lot_high_lod;
        self.frames = old.frames;
        self.last_view = old.last_view;
        self.choose_smoothing(old.smoothing[0]);
        sims::tcc::forget();
        recording::forget();
        eprintln!(
            "LIVE_WINDOW_DEVICE_RESTORED devices={} driver={driver} elapsed_ms={}",
            self.devices,
            started.elapsed().as_millis()
        );
        Ok(())
    }
}

/// Tells which models the portraits need not load. The shown lot also answers
/// for those it is preparing. Another lot may get no frame that takes them.
fn held_for_portraits(
    lots: &BTreeMap<u64, (LotState, OpenLot, sims::Scene)>,
    shown: u64,
) -> impl Fn(u32, u64) -> bool + '_ {
    move |handle, guid| {
        lots.iter().any(|(&lot, (.., sims))| {
            sims.holds(handle, guid) || (lot == shown && sims.prepares(handle, guid))
        })
    }
}

impl SavedSceneRenderer {
    /// Takes the step of edge smoothing for the frames from now on.
    fn choose_smoothing(&mut self, wanted: u32) {
        if self.smoothing[0] == wanted {
            return;
        }
        let taken = supported_samples(&self.adapter, wanted);
        if taken < wanted {
            eprintln!("EDGE_SMOOTHING wanted={wanted} taken={taken}: the adapter has no such step");
        }
        if taken == 1 {
            self.renderer.free_samples();
        }
        self.smoothing = [wanted, taken];
    }

    fn open() -> Result<Self> {
        let mut descriptor = wgpu::InstanceDescriptor::new_without_display_handle();
        // `WGPU_BACKEND=dx12` tries another driver path without a new build.
        descriptor.backends = wgpu::Backends::from_env().unwrap_or(wgpu::Backends::PRIMARY);
        let instance = wgpu::Instance::new(descriptor);
        let adapter = pollster::block_on(instance.request_adapter(&Default::default()))
            .context("find an offscreen wgpu adapter")?;
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            // Without the second one only four samples per pixel are allowed.
            required_features: adapter.features()
                & (wgpu::Features::TEXTURE_COMPRESSION_BC
                    | wgpu::Features::TEXTURE_ADAPTER_SPECIFIC_FORMAT_FEATURES),
            ..Default::default()
        }))
        .context("open the renderer's GPU device")?;
        let loss = device::DeviceLoss::watch(&device, &adapter.get_info());
        let object_budget = device::object_budget(&adapter, false);
        let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let preview = Arc::new(PreviewRenderer::new(&device, &queue));
        let renderer = SceneRenderer::new(&device, &preview, CascadeSettings::default())?;
        let target = RenderTarget::new(&device, FRAME_SIZE);
        let sim_budget = device::sim_budget(&adapter, false);
        let sim_colors = Arc::new(Compositor::new(&device, sim_budget));
        let portraits = Elsewhere::sharing(&device, &sim_colors)?;
        finish_gpu_work(&device, validation)?;
        Ok(Self {
            loader: Default::default(),
            rebuilds: Default::default(),
            land: Default::default(),
            instance,
            adapter,
            window: None,
            device,
            queue,
            loss,
            retry: Default::default(),
            last_answer: None,
            devices: 0,
            preview,
            renderer,
            object_budget,
            sim_colors,
            bad_images: BTreeSet::new(),
            screen_effect: None,
            target,
            detail_target: None,
            unseen: false,
            lots: BTreeMap::new(),
            active_lot_high_lod: None,
            particles: Default::default(),
            portraits,
            photo_subjects: Vec::new(),
            frames: 0,
            last_view: None,
            smoothing: [0, 1],
            redraw_failed: false,
        })
    }

    /// Answers a step while there is no device to draw with: the simulation
    /// goes on, and the scripts see the lot as the last drawn frame left it.
    fn undrawn_frame(&mut self, lot: u64, seconds: Option<f32>) -> CompletedSavedFrame {
        let (_, pending_nodes, wall_geometry, room_lighting) = self
            .last_answer
            .filter(|(drawn, ..)| *drawn == lot)
            .unwrap_or((lot, SIM | OBJECT, Status::Pending, Status::Pending));
        self.frames += 1;
        if seconds.is_some() {
            UNDRAWN_FRAMES.fetch_add(1, Ordering::Relaxed);
        }
        let frame = CompletedSavedFrame {
            number: self.frames,
            lot_id: lot,
            status: LotFrameStatus::default(),
            pending_nodes,
            wall_geometry,
            room_lighting,
        };
        if let Some(window) = self.window.as_ref().filter(|window| window.lot == lot) {
            window.lock().completed_seconds = seconds;
        }
        frame
    }

    /// The work that opens a lot on any thread, from the edits made so far.
    fn opening(
        &self,
        game: &Path,
        selection: &SavedLotSelection,
        sources: Option<LiveSceneSources>,
    ) -> Result<lot_loader::Job<OpenLot>> {
        let path = selection
            .world
            .to_str()
            .context("saved world path is not Unicode")?;
        let preset = format!("world:{path}#{}", selection.key);
        let edits = match sources {
            Some(sources) => lot_edits::read(sources.lot_edits, selection.key.instance)?,
            None => Vec::new(),
        };
        let game = game.to_path_buf();
        let (device, queue) = (self.device.clone(), self.queue.clone());
        let preview = Arc::clone(&self.preview);
        let object_budget = self.object_budget;
        Ok(Box::new(move |stop| {
            // Error scopes belong to a thread, so the errors of a load reach
            // no frame. There is no wait for the GPU, which would hold up the
            // frames that other threads submit.
            let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
            let lot = open_lot_until(
                &preset,
                (&[], edits),
                (Some(&game), None),
                0,
                ASSET_BUDGET,
                (&device, &queue),
                &preview,
                (stop, &|| Box::new(surface_setup::work())),
            );
            if let Some(error) = pollster::block_on(validation.pop()) {
                return Err(error).context("validate the GPU work of the opened lot");
            }
            let mut lot = lot.context("open the requested saved lot")?;
            lot.set_object_gpu_budget(object_budget);
            Ok(lot)
        }))
    }

    /// Opens the window's lot on this thread: there is no frame without it.
    /// An open lot that was edited keeps its picture until the new one is ready.
    fn open_now(
        &mut self,
        game: &Path,
        selection: &SavedLotSelection,
        sources: Option<LiveSceneSources>,
    ) -> Result<()> {
        let lot_id = selection.key.instance;
        let state = LotState::read(sources, lot_id)?;
        if self.lots.contains_key(&lot_id) {
            return self.follow_edit(lot_id, state, sources);
        }
        let job = self.opening(game, selection, sources)?;
        let lot = surface_setup::rest(|| job(&AtomicBool::new(false)))?;
        let sims = sims::Scene::sharing(&self.device, &self.sim_colors)?;
        self.lots.insert(lot_id, (state, lot, sims));
        // The options may have been saved since the last lot opened.
        self.active_lot_high_lod = None;
        Ok(())
    }

    /// Takes a lot that finished loading and starts the next load.
    fn advance_loading(
        &mut self,
        game: &Path,
        selections: &BTreeMap<u64, SavedLotSelection>,
        sources: Option<LiveSceneSources>,
    ) {
        let mut loader = std::mem::take(&mut self.loader);
        let opened = loader.advance(|lot, _| {
            let selection = selections.get(&lot).context("unknown lot to load")?;
            self.opening(game, selection, sources)
        });
        self.loader = loader;
        if let Some((lot_id, state, mut lot)) = opened {
            self.rebuilds.opened(lot_id);
            let shown = self.window.as_ref().is_some_and(|w| w.lot == lot_id);
            lot.set_watched(shown);
            let sims =
                sims::Scene::sharing(&self.device, &self.sim_colors).unwrap_or_else(|error| {
                    eprintln!("Sims of lot {lot_id:016X}: {error:#}");
                    Default::default()
                });
            if let Some((_, old, sims)) = self.lots.insert(lot_id, (state, lot, sims)) {
                lot_loader::discard((old, sims));
            }
            self.active_lot_high_lod = None;
        }
        self.follow_land();
    }

    /// Draws a lot that the window does not show, or asks the loader for it
    /// and returns nothing. A panic costs this lot only: neither the window's
    /// lot nor the renderer depends on it.
    fn draw_other_lot(
        &mut self,
        game: &Path,
        selection: &SavedLotSelection,
        sources: Option<LiveSceneSources>,
        live: Option<(LiveSceneSources, Option<f32>)>,
    ) -> Result<Option<CompletedSavedFrame>> {
        let lot_id = selection.key.instance;
        let frame = draw_or_forget(
            self,
            |renderer| {
                let state = LotState::read(sources, lot_id)?;
                let open = renderer.lots.get(&lot_id);
                if !open.is_some_and(|(opened, ..)| *opened == state) {
                    // A load that failed with its device starts again on the next one.
                    if !renderer.loss.is_lost() {
                        renderer.loader.want(lot_id, state)?;
                    }
                    return Ok(None);
                }
                renderer.draw(game, selection, live).map(Some)
            },
            |renderer| renderer.close_lot(lot_id),
        );
        // The next request opens the lot on a new device.
        if self.loss.is_lost() {
            return Ok(None);
        }
        frame
    }

    /// Tells the HUD which models it can take portraits of and loads those that
    /// no open lot holds. A Sim without one keeps its placeholder.
    fn publish_portraits(&mut self, sources: LiveSceneSources, shown: u64) -> Result<()> {
        let Some(window) = &self.window else {
            return Ok(());
        };
        let mut viewport = window.lock();
        let window::Viewport {
            portrait_subjects: subjects,
            portrait_models: models,
            ..
        } = &mut *viewport;
        let (_, lot, sims) = self.lots.get(&shown).context("missing the shown lot")?;
        sims.publish_models(models);
        let open = held_for_portraits(&self.lots, shown);
        let loaded = self.portraits.refresh(
            subjects,
            // SAFETY: Mono keeps the DLL loaded, the call borrows the list.
            move |sims, context| unsafe {
                (sources.portrait_sims)(
                    sims.as_ptr(),
                    sims.len(),
                    Some(sims::need_model),
                    Some(sims::accept),
                    context,
                )
            },
            open,
            lot.character_assets(),
            (&self.device, &self.queue),
            &self.preview,
        );
        let error = loaded.err().map(|error| format!("{error:#}"));
        if self.portraits.error != error {
            if let Some(error) = &error {
                eprintln!("Portrait models: {error}");
            }
            self.portraits.error = error;
        }
        self.portraits
            .publish(self.lots.values().map(|(.., sims)| sims), models);
        Ok(())
    }

    /// Renders a portrait from the model on whichever lot holds it.
    fn portrait(&mut self, request: sims::portrait::Request, shown: u64) -> Result<Vec<u8>> {
        let gpu = (&self.device, &self.queue);
        let model = request.model();
        let holder = self
            .lots
            .values_mut()
            .find(|(.., sims)| sims.holds(model.handle, model.guid));
        if let Some((_, lot, sims)) = holder {
            return sims.portrait(request, lot, gpu, &self.preview);
        }
        let (_, lot, _) = self.lots.get(&shown).context("missing the shown lot")?;
        self.portraits
            .portrait(request, lot.asset_vfs(), gpu, &self.preview)
    }

    fn close_lot(&mut self, lot: u64) {
        self.loader.withdraw(lot);
        self.rebuilds.withdraw(lot);
        self.land.withdraw(lot);
        if let Some((_, lot, sims)) = self.lots.remove(&lot) {
            lot_loader::discard((lot, sims));
        }
    }

    /// Lets the Sims of all other lots give way to those of the shown one. A
    /// lot drawn aside, for a photo or a request of the scripts, must not ask
    /// for this: the shown lot would lose its detail.
    fn rest_sims(&mut self, shown: u64) {
        let gpu = (&self.device, &self.queue);
        for (_, (_, lot, sims)) in self.lots.iter_mut().filter(|(&id, _)| id != shown) {
            sims.rest(lot, gpu, &self.preview);
        }
    }

    /// Draws an open lot.
    fn draw(
        &mut self,
        game: &Path,
        selection: &SavedLotSelection,
        live: Option<(LiveSceneSources, Option<f32>)>,
    ) -> Result<CompletedSavedFrame> {
        let lot_id = selection.key.instance;
        let weather = live
            .map(|(sources, _)| weather::read(sources.weather, lot_id))
            .transpose()?
            .unwrap_or_default();
        let environment = weather.environment;
        let scene_visible = live.map_or(true, |(sources, _)| (sources.scene_draw)() != 0);
        let mut settings = live
            .map(|(sources, _)| (sources.scene_settings)())
            .unwrap_or_default();
        if self.unseen {
            settings.no_render = 1;
        }
        let focus = match live {
            Some((sources, _)) => sources.lot_focus()?,
            None => None,
        };
        let focused_houseboat = focus
            .and_then(|state| self.lots.get(&state.focus))
            .map(|(_, lot, _)| lot.houseboat);
        if live.is_some() {
            for (_, (_, lot, _)) in self.lots.iter_mut().filter(|(&id, _)| id != lot_id) {
                lot.release_rain();
            }
        }
        // The player can change the option during the game.
        let (smoothing, smoothed) =
            frame_smoothing(live, self.smoothing[0], |sources| (sources.scene_samples)());
        self.choose_smoothing(smoothing);
        let (opened, lot, sims) = self
            .lots
            .get_mut(&lot_id)
            .context("requested saved lot is unavailable")?;
        let mut created = live
            .map(|(sources, _)| created_models::read(sources.created_models, lot_id))
            .transpose()?
            .unwrap_or_default();
        let mut poses = match live {
            Some((sources, Some(seconds))) => clocks::read(sources.clocks, lot_id, seconds)?,
            _ => Vec::new(),
        };
        if let Some((sources, _)) = live {
            clocks::positions(sources.positions, lot_id, &mut poses)?;
        }
        lot.set_clock_poses(&poses);
        lot.set_weather(weather);
        lot.set_focus_visibility(
            environment.force_visibility != 0
                || focus.map_or(true, |state| {
                    state.visible(lot_id, lot.houseboat, focused_houseboat)
                }),
        );
        let high_lod = live.is_some()
            && focus.is_some_and(|state| state.active == lot_id)
            && *self.active_lot_high_lod.get_or_insert_with(|| {
                active_lot_high_lod(game).unwrap_or_else(|error| {
                    eprintln!("Could not select the active lot object detail: {error:#}");
                    false
                })
            });
        lot.set_force_high_lod(high_lod);
        if let Some((sources, _)) = live {
            let detail = (sources.scene_detail)();
            lot.set_scene_detail(
                detail.shadow_map,
                detail.tree_quality,
                detail.post_process != 0,
            );
            lot.set_dark_lot((sources.dark_lot)(lot_id) != 0);
            // Until an edit is rebuilt the live surfaces belong to other walls.
            if *opened == LotState::read(Some(sources), lot_id)? {
                sources.refresh_structure(
                    lot,
                    lot_id,
                    (&self.device, &self.queue, &self.preview),
                )?;
            }
        }
        let scripted = match live {
            Some((sources, Some(_))) => sources.applied_camera()?,
            _ => None,
        };
        let frame = scripted.map(|scene| scene.view);
        let cas = frame.is_some_and(|frame| frame.cas != 0);
        if cas {
            lot.set_focus_visibility(true);
        }
        // The player can change the option while the scene is shown.
        lot.set_reflections(live.is_some_and(|(sources, _)| (sources.mirror_reflections)() != 0));
        let mut viewport = self
            .window
            .as_ref()
            .filter(|window| window.lot == lot_id && matches!(live, Some((_, Some(_)))))
            .map(window::Surface::lock);
        if let Some(viewport) = &mut viewport {
            viewport.move_to(&self.device, &self.loss);
        }
        let pick = match live {
            Some((sources, _))
                if scene_visible
                    && viewport
                        .as_deref()
                        .is_some_and(window::Viewport::interactive) =>
            {
                sources.pick.request()?
            }
            _ => None,
        };
        let validation = self.device.push_error_scope(wgpu::ErrorFilter::Validation);
        sims.pool_surface = live.map(|(sources, _)| sources.pool_surface);
        sims.photographed.clone_from(&self.photo_subjects);
        sims.urgent.clear();
        if let Some(viewport) = &viewport {
            sims.urgent.extend(&viewport.portrait_subjects);
        }
        sims.prepare(
            live.map(|(sources, _)| sources.sims),
            lot_id,
            lot,
            (&self.device, &self.queue),
            &self.preview,
            viewport.as_deref().and_then(|viewport| viewport.followed),
        )?;
        if let (Some(viewport), Some((sources, _))) = (&mut viewport, live) {
            viewport.heads = sims.prepare_heads(
                sources.heads,
                lot.asset_vfs(),
                (&self.device, &self.queue),
                &self.preview,
            )?;
        }
        let mut slots = live
            .map(|(sources, _)| created_models::read_slots(sources.slot_models, lot_id))
            .transpose()?
            .unwrap_or_default();
        slots.retain(|slot| sims.particle_anchors.contains_key(&slot.actor));
        lot.set_slot_models(&self.device, &self.preview, &slots, &mut created)?;
        lot.set_created_models(&self.device, &created)?;
        if let Some((sources, _)) = live {
            media::publish(sources.media, lot, &created)?;
        }
        lot.set_tool_model(live.map_or(0, |(sources, _)| (sources.tool_model)()));
        lot.set_build_mode(live.is_some_and(|(sources, _)| (sources.build_mode)() != 0));
        // Only the window asks about doors. Other views leave them as they are.
        let doors = (self.window.as_ref())
            .filter(|_| viewport.is_some())
            .zip(live)
            .map(|(window, (sources, _))| {
                window
                    .doors
                    .connect((sources.door_rule, sources.door_stays));
                (&window.doors, (sources.door_rule)(lot_id))
            });
        let answers = doors.map(|(doors, rule)| doors.take_answers(lot_id, rule));
        lot.set_live_doors(
            doors.map(|(_, rule)| rule),
            answers.as_deref().unwrap_or_default(),
        );
        let (bound, overlays, faded, geometry, states) = live
            .map(|(sources, _)| sources.materials.snapshot(lot.material_owners(), &created))
            .transpose()?
            .unwrap_or_default();
        let bad_images = &mut self.bad_images;
        lot.set_design_images(&bound, |key| {
            let image = live.map(|(sources, _)| sources.materials.design_image(key));
            Ok(image.and_then(|image| materials::readable(bad_images, key, image)))
        })?;
        lot.set_object_materials(&bound);
        lot.set_object_overlays(&overlays);
        let suppressed = live
            .map(|(sources, _)| sources.materials.suppressed(lot.material_owners()))
            .transpose()?
            .unwrap_or_default();
        lot.set_suppressed_models(&suppressed);
        lot.set_faded_models(&faded);
        lot.set_geometry_states(&geometry);
        lot.set_material_states(&states);
        if let Some((sources, _)) = live {
            let lights = created_models::read_lights(sources.lot_lights, lot_id)?;
            if let Some(rooms) = lot.set_lights(&lights) {
                eprintln!("ROOM_LIGHTS lights={} rooms={rooms}", lights.len());
            }
            let mut town = created_models::read_lights(sources.lot_lights, 0)?;
            let others = created_models::read_lights(sources.ground_lights, lot_id)?;
            lot.set_ground_lights(&[&town[..], &others].concat());
            town.extend(created_models::read_lights(sources.near_lights, lot_id)?);
            if let Some(shining) = lot.set_town_lights(&town) {
                eprintln!("TOWN_LIGHTS lamps={} lights={shining}", town.len());
            }
        }
        let jet_rate = |guid| {
            let jet = live.map_or_else(Default::default, |(sources, _)| {
                (sources.particle_jet)(guid)
            });
            (jet.seconds, (jet.enabled != 0).then_some(jet.control))
        };
        lot.refresh_floor_marks(
            live.map(|(sources, _)| floor_marks::read(sources.floor_marks, lot_id))
                .transpose()?
                .unwrap_or_default(),
        )?;
        let has_ui = viewport.is_some();
        let applied = scripted;
        let mut live_view = None;
        let (target, camera, view, cut) = if let Some(viewport) = &mut viewport {
            live_view = match live {
                Some((sources, _)) => sources.live_view()?.filter(|view| view.lot == lot_id),
                None => None,
            };
            viewport.prepare(lot, scripted, live_view, true)?
        } else {
            let camera = match frame {
                Some(frame) if cas => window::cas_camera(lot, frame, self.target.size)?,
                Some(frame) => lot
                    .view_from_world_lens(
                        frame.optics.pose.eye,
                        frame.optics.pose.target,
                        self.target.size,
                        frame.optics.lens(),
                    )?
                    .with_projection_offset(frame.optics.projection_offset)?,
                None => lot.start.view(self.target.size)?,
            };
            // Untimed detail scans must not overwrite the last displayed
            // offscreen texture while a scripted image request is pending.
            let target = if self.unseen || matches!(live, Some((_, Some(_)))) {
                &self.target
            } else {
                &*self
                    .detail_target
                    .get_or_insert_with(|| RenderTarget::new(&self.device, FRAME_SIZE))
            };
            (target, camera, BuildingView::Exterior, false)
        };
        let camera = if cas {
            lot.studio_camera(camera)?
        } else {
            lot.weather_camera(camera)?
        };
        sims.see(&camera, lot);
        let view = lot.weather_view(view);
        let wall_focus = live.filter(|_| cut).and_then(|(sources, _)| {
            cutaway_point(
                view,
                lot_id,
                |level| lot.level_id(level),
                sources.wall_focus,
            )
        });
        lot.set_wall_cutaway_focus(wall_focus);
        // The player can change the option during the game.
        let mut light = frame_light(live.map(|(sources, _)| (sources.scene_shadows)() != 0));
        if let Some(toward) = lot.toward_light().filter(|_| !cas) {
            light.toward_light = toward;
        }
        let particle_pass = match live.filter(|_| !cas) {
            Some((sources, _world_seconds)) => self.particles.prepare(
                sources.particles,
                lot_id,
                (lot, sims),
                &camera,
                light,
                (&self.device, &self.queue, &self.preview),
            )?,
            None => None,
        };
        lot.set_pick_cursor(pick.as_ref().map(|request| request.uv));
        let coverage = live.filter(|_| !self.unseen).and_then(|(sources, _)| {
            let epoch = (sources.coverage_epoch)();
            (epoch != 0).then_some((epoch, sources.publish_coverage))
        });
        lot.set_capture_coverage(coverage.is_some());
        let submission = live
            .and_then(|(sources, _)| sources.submission)
            .map(Submission::begin);
        self.renderer
            .debug_draw_mode(settings.no_render != 0, settings.no_fill != 0);
        // A frame that nobody sees must not take the textures of the window.
        self.renderer
            .set_samples(if smoothed { self.smoothing[1] } else { 1 });
        let options = LotFrameOptions {
            view,
            roofs: if live.is_some_and(|(sources, _)| (sources.draw_roof)(lot_id) == 0) {
                RoofVisibility::Hidden
            } else {
                RoofVisibility::ExteriorOnly
            },
            light,
        };
        if has_ui {
            self.last_view = Some(LastView {
                lot: lot_id,
                door_rule: doors.map_or(0, |(_, rule)| rule),
                camera: applied,
                live_view,
                roofs: options.roofs,
                light,
                settings,
            });
        }
        let frame = if cas {
            lot.draw_cas(
                (&self.device, &self.queue),
                &self.preview,
                &self.renderer,
                target,
                &camera,
                &options,
            )
        } else {
            lot.draw_with_particle_sources(
                (&self.device, &self.queue),
                &self.preview,
                &self.renderer,
                target,
                &camera,
                (
                    &options,
                    LotParticles {
                        swarm: particle_pass,
                        jet_rate: Some(&jet_rate),
                    },
                ),
            )
        };
        // Thumbnails and photos share this renderer.
        self.renderer.set_samples(1);
        self.renderer.debug_draw_mode(false, false);
        if frame.is_ok() && settings.style != 0 && settings.no_render == 0 && settings.no_fill == 0
        {
            let effect = self.screen_effect.get_or_insert_with(|| {
                screen_effect::ScreenEffect::new(game, lot.asset_vfs(), &self.device, &self.queue)
                    .map_err(|error| {
                        let message = format!("Cannot load installed screen effect: {error:#}");
                        let _ = writeln!(io::stderr().lock(), "{message}");
                        message
                    })
            });
            if let Ok(effect) = effect {
                effect.draw(&self.device, &self.queue, target, settings.style);
            }
        }
        if let Some((sources, Some(_))) =
            live.filter(|_| frame.is_ok() && scene_visible && settings.no_render == 0)
        {
            let segments = debug_lines::read(sources.debug_lines, lot);
            self.preview
                .draw_debug_lines(&self.device, &self.queue, target, &camera, &segments);
        }
        drop(submission);
        finish_gpu_work(&self.device, validation)?;
        let (status, _) = frame.context("draw the active saved lot")?;
        if let Some((doors, rule)) = doors {
            doors.wait(lot_id, rule, lot.waiting_doors());
        }
        if let Some((epoch, publish)) = coverage {
            let words = lot.object_coverage()?;
            // SAFETY: the synchronous publisher copies these words before returning.
            unsafe { publish(epoch, words.as_ptr(), words.len()) };
        }
        if let Some((sources, Some(_))) = live {
            recording::present(
                sources.present_recording,
                &self.device,
                &self.queue,
                target,
                has_ui,
            );
        }
        if let Some(request) = pick {
            request.publish(lot.picked()?)?;
        }
        if live.is_some() {
            sims.report_completed(lot_id, status.actors_drawn);
            self.particles.report_completed(lot_id);
            self.frames = self
                .frames
                .checked_add(1)
                .context("saved frame counter overflowed")?;
            self.redraw_failed = false;
        }
        let frame = CompletedSavedFrame {
            number: self.frames,
            lot_id,
            pending_nodes: pending_nodes(&status, sims.nodes_pending()),
            status,
            wall_geometry: lot.wall_geometry_readiness(),
            room_lighting: lot.lot_lighting_readiness(),
        };
        if let Some(viewport) = &mut viewport {
            viewport.scene_hidden = !scene_visible;
            viewport.picture_done();
            viewport.report(&frame, live.and_then(|(_, seconds)| seconds));
            self.last_answer = Some((
                lot_id,
                frame.pending_nodes,
                frame.wall_geometry,
                frame.room_lighting,
            ));
        }
        Ok(frame)
    }
}

impl SavedSceneRenderer {
    /// Draws the window's last live scene again for the window's current
    /// camera. Everything native comes from the last live frame: no reader,
    /// UI, camera, particle or pick export is called, so a step running on
    /// the Mono thread observes nothing. Particles, debug lines and the
    /// pick wait for the next live frame. Returns whether an image was drawn.
    fn redraw(&mut self) -> Result<bool> {
        let Some(window) = self.window.as_ref() else {
            return Ok(false);
        };
        window.take_redraw();
        let mut viewport = window.lock();
        viewport.move_to(&self.device, &self.loss);
        let Some(last) = self.last_view.filter(|last| last.lot == window.lot) else {
            viewport.drawn_revision = viewport.view_revision();
            return Ok(false);
        };
        let Some((_, lot, _)) = self.lots.get_mut(&last.lot) else {
            viewport.drawn_revision = viewport.view_revision();
            return Ok(false);
        };
        let cas = last.camera.is_some_and(|camera| camera.view.cas != 0);
        // The game's wall mode and level from the last live frame: the DLL is
        // not read again while a step may be changing it.
        let (target, camera, view, _) =
            viewport.prepare(lot, last.camera, last.live_view, false)?;
        let camera = if cas {
            lot.studio_camera(camera)?
        } else {
            lot.weather_camera(camera)?
        };
        let options = LotFrameOptions {
            view: lot.weather_view(view),
            roofs: last.roofs,
            light: last.light,
        };
        let settings = last.settings;
        // The doors keep their last answers. New ones wait for the next step.
        lot.set_live_doors(Some(last.door_rule), &[]);
        let validation = self.device.push_error_scope(wgpu::ErrorFilter::Validation);
        self.renderer
            .debug_draw_mode(settings.no_render != 0, settings.no_fill != 0);
        self.renderer.set_samples(self.smoothing[1]);
        let gpu = (&self.device, &self.queue);
        let frame = if cas {
            lot.draw_cas(
                gpu,
                &self.preview,
                &self.renderer,
                target,
                &camera,
                &options,
            )
        } else {
            lot.draw_with_particle_sources(
                gpu,
                &self.preview,
                &self.renderer,
                target,
                &camera,
                (
                    &options,
                    LotParticles {
                        swarm: None,
                        jet_rate: None,
                    },
                ),
            )
        };
        // Thumbnails and photos share this renderer.
        self.renderer.set_samples(1);
        self.renderer.debug_draw_mode(false, false);
        if frame.is_ok() && settings.style != 0 && settings.no_render == 0 && settings.no_fill == 0
        {
            if let Some(Ok(effect)) = &self.screen_effect {
                effect.draw(&self.device, &self.queue, target, settings.style);
            }
        }
        finish_gpu_work(&self.device, validation)?;
        frame.context("redraw the saved lot for the window camera")?;
        viewport.picture_done();
        (window.doors).wait(last.lot, last.door_rule, lot.waiting_doors());
        Ok(true)
    }
}

fn finish_gpu_work(device: &wgpu::Device, validation: wgpu::ErrorScopeGuard) -> Result<()> {
    device
        .poll(wgpu::PollType::wait_indefinitely())
        .context("wait for saved-lot GPU work")?;
    if let Some(error) = pollster::block_on(validation.pop()) {
        return Err(error).context("validate saved-lot GPU work");
    }
    Ok(())
}

#[cfg(all(test, windows))]
mod stock_callback;

#[cfg(test)]
static INSTALLED_SCENE_TEST: Mutex<()> = Mutex::new(());

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_photo_lot_with_objects_without_memory_is_not_settled() {
        use photo_queue::Models;
        let waiting = LotFrameStatus {
            waiting_for_memory: 1,
            ..Default::default()
        };
        let loading = LotFrameStatus {
            pending_resources: 1,
            waiting_for_memory: 1,
            ..Default::default()
        };
        assert_eq!(photo_models(false, 0, &waiting), Models::Waiting);
        assert_eq!(photo_models(false, 0, &loading), Models::Loading);
        let refused_since = LotFrameStatus {
            loading: 1,
            ..Default::default()
        };
        assert_eq!(photo_models(false, 0, &refused_since), Models::Waiting);
        assert_eq!(photo_models(false, OBJECT, &waiting), Models::Loading);
        assert_eq!(photo_models(true, 0, &waiting), Models::Unlit);
        // A missing model never comes: nothing waits for it.
        let missing = LotFrameStatus {
            detail_load_failures: 1,
            ..Default::default()
        };
        assert_eq!(photo_models(false, 0, &missing), Models::Settled);
    }

    #[test]
    fn the_saved_texture_quality_selects_the_detail_of_the_active_lot() -> Result<()> {
        use std::{env, fs, process::Command};

        const EXPECTED: &str = "OPENHOOD_TEST_ACTIVE_LOT_DETAIL";
        if let Ok(expected) = env::var(EXPECTED) {
            let game = env::var_os("OPENHOOD_GAME_DIR").context("a game folder")?;
            assert_eq!(active_lot_high_lod(Path::new(&game))?.to_string(), expected);
            return Ok(());
        }
        let root = tempfile::tempdir()?;
        let [bin, user, device] =
            ["Game/Bin", "user", "scratch/device"].map(|name| root.path().join(name));
        for folder in [&bin, &user, &device] {
            fs::create_dir_all(folder)?;
        }
        fs::write(
            bin.join("GraphicsRules.sgr"),
            "option TextureQuality
    setting 1
        prop $ConfigGroup ForceActiveLotObjectsToHighLOD false
    setting 3
        prop $ConfigGroup ForceActiveLotObjectsToHighLOD true
end
",
        )?;
        fs::write(user.join("Options.ini"), "[options]\ntexturequality = 3\n")?;
        let start = |expected: &str| -> Result<()> {
            let run = Command::new(env::current_exe()?)
                .args(["--exact", "--nocapture"])
                .arg("saved_scene::tests::the_saved_texture_quality_selects_the_detail_of_the_active_lot")
                .env(EXPECTED, expected)
                .env("OPENHOOD_GAME_DIR", root.path())
                .env("OPENHOOD_USER_DIR", &user)
                .env("OPENHOOD_BOOT_SCRATCH", root.path().join("scratch"))
                .output()?;
            let text = String::from_utf8_lossy(&run.stdout);
            anyhow::ensure!(
                run.status.success() && text.contains("1 passed"),
                "expected {expected}: {text}{}",
                String::from_utf8_lossy(&run.stderr)
            );
            Ok(())
        };
        start("true")?;
        fs::write(
            device.join("Options.ini"),
            "[options]\ntexturequality = 1\n",
        )?;
        start("false")
    }

    #[test]
    fn a_panic_while_drawing_a_photo_lot_costs_that_lot_only() {
        let mut lots = BTreeMap::from([(1, "window"), (5, "photo")]);
        let forget = |lots: &mut BTreeMap<_, _>| lots.retain(|&lot, _| lot != 5);
        let error = draw_or_forget(
            &mut lots,
            |_| -> Result<()> { panic!("broken lot") },
            forget,
        );
        assert_eq!(error.unwrap_err().to_string(), "the lot renderer panicked");
        assert_eq!(lots, BTreeMap::from([(1, "window")]));
        lots.insert(5, "photo");
        assert_eq!(
            draw_or_forget(&mut lots, |lots| Ok(lots.len()), forget).unwrap(),
            2
        );
        assert!(
            draw_or_forget(&mut lots, |_| -> Result<()> { anyhow::bail!("x") }, forget).is_err()
        );
        assert_eq!(lots.len(), 2, "an ordinary error is the caller's to handle");
    }

    #[test]
    fn a_frame_that_panics_with_the_window_locked_does_not_end_the_session() {
        struct Scene {
            window: window::Surface,
            loss: device::DeviceLoss,
            retry: Retry,
        }
        impl Rebuild for Scene {
            fn loss(&self) -> &device::DeviceLoss {
                &self.loss
            }
            fn retry(&mut self) -> &mut Retry {
                &mut self.retry
            }
            fn reopen(&mut self) -> Result<()> {
                self.loss = Default::default();
                Ok(())
            }
        }
        extern "system" fn display(_: u32, _: u32, _: u32, _: u8) {}
        let mut scene = Scene {
            window: window::Surface::new(7, display),
            loss: Default::default(),
            retry: Default::default(),
        };
        // The second loss has no device yet, so its step gets no picture.
        for (loss, expected) in [(1., 101.), (2., 200.)] {
            let mut lose = true;
            let seconds = device::draw_past_losses(
                &mut scene,
                |scene| {
                    let mut viewport = scene.window.lock();
                    if std::mem::take(&mut lose) {
                        scene.loss.lose();
                        panic!("wgpu on a lost device");
                    }
                    viewport.completed_seconds = Some(100. + loss);
                    Ok(100. + loss)
                },
                |scene| {
                    scene.window.lock().completed_seconds = Some(100. * loss);
                    Ok(100. * loss)
                },
            );
            assert_eq!(seconds.unwrap(), expected);
            // The window and the step thread read what the frame left.
            assert_eq!(scene.window.lock().completed_seconds, Some(expected));
        }
    }

    #[test]
    #[ignore = "requires a local GPU adapter"]
    fn the_gpu_errors_of_a_loading_thread_stay_out_of_the_frame() -> Result<()> {
        let gpu = SavedSceneRenderer::open()?;
        let break_rule = |device: &wgpu::Device| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: None,
                size: 4,
                usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::MAP_WRITE,
                mapped_at_creation: false,
            })
        };
        let frame = gpu.device.push_error_scope(wgpu::ErrorFilter::Validation);
        let device = gpu.device.clone();
        let load = thread::spawn(move || {
            let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
            break_rule(&device);
            pollster::block_on(validation.pop()).is_some()
        });
        assert!(load.join().unwrap(), "the loading thread sees its error");
        assert!(pollster::block_on(frame.pop()).is_none());
        // The same call on the frame's own thread is an error of the frame.
        let frame = gpu.device.push_error_scope(wgpu::ErrorFilter::Validation);
        break_rule(&gpu.device);
        assert!(pollster::block_on(frame.pop()).is_some());
        Ok(())
    }

    #[test]
    #[ignore = "requires OPENHOOD_GAME_DIR, OPENHOOD_BOOT_SAVE, OPENHOOD_DETAIL_LOTS (hex instances) and a GPU"]
    fn requested_lots_settle_and_a_session_ends_while_one_opens() -> Result<()> {
        use std::time::Instant;

        let _test = INSTALLED_SCENE_TEST
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let game = std::env::var_os("OPENHOOD_GAME_DIR").context("set OPENHOOD_GAME_DIR")?;
        let save = std::env::var_os("OPENHOOD_BOOT_SAVE").context("set OPENHOOD_BOOT_SAVE")?;
        let lots = std::env::var("OPENHOOD_DETAIL_LOTS").context("set OPENHOOD_DETAIL_LOTS")?;
        let worker = SavedSceneWorker::start(
            Path::new(&game),
            SavedLotSelection::open(Path::new(&save))?,
            None,
            spatial_ready,
        )?;
        let requests = worker.requests.clone().unwrap();
        let ask = |lot| {
            let mut details = requests.details.lock().unwrap();
            requests.queue_detail_frame(&mut details, lot);
            details.status(lot, 0)
        };
        let lots: Vec<_> = lots
            .split_whitespace()
            .map(|lot| u64::from_str_radix(lot, 16))
            .collect::<Result<_, _>>()?;
        for &lot in &lots {
            assert!(requests.details.lock().unwrap().set_priority(lot, 1));
            let start = Instant::now();
            while ask(lot) == Status::Pending {
                ensure!(
                    start.elapsed() < Duration::from_secs(120),
                    "{lot:016X} hangs"
                );
                thread::sleep(Duration::from_millis(5));
            }
            // Walls that the reader cannot build leave the lot Unknown or Failed.
            eprintln!("{lot:016X} {:?} after {:.1?}", ask(lot), start.elapsed());
        }
        // Dropped and asked for again: it opens anew, and the session ends. The
        // idle worker keeps a lot that is wanted again before it is closed.
        let prioritize = |priority| {
            let mut details = requests.details.lock().unwrap();
            assert!(details.set_priority(lots[0], priority));
        };
        prioritize(0);
        requests.sender.send(SceneRequest::Evict(lots[0]))?;
        thread::sleep(Duration::from_secs(1));
        prioritize(1);
        for _ in 0..100 {
            assert_eq!(ask(lots[0]), Status::Pending);
            thread::sleep(Duration::from_millis(5));
        }
        drop(requests);
        let end = Instant::now();
        drop(worker);
        eprintln!("the session ended in {:.1?}", end.elapsed());
        assert!(end.elapsed() < Duration::from_secs(5));
        Ok(())
    }

    /// Frames of the window's lot while others open, as a live session draws
    /// them. Prints the longest ones; the machine decides what they are.
    #[test]
    #[ignore = "requires OPENHOOD_GAME_DIR, OPENHOOD_BOOT_SAVE, OPENHOOD_DETAIL_LOTS (hex instances) and a GPU"]
    fn the_window_keeps_drawing_while_other_lots_open() -> Result<()> {
        use std::sync::atomic::Ordering;
        use std::time::Instant;

        let _test = INSTALLED_SCENE_TEST
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let game = std::env::var_os("OPENHOOD_GAME_DIR").context("set OPENHOOD_GAME_DIR")?;
        let save = std::env::var_os("OPENHOOD_BOOT_SAVE").context("set OPENHOOD_BOOT_SAVE")?;
        let lots = std::env::var("OPENHOOD_DETAIL_LOTS").context("set OPENHOOD_DETAIL_LOTS")?;
        let game = Path::new(&game);
        let home = SavedLotSelection::open(Path::new(&save))?;
        let selections: BTreeMap<_, _> = home
            .world_lots()?
            .into_iter()
            .map(|key| {
                let world = home.world.clone();
                (key.instance, SavedLotSelection { world, key })
            })
            .collect();
        let mut gpu = SavedSceneRenderer::open()?;
        gpu.open_now(game, &home, None)?;
        while gpu.draw(game, &home, None)?.status.pending_resources != 0 {}

        // Stands for the script thread: a fixed piece of work over and over.
        let steps = Arc::new(Mutex::new(Vec::new()));
        let end = Arc::new(AtomicBool::new(false));
        let (step_times, step_end) = (Arc::clone(&steps), Arc::clone(&end));
        let script = thread::spawn(move || {
            let mut memory = vec![1_u64; 1 << 18];
            while !step_end.load(Ordering::Relaxed) {
                let begin = Instant::now();
                for round in 0..8_u64 {
                    for at in 0..memory.len() {
                        let other = (at * 40_503) & (memory.len() - 1);
                        memory[at] = memory[at].wrapping_mul(round | 1) ^ memory[other];
                    }
                }
                std::hint::black_box(&memory);
                step_times.lock().unwrap().push(begin.elapsed());
            }
        });
        let ms = |time: Duration| time.as_secs_f64() * 1000.;
        let report = |what: &str, mut frames: Vec<Duration>| {
            let mut steps = std::mem::take(&mut *steps.lock().unwrap());
            frames.sort_unstable();
            steps.sort_unstable();
            let last = |times: &[Duration], back| {
                times.len().checked_sub(back).map_or(0., |at| ms(times[at]))
            };
            eprintln!(
                "{what}: {} frames, longest {:.1} {:.1} {:.1} ms, median {:.1}; step median {:.2}, 95 % {:.2} ms",
                frames.len(),
                last(&frames, 1),
                last(&frames, 2),
                last(&frames, 3),
                ms(frames[frames.len() / 2]),
                last(&steps, steps.len() / 2 + 1),
                last(&steps, steps.len() / 20 + 1),
            );
        };
        let pace = Duration::from_millis(16);
        let mut alone = Vec::new();
        for _ in 0..200 {
            let begin = Instant::now();
            gpu.draw(game, &home, None)?;
            alone.push(begin.elapsed());
            thread::sleep(pace.saturating_sub(begin.elapsed()));
        }
        report("alone", alone);
        for lot in lots.split_whitespace() {
            let selection = &selections[&u64::from_str_radix(lot, 16)?];
            let start = Instant::now();
            let (mut opening, mut drawing) = (Vec::new(), Vec::new());
            let mut slowest = [Duration::ZERO; 3];
            loop {
                let begin = Instant::now();
                gpu.advance_loading(game, &selections, None);
                let taken = begin.elapsed();
                let other = gpu.draw_other_lot(game, selection, None, None)?;
                let drawn = begin.elapsed();
                gpu.draw(game, &home, None)?;
                let whole = begin.elapsed();
                for (most, time) in slowest
                    .iter_mut()
                    .zip([taken, drawn - taken, whole - drawn])
                {
                    *most = time.max(*most);
                }
                match other {
                    None => opening.push(whole),
                    Some(other) => {
                        if drawing.is_empty() {
                            eprintln!("{lot} opened after {:.1?}", start.elapsed());
                            report("  opening", std::mem::take(&mut opening));
                        }
                        drawing.push(whole);
                        if drawing.len() > 100 && other.status.pending_resources == 0 {
                            break;
                        }
                    }
                }
                ensure!(
                    start.elapsed() < Duration::from_secs(180),
                    "{lot} never settled"
                );
                thread::sleep(pace.saturating_sub(begin.elapsed()));
            }
            report("  drawing", drawing);
            let begin = Instant::now();
            gpu.close_lot(selection.key.instance);
            eprintln!(
                "  longest take, other lot, home: {slowest:.1?}; closed in {:.1?}",
                begin.elapsed()
            );
        }
        end.store(true, Ordering::Relaxed);
        script.join().unwrap();
        Ok(())
    }

    #[test]
    fn only_the_shadows_of_the_light_follow_the_option_of_the_game() {
        let default = SceneLight::default();
        assert_eq!(frame_light(None).shadows, default.shadows);
        for shadows in [false, true, false] {
            let live = frame_light(Some(shadows));
            assert_eq!(live.shadows, shadows);
            assert_eq!(live.toward_light, default.toward_light);
            assert_eq!(live.timestamps, default.timestamps);
        }
    }

    #[test]
    fn a_frame_that_nobody_sees_leaves_the_edge_smoothing_of_the_window() {
        let (shown, scan) = (Some(((), Some(1.))), Some(((), None)));
        assert_eq!(frame_smoothing(shown, 0, |()| 8), (8, true));
        // A redraw of the window after this one still takes eight samples.
        assert_eq!(frame_smoothing(None, 8, |()| 0), (8, false));
        assert_eq!(frame_smoothing(scan, 8, |()| 8), (8, false));
        assert_eq!(frame_smoothing(shown, 8, |()| 0), (0, true));
    }

    #[test]
    fn wall_focus_requires_the_same_lot_and_rendered_floor() {
        extern "C" fn focus() -> oh_scriptcore::saved_camera::WallCutawayFocus {
            oh_scriptcore::saved_camera::WallCutawayFocus {
                lot: 85,
                level: -1,
                local: [2., 3.],
                world: [17., 8., 14.],
            }
        }
        let at = |view, lot| cutaway_point(view, lot, |n| (n == -1).then_some(2), focus);
        assert_eq!(at(BuildingView::Cutaway(2), 85), Some(focus().world));
        assert_eq!(at(BuildingView::Cutaway(2), 86), None);
        assert_eq!(at(BuildingView::Cutaway(1), 85), None);
        assert_eq!(at(BuildingView::WallsDown(2), 85), None);
        assert_eq!(at(BuildingView::Exterior, 85), None);
        assert_eq!(at(BuildingView::SavedExterior, 85), None);
    }

    extern "system" fn spatial_ready(_: u64) -> i32 {
        Status::Complete as i32
    }

    #[test]
    fn tracy_submission_ends_on_a_failed_frame() {
        static MARKS: Mutex<Vec<u8>> = Mutex::new(Vec::new());
        extern "system" fn mark(state: u8) {
            MARKS.lock().unwrap().push(state);
        }
        let submit = || -> Result<()> {
            let _submission = Submission::begin(mark);
            anyhow::bail!("failed frame");
        };
        assert!(submit().is_err());
        assert_eq!(*MARKS.lock().unwrap(), [1, 0]);
    }

    #[test]
    fn only_the_selected_scene_nodes_can_extend_a_masked_wait() {
        let mut frame = LotFrameStatus {
            pending_resources: 17,
            loading: 2,
            detail_load_failures: 4,
            ..Default::default()
        };
        assert_eq!(pending_nodes(&frame, false), 0);
        assert_eq!(pending_nodes(&frame, true), SIM);
        frame.object_nodes_pending = true;
        assert_eq!(pending_nodes(&frame, false), OBJECT);
        assert_eq!(pending_nodes(&frame, true), SIM | OBJECT);
    }

    #[test]
    fn scripts_reach_the_lots_while_a_frame_is_drawn() {
        let (sender, incoming) = mpsc::channel();
        let details = Arc::new(Mutex::new(LotDetails::new([1, 2], 1)));
        *REQUESTS.lock().unwrap() = Some(SceneRequests { sender, details });
        let step = thread::spawn(|| produce_frame(1, 0.0));
        let Ok(SceneRequest::Frame(frame)) = incoming.recv() else {
            panic!("the step asks for a frame first");
        };
        // The renderer is busy with that frame until the reply below.
        let (answer, answered) = mpsc::channel();
        let script = thread::spawn(move || {
            let _ = answer.send((set_lot_detail_priority(2, 1), lot_detail_status(2, 0, 0)));
        });
        let during = answered.recv_timeout(Duration::from_secs(10));
        frame
            .reply
            .send(Err(anyhow::anyhow!("no picture")))
            .unwrap();
        assert_eq!(step.join().unwrap(), 0);
        script.join().unwrap();
        REQUESTS.lock().unwrap().take();
        assert_eq!(
            during.expect("the calls wait for the frame"),
            (1, Poll::base(Status::Pending))
        );
    }

    #[test]
    fn detail_completion_uses_the_stock_components() {
        for (walls, lighting, expected) in [
            (Status::Complete, Status::Complete, Status::Complete),
            (Status::Complete, Status::Pending, Status::Pending),
            (Status::Complete, Status::Unknown, Status::Unknown),
            (Status::Failed, Status::Pending, Status::Failed),
        ] {
            let mut details = LotDetails::new([1], 1);
            let request = details.next_frame(1).unwrap();
            let details = Mutex::new(details);
            let frame = CompletedSavedFrame {
                number: 1,
                lot_id: 1,
                pending_nodes: 0,
                status: LotFrameStatus {
                    loading: 2,
                    pending_resources: 1,
                    detail_load_failures: 1,
                    ..Default::default()
                },
                wall_geometry: walls,
                room_lighting: lighting,
            };
            complete_detail_frame(&details, request, &Ok(frame), spatial_ready);
            assert_eq!(details.lock().unwrap().status(1, 0), expected);
        }
    }

    #[test]
    fn rejects_a_slot_without_a_saved_world() -> anyhow::Result<()> {
        let directory = tempfile::tempdir()?;
        let slot = directory.path().join("Fixture.sims3");
        std::fs::create_dir(&slot)?;
        let error = SavedLotSelection::open(&slot)
            .err()
            .expect("empty save must be rejected before creating a GPU device");
        assert!(format!("{error:#}").contains("contains no .nhd worlds"));
        Ok(())
    }

    #[test]
    #[ignore = "requires installed game resources, the P01 save and its native bridge DLL"]
    fn renders_repeated_completed_frames_of_the_saved_lot() -> Result<()> {
        let _test = INSTALLED_SCENE_TEST
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let game = std::env::var_os("OPENHOOD_GAME_DIR").context("set OPENHOOD_GAME_DIR")?;
        let save = std::env::var_os("OPENHOOD_BOOT_SAVE").context("set OPENHOOD_BOOT_SAVE")?;
        let dll =
            std::env::var_os("OPENHOOD_NATIVE_LIBRARY").context("set OPENHOOD_NATIVE_LIBRARY")?;
        let selection = SavedLotSelection::open(Path::new(&save))?;
        let lot_id = selection.key.instance;
        // SAFETY: the test explicitly selects its locally generated oh-scriptcore DLL.
        let library = unsafe { libloading::Library::new(&dll) }?;
        // SAFETY: the oh-scriptcore export accepts a lot ID and returns a frame number.
        let produce = unsafe { library.get::<ProduceFrame>(b"oh_saved_produce_frame") }?;
        assert_eq!(produce(lot_id), 0);
        {
            let binding = SavedSceneBinding::attach(
                Path::new(&dll),
                Path::new(&game),
                SavedLotSelection::open(Path::new(&save))?,
            )?;
            let requests = binding._worker.requests.as_ref().unwrap();
            assert_eq!(
                requests.details.lock().unwrap().status(0, 0),
                Status::Pending
            );
            assert_eq!(produce(lot_id.wrapping_add(1)), 0);
            assert_eq!(produce(lot_id), 1);
            assert_eq!(produce(lot_id), 2);

            let started = std::time::Instant::now();
            loop {
                let frame = request_frame(requests, lot_id, None)?;
                let detail = requests.details.lock().unwrap().status(0, 0);
                assert_ne!(
                    detail,
                    Status::Complete,
                    "a standalone renderer has no native lot"
                );
                let elapsed = started.elapsed();
                if frame.status.drawn > 0 {
                    eprintln!(
                        "{elapsed:?}: saved lot {:016X}, frame {}, {} placements, {} drawn, {} loading, {} pending, detail {detail:?}",
                        frame.lot_id, frame.number, frame.status.placed, frame.status.drawn,
                        frame.status.loading, frame.status.pending_resources
                    );
                    break;
                }
                ensure!(
                    elapsed < std::time::Duration::from_secs(45),
                    "saved objects never reached a GPU frame ({} loading, {} pending)",
                    frame.status.loading,
                    frame.status.pending_resources,
                );
            }
        }
        assert_eq!(produce(lot_id), 0);
        Ok(())
    }

    #[test]
    #[ignore = "requires installed game resources and the P01 save"]
    fn a_saved_lot_is_drawn_again_after_a_device_loss() -> Result<()> {
        let _test = INSTALLED_SCENE_TEST
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let game = std::env::var_os("OPENHOOD_GAME_DIR").context("set OPENHOOD_GAME_DIR")?;
        let save = std::env::var_os("OPENHOOD_BOOT_SAVE").context("set OPENHOOD_BOOT_SAVE")?;
        let lot = SavedLotSelection::open(Path::new(&save))?.key.instance;
        let worker = SavedSceneWorker::start(
            Path::new(&game),
            SavedLotSelection::open(Path::new(&save))?,
            None,
            spatial_ready,
        )?;
        let requests = worker.requests.as_ref().unwrap();
        let mut frames = 0;
        let mut frame = || -> Result<LotFrameStatus> {
            // A lost device costs no frame, whenever it goes.
            let frame = request_frame(requests, lot, None)?;
            frames += 1;
            Ok(frame.status)
        };
        // Some resources of a save stay pending, so wait until the count of
        // drawn models stands still, or until it reaches `expected`.
        let mut drawn = |expected: Option<usize>| -> Result<usize> {
            let started = Instant::now();
            let (mut last, mut changed) = (0, Instant::now());
            loop {
                let status = frame()?;
                if last != status.drawn {
                    eprintln!(
                        "{:?}: {} drawn, {} loading, {} pending",
                        started.elapsed(),
                        status.drawn,
                        status.loading,
                        status.pending_resources
                    );
                    (last, changed) = (status.drawn, Instant::now());
                }
                let still = last > 0 && changed.elapsed() > Duration::from_secs(20);
                if expected.map_or(still, |expected| last >= expected) {
                    return Ok(last);
                }
                ensure!(
                    started.elapsed() < Duration::from_secs(1200),
                    "{last} drawn"
                );
            }
        };
        let before = drawn(None)?;
        window::tests::lose_device(&requests.sender)?;
        drawn(Some(before)).context("after a loss between frames")?;
        let gpu = window::tests::worker_gpu(&requests.sender)?;
        thread::scope(|scope| -> Result<()> {
            scope.spawn(|| {
                thread::sleep(Duration::from_millis(50));
                let started = Instant::now();
                gpu.destroy();
                eprintln!("destroyed in {:?}", started.elapsed());
            });
            // Frames without a device draw nothing for a second.
            while !gpu.is_lost() {
                request_frame(requests, lot, None)?;
            }
            drawn(Some(before)).context("after a loss during a frame")?;
            Ok(())
        })?;
        eprintln!("{before} models in {frames} frames");
        Ok(())
    }
}
