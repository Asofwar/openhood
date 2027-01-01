//! Scoped native state for managed save diagnostics.

#[cfg(native_stubs)]
use crate::save_handles::streams::{KeptStreams, LotStreams};
#[cfg(native_stubs)]
use crate::{
    saved_world_objects::resource_substitutions::VisualBinding,
    saved_world_routing::SavedWorldRouting,
};
use std::collections::BTreeSet;
use std::{
    collections::{BTreeMap, HashMap},
    sync::atomic::{AtomicU32, Ordering},
    sync::{Mutex, PoisonError},
};
#[cfg(native_stubs)]
use std::{ffi::c_void, sync::OnceLock};
#[cfg(native_stubs)]
use {crate::simulator_table::SimulatorTables, std::collections::HashSet};

use anyhow::{anyhow, ensure, Context, Result};
use oh_world::change_log::ChangeLog;
use oh_world::lot_detail::Status as LotDetailStatus;
#[cfg(native_stubs)]
use oh_world::native_objects::NativeTransform;
use oh_world::native_objects::{
    GuidMap, NativeLocation, NativeObjectState, NativeObjects, INVALID_NATIVE_OBJECT,
};
#[cfg(any(native_stubs, test))]
use {oh_dbpf::Tgi, oh_formats::save_native::sacs::GraphDefinitions, std::sync::Arc};

use crate::{
    saved_lot_groups::SavedLotBinding,
    saved_routes::SavedRoute,
    saved_sacs::{SavedDriver, DRIVER_TAG},
    saved_world_objects::SavedScriptBinding,
};

const READER_TAG: u32 = 0x4100_0000;
const READER_SLOT_MASK: u32 = 0x00ff_ffff;
const SACS_ENTER_STATE: &str = "SACS_EnterStateImpl";

#[cfg(native_stubs)]
pub(crate) mod writer;

// A fixture can unmount and replace the process-wide reader. Hold this
// throughout the test, including gaps between successive mounts.
#[cfg(test)]
pub(super) static TEST_WORLD: Mutex<()> = Mutex::new(());

static READERS: ReaderLock = ReaderLock::new(Readers {
    last_slot: 0,
    last_object_slot: 0,
    active: None,
});

/// The process-wide saved reader behind a mutex that counts the
/// acquisitions which may change it. A route search re-reads the world
/// after a managed portal callback unless the count shows that nothing
/// could have changed it in the meantime.
struct ReaderLock {
    readers: Mutex<Readers>,
    writes: std::sync::atomic::AtomicU64,
}

impl ReaderLock {
    const fn new(readers: Readers) -> Self {
        Self {
            readers: Mutex::new(readers),
            writes: std::sync::atomic::AtomicU64::new(0),
        }
    }

    /// Counts the acquisition under the guard, also when poisoned, so a
    /// thread still waiting when a route pass ends is counted after it.
    #[track_caller]
    fn lock(&self) -> std::sync::LockResult<std::sync::MutexGuard<'_, Readers>> {
        let guard = self.readers.lock();
        self.wrote();
        guard
    }

    #[track_caller]
    fn try_lock(&self) -> std::sync::TryLockResult<std::sync::MutexGuard<'_, Readers>> {
        let guard = self.readers.try_lock();
        if !matches!(guard, Err(std::sync::TryLockError::WouldBlock)) {
            self.wrote();
        }
        guard
    }

    /// Locks for reading. The caller may change nothing a route search
    /// reads, also through the reader's cells; only caches whose contents
    /// follow from what they cache may fill.
    fn read(&self) -> std::sync::LockResult<ReadGuard<'_>> {
        self.readers
            .lock()
            .map(ReadGuard)
            .map_err(|poisoned| PoisonError::new(ReadGuard(poisoned.into_inner())))
    }

    /// Acquisitions with [`Self::lock`] and [`Self::try_lock`] so far.
    #[cfg(native_stubs)]
    fn writes(&self) -> u64 {
        self.writes.load(Ordering::SeqCst)
    }

    #[track_caller]
    fn wrote(&self) {
        self.writes.fetch_add(1, Ordering::SeqCst);
        #[cfg(native_stubs)]
        routes::note_reader_lock(std::panic::Location::caller());
    }
}

/// A [`ReaderLock::read`] guard, without mutable access.
struct ReadGuard<'a>(std::sync::MutexGuard<'a, Readers>);

impl std::ops::Deref for ReadGuard<'_> {
    type Target = Readers;

    fn deref(&self) -> &Readers {
        &self.0
    }
}

#[cfg(native_stubs)]
pub(super) type ProxyLookup = extern "system" fn(u64, i32) -> *mut c_void;
#[cfg(native_stubs)]
static PROXY_LOOKUP: OnceLock<ProxyLookup> = OnceLock::new();

#[cfg(native_stubs)]
type QueryCallback<T> = extern "system" fn(*mut c_void, *const u64, i32, i32, *mut i32) -> T;
#[cfg(native_stubs)]
pub(super) type QueryLookup = QueryCallback<*mut c_void>;
#[cfg(native_stubs)]
pub(super) type QueryCountLookup = QueryCallback<u32>;
#[cfg(native_stubs)]
static QUERY_LOOKUP: OnceLock<QueryLookup> = OnceLock::new();
#[cfg(native_stubs)]
static QUERY_COUNT_LOOKUP: OnceLock<QueryCountLookup> = OnceLock::new();

#[cfg(native_stubs)]
pub(super) fn register_query_lookup(callback: Option<QueryLookup>) -> i32 {
    i32::from(callback.is_some_and(|callback| QUERY_LOOKUP.set(callback).is_ok()))
}

#[cfg(native_stubs)]
pub(super) fn register_query_count_lookup(callback: Option<QueryCountLookup>) -> i32 {
    i32::from(callback.is_some_and(|callback| QUERY_COUNT_LOOKUP.set(callback).is_ok()))
}

#[cfg(native_stubs)]
pub(super) fn register_proxy_lookup(callback: Option<ProxyLookup>) -> i32 {
    i32::from(callback.is_some_and(|callback| PROXY_LOOKUP.set(callback).is_ok()))
}

/// The reader whose world initialization began. It stays set until that
/// reader is dropped, so it marks the whole live session, not only loading.
static INITIALIZING_READER: AtomicU32 = AtomicU32::new(0);

pub(super) fn begin_initialization(handle: u32) -> bool {
    let Ok(readers) = READERS.lock() else {
        return false;
    };
    let ready = readers.active.as_ref().is_some_and(|reader| {
        reader.handle == handle && reader.unresolved.is_empty() && reader.unimplemented.is_empty()
    });
    if ready {
        INITIALIZING_READER.store(handle, Ordering::Release);
    }
    ready
}

/// The last block line printed, so a continuing session logs each new state once.
static LAST_BLOCKED: Mutex<Option<String>> = Mutex::new(None);

/// Store `line` as the last printed block and tell whether it differs from the previous one.
fn changed(last: &mut Option<String>, line: String) -> bool {
    if last.as_deref() == Some(line.as_str()) {
        return false;
    }
    *last = Some(line);
    true
}

#[cfg(test)]
mod block_line_tests {
    use super::changed;

    #[test]
    fn a_repeated_block_line_is_reported_once() {
        let mut last = None;
        assert!(changed(&mut last, "a".to_owned()));
        assert!(!changed(&mut last, "a".to_owned()));
        assert!(changed(&mut last, "b".to_owned()));
        assert!(changed(&mut last, "a".to_owned()));
    }
}

/// How many calls of this world had no implementation so far.
#[cfg(native_stubs)]
pub(super) fn unsupported_call_count(handle: u32) -> Option<usize> {
    let readers = READERS.lock().ok()?;
    let reader = readers.active.as_ref().filter(|r| r.handle == handle)?;
    Some(reader.unimplemented.values().sum())
}

/// Whether this world has met a call without an implementation or lost a payload.
#[cfg(native_stubs)]
pub(super) fn has_refused(handle: u32) -> bool {
    READERS.lock().is_ok_and(|readers| {
        let reader = readers.active.as_ref().filter(|r| r.handle == handle);
        reader.is_some_and(|r| !r.unresolved.is_empty() || !r.unimplemented.is_empty())
    })
}

pub(super) fn can_post_load(handle: u32) -> bool {
    READERS.lock().is_ok_and(|readers| {
        readers.active.as_ref().is_some_and(|reader| {
            let ready = reader.unresolved.is_empty() && reader.unimplemented.is_empty();
            if reader.handle == handle && !ready {
                #[cfg(native_stubs)]
                routes::summarize(reader);
                // Names the operations that stop the saved world, as InitObjects does per object.
                let line = format!(
                    "Saved world blocked by {} missing and {:?} unrestored payloads and unsupported calls {:?}",
                    reader.unresolved.missing,
                    reader.unresolved.unrestored,
                    reader.unimplemented
                );
                // A session that keeps going past a block asks every frame; name each change once.
                #[cfg(any(native_stubs, test))]
                scout::observe(&reader.unimplemented);
                if let Ok(mut last) = LAST_BLOCKED.lock() {
                    #[cfg(native_stubs)]
                    let played = crate::live_refusals::keeps_playing();
                    #[cfg(not(native_stubs))]
                    let played = false;
                    if changed(&mut last, reader.unimplemented.log_key(&line, played)) {
                        eprintln!("{line}");
                    }
                }
            }
            reader.handle == handle && ready
        })
    })
}

struct Readers {
    last_slot: u32,
    last_object_slot: u32,
    active: Option<Reader>,
}

pub(crate) struct Reader {
    handle: u32,
    #[cfg(native_stubs)]
    pending_adds_started: bool,
    /// Script objects created before the loading `PendingAdds`, in the order
    /// they entered the pending table. A removed object stays listed: the
    /// table drops it only in `PendingAdds`.
    #[cfg(native_stubs)]
    created_while_loading: Vec<u64>,
    #[cfg(native_stubs)]
    look_at: look_at::Queue,
    #[cfg(native_stubs)]
    sounds: oh_audio::ObjectSounds,
    /// Stands in for `sounds` while the particle scene uses them.
    #[cfg(native_stubs)]
    idle_sounds: Option<oh_audio::ObjectSounds>,
    #[cfg(native_stubs)]
    sound_sources: HashMap<String, crate::object_audio::Source>,
    /// Samples already refused because the mixer could not decode them.
    #[cfg(native_stubs)]
    failed_samples: HashSet<String>,
    /// What clips asked for in vain, by name and check, each reported once.
    #[cfg(native_stubs)]
    clip_failures: HashSet<(String, String)>,
    /// How often clips asked for names the audio tables do not have.
    #[cfg(native_stubs)]
    unresolved_clip_sounds: HashMap<String, u32>,
    /// Effects that end with their clips.
    #[cfg(native_stubs)]
    clip_effects: Vec<sacs::ClipEffect>,
    /// The clips whose events started object sounds, by the sound's ID. An
    /// ID stays here until another object sound takes it.
    #[cfg(native_stubs)]
    clip_sounds: HashMap<u32, Tgi>,
    /// Sounds made by `Audio_CreateSoundImpl` that wait for
    /// `Audio_StartSoundByIdImpl`, with the event's name and voice; `None`
    /// when the create made no sound.
    #[cfg(native_stubs)]
    created_sounds: HashMap<u32, Option<(String, crate::object_audio::Resident)>>,
    #[cfg(native_stubs)]
    music: HashMap<u32, music::Pending>,
    /// Script sound arrays by ID.
    #[cfg(native_stubs)]
    sound_arrays: sound_arrays::SoundArrays,
    #[cfg(native_stubs)]
    ambience: Option<ambience::World>,
    #[cfg(native_stubs)]
    ambient_sources: HashMap<u64, crate::object_audio::Source>,
    #[cfg(native_stubs)]
    sound_epoch: std::time::Instant,
    #[cfg(native_stubs)]
    sound_frame: u64,
    #[cfg(native_stubs)]
    scene_clock: std::time::Instant,
    #[cfg(native_stubs)]
    menu_state: menu::State,
    #[cfg(native_stubs)]
    particle_scene: swarm::Scene,
    #[cfg(native_stubs)]
    scene_media: scene_media::Media,
    #[cfg(native_stubs)]
    applied_camera: Option<crate::saved_camera::SavedCameraView>,
    #[cfg(native_stubs)]
    camera_visibility: camera::Visibility,
    #[cfg(native_stubs)]
    camera_controller_type: u32,
    #[cfg(native_stubs)]
    camera_controls: camera::controller::State,
    #[cfg(native_stubs)]
    camera_follow: Option<camera::ObjectFollow>,
    /// Last distinct world point sent to the cutaway controller.
    #[cfg(native_stubs)]
    wall_focus: Option<crate::saved_camera::WallCutawayFocus>,
    /// Current map-view state of the scene camera, independent of its saved pose.
    #[cfg(native_stubs)]
    camera_map: bool,
    #[cfg(native_stubs)]
    camera_transition: camera::transition::Transition,
    #[cfg(native_stubs)]
    camera_travel: Option<camera::travel::Travel>,
    /// The height that a shown roof has added to the camera at rest.
    #[cfg(native_stubs)]
    camera_raise: camera::roof::Raise,
    #[cfg(native_stubs)]
    camera_roofs: std::cell::RefCell<camera::roof::Cache>,
    /// How often the scripts have asked the camera for a view or a follow.
    #[cfg(native_stubs)]
    camera_requests: u32,
    #[cfg(native_stubs)]
    camera_shake: camera::shake::Shake,
    /// Camera mode tuning the scripts loaded, by `Camera_LoadTuning` type.
    #[cfg(native_stubs)]
    camera_tuning: BTreeMap<u32, camera::CameraTuning>,
    #[cfg(native_stubs)]
    time_controllers: HashMap<u64, crate::time_controller::TimeController>,
    #[cfg(native_stubs)]
    visual_bindings: HashMap<u64, VisualBinding>,
    #[cfg(native_stubs)]
    refreshed_boxes: map_tag::RefreshedBoxes,
    /// Catalog words and footprints the placement and route queries read.
    #[cfg(native_stubs)]
    resources: placement::Resources,
    #[cfg(native_stubs)]
    animation_rigs: HashMap<u64, (Tgi, bool)>,
    #[cfg(native_stubs)]
    cas_scene: cas_scene::Scene,
    #[cfg(native_stubs)]
    light_updates_disabled: bool,
    #[cfg(native_stubs)]
    look_bindings: std::cell::RefCell<HashMap<u64, look_target::Target>>,
    #[cfg(native_stubs)]
    clip_poses: clip_pose::Cache,
    #[cfg(native_stubs)]
    outdoor_rooms: std::cell::RefCell<scene_entry::OutdoorRooms>,
    #[cfg(native_stubs)]
    rest_poses: clip_pose::Rests,
    #[cfg(native_stubs)]
    ik_roots: ik_targets::Roots,
    #[cfg(native_stubs)]
    slot_joints: BTreeMap<u64, slot_links::Joint>,
    #[cfg(native_stubs)]
    components: GuidMap<component_queries::SavedComponents>,
    /// `Some(refreshed)` per saved group; `None` when the result is unknown.
    #[cfg(native_stubs)]
    refreshed_lots: HashMap<u64, Option<bool>>,
    #[cfg(native_stubs)]
    build_changes: rooms::changes::State,
    /// Ocean object the world route manager stores at `+0x988`; route planning
    /// compares candidate owners with it.
    #[cfg(native_stubs)]
    pub(crate) ocean_portal_owner: Option<u64>,
    /// Portal changes and their runtime handles since the world was loaded.
    #[cfg(native_stubs)]
    pub(crate) portal_edits: crate::route_search::portal_edits::PortalEdits,
    #[cfg(native_stubs)]
    pub(crate) footprints: HashMap<u64, footprints::ObjectFootprint>,
    pub(crate) world: NativeObjects,
    #[cfg(native_stubs)]
    pub(crate) routing: Option<SavedWorldRouting>,
    #[cfg(native_stubs)]
    routes: routes::State,
    #[cfg(native_stubs)]
    lot_focus: lot_focus::Focus,
    #[cfg(native_stubs)]
    terrain_edits: HashMap<u64, lot_terrain::Surface>,
    #[cfg(native_stubs)]
    terrain_objects: lot_terrain::objects::Known,
    #[cfg(native_stubs)]
    tool_history: tool_edit::History,
    global_object_group: u64,
    pub(crate) locations: location_events::Locations,
    #[cfg(native_stubs)]
    room_markers: crate::room_markers::RoomMarkers,
    #[cfg(native_stubs)]
    floor_features: std::cell::RefCell<HashMap<u64, rooms::features::Grid>>,
    #[cfg(native_stubs)]
    terrain_surfaces: std::cell::RefCell<rooms::terrain_surface::Cache>,
    #[cfg(native_stubs)]
    rugs: footsteps::Rugs,
    #[cfg(native_stubs)]
    rug_order: rug_order::RugOrder,
    #[cfg(any(native_stubs, test))]
    dynamic: GuidMap<DynamicObject>,
    /// The saved objects with a light resource, in the order of the save.
    #[cfg(native_stubs)]
    lites: Vec<(u64, Tgi)>,
    /// Those of `lites` on each lot asked for, at a revision of `locations`.
    #[cfg(native_stubs)]
    lot_lites: (u64, HashMap<u64, Vec<(u64, Tgi)>>),
    /// The lamps of other lots round the lot last asked for.
    #[cfg(native_stubs)]
    near_lites: Option<scene_entry::NearLites>,
    #[cfg(native_stubs)]
    ground_lites: Option<scene_entry::GroundLites>,
    /// Whether a light resource has lights and not only occluders.
    #[cfg(native_stubs)]
    shining: std::cell::RefCell<HashMap<Tgi, bool>>,
    /// Whether a light resource has a light for the ground.
    #[cfg(native_stubs)]
    grounding: std::cell::RefCell<HashMap<Tgi, bool>>,
    /// Native objects that remain alive after losing their script binding.
    #[cfg(native_stubs)]
    disabled_scripts: HashSet<u64>,
    #[cfg(native_stubs)]
    // Saved object GUID to its current manager and the order it joined.
    joined_managers: HashMap<u64, (u64, u64)>,
    /// Objects removed from their object manager and not yet destroyed,
    /// with whether a frame has already reported that state.
    #[cfg(native_stubs)]
    unmanaged: BTreeMap<u64, bool>,
    /// Incomplete scene receivers by owner and originating import. A destroyed
    /// reservation has no pending report at the next frame.
    #[cfg(native_stubs)]
    scene_entries: BTreeMap<(u64, &'static str), bool>,
    /// The call that created each JAZZ prop whose scene entry is pending.
    #[cfg(native_stubs)]
    prop_origins: BTreeMap<u64, sacs::Origin>,
    /// `Prop` definitions already reported as absent from the install.
    #[cfg(native_stubs)]
    absent_props: BTreeSet<Tgi>,
    /// The saved objects that views of other lots show too: the buildings of
    /// the town and the plants.
    #[cfg(native_stubs)]
    kept_afar: BTreeSet<u64>,
    /// Dynamic objects added to an object manager so far.
    #[cfg(native_stubs)]
    manager_adds: u64,
    /// When an object last entered the tile lists of its lot, for those that
    /// did after the save was read.
    #[cfg(native_stubs)]
    pub(crate) listed: HashMap<u64, u64>,
    /// How often [`Self::list_again`] ran.
    #[cfg(native_stubs)]
    listings: u64,
    /// Each loaded world starts in Live independently of tool and view changes.
    #[cfg(native_stubs)]
    play_mode: crate::user_tools::PlayMode,
    /// The lot and the platform or pool that a script used during an edit, so
    /// that it still has the passages from before.
    #[cfg(native_stubs)]
    busy_owners: BTreeSet<(u64, u64)>,
    /// Lots without a level for a pool or a basement with the tool that found
    /// it, each of which is logged once.
    #[cfg(native_stubs)]
    dry_lots: BTreeSet<(u64, &'static str)>,
    /// The world's user tool starts at 302.
    #[cfg(native_stubs)]
    tool: u32,
    lot_ids: BTreeSet<u64>,
    #[cfg(native_stubs)]
    lot_state: HashMap<u64, lot_state::Lot>,
    #[cfg(native_stubs)]
    hand: lot_state::hand::Hand,
    #[cfg(native_stubs)]
    object_tuning: lot_state::tuning::Data,
    #[cfg(native_stubs)]
    presentation: world_weather::State,
    #[cfg(native_stubs)]
    worth_products: lot_state::worth::Products,
    #[cfg(native_stubs)]
    discovery: crate::route_search::swim::Discovery,
    #[cfg(native_stubs)]
    map_tag_lots: HashMap<u64, map_tag::Bounds>,
    /// Grows whenever saved Locations or spatial shapes change; with the
    /// world revision it keys [`Reader::query_cache`].
    #[cfg_attr(not(native_stubs), allow(dead_code))]
    query_revision: u64,
    /// The objects its latest steps concern.
    #[cfg_attr(not(native_stubs), allow(dead_code))]
    query_changes: ChangeLog,
    /// Query records derived from the world, brought up to date after any
    /// change.
    #[cfg(native_stubs)]
    query_cache: std::cell::RefCell<QueryCache>,
    #[cfg(native_stubs)]
    shelter: std::cell::RefCell<roof_above::Cache>,
    #[cfg(native_stubs)]
    spatial_shapes: HashMap<u64, SavedSpatialShape>,
    #[cfg(native_stubs)]
    tree_bounds: HashMap<u64, plant_bounds::GroupBounds>,
    /// The first scene handle and the number of the plants a created tree has
    /// besides its first one.
    #[cfg_attr(not(native_stubs), allow(dead_code))]
    plant_nodes: HashMap<u64, (u32, u32)>,
    #[cfg(native_stubs)]
    saved_rows: scene_entry::SavedRows,
    /// Saved and registered shape poses of moved or hidden routing owners.
    #[cfg(native_stubs)]
    shape_poses: HashMap<u64, motion::ShapePose>,
    /// The areas on the lanes of platforms and pools that scripts have
    /// switched. The engine builds them, so no resource describes them.
    #[cfg(native_stubs)]
    pub(crate) lanes: HashMap<u64, crate::footprints::FootprintState>,
    /// Owners moved without carrying their shapes, for the trace only.
    #[cfg(native_stubs)]
    footprint_lag: HashMap<u64, motion::FootprintLag>,
    /// The Locations of objects that stand beside the lot of their root.
    #[cfg(native_stubs)]
    beside: HashMap<u64, slot_links::beside::Beside>,
    #[cfg(native_stubs)]
    spatial_guids: Vec<u64>,
    // Only the initial segment has native save ordinals. Later slots belong to scripts.
    saved_payload_count: usize,
    payloads: Vec<Option<SavedPayload>>,
    object_handles: HashMap<u32, usize>,
    #[cfg(any(native_stubs, test))]
    runtime_drivers: HashMap<u32, SavedDriver>,
    /// Handles scripts have closed while the host's component keeps the
    /// driver. Only native work still resolves them.
    closed_drivers: BTreeSet<u32>,
    /// Host object whose SACS component lists each runtime driver.
    #[cfg(any(native_stubs, test))]
    runtime_driver_hosts: HashMap<u32, u64>,
    /// NOBJ indices of the saved drivers each SACS component lists.
    #[cfg(native_stubs)]
    sacs_drivers: HashMap<u64, Vec<i32>>,
    #[cfg(any(native_stubs, test))]
    runtime_graphs: HashMap<Tgi, Arc<GraphDefinitions>>,
    pending_sacs_entries: Vec<u32>,
    /// The saved SACS drivers have been put in the first update.
    #[cfg(native_stubs)]
    saved_sacs_resumed: bool,
    sacs_random: crate::route_search::scoring::NativeRandom,
    resolved: BTreeMap<u32, usize>,
    unimplemented: crate::live_refusals::Refusals,
    unresolved: UnresolvedPayloads,
}

#[cfg(native_stubs)]
pub(crate) mod ambience;
#[cfg(native_stubs)]
pub(crate) mod camera;
#[cfg(native_stubs)]
pub(crate) mod cas_scene;
#[cfg(native_stubs)]
pub(crate) mod component_queries;
#[cfg(native_stubs)]
mod created_sim;
#[cfg(native_stubs)]
pub(crate) mod light_rigs;
#[cfg(native_stubs)]
pub(crate) use crate::resources::{sim_outfit_rig_key, sim_rig_key};
#[cfg(native_stubs)]
pub(super) use created_sim::{stage_sim, CreatedSim};
#[cfg(native_stubs)]
mod clip_pose;
#[cfg(native_stubs)]
pub(crate) mod display_level;
#[cfg(native_stubs)]
pub(crate) mod footprints;
#[cfg(native_stubs)]
pub(crate) mod footsteps;
#[cfg(native_stubs)]
mod ik_targets;
#[cfg(any(native_stubs, test))]
mod line_of_sight;
pub(crate) mod location_events;
#[cfg(native_stubs)]
pub(crate) mod look_at;
#[cfg(native_stubs)]
mod look_target;
#[cfg(all(test, native_stubs))]
pub(crate) use look_target::tests::rig as look_target_rig;
#[cfg(native_stubs)]
pub(crate) mod lot_focus;
#[cfg(any(native_stubs, test))]
pub(crate) mod lot_queries;
#[cfg(native_stubs)]
mod lot_roster;
#[cfg(native_stubs)]
pub(crate) mod lot_state;
#[cfg(native_stubs)]
pub(crate) mod lot_terrain;
#[cfg(native_stubs)]
pub(crate) mod tool_edit;
#[cfg(all(native_stubs, test))]
use lot_roster::{lot_candidates_cached, lot_candidates_reference};
#[cfg(native_stubs)]
use lot_roster::{lot_query_candidates, LotCache};
#[cfg(native_stubs)]
pub(crate) mod map_tag;
#[cfg(any(native_stubs, test))]
mod motion;
#[cfg(native_stubs)]
pub(crate) use motion::{set_object_forward, set_object_rotation, set_object_transform};
#[cfg(native_stubs)]
pub(crate) mod inventory;
#[cfg(native_stubs)]
pub(crate) mod object_clone;
#[cfg(any(native_stubs, test))]
pub(crate) mod outside_lot;
#[cfg(native_stubs)]
pub(crate) mod photo;
#[cfg(any(native_stubs, test))]
mod physics_bodies;
#[cfg(any(native_stubs, test))]
pub(crate) mod placement;
#[cfg(native_stubs)]
pub(crate) mod placement_pqi;
#[cfg(any(native_stubs, test))]
pub(crate) mod plant_bounds;
#[cfg(any(native_stubs, test))]
mod query_index;
#[cfg(all(test, native_stubs))]
pub(crate) mod query_speed;
#[cfg(native_stubs)]
pub(crate) mod roof_above;
#[cfg(native_stubs)]
pub(crate) mod roofs;
#[cfg(native_stubs)]
pub(crate) mod rooms;
#[cfg(native_stubs)]
mod route_animation;
#[cfg(native_stubs)]
pub(crate) mod rug_order;
#[cfg(native_stubs)]
pub(crate) use route_animation::{
    can_transition_walkstyle, estimated_travel_time, minimum_locomotion_distance,
};
#[cfg(native_stubs)]
pub(crate) mod menu;
#[cfg(native_stubs)]
mod meteor_trace;
#[cfg(native_stubs)]
mod routes;
#[cfg(native_stubs)]
pub use menu::pie_menu;
#[cfg(all(test, native_stubs))]
pub(crate) use routes::{
    follow::walk as route_walk, goal_replay as route_goal_replay, replay as route_replay,
    speed as route_speed,
};
pub(crate) mod sacs;
#[cfg(native_stubs)]
pub(crate) use routes::{
    avoidance as route_avoidance, create as create_routes, display as route_display,
    door_portals::Doors,
    events as route_events,
    follow::{
        advance_routes, create_segment_before_route_end, edit_route_segment, find_route_obstacles,
        lists as route_lists, native_route_obstacles, reset_steering, route_sample,
        route_segment_before, routing_motion, set_path_data, set_path_end_orientation,
        set_travel_interval, stairs::begin as begin_stairs, start_route, start_route_group,
        stop_route, update_route_group, update_route_spec,
    },
    obstruction::{
        idle_at_current_location, object_obstruction, obstruction_at_world_or_lot_point,
        route_destination_obstruction, route_point_obstruction, route_point_routable,
        route_sim_obstruction, routing_blocker_check_2d, set_route_profile, slot_obstruction,
    },
    portal_fill::PortalFills,
    route_start_argument,
    slot_portals::refresh as refresh_slot_portals,
    GuessedPlan,
};
#[cfg(any(native_stubs, test))]
mod sight;
#[cfg(native_stubs)]
pub(crate) use sight::can_see_object;
#[cfg(all(native_stubs, test))]
pub(crate) use sight::sight_answer;
#[cfg(native_stubs)]
pub(crate) use sight::INITIAL_MODEL_BOUNDS;
#[cfg(native_stubs)]
mod bridge_deck;
#[cfg(native_stubs)]
pub(crate) mod music;
#[cfg(any(native_stubs, test))]
pub(crate) mod offscreen_road;
#[cfg(native_stubs)]
pub(crate) mod ponds;
#[cfg(native_stubs)]
pub(crate) mod puddles;
#[cfg(native_stubs)]
pub(crate) mod road_places;
#[cfg(native_stubs)]
pub(crate) mod route_candidates;
#[cfg(native_stubs)]
pub(crate) mod scene_entry;
#[cfg(native_stubs)]
pub(crate) mod scene_media;
#[cfg(any(native_stubs, test))]
pub(crate) mod scout;
#[cfg(any(native_stubs, test))]
pub(crate) mod shape_rays;
#[cfg(native_stubs)]
pub(crate) mod shore_places;
#[cfg(any(native_stubs, test))]
pub(crate) mod slot_links;
#[cfg(native_stubs)]
pub(crate) mod snow;
#[cfg(native_stubs)]
pub(crate) mod sound_arrays;
#[cfg(native_stubs)]
mod sound_objects;
#[cfg(native_stubs)]
pub(crate) mod special_lot;
#[cfg(native_stubs)]
pub(crate) mod swarm;
#[cfg(native_stubs)]
pub(crate) mod terrain;
#[cfg(native_stubs)]
pub(crate) mod wall_placement;
#[cfg(native_stubs)]
pub(crate) mod world_weather;

#[cfg(native_stubs)]
impl Reader {
    /// The object left the tile lists of its lot and entered them again at
    /// their end. Joining a lot does that, and so does every call that sets
    /// the position or the rotation, even to the same one.
    fn list_again(&mut self, guid: u64) {
        self.listings += 1;
        self.listed.insert(guid, self.listings);
    }
}

/// Resolved position, with lot zero for a known point outside all lots.
#[derive(Debug, PartialEq)]
pub(crate) struct SavedPlacedLocation {
    pub(crate) lot: u64,
    pub(super) level: i32,
    pub(super) room: Option<i16>,
}

impl SavedPlacedLocation {
    pub(crate) fn outside(level: i32) -> Self {
        Self {
            lot: 0,
            level,
            room: Some(-1),
        }
    }
}

/// Reports completion of the detailed renderer's lot-local object refresh.
#[allow(unsafe_code)]
#[no_mangle]
pub extern "system" fn oh_saved_lot_spatial_readiness(lot: u64) -> i32 {
    #[cfg(native_stubs)]
    let lowest = crate::save_handles::lot_lowest_level(lot);
    #[cfg(not(native_stubs))]
    let lowest = None;
    let status = match READERS.lock() {
        Ok(mut readers) => match readers.active.as_mut() {
            Some(reader) => walk_lot_objects(reader, lot, lowest),
            None => LotDetailStatus::Pending,
        },
        Err(_) => LotDetailStatus::Failed,
    };
    status as i32
}

/// During detail stage `0x12` the lot visits its cell grid and sets VisualState
/// bit `0x40` for objects on the active lot. The grid contains objects held by
/// that lot's manager with a Location at or above its lowest level. The renderer
/// handles Location wall cutout refreshes and event `0x068F4078`.
fn walk_lot_objects(reader: &mut Reader, lot: u64, lowest: Option<i32>) -> LotDetailStatus {
    if !reader.lot_ids.contains(&lot) {
        return LotDetailStatus::Unknown;
    }
    #[cfg(native_stubs)]
    let active = crate::display_levels::active() == Some(lot);
    #[cfg(not(native_stubs))]
    let active = false;
    if set_lot_objects_active(reader, lot, lowest, active) {
        LotDetailStatus::Complete
    } else {
        LotDetailStatus::Unknown
    }
}

fn set_lot_objects_active(reader: &mut Reader, lot: u64, lowest: Option<i32>, on: bool) -> bool {
    let Some(members) = lot_cell_objects(reader, lot, lowest) else {
        return false;
    };
    for guid in members {
        reader.world.set_on_active_lot(guid, on);
    }
    true
}

/// `World_SetActiveLotImpl` updates the active-lot flag for the lot's cell objects.
#[cfg(native_stubs)]
fn mark_active_lot_objects(lot: u64, on: bool) {
    let lowest = crate::save_handles::lot_lowest_level(lot);
    let Ok(mut readers) = READERS.lock() else {
        return;
    };
    let Some(reader) = readers.active.as_mut() else {
        return;
    };
    if reader.lot_ids.contains(&lot) && !set_lot_objects_active(reader, lot, lowest, on) {
        *reader
            .unimplemented
            .entry("World_SetActiveLotImpl")
            .or_default() += 1;
    }
}

/// The objects in the lot's cell grid, or `None` when membership is unknown.
fn lot_cell_objects(reader: &Reader, lot: u64, lowest: Option<i32>) -> Option<Vec<u64>> {
    let mut members = Vec::new();
    for object in reader.world.iter() {
        #[cfg(native_stubs)]
        let manager = manager_of_object(reader, object.guid);
        #[cfg(not(native_stubs))]
        let manager = Some(object.group);
        if in_lot_cells(manager == Some(lot), object.location, lowest)? {
            members.push(object.guid);
        }
    }
    Some(members)
}

/// An object enters its manager's cell grid if it has a Location on a level
/// at or above the lot's lowest level.
fn in_lot_cells(
    managed: bool,
    location: Option<oh_world::native_objects::NativeLocation>,
    lowest: Option<i32>,
) -> Option<bool> {
    match location {
        Some(location) if managed => Some(location.level >= lowest?),
        _ => Some(false),
    }
}

/// Serialized state reconstructed into the service that owns each native type.
pub(super) enum SavedPayload {
    Route(std::cell::RefCell<Box<SavedRoute>>),
    Driver(Box<SavedDriver>),
    Unsupported(u32),
}

impl SavedPayload {
    fn type_id(&self) -> u32 {
        match self {
            Self::Route(_) => oh_formats::save_native::route::ROUTE_TYPE,
            Self::Driver(_) => oh_formats::save_native::sacs::DRIVER_TYPE,
            Self::Unsupported(type_id) => *type_id,
        }
    }

    fn handle_tag(&self) -> Option<u32> {
        match self {
            Self::Route(_) => Some(0x25),
            Self::Driver(_) => Some(u32::from(DRIVER_TAG)),
            Self::Unsupported(_) => None,
        }
    }
}

/// Counts unsuccessful managed requests, retaining the type for indexed payloads.
#[derive(Clone, Default)]
pub(crate) struct UnresolvedPayloads {
    pub(crate) missing: usize,
    pub(crate) unrestored: BTreeMap<u32, usize>,
}

impl UnresolvedPayloads {
    pub(crate) fn is_empty(&self) -> bool {
        self.missing == 0 && self.unrestored.is_empty()
    }
}

/// Owns one staged world and its reader handle until the load attempt ends.
pub(crate) struct SavedNativeReader {
    handle: u32,
    bindings: Vec<SavedScriptBinding>,
    lots: Vec<SavedLotBinding>,
    object_count: usize,
}

impl SavedNativeReader {
    pub(crate) fn mount(
        world: NativeObjects,
        scripts: impl IntoIterator<Item = SavedScriptBinding>,
        payloads: Vec<Option<SavedPayload>>,
        global_object_group: u64,
        lots: Vec<SavedLotBinding>,
        locations: HashMap<u64, SavedPlacedLocation>,
        #[cfg(native_stubs)] routing: Option<SavedWorldRouting>,
    ) -> Result<Self> {
        // Samples that failed in the world before are not this one's.
        #[cfg(native_stubs)]
        crate::object_audio::take_failed_samples();
        let mut bindings = Vec::new();
        for binding in scripts {
            let handle = world
                .handle_for_guid(binding.guid)
                .context("script object was not materialized")?;
            let index = world
                .get(handle)
                .and_then(|object| object.managed_record)
                .context("script object lacks its managed record")?;
            ensure!(
                index == binding.managed_record,
                "staged script object has a mismatched managed record"
            );
            bindings.push(binding);
        }

        let mut readers = READERS
            .lock()
            .map_err(|_| anyhow!("native reader lock was poisoned"))?;
        ensure!(
            readers.active.is_none(),
            "saved native reader already mounted"
        );
        let slot = readers
            .last_slot
            .checked_add(1)
            .filter(|slot| *slot <= READER_SLOT_MASK)
            .context("saved native reader handles exhausted")?;
        readers.last_slot = slot;
        let handle = READER_TAG | slot;
        let object_count = world.len();
        #[cfg(native_stubs)]
        let spatial_guids = world
            .iter()
            .filter(|object| {
                object.spatial.physics_visible_for_los.is_some() && object.managed_record.is_some()
            })
            .map(|object| object.guid)
            .collect();
        readers.active = Some(Reader {
            handle,
            #[cfg(native_stubs)]
            pending_adds_started: false,
            #[cfg(native_stubs)]
            created_while_loading: Vec::new(),
            #[cfg(native_stubs)]
            look_at: look_at::Queue::default(),
            #[cfg(native_stubs)]
            sounds: {
                let mut sounds = oh_audio::ObjectSounds::default();
                sounds.set_output_mode(crate::object_audio::output_mode());
                crate::object_audio::apply_volume_options(&mut sounds);
                #[cfg(native_stubs)]
                sounds.set_output_muted(crate::commands::cheats::output_muted());
                sounds
            },
            #[cfg(native_stubs)]
            idle_sounds: None,
            #[cfg(native_stubs)]
            sound_sources: Default::default(),
            #[cfg(native_stubs)]
            failed_samples: Default::default(),
            #[cfg(native_stubs)]
            clip_failures: HashSet::new(),
            #[cfg(native_stubs)]
            clip_effects: Vec::new(),
            #[cfg(native_stubs)]
            unresolved_clip_sounds: HashMap::new(),
            #[cfg(native_stubs)]
            clip_sounds: HashMap::new(),
            #[cfg(native_stubs)]
            created_sounds: HashMap::new(),
            #[cfg(native_stubs)]
            music: HashMap::new(),
            #[cfg(native_stubs)]
            sound_arrays: HashMap::new(),
            #[cfg(native_stubs)]
            ambience: None,
            #[cfg(native_stubs)]
            ambient_sources: HashMap::new(),
            #[cfg(native_stubs)]
            sound_epoch: std::time::Instant::now(),
            #[cfg(native_stubs)]
            sound_frame: 0,
            #[cfg(native_stubs)]
            scene_clock: std::time::Instant::now(),
            #[cfg(native_stubs)]
            menu_state: menu::State::default(),
            #[cfg(native_stubs)]
            particle_scene: swarm::Scene::default(),
            #[cfg(native_stubs)]
            scene_media: scene_media::Media::default(),
            #[cfg(native_stubs)]
            applied_camera: None,
            #[cfg(native_stubs)]
            camera_visibility: camera::Visibility::load(),
            #[cfg(native_stubs)]
            camera_controller_type: camera::MAIN_CONTROLLER,
            #[cfg(native_stubs)]
            camera_controls: camera::controller::State::default(),
            #[cfg(native_stubs)]
            camera_follow: None,
            #[cfg(native_stubs)]
            wall_focus: None,
            #[cfg(native_stubs)]
            camera_map: false,
            #[cfg(native_stubs)]
            camera_transition: camera::transition::Transition::default(),
            #[cfg(native_stubs)]
            camera_travel: None,
            #[cfg(native_stubs)]
            camera_raise: Default::default(),
            #[cfg(native_stubs)]
            camera_roofs: Default::default(),
            #[cfg(native_stubs)]
            camera_requests: 0,
            #[cfg(native_stubs)]
            camera_shake: camera::shake::Shake::default(),
            #[cfg(native_stubs)]
            camera_tuning: camera::initial_tuning(),
            #[cfg(native_stubs)]
            time_controllers: HashMap::new(),
            #[cfg(native_stubs)]
            visual_bindings: HashMap::new(),
            #[cfg(native_stubs)]
            refreshed_boxes: Default::default(),
            #[cfg(native_stubs)]
            resources: Default::default(),
            #[cfg(native_stubs)]
            animation_rigs: HashMap::new(),
            #[cfg(native_stubs)]
            cas_scene: Default::default(),
            #[cfg(native_stubs)]
            light_updates_disabled: false,
            #[cfg(native_stubs)]
            look_bindings: Default::default(),
            #[cfg(native_stubs)]
            clip_poses: Default::default(),
            #[cfg(native_stubs)]
            outdoor_rooms: Default::default(),
            #[cfg(native_stubs)]
            rest_poses: Default::default(),
            #[cfg(native_stubs)]
            ik_roots: Default::default(),
            #[cfg(native_stubs)]
            slot_joints: BTreeMap::new(),
            #[cfg(native_stubs)]
            components: GuidMap::default(),
            #[cfg(native_stubs)]
            refreshed_lots: HashMap::new(),
            #[cfg(native_stubs)]
            build_changes: Default::default(),
            #[cfg(native_stubs)]
            ocean_portal_owner: None,
            #[cfg(native_stubs)]
            portal_edits: Default::default(),
            #[cfg(native_stubs)]
            footprints: HashMap::new(),
            world,
            #[cfg(native_stubs)]
            routing,
            #[cfg(native_stubs)]
            routes: routes::State::new(),
            #[cfg(native_stubs)]
            lot_focus: lot_focus::Focus::new(),
            #[cfg(native_stubs)]
            terrain_edits: HashMap::new(),
            #[cfg(native_stubs)]
            terrain_objects: Default::default(),
            #[cfg(native_stubs)]
            tool_history: tool_edit::History::default(),
            global_object_group,
            locations: locations.into(),
            #[cfg(native_stubs)]
            room_markers: crate::room_markers::RoomMarkers::default(),
            #[cfg(native_stubs)]
            floor_features: Default::default(),
            #[cfg(native_stubs)]
            terrain_surfaces: Default::default(),
            #[cfg(native_stubs)]
            rugs: Default::default(),
            #[cfg(native_stubs)]
            rug_order: Default::default(),
            #[cfg(any(native_stubs, test))]
            dynamic: GuidMap::default(),
            #[cfg(native_stubs)]
            lites: Vec::new(),
            #[cfg(native_stubs)]
            lot_lites: Default::default(),
            #[cfg(native_stubs)]
            near_lites: None,
            #[cfg(native_stubs)]
            ground_lites: None,
            #[cfg(native_stubs)]
            shining: Default::default(),
            #[cfg(native_stubs)]
            grounding: Default::default(),
            #[cfg(native_stubs)]
            disabled_scripts: HashSet::new(),
            #[cfg(native_stubs)]
            joined_managers: HashMap::new(),
            #[cfg(native_stubs)]
            unmanaged: BTreeMap::new(),
            #[cfg(native_stubs)]
            scene_entries: BTreeMap::new(),
            #[cfg(native_stubs)]
            prop_origins: BTreeMap::new(),
            #[cfg(native_stubs)]
            absent_props: BTreeSet::new(),
            #[cfg(native_stubs)]
            kept_afar: BTreeSet::new(),
            #[cfg(native_stubs)]
            manager_adds: 0,
            #[cfg(native_stubs)]
            listed: HashMap::new(),
            #[cfg(native_stubs)]
            listings: 0,
            #[cfg(native_stubs)]
            play_mode: crate::user_tools::PlayMode::default(),
            #[cfg(native_stubs)]
            busy_owners: BTreeSet::new(),
            #[cfg(native_stubs)]
            dry_lots: BTreeSet::new(),
            #[cfg(native_stubs)]
            tool: 0x12E,
            lot_ids: lots.iter().map(|lot| lot.id).collect(),
            #[cfg(native_stubs)]
            lot_state: HashMap::new(),
            #[cfg(native_stubs)]
            hand: Default::default(),
            #[cfg(native_stubs)]
            object_tuning: Default::default(),
            #[cfg(native_stubs)]
            presentation: Default::default(),
            #[cfg(native_stubs)]
            worth_products: Default::default(),
            #[cfg(native_stubs)]
            discovery: Default::default(),
            #[cfg(native_stubs)]
            map_tag_lots: HashMap::new(),
            query_revision: 0,
            query_changes: ChangeLog::default(),
            #[cfg(native_stubs)]
            query_cache: Default::default(),
            #[cfg(native_stubs)]
            shelter: Default::default(),
            #[cfg(native_stubs)]
            spatial_shapes: HashMap::new(),
            #[cfg(native_stubs)]
            tree_bounds: HashMap::new(),
            plant_nodes: HashMap::new(),
            #[cfg(native_stubs)]
            saved_rows: scene_entry::SavedRows::default(),
            #[cfg(native_stubs)]
            shape_poses: HashMap::new(),
            #[cfg(native_stubs)]
            lanes: HashMap::new(),
            #[cfg(native_stubs)]
            footprint_lag: HashMap::new(),
            #[cfg(native_stubs)]
            beside: HashMap::new(),
            #[cfg(native_stubs)]
            spatial_guids,
            #[cfg(any(native_stubs, test))]
            runtime_graphs: payloads
                .iter()
                .filter_map(|payload| match payload {
                    Some(SavedPayload::Driver(driver)) if !driver.lacks_graph() => {
                        Some(driver.definition())
                    }
                    _ => None,
                })
                .collect(),
            saved_payload_count: payloads.len(),
            payloads,
            object_handles: HashMap::new(),
            #[cfg(any(native_stubs, test))]
            runtime_drivers: HashMap::new(),
            closed_drivers: BTreeSet::new(),
            #[cfg(any(native_stubs, test))]
            runtime_driver_hosts: HashMap::new(),
            #[cfg(native_stubs)]
            sacs_drivers: HashMap::new(),
            pending_sacs_entries: Vec::new(),
            #[cfg(native_stubs)]
            saved_sacs_resumed: false,
            sacs_random: sacs::random_stream(),
            resolved: BTreeMap::new(),
            unimplemented: crate::live_refusals::Refusals::default(),
            unresolved: UnresolvedPayloads::default(),
        });
        #[cfg(native_stubs)]
        if let Some(reader) = readers.active.as_mut() {
            scene_entry::find_rows_elsewhere(reader);
        }
        Ok(Self {
            handle,
            bindings,
            lots,
            object_count,
        })
    }

    pub(crate) fn handle(&self) -> u32 {
        self.handle
    }

    pub(crate) fn bindings(&self) -> &[SavedScriptBinding] {
        &self.bindings
    }

    pub(crate) fn lots(&self) -> &[SavedLotBinding] {
        &self.lots
    }

    pub(crate) fn object_count(&self) -> usize {
        self.object_count
    }

    #[cfg(native_stubs)]
    pub(super) fn resolved_counts(&self) -> Result<BTreeMap<u32, usize>> {
        READERS
            .lock()
            .map_err(|_| anyhow!("native reader lock was poisoned"))?
            .active
            .as_ref()
            .filter(|reader| reader.handle == self.handle)
            .map(|reader| reader.resolved.clone())
            .context("saved native reader was unmounted")
    }

    #[cfg(any(native_stubs, test))]
    pub(super) fn unsupported_calls(&self) -> Result<BTreeMap<&'static str, usize>> {
        READERS
            .lock()
            .map_err(|_| anyhow!("native reader lock was poisoned"))?
            .active
            .as_ref()
            .filter(|reader| reader.handle == self.handle)
            .map(|reader| (*reader.unimplemented).clone())
            .context("saved native reader was unmounted")
    }

    pub(crate) fn unresolved(&self) -> Result<UnresolvedPayloads> {
        READERS
            .lock()
            .map_err(|_| anyhow!("native reader lock was poisoned"))?
            .active
            .as_ref()
            .filter(|reader| reader.handle == self.handle)
            .map(|reader| reader.unresolved.clone())
            .context("saved native reader was unmounted")
    }

    #[cfg(native_stubs)]
    pub(crate) fn set_visual_bindings(
        &self,
        bindings: HashMap<u64, VisualBinding>,
        animation_rigs: HashMap<u64, (Tgi, bool)>,
    ) -> Result<()> {
        let mut readers = READERS
            .lock()
            .map_err(|_| anyhow!("native reader lock was poisoned"))?;
        let reader = readers
            .active
            .as_mut()
            .filter(|reader| reader.handle == self.handle)
            .context("saved native reader was unmounted")?;
        reader.visual_bindings = bindings;
        reader.animation_rigs = animation_rigs;
        reader.query_revision = reader.query_revision.wrapping_add(1);
        reader.look_bindings.get_mut().clear();
        slot_links::follow_saved_bones(reader);
        show_saved_look(reader);
        Ok(())
    }

    /// Installs the saved driver lists of the SACS components.
    #[cfg(native_stubs)]
    pub(crate) fn set_sacs_drivers(&self, drivers: HashMap<u64, Vec<i32>>) -> Result<()> {
        let mut readers = READERS
            .lock()
            .map_err(|_| anyhow!("native reader lock was poisoned"))?;
        readers
            .active
            .as_mut()
            .filter(|reader| reader.handle == self.handle)
            .context("saved native reader was unmounted")?
            .sacs_drivers = drivers;
        Ok(())
    }

    /// Installs the lot refresh flags answered by `World_LotWasRefreshedImpl`.
    #[cfg(native_stubs)]
    pub(crate) fn set_refreshed_lots(&self, refreshed: HashMap<u64, Option<bool>>) -> Result<()> {
        let mut readers = READERS
            .lock()
            .map_err(|_| anyhow!("native reader lock was poisoned"))?;
        readers
            .active
            .as_mut()
            .filter(|reader| reader.handle == self.handle)
            .context("saved native reader was unmounted")?
            .refreshed_lots = refreshed;
        Ok(())
    }

    /// Installs component state and resolves the spatial bounds once per load.
    #[cfg(native_stubs)]
    pub(crate) fn set_components(
        &self,
        objects: &[crate::saved_world_objects::SavedWorldObject],
    ) -> Result<()> {
        let components: GuidMap<_> = objects
            .iter()
            .map(|object| {
                (
                    object.guid,
                    component_queries::SavedComponents::from_saved(object),
                )
            })
            .collect();
        let tree_bounds = plant_bounds::from_saved(objects, &components);
        // Reads the catalog, so before the lock.
        #[cfg(native_stubs)]
        let kept_afar = scene_entry::kept_afar(objects, crate::catalog_products::object_entry);
        let mut readers = READERS
            .lock()
            .map_err(|_| anyhow!("native reader lock was poisoned"))?;
        let reader = readers
            .active
            .as_mut()
            .filter(|reader| reader.handle == self.handle)
            .context("saved native reader was unmounted")?;
        reader.components = components;
        reader.tree_bounds = tree_bounds;
        #[cfg(native_stubs)]
        {
            let lites = objects.iter();
            reader.lites = lites.filter_map(|o| Some((o.guid, o.lite?))).collect();
            reader.lot_lites = Default::default();
            reader.near_lites = None;
            reader.ground_lites = None;
            reader.kept_afar = kept_afar;
        }
        reader.query_revision = reader.query_revision.wrapping_add(1);
        Ok(())
    }
}

impl Drop for SavedNativeReader {
    fn drop(&mut self) {
        crate::sim_models::clear(self.handle);
        let mut readers = READERS.lock().unwrap_or_else(PoisonError::into_inner);
        if readers
            .active
            .as_ref()
            .is_some_and(|reader| reader.handle == self.handle)
        {
            INITIALIZING_READER.store(0, Ordering::Release);
            #[cfg(native_stubs)]
            crate::scene_picture::reset();
            // Before another world can mount and set priorities of its own.
            #[cfg(native_stubs)]
            crate::saved_lot_detail::forget_world();
            let removed = readers.active.take();
            drop(readers);
            #[cfg(native_stubs)]
            crate::design::reset();
            #[cfg(native_stubs)]
            if let Some(reader) = &removed {
                routes::summarize(reader);
            }
            drop(removed);
            #[cfg(native_stubs)]
            crate::sim_models::swap::callbacks::dispatch();
            #[cfg(native_stubs)]
            crate::simulator_table::release(self.handle);
        }
    }
}

pub(crate) fn global_object_manager_id() -> u64 {
    READERS
        .lock()
        .ok()
        .and_then(|readers| {
            readers
                .active
                .as_ref()
                .map(|reader| reader.global_object_group)
        })
        .unwrap_or(0)
}

/// The refusals since the last call, by entry point.
#[cfg(all(test, native_stubs))]
pub(crate) fn take_refusals() -> BTreeMap<&'static str, usize> {
    let mut readers = READERS.lock().unwrap();
    std::mem::take(&mut *readers.active.as_mut().unwrap().unimplemented)
}

pub(crate) fn record_unimplemented(entry_point: &'static str) {
    if let Ok(mut readers) = READERS.lock() {
        if let Some(reader) = readers.active.as_mut() {
            let count = reader.unimplemented.entry(entry_point).or_default();
            *count = count.saturating_add(1);
        }
    }
}

/// Whether a save world is mounted.
#[cfg(native_stubs)]
pub(crate) fn world_mounted() -> bool {
    READERS.lock().is_ok_and(|readers| readers.active.is_some())
}

#[cfg(native_stubs)]
pub(super) fn set_play_mode(mode: crate::user_tools::PlayMode) {
    // Frame callbacks can read the world. Check the producer before locking it.
    let has_view = crate::saved_frames::has_frame_producer();
    let Ok(mut readers) = READERS.lock() else {
        return;
    };
    let Some(reader) = readers.active.as_mut() else {
        return;
    };
    // The routing listener also runs when another subsystem does not
    // accept the view transition. Build, Buy and Blueprint share one batch.
    reader
        .portal_edits
        .mode(mode.editor(), crate::display_levels::active().unwrap_or(0));
    let editor_transition = reader.play_mode.editor() || mode.editor();
    if editor_transition
        && (reader.play_mode.editor()
            || crate::display_levels::active().is_some_and(|id| reader.lot_ids.contains(&id)))
    {
        reader.play_mode = mode;
    } else if !reader.play_mode.select(mode, has_view) {
        record_unimplemented_in(reader, crate::user_tools::GENERIC);
    }
    drop(readers);
    lot_state::modes::refresh_entrance();
}

#[cfg(native_stubs)]
pub(crate) fn mark_routing_room(lot: u64, room: i32) {
    let Ok(mut readers) = READERS.lock() else {
        return;
    };
    if let Some(reader) = readers.active.as_mut().filter(|r| {
        r.routing
            .as_ref()
            .is_some_and(|w| w.portal_locks.contains_key(&lot))
    }) {
        reader.portal_edits.mark_room(lot, room);
    }
}

#[cfg(native_stubs)]
pub(crate) fn finish_editor_routing() {
    use crate::route_search::{world::RouteFilter, SearchWorld};
    let Ok(mut readers) = READERS.lock() else {
        return;
    };
    let Some(reader) = readers.active.as_mut() else {
        return;
    };
    let Some(id) = reader.portal_edits.editing() else {
        return;
    };
    // New ground can part a room, or join its parts again.
    let routing = reader.routing.as_ref();
    let ground = routing.is_some_and(|routing| routing.dirty_lots.contains(&id));
    let result = routes::obstruction::query_world(reader, RouteFilter::default(), |world| {
        world.world_failure()?;
        terrain::prepare_lot(world, id, ground)
    });
    match result {
        Ok(lot) => {
            if let Some(routing) = reader.routing.as_mut().filter(|_| ground) {
                reader.portal_edits.mark_lot(id, lot.areas.len());
                routing.dirty_lots.remove(&id);
                // The map of the world still has to follow, with the town.
                reader.routes.layout_changed = true;
            }
            reader.portal_edits.complete(id, lot);
        }
        Err(_) => record_unimplemented_in(reader, "RouteManager_OnExitBuildBuy"),
    }
}

/// A different tool is stored and announced with message
/// `0x487C406`. Its listeners are the sound manager while world audio is
/// initialised and the world view, which only the renderer reads.
#[cfg(native_stubs)]
pub(crate) fn set_world_tool(tool: u32) {
    let listening = {
        let Ok(mut readers) = READERS.lock() else {
            return;
        };
        let Some(reader) = readers.active.as_mut() else {
            return;
        };
        if reader.tool == tool {
            return;
        }
        reader.tool = tool;
        reader
            .ambience
            .as_ref()
            .is_some_and(|world| world.listening())
    };
    if listening {
        ambience::tool_changed(tool);
    }
}

#[cfg(native_stubs)]
pub(crate) fn object_set_ghost_state(guid: u64, ghost_type: u32, age_gender_species: u32) {
    let Ok(mut readers) = READERS.lock() else {
        return;
    };
    let Some(reader) = readers.active.as_mut() else {
        return;
    };
    // Like the original, an object without VisualState ignores the call.
    reader
        .world
        .set_ghost_state(guid, ghost_type, age_gender_species);
}

#[cfg(native_stubs)]
pub(crate) fn set_model_current_lot(guid: u64, on: bool) {
    if let Ok(mut readers) = READERS.lock() {
        if let Some(reader) = readers.active.as_mut() {
            reader.world.set_on_active_lot(guid, on);
        }
    }
}

#[cfg(native_stubs)]
pub(crate) fn set_model_suppressed(guid: u64, hidden: bool) {
    if let Ok(mut readers) = READERS.lock() {
        if let Some(reader) = readers.active.as_mut() {
            reader.world.set_model_suppressed(guid, hidden);
        }
    }
}

#[cfg(native_stubs)]
pub(crate) fn object_propagate_fade(guid: u64, enabled: bool) {
    let Ok(mut readers) = READERS.lock() else {
        return;
    };
    let Some(reader) = readers.active.as_mut() else {
        return;
    };
    // The flag only marks this model; the scene applies it to attached children.
    reader.world.propagate_fade(guid, enabled);
}

/// `World_WallExistsBetweenImpl` tests the segment between two managed
/// `LotLocation`s. An unloaded lot has no walls.
#[cfg(native_stubs)]
pub(crate) fn wall_exists_between(lot: u64, from: [u8; 12], to: [u8; 12]) -> i8 {
    let tile = |bytes: [u8; 12]| {
        let word = |at: usize| {
            i32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
        };
        ([word(0), word(4)], i32::from(bytes[8] as i8))
    };
    let package = crate::save_resource_scope::active_package().ok().flatten();
    let Ok(mut readers) = READERS.lock() else {
        return 0;
    };
    let Some(reader) = readers.active.as_mut() else {
        return 0;
    };
    if !reader.lot_ids.contains(&lot) {
        return 0;
    }
    match package
        .as_deref()
        .map(|package| crate::save_handles::wall_between_tiles(package, lot, tile(from), tile(to)))
    {
        Some(Ok(found)) => i8::from(found),
        _ => {
            *reader
                .unimplemented
                .entry("World_WallExistsBetweenImpl")
                .or_default() += 1;
            0
        }
    }
}

/// `World_GetRoomIdImpl` looks up a managed `LotLocation` (X, Z, level byte).
/// An unloaded lot has no rooms and gives -1.
#[cfg(native_stubs)]
pub(crate) fn room_at_lot_location(lot: u64, location: [u8; 12], definition: i32) -> i16 {
    let word = |at: usize| {
        i32::from_le_bytes([
            location[at],
            location[at + 1],
            location[at + 2],
            location[at + 3],
        ])
    };
    let package = crate::save_resource_scope::active_package().ok().flatten();
    let room = {
        let Ok(readers) = READERS.read() else {
            return -1;
        };
        let Some(reader) = readers.active.as_ref() else {
            return -1;
        };
        if !reader.lot_ids.contains(&lot) {
            return -1;
        }
        let tile = [word(0), word(4)];
        package.as_deref().map(|package| {
            crate::save_handles::room_at_lot_tile(package, lot, tile, location[8] as i8, definition)
        })
    };
    match room {
        Some(Ok(room)) => room,
        _ => {
            record_unimplemented("World_GetRoomIdImpl");
            -1
        }
    }
}

/// `World_ObjectSetNeverFade`: objects without VisualState ignore the call.
#[cfg(native_stubs)]
pub(crate) fn object_set_never_fade(guid: u64, enabled: bool) {
    let Ok(mut readers) = READERS.lock() else {
        return;
    };
    if let Some(reader) = readers.active.as_mut() {
        reader.world.set_never_fade(guid, enabled);
    }
}

#[cfg(native_stubs)]
pub(crate) fn object_remove_visual_override(guid: u64, kind: u16) -> i8 {
    let Ok(mut readers) = READERS.lock() else {
        return 0;
    };
    let Some(reader) = readers.active.as_mut() else {
        return 0;
    };
    reader.world.remove_visual_override(guid, kind) as i8
}

#[cfg(native_stubs)]
pub(crate) fn scratch_object(guid: u64, enabled: bool) {
    let Ok(mut readers) = READERS.lock() else {
        return;
    };
    if let Some(reader) = readers.active.as_mut() {
        reader.world.queue_scratch_object(guid, enabled);
    }
}

/// The catalog's own snow exclusion, read from the object definition.
/// `None` keeps the reason as loaded: an object without a definition (an
/// effect, an OBJK prop, or no catalog key) has nothing to read it from.
#[cfg(any(native_stubs, test))]
fn catalog_snow_block<'a>(
    catalog: Option<Tgi>,
    read: impl FnOnce(Tgi) -> Result<Option<std::borrow::Cow<'a, [u8]>>>,
) -> Result<Option<bool>> {
    let Some(key) = catalog.filter(|key| key.type_id == oh_formats::types::OBJD) else {
        return Ok(None);
    };
    let bytes = read(key)?.with_context(|| format!("missing object definition {key}"))?;
    Ok(Some(oh_formats::objd::catalog_blocks_snow(&bytes)?))
}

#[cfg(native_stubs)]
pub(crate) fn set_object_snow(guid: u64, enabled: bool) {
    let Ok(mut readers) = READERS.lock() else {
        return;
    };
    let Some(reader) = readers.active.as_mut() else {
        return;
    };
    if !reader.world.has_visual_state(guid) {
        return;
    }
    let supported = (|| -> Result<()> {
        let mut chain = Vec::new();
        let mut current = guid;
        while reader.world.has_visual_state(current) {
            ensure!(
                !chain.iter().any(|&(id, _)| id == current),
                "cycle in snow attachment chain"
            );
            let obj = reader
                .world
                .handle_for_guid(current)
                .and_then(|h| reader.world.get(h))
                .context("missing attachment")?;
            let blocks = catalog_snow_block(obj.catalog, crate::object_factory::saved_or_catalog)
                .with_context(|| format!("snow exclusion of {current:#018X}"))?;
            chain.push((current, blocks));
            let Some(parent) = obj.transform.and_then(|t| t.parent) else {
                break;
            };
            ensure!(
                reader.world.handle_for_guid(parent.guid).is_some(),
                "unresolved snow parent"
            );
            current = parent.guid;
        }
        let mut inherited = false;
        for &(owner, catalog_blocks) in chain.iter().rev() {
            inherited = reader
                .world
                .restore_snow_reasons(owner, catalog_blocks, inherited);
        }
        let seasons = crate::resources::installed_product_flags() & 0x8000 != 0;
        let mut pending = Vec::new();
        if reader.world.set_leaf_snow(guid, enabled, seasons) == Some(true) {
            pending.push(guid);
        }
        // A changed aggregate reaches attached children through their parent reason.
        let mut visited = vec![guid];
        while let Some(parent) = pending.pop() {
            let blocked = reader.world.snow_blocked(parent).unwrap_or(false);
            let children: Vec<_> = reader
                .world
                .iter()
                .filter(|child| {
                    child
                        .transform
                        .and_then(|t| t.parent)
                        .is_some_and(|p| p.guid == parent)
                        && reader.world.has_visual_state(child.guid)
                })
                .map(|child| (child.guid, child.catalog))
                .collect();
            for (child, catalog) in children {
                ensure!(
                    !visited.contains(&child),
                    "cycle in snow attachment children"
                );
                visited.push(child);
                let catalog_blocks =
                    catalog_snow_block(catalog, crate::object_factory::saved_or_catalog)
                        .with_context(|| format!("snow exclusion of child {child:#018X}"))?;
                if reader
                    .world
                    .inherit_parent_snow(child, catalog_blocks, blocked, seasons)
                    == Some(true)
                {
                    pending.push(child);
                }
            }
        }
        Ok(())
    })();
    if let Err(error) = supported {
        if INITIALIZING_READER.load(Ordering::Acquire) == reader.handle {
            eprintln!("Snow state {guid:#018X}: {error:#}");
            *reader
                .unimplemented
                .entry("World_SetObjectSnowImpl")
                .or_default() += 1;
        }
    }
}

#[cfg(any(native_stubs, test))]
const MODEL: u32 = 0x0166_1233;

/// The MODL key `World_ObjectSetModel` builds from a name hash
/// and a product group. The base game (group 0) falls back to the first
/// expansion's key when only that one exists.
#[cfg(any(native_stubs, test))]
fn model_key(hash: u32, group: u32, exists: impl Fn(&Tgi) -> bool) -> Tgi {
    let key = Tgi {
        type_id: MODEL,
        group: 1 ^ group,
        instance: u64::from(hash ^ group),
    };
    if group != 0 || exists(&key) {
        return key;
    }
    let expansion = Tgi {
        group: key.group ^ 0x0800_0000,
        instance: if key.instance & 0xf800_0000 == 0 {
            key.instance ^ 0x0800_0000
        } else {
            key.instance
        },
        ..key
    };
    if exists(&expansion) {
        expansion
    } else {
        key
    }
}

#[cfg(native_stubs)]
pub(crate) fn object_set_model(guid: u64, hash: u32, group: u32) {
    let Ok(mut readers) = READERS.lock() else {
        return;
    };
    let Some(reader) = readers.active.as_mut() else {
        return;
    };
    if !reader.world.has_model_node(guid) {
        return;
    }
    let key = model_key(hash, group, |key| {
        crate::save_resource_scope::contains(key)
            || crate::resources::player_vfs().is_ok_and(|vfs| vfs.get(key).is_some())
    });
    replace_model(reader, guid, key, "World_ObjectSetModel");
}

/// The key overload takes a complete TGI without hashing its instance
/// or substituting the first expansion for a missing base-game model.
#[cfg(native_stubs)]
pub(crate) fn object_set_model_key(guid: u64, key: Tgi) {
    let Ok(mut readers) = READERS.lock() else {
        return;
    };
    if let Some(reader) = readers.active.as_mut() {
        if reader.world.has_model_node(guid) {
            replace_model(reader, guid, key, "World_ObjectSetModelKey");
        }
    }
}

#[cfg(native_stubs)]
fn replace_model(reader: &mut Reader, guid: u64, key: Tgi, entry: &'static str) {
    if reader.world.saved_model_source(guid) == Some(key) {
        return;
    }
    // The reload reads the bounds of the proxy that shares the
    // model's group and instance.
    let proxy = Tgi {
        type_id: oh_formats::types::VPXY,
        ..key
    };
    let read = crate::object_factory::saved_or_catalog;
    let bounds = read(proxy).and_then(|bytes| {
        bytes
            .as_deref()
            .map(oh_formats::objd::parse_vpxy_bounds)
            .transpose()
            .map_err(Into::into)
    });
    let source = matches!(bounds, Ok(Some(_))).then_some(proxy);
    if reader.world.set_model_source(guid, key, source) != Some(true) {
        return;
    }
    let bindings = crate::object_factory::read_model_bindings(key, read);
    if bounds.is_err() || bindings.is_err() {
        record_unimplemented_in(reader, entry);
    }
    if let Err(error) = bounds {
        eprintln!("Cannot read model bounds {proxy} for {guid:016X}: {error:#}");
    }
    match bindings {
        Ok(bindings) => reader.world.bind_catalog_materials(guid, bindings),
        Err(error) => eprintln!("Cannot bind model {key} for {guid:016X}: {error:#}"),
    }
}

#[cfg(native_stubs)]
pub(crate) fn update_appearance(
    guid: u64,
    command: Option<oh_world::native_objects::appearance::Command>,
    entry: &'static str,
) {
    let Ok(mut readers) = READERS.lock() else {
        return;
    };
    let Some(reader) = readers.active.as_mut() else {
        return;
    };
    if reader.world.handle_for_guid(guid).is_none() {
        return;
    }
    let refusal = match command {
        // The name table hashes ASCII names only.
        None => Some("name".to_owned()),
        Some(command) => apply_appearance(reader, guid, command),
    };
    let Some(reason) = refusal else {
        return;
    };
    // Reset blend messages have an ECS scene receiver. Asset changes and
    // non-reset blends with unverified prior weight still require scene bindings.
    if INITIALIZING_READER.load(Ordering::Acquire) == reader.handle {
        eprintln!("APPEARANCE_FAIL entry={entry} object={guid:016X} reason={reason}");
        *reader.unimplemented.entry(entry).or_default() += 1;
    }
}

/// Applies a command to the components of an object and binds what the scene
/// must show for it. The answer names what the scene cannot show.
#[cfg(native_stubs)]
fn apply_appearance(
    reader: &mut Reader,
    guid: u64,
    command: oh_world::native_objects::appearance::Command,
) -> Option<String> {
    use oh_world::native_objects::appearance::Command;
    let material = match &command {
        Command::Material { name, .. } => Some(*name),
        _ => None,
    };
    let geometry = match &command {
        Command::Geometry(name) => Some(*name),
        _ => None,
    };
    let changes = reader.world.update_appearance(guid, command);
    let dynamic = reader.dynamic.contains_key(&guid);
    let mut unbound = None;
    // The scene takes any name and shows the plain look where the model has
    // no set of that name. An object without a model resource has no sets at
    // all, so the name stays in its Model component and nothing else happens.
    if (changes.material || changes.geometry)
        && reader.world.catalog_bindings(guid).is_none()
        && !without_model(reader, guid)
    {
        let read = if dynamic {
            let source = reader.world.saved_model_source(guid);
            source
                .context("a created object without its model")
                .and_then(crate::object_factory::catalog_materials)
        } else {
            saved_bindings(reader, guid)
        };
        match read {
            Ok(bindings) => reader.world.bind_catalog_materials(guid, bindings),
            Err(error) => {
                let binding = reader.visual_bindings.get(&guid);
                unbound = Some(format!("model binding={binding:?}: {error:#}"));
            }
        }
    }
    if unbound.is_some() {
        return unbound;
    }
    if let Some((_, duration, reset)) = changes.blend {
        if !reset {
            return Some("blend from an unknown weight".into());
        }
        if !duration.is_finite() {
            return Some(format!("blend time {duration}"));
        }
    }
    reader.world.catalog_bindings(guid)?;
    if let Some(name) = material.filter(|_| changes.material) {
        // Only the scene needs the decoded textures. Decoding them here too
        // stopped the scripts for up to 0.4 s.
        let has_data = if dynamic {
            crate::object_factory::catalog_has_data
        } else {
            crate::object_factory::saved_or_catalog_has_data
        };
        let mut missing = None;
        let bound = reader.world.can_bind_material(guid, name, |texture| {
            let found = matches!(has_data(texture), Ok(true));
            if !found {
                missing = Some(texture);
            }
            found
        });
        if !bound {
            return Some(format!("material={name:08X} texture={missing:?}"));
        }
    }
    let name = geometry.filter(|_| changes.geometry)?;
    (!reader.world.can_bind_geometry(guid, name)).then(|| format!("geometry={name:08X}"))
}

/// Whether the Model component of an object names no model resource. The
/// look of a Sim comes from its outfit, which has no material sets.
#[cfg(native_stubs)]
fn without_model(reader: &Reader, guid: u64) -> bool {
    let object = reader
        .world
        .handle_for_guid(guid)
        .and_then(|handle| reader.world.get(handle));
    object.is_some_and(|object| object.spatial.sim)
        || (!matches!(
            reader.visual_bindings.get(&guid),
            Some(VisualBinding::RefreshPrimary | VisualBinding::Unresolved)
        ) && reader.world.saved_model_source(guid).is_none())
}

/// Material and geometry sets of the model a saved object shows.
#[cfg(native_stubs)]
fn saved_bindings(
    reader: &Reader,
    guid: u64,
) -> Result<oh_world::native_objects::appearance::CatalogMaterials> {
    let model = saved_model(reader, guid)?;
    crate::object_factory::read_model_bindings(model, crate::object_factory::saved_or_catalog)
        .with_context(|| format!("visual {model}"))
}

#[cfg(native_stubs)]
fn saved_model(reader: &Reader, guid: u64) -> Result<Tgi> {
    match reader.visual_bindings.get(&guid) {
        Some(VisualBinding::Stored) => reader.world.saved_model_source(guid),
        Some(VisualBinding::RefreshPrimary) => {
            let object = reader
                .world
                .handle_for_guid(guid)
                .and_then(|handle| reader.world.get(handle));
            let product = object
                .and_then(|object| object.catalog)
                .context("no product")?;
            let read = &mut crate::object_factory::saved_or_catalog;
            Some(crate::time_controller::catalog_proxy(product, read)?)
        }
        Some(VisualBinding::Unresolved) | None => None,
    }
    .context("unresolved visual resource")
}

/// The models of the loaded objects draw the material and geometry states
/// saved with them, before any script selects another.
/// A script that selects the saved state again changes nothing, so no later
/// call would bring it to the scene.
#[cfg(native_stubs)]
fn show_saved_look(reader: &mut Reader) {
    let mut models = HashMap::new();
    for guid in reader.world.saved_look_owners() {
        let Ok(model) = saved_model(reader, guid) else {
            continue;
        };
        let bindings = models.entry(model).or_insert_with(|| {
            let read = crate::object_factory::saved_or_catalog;
            crate::object_factory::read_model_bindings(model, read)
                .map_err(|error| eprintln!("Cannot read the saved look of {model}: {error:#}"))
                .ok()
        });
        if let Some(bindings) = bindings {
            reader.world.bind_catalog_materials(guid, bindings.clone());
            reader.world.queue_saved_look(guid);
        }
    }
}

/// Count an unmodelled call once world initialization has begun. Despite the
/// name this is a live stop for the rest of the session (see
/// `INITIALIZING_READER`); only calls before initialization are ignored.
#[cfg(any(native_stubs, test))]
pub(crate) fn record_initialization_stub(entry_point: &'static str) {
    let handle = INITIALIZING_READER.load(Ordering::Acquire);
    if handle != 0 {
        if let Ok(mut readers) = READERS.lock() {
            if let Some(reader) = readers
                .active
                .as_mut()
                .filter(|reader| reader.handle == handle)
            {
                let count = reader.unimplemented.entry(entry_point).or_default();
                *count = count.saturating_add(1);
            }
        }
    }
}

pub(crate) fn load_object(handle: u32, ordinal: i32) -> u32 {
    let Ok(ordinal) = usize::try_from(ordinal) else {
        return INVALID_NATIVE_OBJECT;
    };
    let Ok(mut readers) = READERS.lock() else {
        return INVALID_NATIVE_OBJECT;
    };
    let Readers {
        active,
        last_object_slot,
        ..
    } = &mut *readers;
    let Some(reader) = active.as_mut().filter(|reader| reader.handle == handle) else {
        return INVALID_NATIVE_OBJECT;
    };
    let Some(payload) = reader.payloads[..reader.saved_payload_count]
        .get(ordinal)
        .and_then(Option::as_ref)
    else {
        reader.unresolved.missing = reader.unresolved.missing.saturating_add(1);
        return INVALID_NATIVE_OBJECT;
    };
    let type_id = payload.type_id();
    if let Some((tag, slot)) = payload
        .handle_tag()
        .zip(last_object_slot.checked_add(1))
        .filter(|(_, slot)| *slot <= READER_SLOT_MASK)
    {
        *last_object_slot = slot;
        let handle = (tag << 24) | slot;
        reader.object_handles.insert(handle, ordinal);
        *reader.resolved.entry(type_id).or_default() += 1;
        sacs::schedule_restored(reader, handle);
        return handle;
    }
    let count = reader.unresolved.unrestored.entry(type_id).or_default();
    *count = count.saturating_add(1);
    INVALID_NATIVE_OBJECT
}

pub(super) fn with_route<R>(handle: u32, action: impl FnOnce(&mut SavedRoute) -> R) -> Option<R> {
    with_payload(handle, |payload| match payload {
        SavedPayload::Route(route) => Some(action(route.get_mut())),
        _ => None,
    })
}

#[cfg(native_stubs)]
pub(super) fn set_route_lock_keys(handle: u32, keys: &[u64]) {
    with_route(handle, |route| route.set_lock_keys(keys));
}

#[cfg(native_stubs)]
pub(crate) fn force_weather(guid: u64, weather: u16) {
    if let Ok(mut readers) = READERS.lock() {
        if let Some(reader) = readers.active.as_mut() {
            reader.world.force_weather(guid, weather);
        }
    }
}

#[cfg(native_stubs)]
pub(super) fn set_steering_debug_identifier(guid: u64, identifier: Vec<u8>) {
    if let Ok(mut readers) = READERS.lock() {
        if let Some(reader) = readers.active.as_mut() {
            reader.world.set_steering_debug_identifier(guid, identifier);
        }
    }
}

#[cfg(native_stubs)]
pub(super) fn update_vehicle_route(
    guid: u64,
    update: oh_world::native_objects::vehicle::VehicleRouteUpdate,
) {
    if let Ok(mut readers) = READERS.lock() {
        if let Some(reader) = readers.active.as_mut() {
            reader.world.update_vehicle_route(guid, update);
        }
    }
}

/// Follower position and forward axis for the route:
/// `None` when no object has the GUID, unsupported when its world pose is
/// not available.
#[cfg(native_stubs)]
fn follower_pose(
    world: &NativeObjects,
    dynamic: &GuidMap<DynamicObject>,
    guid: u64,
) -> Result<Option<crate::route_plan::FollowerPose>, crate::route_plan::Unsupported> {
    let known = dynamic.contains_key(&guid) || world.handle_for_guid(guid).is_some();
    if !known {
        return Ok(None);
    }
    let pose = world
        .transform_pose(guid)
        .ok_or(crate::route_plan::Unsupported)?;
    Ok(Some(crate::route_plan::FollowerPose {
        position: pose.position,
        forward: pose.z_axis(),
    }))
}

/// `Route_PlanFromPoint` resolves a surface before the point search.
#[cfg(native_stubs)]
pub(super) fn plan_route_from_point(handle: u32, position: [f32; 3]) -> [u8; 72] {
    routes::registered(handle, routes::Request::PlanFromPoint(position))
}

/// `Route_Plan` uses the active world and the follower of this handle.
#[cfg(native_stubs)]
pub(super) fn plan_route(handle: u32) -> [u8; 72] {
    routes::registered(handle, routes::Request::Plan)
}

/// `Route_Replan` starts at the current follower position.
#[cfg(native_stubs)]
pub(super) fn replan_route(handle: u32) -> [u8; 72] {
    routes::registered(handle, routes::Request::Replan)
}

/// `Route_ReplanFromPosition` replans a saved route from an explicit world point.
#[cfg(native_stubs)]
pub(super) fn replan_route_from_position(handle: u32, position: [f32; 3]) -> [u8; 72] {
    routes::registered(handle, routes::Request::ReplanFromPosition(position))
}

pub(super) fn with_driver<R>(handle: u32, action: impl FnOnce(&mut SavedDriver) -> R) -> Option<R> {
    let mut readers = READERS.lock().ok()?;
    let reader = readers.active.as_mut()?;
    if reader.closed_drivers.contains(&handle) {
        return None;
    }
    #[cfg(any(native_stubs, test))]
    if let Some(driver) = reader.runtime_drivers.get_mut(&handle) {
        return Some(action(driver));
    }
    let &ordinal = reader.object_handles.get(&handle)?;
    match reader.payloads.get_mut(ordinal)?.as_mut()? {
        SavedPayload::Driver(driver) => Some(action(driver)),
        _ => None,
    }
}

#[cfg(native_stubs)]
pub(crate) use sacs::long_wait::check as long_sacs_waits;
#[cfg(native_stubs)]
pub(crate) use sacs::resume_saved_sacs;
pub(crate) use sacs::{enter_sacs_state, update_sacs};

/// A driver acquired at runtime or restored from the save.
fn live_driver<'a>(
    runtime: &'a mut HashMap<u32, SavedDriver>,
    handles: &HashMap<u32, usize>,
    payloads: &'a mut [Option<SavedPayload>],
    handle: u32,
) -> Option<&'a mut SavedDriver> {
    if let Some(driver) = runtime.get_mut(&handle) {
        return Some(driver);
    }
    match payloads.get_mut(*handles.get(&handle)?)?.as_mut()? {
        SavedPayload::Driver(driver) => Some(driver),
        _ => None,
    }
}

/// Reports whether any live SACS driver still needs an animation update.
pub(crate) fn has_pending_sacs() -> bool {
    READERS.lock().is_ok_and(|readers| {
        readers.active.as_ref().is_some_and(|reader| {
            reader.pending_sacs_entries.iter().any(|handle| {
                reader.runtime_drivers.contains_key(handle)
                    || reader.object_handles.contains_key(handle)
            })
        })
    })
}

#[cfg(native_stubs)]
pub(crate) use sacs::acquire::acquire_driver;
#[cfg(test)]
use sacs::acquire::acquire_driver_with;

#[cfg(native_stubs)]
pub(super) fn set_driver_actor(handle: u32, name: u32, guid: u64) {
    if let Ok(mut readers) = READERS.lock() {
        if let Some(reader) = readers.active.as_mut() {
            if reader.closed_drivers.contains(&handle) {
                return;
            }
            let object = reader.world.handle_for_guid(guid).map_or(0, |_| guid);
            let bind = match object {
                0 => sacs::props::ActorBind::Write,
                object => reader.actor_bind(object),
            };
            let origin = sacs::Origin::new(reader, "set_actor", handle);
            if bind == sacs::props::ActorBind::Skip {
                sacs::trace_set_actor(&origin, name, object, None, "animation_without_rig");
                return;
            }
            if let Some(driver) = live_driver(
                &mut reader.runtime_drivers,
                &reader.object_handles,
                &mut reader.payloads,
                handle,
            ) {
                let mut frame = crate::saved_sacs::Frame::default();
                driver.replace_actor(name, object, &mut frame);
                if bind == sacs::props::ActorBind::Unknown {
                    for &old in &frame.retired_props {
                        sacs::trace_set_actor(
                            &origin,
                            name,
                            object,
                            Some(old),
                            "animation_component_not_known",
                        );
                    }
                }
                sacs::commit(reader, &mut frame, &origin);
            }
        }
    }
}
fn with_payload<R>(handle: u32, action: impl FnOnce(&mut SavedPayload) -> Option<R>) -> Option<R> {
    let mut readers = READERS.lock().ok()?;
    let reader = readers.active.as_mut()?;
    let &ordinal = reader.object_handles.get(&handle)?;
    action(reader.payloads.get_mut(ordinal)?.as_mut()?)
}

pub(super) fn release_object(handle: u32, expected_tag: u32) {
    if handle >> 24 != expected_tag {
        return;
    }
    if let Ok(mut readers) = READERS.lock() {
        if let Some(reader) = readers.active.as_mut() {
            if expected_tag == u32::from(DRIVER_TAG) {
                sacs::release::close(reader, handle);
                return;
            }
            if let Some(slot) = reader.object_handles.remove(&handle) {
                if slot >= reader.saved_payload_count {
                    #[cfg(native_stubs)]
                    routes::follow::release_slot(reader, slot);
                    reader.payloads[slot] = None;
                    #[cfg(native_stubs)]
                    create_routes::recycle(reader, slot);
                }
            }
        }
    }
}

fn with_object<R>(guid: u64, read: impl FnOnce(&NativeObjectState) -> R) -> Option<R> {
    let readers = READERS.read().ok()?;
    let world = &readers.active.as_ref()?.world;
    world.get(world.handle_for_guid(guid)?).map(read)
}

#[cfg(native_stubs)]
pub(super) fn object_slot_resource(guid: u64) -> Option<Tgi> {
    with_object(guid, |object| object.slot_resource).flatten()
}

#[cfg(native_stubs)]
pub(super) fn slot_enabled(guid: u64, name: u32) -> u8 {
    let Ok(readers) = READERS.lock() else {
        return 0;
    };
    u8::from(
        readers
            .active
            .as_ref()
            .is_some_and(|reader| reader.world.slot_enabled(guid, name)),
    )
}

#[cfg(native_stubs)]
pub(super) fn enable_slot(guid: u64, name: u32, enabled: i32) -> u8 {
    let Ok(mut readers) = READERS.lock() else {
        return 0;
    };
    let Some(reader) = readers.active.as_mut() else {
        return 0;
    };
    let world = &mut reader.world;
    let Some(owner) = world
        .handle_for_guid(guid)
        .and_then(|handle| world.get(handle))
    else {
        return 0;
    };
    if !owner.has_slots() {
        return 0;
    }
    // Success depends on the component, not the name. Re-enabling a
    // missing slot cannot alter any state and needs no resource lookup.
    let enabled = enabled as u8 != 0;
    if !enabled && name != 0 {
        let Some(key) = owner.slot_resource else {
            return 1;
        };
        match crate::slots::find_slot_resource(key, |bytes| {
            Ok(oh_formats::lot::parse_slot_table(bytes)?.contains_name(name))
        }) {
            Ok(Some(true)) => {}
            Ok(_) => return 1,
            Err(_) => {
                record_unimplemented_in(reader, "Slots_EnableSlotImpl");
                return 0;
            }
        }
    }
    world.set_slot_enabled(guid, name, enabled);
    1
}

#[cfg(native_stubs)]
pub(super) fn static_slot_rig(guid: u64) -> Option<Tgi> {
    let readers = READERS.lock().ok()?;
    let reader = readers.active.as_ref()?;
    let &(rig, has_controllers) = reader.animation_rigs.get(&guid)?;
    let posed = reader
        .components
        .get(&guid)
        .is_some_and(component_queries::SavedComponents::has_pose);
    if has_controllers || posed || reader.time_controllers.contains_key(&guid) {
        return None;
    }
    (rig.type_id == oh_formats::types::RIG).then_some(rig)
}

/// A standalone effect whose parent belongs to the loaded save.
#[cfg(native_stubs)]
pub(super) fn effect_on_saved_parent(child: u64, parent: u64) -> bool {
    let Ok(readers) = READERS.lock() else {
        return false;
    };
    readers.active.as_ref().is_some_and(|reader| {
        reader.world.effect(child).is_some()
            && reader.world.handle_for_guid(parent).is_some()
            && !reader.dynamic.contains_key(&parent)
    })
}

#[cfg(native_stubs)]
pub(super) fn attach_effect_to_slot(
    child: u64,
    key: Tgi,
    offset: NativeTransform,
    slot: oh_world::native_objects::attachment::NativeSlotFrame,
) -> Result<bool> {
    let mut readers = READERS
        .lock()
        .map_err(|_| anyhow!("native reader lock was poisoned"))?;
    let Some(reader) = readers.active.as_mut() else {
        return Ok(false);
    };
    let world = &mut reader.world;
    let Some(child_handle) = world.handle_for_guid(child) else {
        return Ok(false);
    };
    let Some(child_state) = world.get(child_handle) else {
        return Ok(false);
    };
    if child_state.transform.is_none() {
        return Ok(false);
    }
    ensure!(
        world.effect(child).is_some(),
        "attachment child is not a standalone effect"
    );
    let parent = offset.parent.context("attachment has no parent")?.guid;
    let Some(parent_handle) = world.handle_for_guid(parent) else {
        return Ok(false);
    };
    ensure!(
        !reader.dynamic.contains_key(&parent),
        "dynamic parent attachment is unsupported"
    );
    let parent_key = world
        .get(parent_handle)
        .and_then(|state| state.slot_resource);
    ensure!(
        parent_key == Some(key),
        "attachment parent slot resource changed"
    );
    let attached = world.attach_effect_to_saved_slot(child, offset, slot);
    if attached
        && slot.resting_bone_frame.is_some()
        && std::env::var_os("OPENHOOD_NATIVE_TRACE_CLASS")
            .is_some_and(|class| class == "ScriptCore.Slots")
    {
        if let Some(pose) = world.world_pose(child) {
            use std::io::{self, Write};
            let [x, y, z] = pose.position;
            let _ = writeln!(
                io::stdout().lock(),
                "BOOT_STAGE\tAttached effect {child:016X} to object {parent:016X} bone {:08X} at [{x:.5}, {y:.5}, {z:.5}]",
                slot.bone_hash
            );
        }
    }
    Ok(attached)
}

/// The static pose of the owner: the original composes slots with the
/// Transform, not with an animated joint above it.
#[cfg(native_stubs)]
pub(super) fn object_slot_pose(
    guid: u64,
) -> Option<(
    Option<Tgi>,
    Option<oh_world::native_objects::NativeWorldPose>,
)> {
    let readers = READERS.lock().ok()?;
    let world = &readers.active.as_ref()?.world;
    let object = world.get(world.handle_for_guid(guid)?)?;
    object.transform?;
    Some((object.slot_resource, world.transform_pose(guid)))
}

#[cfg(native_stubs)]
pub(super) fn object_time_controller_source(
    guid: u64,
) -> Option<(u32, crate::time_controller::RigSource)> {
    let readers = READERS.lock().ok()?;
    let reader = readers.active.as_ref()?;
    Some((reader.handle, rig_source(reader, guid)?))
}

/// Vehicle setup already holds the reader lock while binding the body.
#[cfg(native_stubs)]
fn rig_source(reader: &Reader, guid: u64) -> Option<crate::time_controller::RigSource> {
    let object = reader.world.get(reader.world.handle_for_guid(guid)?)?;
    if let Some(key) = reader.components.get(&guid).and_then(|c| c.rig_request) {
        return Some(crate::time_controller::RigSource::SavedRig(key));
    }
    let binding = reader
        .visual_bindings
        .get(&guid)
        .copied()
        .unwrap_or_else(
            || match (reader.dynamic.contains_key(&guid), object.visual) {
                (true, Some(_)) => VisualBinding::Stored,
                (true, None) => VisualBinding::RefreshPrimary,
                (false, _) => VisualBinding::Unresolved,
            },
        );
    let rig = reader
        .animation_rigs
        .get(&guid)
        .map(|&(rig, _)| rig)
        .filter(|_| !reader.dynamic.contains_key(&guid));
    Some(crate::time_controller::RigSource::new(
        rig,
        object.visual,
        object.catalog,
        binding,
    ))
}

#[cfg(native_stubs)]
pub(super) fn install_time_controller(
    handle: u32,
    guid: u64,
    controller: crate::time_controller::TimeController,
) {
    let Ok(mut readers) = READERS.lock() else {
        return;
    };
    if let Some(reader) = readers
        .active
        .as_mut()
        .filter(|reader| reader.handle == handle && reader.world.handle_for_guid(guid).is_some())
    {
        reader.time_controllers.insert(guid, controller);
        reader.world.invalidate_resting_attachment_bones(guid);
    }
}

#[cfg(native_stubs)]
pub(super) fn set_time_controller_period(guid: u64, bone: u32, period: f32) -> Option<Result<()>> {
    READERS
        .lock()
        .ok()?
        .active
        .as_mut()?
        .time_controllers
        .get_mut(&guid)
        .map(|controller| controller.set_period(bone, period))
}

#[cfg(native_stubs)]
pub(super) fn has_scene_object(guid: u64) -> bool {
    READERS.lock().ok().is_some_and(|readers| {
        readers
            .active
            .as_ref()
            .is_some_and(|r| r.world.handle_for_guid(guid).is_some())
    })
}

#[cfg(native_stubs)]
pub(super) fn sim_frame(lot: u64) -> Option<Vec<crate::sim_frame::publish::Node>> {
    let private = crate::windows::scene::attached_objects();
    let eye = camera::position();
    let mut nodes = sim_nodes(|reader, guid| {
        if private.contains(&guid) || !scene_entry::model_present(reader, guid) {
            return None;
        }
        // Slot parents and global placement groups can change the rendering lot.
        let (level, _) = scene_entry::object_floor(reader, guid, lot)?;
        let world = reader
            .world
            .world_pose(guid)
            .map(|pose| [pose.x_axis(), pose.up, pose.z_axis(), pose.position]);
        Some((level, world, scene_entry::opacity(reader, guid)))
    })?;
    // Models are prepared in this order, one after the other.
    let distance = |node: &crate::sim_frame::publish::Node| {
        let place = node.world.map_or(eye, |[.., place]| place);
        (0..3).map(|i| (place[i] - eye[i]).powi(2)).sum::<f32>()
    };
    nodes.sort_by(|a, b| distance(a).total_cmp(&distance(b)));
    Some(nodes)
}

#[cfg(native_stubs)]
pub(super) fn private_sim_frame(objects: &[u64]) -> Option<Vec<crate::sim_frame::publish::Node>> {
    let origin = [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.], [0.; 3]];
    let mut nodes = sim_nodes(|reader, guid| {
        (objects.contains(&guid)
            && reader.cas_scene.private(guid)
            && !reader
                .world
                .model_draw_state(guid)
                .is_some_and(|m| m.do_not_draw))
        .then_some((0, Some(origin), 1.))
    })?;
    nodes.sort_by_key(|node| objects.iter().position(|&guid| guid == node.guid));
    Some(nodes)
}

/// The models of Sims for their portraits. Those need neither a place in the
/// world nor a lot that is drawn, so a Sim at work has one too.
#[cfg(native_stubs)]
pub(super) fn portrait_sims(sims: &[u64]) -> Option<Vec<crate::sim_frame::publish::Node>> {
    let origin = [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.], [0.; 3]];
    sim_nodes(|_, guid| sims.contains(&guid).then_some((0, Some(origin), 1.)))
}

#[cfg(native_stubs)]
pub(super) fn sculpture_pose(owner: u64) -> Option<crate::sim_frame::publish::Node> {
    sim_nodes(|_, guid| (owner == guid).then_some((0, None, 1.)))?.pop()
}

/// A Sim's floor, its place in the world and its opacity.
#[cfg(native_stubs)]
type SimPlacement = (i32, Option<[[f32; 3]; 4]>, f32);

#[cfg(native_stubs)]
fn sim_nodes(
    placement: impl Fn(&Reader, u64) -> Option<SimPlacement>,
) -> Option<Vec<crate::sim_frame::publish::Node>> {
    // A worker of the renderer asks while the scripts run.
    let readers = READERS.read().ok()?;
    let Some(reader) = readers.active.as_ref() else {
        return Some(Vec::new());
    };
    Some(crate::sim_models::snapshot(reader.handle, |guid, state| {
        let (level, world, opacity) = placement(reader, guid)?;
        let object = reader.world.handle_for_guid(guid)?;
        let handle = match state {
            crate::sim_models::State::Built(model) => model.frame_handle,
            _ => object,
        };
        Some(crate::sim_frame::publish::Node {
            guid,
            handle,
            level,
            world,
            rig: reader.animation_rigs.get(&guid).map(|&(rig, _)| rig),
            rotations: reader.look_at.rotations(guid, handle),
            translations: {
                let look = reader.look_at.translations(guid, handle);
                match reader
                    .components
                    .get(&guid)
                    .zip(reader.animation_rigs.get(&guid))
                {
                    Some((item, &(rig, _))) => item.combined_positions(rig, look),
                    None => look,
                }
            },
            samples: reader
                .components
                .get(&guid)
                .and_then(|item| item.samples())
                .unwrap_or_default(),
            ik_targets: ik_targets::of(reader, guid),
            state: state.clone(),
            opacity,
            ghost: reader.world.ghost_state(guid).unwrap_or_default(),
            occult: {
                use crate::sim_frame::{ALIEN, GENIE, VAMPIRE, WEREWOLF};
                use oh_world::native_objects::appearance::{
                    ALIEN_FIXUP, GENIE_FIXUP, VAMPIRE_FIXUP, WEREWOLF_FIXUP,
                };
                [
                    (VAMPIRE_FIXUP, VAMPIRE),
                    (GENIE_FIXUP, GENIE),
                    (WEREWOLF_FIXUP, WEREWOLF),
                    (ALIEN_FIXUP, ALIEN),
                ]
                .into_iter()
                .filter(|&(fixup, _)| reader.world.has_visual_fixup(guid, fixup))
                .fold(0, |looks, (_, look)| looks | look)
            },
        })
    }))
}

#[cfg(native_stubs)]
pub(super) fn clock_frame(lot: u64, seconds: f32) -> Option<Vec<crate::clock_frame::ClockTrackV1>> {
    let readers = READERS.lock().ok()?;
    let mut tracks = Vec::new();
    let Some(reader) = readers.active.as_ref() else {
        return Some(tracks);
    };
    for (&guid, controller) in &reader.time_controllers {
        let belongs_to_lot = reader
            .world
            .handle_for_guid(guid)
            .and_then(|handle| reader.world.get(handle))
            .is_some_and(|object| object.group == lot);
        if belongs_to_lot {
            controller.frame_tracks(guid, seconds, &mut tracks);
        }
    }
    for posed in clip_pose::frame(reader, lot) {
        let turned = posed.rotations();
        tracks.extend(turned.into_iter().map(|(bone, rotation)| {
            crate::clock_frame::ClockTrackV1 {
                guid: posed.guid,
                rig_instance: posed.rig.instance,
                rig_group: posed.rig.group,
                bone,
                rotation,
            }
        }));
    }
    Some(tracks)
}

/// Samples a loaded object's registered clock channel at the given world time of day.
///
/// The result is a local-space quaternion in XYZW order.
#[cfg(native_stubs)]
pub fn saved_time_bone_rotation(guid: u64, bone: u32, world_seconds: f32) -> Option<[f32; 4]> {
    READERS
        .lock()
        .ok()?
        .active
        .as_ref()?
        .time_controllers
        .get(&guid)?
        .rotation_at(bone, world_seconds)
}

/// Identifies a newly reserved object and the save world that owns it.
#[cfg(any(native_stubs, test))]
#[derive(Clone, Copy)]
pub(super) struct StagedObject {
    reader: u32,
    pub(super) guid: u64,
    handle: u32,
}

#[cfg(native_stubs)]
pub(super) fn bind_catalog_materials(
    object: StagedObject,
    materials: oh_world::native_objects::appearance::CatalogMaterials,
) {
    if let Ok(mut readers) = READERS.lock() {
        if let Some(reader) = readers
            .active
            .as_mut()
            .filter(|r| r.handle == object.reader)
        {
            reader.world.bind_catalog_materials(object.guid, materials);
        }
    }
}

/// Hands a finished model to the scene node of a staged object.
#[cfg(native_stubs)]
pub(super) fn give_model(object: StagedObject, model: Arc<crate::sim_models::Model>) {
    crate::sim_models::swap::install(object.reader, object.guid, Some(model), false, None);
}

/// The slot table of an object, if it has the component.
#[cfg(all(native_stubs, test))]
pub(super) fn slot_table(guid: u64) -> Option<Option<Tgi>> {
    let readers = READERS.lock().ok()?;
    let reader = readers.active.as_ref()?;
    let object = reader.world.get(reader.world.handle_for_guid(guid)?)?;
    object.spatial.slots.then_some(object.slot_resource)
}

#[cfg(native_stubs)]
#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct CreatedScript {
    pub(super) class_name: Arc<str>,
    pub(super) allow_catalog_class_update: bool,
}

#[cfg(any(native_stubs, test))]
#[derive(Default)]
struct DynamicObject {
    published: bool,
    /// The creation path established whether the object has Lighting.
    lighting_known: bool,
    #[cfg(native_stubs)]
    lite: Option<Tgi>,
    #[cfg(native_stubs)]
    script: Option<CreatedScript>,
    #[cfg(native_stubs)]
    manager: Option<u64>,
    /// When the object joined its manager, counted per load.
    #[cfg(native_stubs)]
    manager_order: u64,
    #[cfg(native_stubs)]
    has_transform: bool,
    /// Audio becomes active on scene entry, even without a manager.
    #[cfg(native_stubs)]
    audio_active: bool,
    #[cfg(native_stubs)]
    disallow_hiding: bool,
    #[cfg(native_stubs)]
    scene_floor: Option<([f32; 3], SavedPlacedLocation)>,
}

#[cfg(test)]
pub(super) fn stage_object(
    catalog: Tgi,
    visual: Option<Tgi>,
    // Some(None) is an existing slot component with a null resource key.
    slots: Option<Option<Tgi>>,
    // A Footprint can own a lock even when both resource keys are null.
    footprint: Option<[Option<Tgi>; 2]>,
    has_transform: bool,
    appearance: oh_world::native_objects::appearance::Appearance,
) -> Result<StagedObject> {
    stage_catalog_object(
        catalog,
        CatalogModel {
            visual,
            slots,
            footprint,
            has_transform,
            appearance,
            steering: None,
            lighting: None,
        },
        Default::default(),
    )
}

#[cfg(any(native_stubs, test))]
#[derive(Default)]
pub(super) struct CatalogAnimation {
    pub sacs: bool,
    /// Outer Some means an Animation component, including one with no rig.
    #[cfg(native_stubs)]
    pub animation_rig: Option<Option<Tgi>>,
}

#[cfg(any(native_stubs, test))]
pub(super) struct CatalogModel {
    pub(super) visual: Option<Tgi>,
    pub(super) slots: Option<Option<Tgi>>,
    pub(super) footprint: Option<[Option<Tgi>; 2]>,
    pub(super) has_transform: bool,
    pub(super) appearance: oh_world::native_objects::appearance::Appearance,
    /// Steering type of a catalog Steering component, if the object has one.
    pub(super) steering: Option<u32>,
    /// Whether the OBJK lists Lighting. `None` when the creation path does
    /// not establish the component list.
    pub(super) lighting: Option<bool>,
}

#[cfg(test)]
pub(super) fn stage_catalog_object(
    catalog: Tgi,
    model: CatalogModel,
    animation: CatalogAnimation,
) -> Result<StagedObject> {
    stage_import(catalog, model, animation, None)
}

#[cfg(any(native_stubs, test))]
pub(super) fn stage_import(
    catalog: Tgi,
    model: CatalogModel,
    animation: CatalogAnimation,
    reserved: Option<u64>,
) -> Result<StagedObject> {
    let mut readers = READERS
        .lock()
        .map_err(|_| anyhow!("native reader lock was poisoned"))?;
    let reader = readers.active.as_mut().context("no saved native world")?;
    if reserved.is_none() {
        return stage_catalog_object_in(reader, catalog, model, animation);
    }
    stage_identified_object(reader, catalog, model, animation, reserved)
}

#[cfg(any(native_stubs, test))]
fn stage_catalog_object_in(
    reader: &mut Reader,
    catalog: Tgi,
    model: CatalogModel,
    animation: CatalogAnimation,
) -> Result<StagedObject> {
    stage_identified_object(reader, catalog, model, animation, None)
}

#[cfg(any(native_stubs, test))]
fn stage_identified_object(
    reader: &mut Reader,
    catalog: Tgi,
    model: CatalogModel,
    animation: CatalogAnimation,
    reserved: Option<u64>,
) -> Result<StagedObject> {
    let CatalogModel {
        visual,
        slots,
        footprint,
        has_transform,
        appearance,
        steering,
        lighting,
    } = model;
    let guid = match reserved {
        Some(id) => {
            ensure!(
                id != 0 && reader.world.handle_for_guid(id).is_none(),
                "duplicate import identifier"
            );
            id
        }
        None => {
            crate::download_content::object_guid(|id| reader.world.handle_for_guid(id).is_some())
                .context("cannot obtain an unused dynamic object GUID")?
        }
    };
    let standalone = matches!(
        catalog.type_id,
        oh_world::native_objects::effect::EFFECT_OBJECT | oh_formats::types::OBJK
    );
    let handle = reader.world.insert_dynamic(NativeObjectState {
        guid,
        group: reader.global_object_group,
        group_origin: [0.0; 3],
        group_heading: 0.0,
        destination_frame: has_transform.then_some(Default::default()),
        spatial: oh_world::native_objects::NativeSpatialComponents {
            slots: slots.is_some(),
            footprint: footprint.is_some(),
            model: appearance.material.is_some(),
            steering: steering.is_some(),
            steering_kind: steering.unwrap_or_default(),
            ..Default::default()
        },
        // The catalog factory decides Lighting (OBJK list or a LITE in the
        // model). A new component starts at full dimmer and an unset colour.
        lighting_dimmer: (lighting == Some(true)).then_some(1.0),
        sacs: animation.sacs,
        audio: false,
        catalog: Some(catalog),
        preset: None,
        visual,
        slot_resource: slots.flatten(),
        managed_record: None,
        // The catalog factory moves the new Transform out of the world
        // before the script constructor can read it.
        transform: has_transform.then_some(oh_world::native_objects::NativeTransform {
            position: if standalone {
                [0.; 3]
            } else {
                DETACHED_POSITION
            },
            rotation: [0., 0., 0., 1.],
            parent: None,
        }),
        location: Some(NativeLocation {
            flags: 0x10,
            x: 0.0,
            z: 0.0,
            level: i32::MAX,
        }),
    })?;
    reader.world.restore_appearance(guid, appearance);
    #[cfg(native_stubs)]
    if animation.sacs || animation.animation_rig.is_some() {
        reader.components.insert(
            guid,
            component_queries::SavedComponents::from_catalog(animation.animation_rig.is_some()),
        );
        if let Some(Some(rig)) = animation.animation_rig {
            reader.animation_rigs.insert(guid, (rig, false));
            reader.touch(guid);
            // A Sim-kind Steering of any catalog object reads the row of this rig.
            if steering == Some(1) {
                set_steering_flags(guid, Some(rig), crate::resources::rig_steering_flags);
            }
        }
    } else {
        // The OBJK lists every component, so a missing Animation or SACS is
        // known: component queries answer as for any object without them.
        reader.components.entry(guid).or_default().components_known = true;
    }
    #[cfg(native_stubs)]
    if let Some(keys) = footprint {
        reader
            .footprints
            .insert(guid, footprints::ObjectFootprint::Created(keys, true));
    }
    reader.dynamic.insert(
        guid,
        DynamicObject {
            #[cfg(native_stubs)]
            has_transform,
            lighting_known: lighting.is_some(),
            ..Default::default()
        },
    );
    Ok(StagedObject {
        reader: reader.handle,
        guid,
        handle,
    })
}

#[cfg(native_stubs)]
pub(super) fn stage_script(object: StagedObject, script: CreatedScript) -> Result<()> {
    let mut readers = READERS
        .lock()
        .map_err(|_| anyhow!("native reader lock was poisoned"))?;
    let dynamic = readers
        .active
        .as_mut()
        .filter(|reader| reader.handle == object.reader)
        .and_then(|reader| reader.dynamic.get_mut(&object.guid))
        .filter(|dynamic| !dynamic.published && dynamic.script.is_none())
        .context("no unbound staged object for Script")?;
    dynamic.script = Some(script);
    Ok(())
}

/// Marks a staged object that has no Script component. The simulator never
/// lists it, no proxy lookup finds it, and its destruction retires no proxy.
#[cfg(native_stubs)]
pub(super) fn stage_without_script(object: StagedObject) -> Result<()> {
    let mut readers = READERS
        .lock()
        .map_err(|_| anyhow!("native reader lock was poisoned"))?;
    let reader = readers
        .active
        .as_mut()
        .filter(|reader| reader.handle == object.reader)
        .context("the staged object's world has changed")?;
    reader.disabled_scripts.insert(object.guid);
    Ok(())
}

#[cfg(any(native_stubs, test))]
pub(crate) fn initialization_complete(guid: u64) -> i8 {
    // Missing and already-published proxies have no outstanding creation.
    // The creator can query its own GUID while Init(false) is re-entering.
    let Ok(readers) = READERS.lock() else {
        return 0;
    };
    let pending = readers
        .active
        .as_ref()
        .and_then(|reader| reader.dynamic.get(&guid))
        .is_some_and(|object| !object.published);
    i8::from(!pending)
}

/// A new script object waits in the pending table until the next simulator
/// step; during loading, until the first `PendingAdds`. Returns `false` when
/// the table cannot take it.
#[cfg(native_stubs)]
fn add_to_pending_table(reader: &mut Reader, guid: u64) -> bool {
    if reader.disabled_scripts.contains(&guid) {
        return true;
    }
    if !reader.pending_adds_started {
        reader.created_while_loading.push(guid);
        return true;
    }
    crate::simulator_table::with(reader.handle, |tables| tables.add_created(guid))
        .map_or(true, |added| added.is_some())
}

#[cfg(any(native_stubs, test))]
pub(super) fn publish_object(object: StagedObject) -> bool {
    let Ok(mut readers) = READERS.lock() else {
        return false;
    };
    let Some(reader) = readers
        .active
        .as_mut()
        .filter(|reader| reader.handle == object.reader)
    else {
        return false;
    };
    let Some(dynamic) = reader.dynamic.get_mut(&object.guid) else {
        return false;
    };
    if dynamic.published || reader.world.handle_for_guid(object.guid) != Some(object.handle) {
        return false;
    }
    dynamic.published = true;
    #[cfg(native_stubs)]
    if !add_to_pending_table(reader, object.guid) {
        *reader
            .unimplemented
            .entry("Simulator_CreateObjectImpl")
            .or_default() += 1;
    }
    true
}

#[cfg(any(native_stubs, test))]
pub(super) fn rollback_object(object: StagedObject) {
    if let Ok(mut readers) = READERS.lock() {
        if let Some(reader) = readers
            .active
            .as_mut()
            .filter(|reader| reader.handle == object.reader)
        {
            if reader
                .dynamic
                .get(&object.guid)
                .is_some_and(|dynamic| !dynamic.published)
                && reader.world.remove_dynamic(object.handle)
            {
                #[cfg(native_stubs)]
                reader.sounds.remove_owner(object.guid);
                #[cfg(native_stubs)]
                reader.time_controllers.remove(&object.guid);
                #[cfg(native_stubs)]
                reader.look_bindings.get_mut().remove(&object.guid);
                #[cfg(native_stubs)]
                reader.footprints.remove(&object.guid);
                #[cfg(native_stubs)]
                reader.footprint_lag.remove(&object.guid);
                #[cfg(native_stubs)]
                reader.beside.remove(&object.guid);
                #[cfg(native_stubs)]
                created_sim::remove(reader, object.guid);
                #[cfg(native_stubs)]
                scene_entry::forget(reader, object.guid);
                reader.touch(object.guid);
                reader.locations.remove(&object.guid);
                reader.dynamic.remove(&object.guid);
                #[cfg(native_stubs)]
                reader.disabled_scripts.remove(&object.guid);
            }
        }
    }
}

/// Detach just the script. A missing native owner can name a standalone task.
/// Return whether a managed proxy still needs to be retired outside the lock.
#[cfg(native_stubs)]
pub(super) fn disable_script(guid: u64) -> Result<Option<bool>> {
    let mut readers = READERS
        .lock()
        .map_err(|_| anyhow!("native reader lock was poisoned"))?;
    let Some(reader) = readers.active.as_mut() else {
        return Ok(None);
    };
    let Some(handle) = reader.world.handle_for_guid(guid) else {
        return Ok(None);
    };
    let bound = if let Some(dynamic) = reader.dynamic.get(&guid) {
        dynamic.script.is_some()
    } else {
        reader
            .world
            .get(handle)
            .is_some_and(|object| object.managed_record.is_some())
    };
    if !bound || !reader.disabled_scripts.insert(guid) {
        return Ok(Some(false));
    }
    queue_removal(reader, guid);
    reader.touch(guid);
    Ok(Some(true))
}

#[cfg(native_stubs)]
pub(super) fn destroy_dynamic(guid: u64) -> Option<bool> {
    let mut readers = READERS.lock().ok()?;
    let reader = readers.active.as_mut()?;
    destroy_dynamic_in(reader, guid)
}

#[cfg(native_stubs)]
fn destroy_dynamic_in(reader: &mut Reader, guid: u64) -> Option<bool> {
    if !reader.dynamic.contains_key(&guid) {
        return None;
    }
    // A created object that cannot be torn down stays alive. `None` keeps
    // the callers' "not destroyed" contract; the record stops the session.
    let refuse = |reader: &mut Reader, error: &dyn std::fmt::Display| {
        record_unimplemented_in(reader, "Simulator_DestroyObjectImpl");
        eprintln!("Cannot destroy created object {guid:016X}: {error:#}");
        None
    };
    let Some(handle) = reader.world.handle_for_guid(guid) else {
        return refuse(reader, &"missing world handle");
    };
    let remove_proxy = reader.world.effect(guid).is_none();
    if let Err(error) = slot_links::release_children(reader, guid) {
        return refuse(reader, &error);
    }
    reader.slot_joints.remove(&guid);
    let release_pose = reader.particle_scene.release_pose(&reader.world, guid);
    if !reader.world.remove_dynamic(handle) {
        return refuse(reader, &"the world kept the object");
    }
    if let Some(routing) = reader.routing.as_mut() {
        routing.withdraw_created(guid);
        routing.forget_contours(guid);
    }
    reader.object_tuning.forget(guid);
    reader.hand.forget(guid);
    world_weather::forget(reader, guid);
    queue_removal(reader, guid);
    reader.routes.forget(guid);
    #[cfg(native_stubs)]
    reader.sounds.remove_owner(guid);
    reader
        .particle_scene
        .release(guid, release_pose, &mut reader.sounds);
    reader.touch(guid);
    reader.locations.remove(&guid);
    reader.time_controllers.remove(&guid);
    reader.look_bindings.get_mut().remove(&guid);
    reader.footprints.remove(&guid);
    reader.footprint_lag.remove(&guid);
    reader.beside.remove(&guid);
    reader.tree_bounds.remove(&guid);
    reader.joined_managers.remove(&guid);
    reader.visual_bindings.remove(&guid);
    reader.cas_scene.remove(guid);
    created_sim::remove(reader, guid);
    reader.dynamic.remove(&guid);
    scene_entry::forget(reader, guid);
    Some(remove_proxy && !reader.disabled_scripts.remove(&guid))
}

#[cfg(native_stubs)]
pub(super) fn begin_pending_adds(handle: u32) -> bool {
    let Ok(mut readers) = READERS.lock() else {
        return false;
    };
    let Some(reader) = readers
        .active
        .as_mut()
        .filter(|reader| reader.handle == handle)
    else {
        return false;
    };
    if reader.pending_adds_started || INITIALIZING_READER.load(Ordering::Acquire) != handle {
        return false;
    }
    reader.pending_adds_started = true;
    location_events::start(reader);
    true
}

/// The second loop of `PendingAdds` walks the pending table
/// (`+0x1680`) by buckets and inserts each object into the object table
/// (`+0x1660`), which is empty until then. `moved` is that walk.
#[cfg(native_stubs)]
pub(super) fn set_publication_order(handle: u32, moved: &[u64]) -> bool {
    let Ok(readers) = READERS.lock() else {
        return false;
    };
    if !readers
        .active
        .as_ref()
        .is_some_and(|reader| reader.handle == handle && reader.pending_adds_started)
        || crate::simulator_table::with(handle, |_| ()).is_some()
    {
        return false;
    }
    let Some(tables) = crate::simulator_table::SimulatorTables::after_pending_adds(handle, moved)
    else {
        return false;
    };
    crate::simulator_table::install(tables);
    true
}

/// `Simulator_DestroyObjectImpl` queues a published object for removal.
/// The next simulator step erases it.
#[cfg(native_stubs)]
fn queue_removal(reader: &Reader, guid: u64) {
    crate::simulator_table::with(reader.handle, |tables| tables.destroy(guid));
}

#[cfg(native_stubs)]
pub(super) fn destroy_saved(guid: u64) -> Result<Option<bool>> {
    let mut readers = READERS
        .lock()
        .map_err(|_| anyhow!("native reader lock was poisoned"))?;
    let Some(reader) = readers.active.as_mut() else {
        return Ok(None);
    };
    destroy_saved_in(reader, guid)
}

/// `destroy_saved` would refuse this object. The scripts must not hear of a
/// destruction that is known not to happen.
#[cfg(native_stubs)]
pub(super) fn destruction_refused(guid: u64) -> bool {
    let Ok(readers) = READERS.lock() else {
        return true;
    };
    readers.active.as_ref().is_some_and(|reader| {
        let ready = reader.pending_adds_started
            || INITIALIZING_READER.load(Ordering::Acquire) == reader.handle;
        !reader.dynamic.contains_key(&guid)
            && (!ready
                || reader
                    .routing
                    .as_ref()
                    .is_some_and(|routing| routing.has_stair(guid)))
    })
}

#[cfg(native_stubs)]
fn destroy_saved_in(reader: &mut Reader, guid: u64) -> Result<Option<bool>> {
    if reader.dynamic.contains_key(&guid) {
        return Ok(None);
    }
    let Some(handle) = reader.world.handle_for_guid(guid) else {
        return Ok(None);
    };
    let Some(object) = reader.world.get(handle) else {
        return Ok(None);
    };
    let remove_proxy = object.managed_record.is_some();
    let sacs = object.sacs;
    ensure!(
        reader.pending_adds_started || INITIALIZING_READER.load(Ordering::Acquire) == reader.handle,
        "saved object destruction requires an initializing or published world"
    );
    // Destroying an owner that never left its manager tears its portals and
    // shapes down as footprint event 0x0A does. Stairs stay refused.
    if !reader.routing.as_ref().is_some_and(|r| r.has_stair(guid)) {
        drop_portals(reader, guid);
    }
    if let Some(routing) = reader.routing.as_mut().filter(|r| r.has_owner(guid)) {
        ensure!(
            routing.remove_owner_shapes(guid),
            "saved stair owners need their native teardown"
        );
    }
    if let Some(routing) = reader.routing.as_mut() {
        routing.forget_contours(guid);
    }
    slot_links::release_children(reader, guid)?;
    reader.slot_joints.remove(&guid);
    ensure!(
        reader.world.remove_saved_leaf(handle),
        "saved object has attached children"
    );
    reader.object_tuning.forget(guid);
    reader.hand.forget(guid);
    world_weather::forget(reader, guid);
    queue_removal(reader, guid);
    if sacs {
        release_sacs_drivers(reader, guid);
    }
    reader.routes.forget(guid);
    reader.sounds.remove_owner(guid);
    reader.touch(guid);
    reader.locations.remove(&guid);
    reader.joined_managers.remove(&guid);
    reader.time_controllers.remove(&guid);
    reader.visual_bindings.remove(&guid);
    reader.touch(guid);
    reader.spatial_shapes.remove(&guid);
    reader.tree_bounds.remove(&guid);
    reader.particle_scene.remove(guid, &mut reader.sounds);
    reader.footprints.remove(&guid);
    reader.footprint_lag.remove(&guid);
    reader.beside.remove(&guid);
    reader.shape_poses.remove(&guid);
    reader.lanes.remove(&guid);
    reader.components.remove(&guid);
    crate::sim_models::forget(guid);
    reader.animation_rigs.remove(&guid);
    reader.cas_scene.remove(guid);
    reader.look_bindings.get_mut().remove(&guid);
    scene_entry::forget(reader, guid);
    Ok(Some(remove_proxy && !reader.disabled_scripts.remove(&guid)))
}

/// Event 6 of the SACS component drops the component's
/// reference to each listed driver and unregisters the driver's handle
/// (tag `0x20`), so the handles managed code still holds stop resolving.
#[cfg(native_stubs)]
fn release_sacs_drivers(reader: &mut Reader, guid: u64) {
    let saved = reader.sacs_drivers.remove(&guid).unwrap_or_default();
    let mut props = Vec::new();
    for &ordinal in &saved {
        if let Some(Some(SavedPayload::Driver(driver))) = reader.payloads.get_mut(ordinal as usize)
        {
            // A restored driver has no handle of its own here.
            let graph = Some(driver.graph_key());
            let origin = sacs::Origin::detached("host_destroyed", 0, graph);
            props.push((origin, driver.take_props().collect::<Vec<_>>()));
        }
    }
    let released =
        |ordinal: &usize| i32::try_from(*ordinal).is_ok_and(|index| saved.contains(&index));
    reader
        .object_handles
        .retain(|handle, ordinal| *handle >> 24 != u32::from(DRIVER_TAG) || !released(ordinal));
    let hosts = &mut reader.runtime_driver_hosts;
    reader
        .pending_sacs_entries
        .retain(|handle| hosts.get(handle) != Some(&guid));
    reader.runtime_drivers.retain(|handle, driver| {
        let hosted = hosts.get(handle) == Some(&guid);
        if hosted {
            hosts.remove(handle);
            let graph = Some(driver.graph_key());
            let origin = sacs::Origin::detached("host_destroyed", *handle, graph);
            props.push((origin, driver.take_props().collect::<Vec<_>>()));
        }
        !hosted
    });
    let (runtime, saved) = (&reader.runtime_drivers, &reader.object_handles);
    reader
        .closed_drivers
        .retain(|handle| runtime.contains_key(handle) || saved.contains_key(handle));
    for (origin, props) in props {
        sacs::props::retire(reader, props, &origin);
    }
}

#[cfg(any(native_stubs, test))]
pub(crate) fn can_get_proxy(guid: u64, pre_init: bool) -> bool {
    // Managed portal lock handlers look up two proxies per question; a
    // read leaves the batch of questions open.
    let Ok(readers) = READERS.read() else {
        return false;
    };
    let Some(reader) = readers.active.as_ref() else {
        return false;
    };
    #[cfg(native_stubs)]
    if reader.disabled_scripts.contains(&guid) {
        return false;
    }
    if let Some(dynamic) = reader.dynamic.get(&guid) {
        return reader.world.effect(guid).is_none() && (pre_init || dynamic.published);
    }
    reader
        .world
        .handle_for_guid(guid)
        .and_then(|handle| reader.world.get(handle))
        .is_some_and(|object| object.managed_record.is_some())
}

#[cfg(any(native_stubs, test))]
const DETACHED_POSITION: [f32; 3] = [-20_000.0; 3];

#[cfg(native_stubs)]
pub(crate) fn world_object_set_position(guid: u64, position: [f32; 3], _level: i32) {
    let Ok(mut readers) = READERS.lock() else {
        return;
    };
    let Some(reader) = readers.active.as_mut() else {
        return;
    };
    let Some(handle) = reader.world.handle_for_guid(guid) else {
        return;
    };
    // The World entry point removes the current manager before the optional lot callback.
    // With no ordinary lot under X/Z that callback (the sole consumer of level) is skipped.
    let outside_lots = manager_for_position(
        reader.global_object_group,
        &reader.lot_ids,
        reader.routing.as_ref(),
        0,
        position,
    ) == Some(reader.global_object_group);
    if let Some(dynamic) = reader.dynamic.get_mut(&guid) {
        if outside_lots && dynamic.manager.is_none() {
            return;
        }
        if outside_lots
            && dynamic.manager == Some(reader.global_object_group)
            && !reader.locations.contains_key(&guid)
            && reader.world.place_dynamic(handle, 0, None)
        {
            dynamic.manager = None;
            dynamic.audio_active = false;
            reader.sounds.deactivate(guid);
            reader.world.queue_model_scene_exit(guid);
            reader.spatial_guids.retain(|&candidate| candidate != guid);
            return;
        }
    }
    let count = reader
        .unimplemented
        .entry("World_ObjectSetPosition")
        .or_default();
    *count = count.saturating_add(1);
}

/// The one-argument entry point always uses the global manager. An owner
/// already held by any manager gets neither a new list position nor a scene event.
#[cfg(native_stubs)]
pub(crate) fn add_object_to_manager(guid: u64) {
    const ENTRY: &str = "World_AddObjectToObjectManagerImpl";
    let Ok(mut readers) = READERS.lock() else {
        return;
    };
    let Some(reader) = readers.active.as_mut() else {
        return;
    };
    let global = reader.global_object_group;
    if global == 0 || manager_of_object(reader, guid) != Some(0) {
        return;
    }
    let Some(handle) = reader.world.handle_for_guid(guid) else {
        return;
    };
    if reader.dynamic.contains_key(&guid) {
        if register_created_object(reader, handle, guid, global, None).is_none() {
            record_unimplemented_in(reader, ENTRY);
            return;
        }
    } else {
        lot_roster::transfer_saved(reader, guid, global);
        index_managed_body(reader, handle, guid);
    }
    // Saved Audio still needs to know if the object left its manager previously.
    let pending = scene_entry::enter(reader, guid, ENTRY);
    reader.unmanaged.remove(&guid);
    motion::place_created(reader, guid);
    routes::door_portals::follow(reader, guid, false);
    let world = reader.handle;
    drop(readers);
    resume_object_sounds(world, guid, pending);
}

#[cfg(native_stubs)]
fn register_created_object(
    reader: &mut Reader,
    handle: u32,
    guid: u64,
    manager: u64,
    transform: Option<NativeTransform>,
) -> Option<()> {
    let dynamic = reader.dynamic.get_mut(&guid)?;
    if !reader.world.place_dynamic(handle, manager, transform) {
        return None;
    }
    dynamic.manager = Some(manager);
    reader.manager_adds += 1;
    dynamic.manager_order = reader.manager_adds;
    reader.list_again(guid);
    index_managed_body(reader, handle, guid);
    Some(())
}

#[cfg(native_stubs)]
pub(crate) fn add_object_to_managers(
    guid: u64,
    group: u64,
    position: [f32; 3],
    facing: [f32; 3],
) -> i8 {
    let Ok(mut readers) = READERS.lock() else {
        return 0;
    };
    let Some(reader) = readers.active.as_mut() else {
        return 0;
    };
    let Some(handle) = reader.world.handle_for_guid(guid) else {
        return 0;
    };
    let placed = (|| {
        let dynamic = reader.dynamic.get_mut(&guid)?;
        let manager = manager_for_position(
            reader.global_object_group,
            &reader.lot_ids,
            reader.routing.as_ref(),
            group,
            position,
        )?;
        if dynamic.manager.is_some() {
            // Moving an object already held by a manager is a separate operation.
            return None;
        }
        let transform = if dynamic.has_transform {
            Some(NativeTransform {
                position,
                rotation: world_facing_rotation(facing)?,
                parent: None,
            })
        } else {
            None
        };
        register_created_object(reader, handle, guid, manager, transform)?;
        if transform.is_some() {
            motion::locate_added(reader, guid, manager, position);
        }
        Some(scene_entry::enter(
            reader,
            guid,
            "World_AddObjectToObjectManagersImpl",
        ))
    })();
    let Some(pending) = placed else {
        let count = reader
            .unimplemented
            .entry("World_AddObjectToObjectManagersImpl")
            .or_default();
        *count = count.saturating_add(1);
        return 0;
    };
    let world = reader.handle;
    drop(readers);
    resume_object_sounds(world, guid, pending);
    1
}

/// The Physics component inserts its body when the manager accepts the
/// object, independently of scene entry and simulator publication.
#[cfg(native_stubs)]
fn index_managed_body(reader: &mut Reader, handle: u32, guid: u64) {
    if reader.world.get(handle).is_some_and(|object| {
        let spatial = object.spatial;
        spatial.physics_visible_for_los.is_some()
            && (object.managed_record.is_some() || spatial.sim || spatial.model || spatial.tree)
    }) && !reader.spatial_guids.contains(&guid)
    {
        reader.spatial_guids.push(guid);
        lot_state::trees::measure(reader, guid);
    }
}

/// The matrix of the routing data and the lot's own frame round differently,
/// by under half a millimetre in a saved world. TS3W goes by the frame, so it
/// decides within this distance of an edge. Farther away both agree and the
/// lot resource need not be read, as some callers ask every frame.
#[cfg(native_stubs)]
const LOT_EDGE: f32 = 0.01;

/// The manager of a world position: the lot there, as [`saved_frame_lot`]
/// finds it, or the global one.
#[cfg(native_stubs)]
fn manager_for_position(
    global: u64,
    known: &BTreeSet<u64>,
    routing: Option<&SavedWorldRouting>,
    requested: u64,
    position: [f32; 3],
) -> Option<u64> {
    if requested != 0 && position.into_iter().all(f32::is_finite) {
        return (requested == global || known.contains(&requested)).then_some(requested);
    }
    manager_at(global, routing, position).ok()
}

/// As [`manager_for_position`] without a requested manager. The error names
/// the check that failed.
#[cfg(native_stubs)]
fn manager_at(
    global: u64,
    routing: Option<&SavedWorldRouting>,
    position: [f32; 3],
) -> Result<u64, String> {
    if !position.into_iter().all(f32::is_finite) {
        return Err("position".to_owned());
    }
    let lot = if position == DETACHED_POSITION {
        None
    } else {
        lot_among(&routing.ok_or("no_routing")?.lots, position)?
    };
    lot.or((global != 0).then_some(global))
        .ok_or_else(|| "no_global_manager".to_owned())
}

/// What the routing rectangle of a lot tells about the lot's own frame.
#[cfg(native_stubs)]
#[derive(Clone, Copy, Debug, PartialEq)]
enum FrameSide {
    Inside,
    Outside,
    /// Only the frame can tell. The rectangle has an opinion on a border and
    /// none when it is stored without its margin.
    Open(Option<bool>),
}

/// Compares a point in lot coordinates with a stored routing rectangle, which
/// carries half a tile of margin around whole tiles. Four lots of Isla
/// Paradiso are stored without it, so the rectangle says nothing about them.
#[cfg(native_stubs)]
fn frame_side([min_x, min_z, max_x, max_z]: [f32; 4], [x, _, z]: [f32; 3]) -> FrameSide {
    let (width, depth) = (max_x - 0.5, max_z - 0.5);
    // A cast and not `fract`, which calls the C library here. Every lot of the
    // town is compared for each point.
    let whole = |side: f32| side as i32 as f32 == side;
    if min_x != -0.5 || min_z != -0.5 || !whole(width) || !whole(depth) {
        return FrameSide::Open(None);
    }
    let sides = [x, width - x, z, depth - z];
    let inside = sides.into_iter().fold(f32::INFINITY, f32::min);
    if inside.abs() < LOT_EDGE {
        FrameSide::Open(Some(inside >= 0.))
    } else if inside > 0. {
        FrameSide::Inside
    } else {
        FrameSide::Outside
    }
}

/// The lot whose own frame holds X and Z, as TS3W picks it; the height takes
/// no part. Of two lots whose frames hold the point the world's list names one
/// first. The error names the check that failed.
#[cfg(native_stubs)]
fn lot_among(
    lots: &[oh_formats::lot_routing::LotPlacement],
    position: [f32; 3],
) -> Result<Option<u64>, String> {
    let [x, _, z] = position;
    let mounted = || {
        let package = crate::save_resource_scope::active_package();
        package.map_err(|_| "save_scope".to_owned())
    };
    let mut selected = None;
    for lot in lots {
        let id = lot.id();
        let holds = match frame_side(lot.local_bounds(), lot.world_to_local([x, 0.0, z])) {
            FrameSide::Inside => true,
            FrameSide::Outside => false,
            FrameSide::Open(guess) => match mounted()? {
                Some(package) => crate::save_handles::lot_frame_holds(&package, id, position)
                    .map_err(|error| format!("lot_frame lot={id:016X} error=\"{error:#}\""))?,
                None => guess.ok_or_else(|| format!("lot_bounds lot={id:016X}"))?,
            },
        };
        if !holds {
            continue;
        }
        selected = Some(match (selected, mounted()?) {
            (None, _) => id,
            (Some(first), Some(package)) => {
                crate::save_handles::first_listed_lot(&package, [first, id]).map_err(|error| {
                    format!("two_lots lots={first:016X},{id:016X} error=\"{error:#}\"")
                })?
            }
            (Some(first), None) => return Err(format!("two_lots lots={first:016X},{id:016X}")),
        });
    }
    Ok(selected)
}

/// `World_IsPosInsideGreenhouseImpl` tests a circle on the lot under the point
/// (`Lot+0x31C`), the one that keeps snow and rain off. Its centre follows the
/// last object added to the lot whose catalog entry has bit 17 of the secondary
/// OBJD flags. Without such an object the result is false.
#[cfg(native_stubs)]
pub(crate) fn is_pos_inside_greenhouse(position: [f32; 3]) -> i8 {
    let classify = || -> Option<bool> {
        let readers = READERS.lock().ok()?;
        let reader = readers.active.as_ref()?;
        let lot = manager_for_position(
            reader.global_object_group,
            &reader.lot_ids,
            reader.routing.as_ref(),
            0,
            position,
        )?;
        Some(lot != reader.global_object_group && snow::in_greenhouse(reader, lot, position))
    };
    classify().map_or_else(
        || {
            record_unimplemented("World_IsPosInsideGreenhouseImpl");
            0
        },
        i8::from,
    )
}

/// The answer of `World_IsPositionOutsideImpl`, or the name of the check that
/// could not decide it. TS3W finds the lot as `World_GetLotLocationImpl` does.
#[cfg(native_stubs)]
pub(crate) fn outside(position: [f32; 3]) -> Result<bool, String> {
    let Some((package, lot)) = saved_frame_lot(position)? else {
        return Ok(true);
    };
    crate::save_handles::position_is_outside_on_lot(&package, lot, position)
        .map_err(|error| format!("lot_query lot={lot:016X} error=\"{error:#}\""))
}

#[cfg(native_stubs)]
pub(crate) fn is_position_outside(position: [f32; 3]) -> i8 {
    const ENTRY: &str = "World_IsPositionOutsideImpl";
    outside(position).map_or_else(
        |check| {
            if sacs::query_trace() {
                let [x, y, z] = position;
                eprintln!("LOT_FAIL entry={ENTRY} check={check} position={x},{y},{z}");
            }
            record_unimplemented(ENTRY);
            0
        },
        i8::from,
    )
}

/// `World_GetTerrainTypeImpl` returns the terrain class at a world point as
/// `TerrainType` flags.
#[cfg(native_stubs)]
pub(crate) fn terrain_type(x: f32, z: f32, level: i32) -> i32 {
    let classify = || -> Option<i32> {
        let package = crate::save_resource_scope::active_package().ok()?;
        let readers = READERS.lock().ok()?;
        let reader = readers.active.as_ref()?;
        terrain_type_at(reader, package.as_deref(), x, z, level)
    };
    classify().unwrap_or_else(|| {
        record_unimplemented("World_GetTerrainTypeImpl");
        TERRAIN_WORLD
    })
}

/// Shared by the terrain native and replan, which already holds the reader lock.
#[cfg(native_stubs)]
fn terrain_type_at(
    reader: &Reader,
    package: Option<&oh_dbpf::Package>,
    x: f32,
    z: f32,
    level: i32,
) -> Option<i32> {
    let streams = package.map(KeptStreams::new);
    terrain_type_with(reader, streams.as_ref(), x, z, level)
}

/// [`terrain_type_at`] for many points: what `streams` has read is kept.
#[cfg(native_stubs)]
fn terrain_type_with(
    reader: &Reader,
    streams: Option<&KeptStreams<'_>>,
    x: f32,
    z: f32,
    level: i32,
) -> Option<i32> {
    let package = streams.map(LotStreams::package);
    let routing = reader.routing.as_ref()?;
    let lot = manager_for_position(
        reader.global_object_group,
        &reader.lot_ids,
        Some(routing),
        0,
        [x, 0., z],
    )?;
    let on_lot = lot != reader.global_object_group;
    if level == 0 {
        let water = ponds::SavedWater::new(reader, routing, package);
        let floor = if on_lot {
            floor_at_lot(streams?, lot, x, z)?
        } else {
            None
        };
        let height = floor
            .or_else(|| routing.heightmap.sample_height(x, z))
            .unwrap_or(OUTSIDE_WORLD_HEIGHT);
        if let Some(kind) = crate::pond_water::terrain_water(&water, [x, z], height) {
            return Some(kind);
        }
    }
    if on_lot {
        return crate::save_handles::lot_surface(streams?, lot, [x, z], &mut foundation_kind).ok();
    }
    // The road query excludes sidewalks and standalone footpaths.
    Some(
        if routing
            .roads
            .as_ref()
            .is_some_and(|roads| roads.on_road([x, z]))
        {
            TERRAIN_ROAD
        } else {
            TERRAIN_WORLD
        },
    )
}

/// `World_GetTerrainHeightImpl` for level 0 with lots: the floor of the lot
/// under the point, else the world heightmap, and -100 outside the world.
/// With objects included, a point without a lot floor takes the deck of the
/// road bridge that holds it, unless the ground there is higher.
#[cfg(native_stubs)]
pub(crate) fn terrain_height(x: f32, z: f32, include_objects: bool) -> f32 {
    // The ordered map bounds reject an unordered coordinate before any floor or bridge lookup.
    if !x.is_finite() || !z.is_finite() {
        return OUTSIDE_WORLD_HEIGHT;
    }
    let measure = || -> Option<f32> {
        let package = crate::save_resource_scope::active_package().ok()?;
        let readers = READERS.lock().ok()?;
        let reader = readers.active.as_ref()?;
        let package = package.as_deref()?;
        if include_objects {
            if let Some(floor) = lot_floor_height(reader, package, x, z)? {
                return Some(floor);
            }
            let ground = || ground_height(reader, package, x, z);
            match bridge_deck::height(reader, [x, z], ground) {
                Ok(Some(height)) => return Some(height),
                Ok(None) => {}
                Err(_) => {
                    if sacs::query_trace() {
                        eprintln!("HEIGHT_FAIL x={x} z={z} check=bridge");
                    }
                    return None;
                }
            }
        }
        ground_height(reader, package, x, z)
    };
    measure().unwrap_or_else(|| {
        record_unimplemented("World_GetTerrainHeightImpl");
        OUTSIDE_WORLD_HEIGHT
    })
}

/// The one-place and array imports share the same object placement test.
#[cfg(native_stubs)]
pub(crate) fn place_on_road(
    object: u64,
    position: [f32; 3],
    kind: u32,
) -> Option<crate::road_network::RoadPlace> {
    let Some((places, _)) = road_places::find(object, position, kind, 1, 0.) else {
        record_unimplemented("World_FindPlaceOnRoad");
        return None;
    };
    places.into_iter().next()
}

/// The floor of the lot under the point on level 0: `Some(None)` off lots
/// or where the lot has no floor there.
#[cfg(native_stubs)]
fn lot_floor_height(
    reader: &Reader,
    package: &impl LotStreams,
    x: f32,
    z: f32,
) -> Option<Option<f32>> {
    let routing = reader.routing.as_ref()?;
    let lot = manager_for_position(
        reader.global_object_group,
        &reader.lot_ids,
        Some(routing),
        0,
        [x, 0., z],
    )?;
    if lot == reader.global_object_group {
        return Some(None);
    }
    floor_at_lot(package, lot, x, z)
}

#[cfg(native_stubs)]
fn floor_at_lot(package: &impl LotStreams, lot: u64, x: f32, z: f32) -> Option<Option<f32>> {
    let height =
        crate::save_handles::lot_terrain_height(package, lot, [x, z], &mut foundation_kind).ok()?;
    // A floor at the outside-world height counts as no floor.
    Some(((height - OUTSIDE_WORLD_HEIGHT).abs() > 1.0 / 65536.0).then_some(height))
}

/// Level 0 ground height includes lots and excludes objects. It uses the lot
/// floor under the point or the world heightmap elsewhere. `None` indicates
/// an unresolved lot floor.
#[cfg(native_stubs)]
fn ground_height(reader: &Reader, package: &oh_dbpf::Package, x: f32, z: f32) -> Option<f32> {
    ground_height_with(reader, package, x, z)
}

/// [`ground_height`] for many points, with streams that can be kept.
#[cfg(native_stubs)]
fn ground_height_with(reader: &Reader, package: &impl LotStreams, x: f32, z: f32) -> Option<f32> {
    if let Some(floor) = lot_floor_height(reader, package, x, z)? {
        return Some(floor);
    }
    let routing = reader.routing.as_ref()?;
    Some(
        routing
            .heightmap
            .sample_height(x, z)
            .unwrap_or(OUTSIDE_WORLD_HEIGHT),
    )
}

/// Finds the catalog deck foundation kind (`+0x88`) by the low 32 bits of
/// its instance. The catalog indexes every `316C78F2` resource by instance
/// and searches in instance order.
#[cfg(native_stubs)]
pub(crate) fn foundation_kind(product: i32) -> Result<Option<u32>> {
    use oh_formats::catalog_foundation as cfnd;

    let vfs = crate::resources::player_vfs()?;
    let mut matches: Vec<_> = vfs
        .iter_type(cfnd::TYPE)
        .filter(|resource| resource.tgi().instance as u32 == product as u32)
        .collect();
    matches.sort_by_key(|resource| resource.tgi().instance);
    let Some(first) = matches.first().copied() else {
        return Ok(None);
    };
    ensure!(
        matches
            .iter()
            .filter(|resource| resource.tgi().instance == first.tgi().instance)
            .count()
            == 1,
        "catalog foundation {:016X} exists in several groups",
        first.tgi().instance
    );
    Ok(Some(cfnd::kind(&vfs.read(&first)?)?))
}

/// `World_GetTerrainExtentsImpl` returns the world bounds (`World+0xB4..+0xC0`)
/// as a `Rect` or zeros when the world manager is absent.
#[cfg(native_stubs)]
pub(crate) fn terrain_extents() -> [u8; 16] {
    let extents = READERS
        .lock()
        .ok()
        .and_then(|readers| readers.active.as_ref()?.routing.as_ref()?.extents);
    let Some(extents) = extents else {
        record_unimplemented("World_GetTerrainExtentsImpl");
        return [0; 16];
    };
    let mut bytes = [0; 16];
    for (chunk, value) in bytes.chunks_exact_mut(4).zip(extents) {
        chunk.copy_from_slice(&value.to_le_bytes());
    }
    bytes
}

/// `World_GetLotMainEntranceLocationImpl` locates the lot's main entrance
/// portal in world coordinates.
///
/// The lot's routing record names the portal index (LOT_LOCATION `+40`,
/// `LotRouting+0x14`, -1 for none); see `SavedWorldRouting::main_entrance`.
/// Y is the terrain height sampled with lots and without objects.
#[cfg(native_stubs)]
pub(crate) fn lot_main_entrance(lot: u64) -> Option<[f32; 3]> {
    const ENTRY: &str = "World_GetLotMainEntranceLocationImpl";
    // Lot routing rejects the empty and invalid lot identifiers.
    if lot == 0 || lot == u64::MAX {
        return None;
    }
    let package = crate::save_resource_scope::active_package().ok().flatten();
    let readers = READERS.lock().ok()?;
    let Some(reader) = readers.active.as_ref() else {
        drop(readers);
        record_unimplemented(ENTRY);
        return None;
    };
    let Some(routing) = reader.routing.as_ref() else {
        drop(readers);
        record_unimplemented(ENTRY);
        return None;
    };
    let ([x, z], level) = if reader.portal_edits.entrance(lot).refresh_boundary {
        rooms::entrance::boundary(reader, package.as_deref()?, lot)?
    } else {
        routing.main_entrance(lot)?
    };
    let height = if level == 0 {
        package
            .as_deref()
            .and_then(|package| ground_height(reader, package, x, z))
    } else {
        None
    };
    drop(readers);
    let Some(y) = height else {
        record_unimplemented(ENTRY);
        return None;
    };
    Some([x, y, z])
}

#[cfg(native_stubs)]
const TERRAIN_WORLD: i32 = 1;
#[cfg(native_stubs)]
const TERRAIN_ROAD: i32 = 4;
/// Terrain height returned for a point outside the world.
#[cfg(native_stubs)]
const OUTSIDE_WORLD_HEIGHT: f32 = -100.;

#[cfg(native_stubs)]
type SavedPointLot = (std::sync::Arc<oh_dbpf::Package>, u64);

/// The lot `World_GetLotLocationImpl` reports for a world position, or the
/// name of the check that could not decide it. `Ok(None)` is a point on no lot.
///
/// Without a mounted save there is no lot either.
#[cfg(native_stubs)]
fn saved_frame_lot(position: [f32; 3]) -> Result<Option<SavedPointLot>, String> {
    let [x, _, z] = position;
    if !x.is_finite() || !z.is_finite() {
        return Ok(None);
    }
    let Some(package) =
        crate::save_resource_scope::active_package().map_err(|_| "save_scope".to_owned())?
    else {
        return Ok(None);
    };
    let lot = {
        let readers = READERS.lock().map_err(|_| "reader_lock".to_owned())?;
        let reader = readers.active.as_ref().ok_or("no_reader")?;
        let routing = reader.routing.as_ref().ok_or("no_routing")?;
        lot_among(&routing.lots, position)?
    };
    Ok(lot.map(|lot| (package, lot)))
}

/// `World_GetRoomIdAtPosImpl` finds the lot as `World_GetLotLocationImpl`
/// does, by the lot's own frame.
#[cfg(native_stubs)]
pub(crate) fn room_at_position(position: [f32; 3], definition: i32) -> i16 {
    const ENTRY: &str = "World_GetRoomIdAtPosImpl";
    let room = || -> Result<i16, String> {
        let Some((package, lot)) = saved_frame_lot(position)? else {
            return Ok(-1);
        };
        crate::save_handles::room_at_lot_position(&package, lot, position, definition)
            .map_err(|error| format!("lot_query lot={lot:016X} error=\"{error:#}\""))
    };
    room().unwrap_or_else(|check| {
        if sacs::query_trace() {
            eprintln!(
                "{}",
                component_queries::lot_fail_line(ENTRY, check, position, definition)
            );
        }
        record_unimplemented(ENTRY);
        -1
    })
}

#[cfg(native_stubs)]
pub(crate) fn door_rooms(guid: u64, definition: i32) -> *mut c_void {
    door_rooms_to(guid, definition, crate::slots::allocate_words)
}

#[cfg(native_stubs)]
pub(crate) fn door_rooms_to(
    guid: u64,
    definition: i32,
    write: rooms::arrays::Writer,
) -> *mut c_void {
    let write =
        || door_sides(guid, definition)?.map_or(Ok(std::ptr::null_mut()), |rows| write(&rows));
    write().unwrap_or_else(|error| {
        if sacs::query_trace() {
            eprintln!("DOOR_FAIL object={guid:016X} definition={definition} error=\"{error:#}\"");
        }
        record_unimplemented("World_GetDoorRoomsImpl");
        std::ptr::null_mut()
    })
}

/// `None` without a mounted save or for an unknown object.
#[cfg(native_stubs)]
fn door_sides(guid: u64, definition: i32) -> Result<Option<Vec<u32>>> {
    let Some(package) = crate::save_resource_scope::active_package()? else {
        return Ok(None);
    };
    let (catalog, lot, pose) = {
        let readers = READERS
            .read()
            .map_err(|_| anyhow!("saved reader lock is poisoned"))?;
        let reader = readers.active.as_ref().context("missing saved reader")?;
        let Some(handle) = reader.world.handle_for_guid(guid) else {
            return Ok(None);
        };
        let object = reader.world.get(handle).context("missing door object")?;
        let catalog = object.catalog.context("missing door catalog key")?;
        let location = object.location.context("missing door Location")?;
        let placed = reader
            .locations
            .get(&guid)
            .context("missing saved door room location")?;
        if placed.lot == 0 {
            return Ok(None);
        }
        // The original takes the point and the level of the Location as they
        // are, whatever its flags say about how they came to be.
        ensure!(
            object.group == placed.lot && location.level == placed.level,
            "unsupported non-wall door placement"
        );
        let turn = if let Some(transform) = object.world_transform() {
            let [qx, qy, qz, qw] = transform.rotation;
            ensure!(qx == 0.0 && qz == 0.0, "unsupported tilted door");
            (2.0 * qw * qy).atan2(1.0 - 2.0 * qy * qy)
        } else {
            // A door in the slot of another object turns with it.
            let pose = reader.world.world_pose(guid).context("missing door pose")?;
            ensure!(pose.up[1] > 0.999_99, "unsupported tilted door");
            let [x, _, z] = pose.z_axis();
            x.atan2(z)
        };
        let heading = object
            .destination_frame
            .context("missing door lot frame")?
            .heading;
        let yaw = turn - heading;
        ensure!(yaw.is_finite(), "invalid door yaw");
        let octant = ((yaw / f32::from_bits(0x3f49_0fda)).round_ties_even() as i32).rem_euclid(8);
        (
            catalog,
            placed.lot,
            crate::save_handles::DoorRoomPose {
                xz: [location.x, location.z],
                level: location.level,
                octant,
            },
        )
    };
    let data = crate::object_factory::saved_or_catalog(catalog)?
        .context("missing door catalog resource")?;
    let cutouts = oh_formats::objd::wall_cutouts(&data)?;
    crate::save_handles::door_rooms_on_lot(&package, lot, pose, definition, &cutouts).map(Some)
}

#[cfg(native_stubs)]
pub(crate) fn world_facing_rotation([x, y, z]: [f32; 3]) -> Option<[f32; 4]> {
    let horizontal = x.hypot(z);
    if !horizontal.is_finite() || !y.is_finite() || horizontal == 0.0 {
        return None;
    }
    let (s_yaw, c_yaw) = (0.5 * x.atan2(z)).sin_cos();
    let (s_pitch, c_pitch) = (-0.5 * y.atan2(horizontal)).sin_cos();
    Some([
        c_yaw * s_pitch,
        s_yaw * c_pitch,
        -s_yaw * s_pitch,
        c_yaw * c_pitch,
    ])
}

#[cfg(native_stubs)]
pub(crate) fn object_manager_id(guid: u64) -> u64 {
    READERS
        .lock()
        .ok()
        .and_then(|readers| manager_of_object(readers.active.as_ref()?, guid))
        .unwrap_or(0)
}

#[cfg(native_stubs)]
fn manager_of_object(reader: &Reader, guid: u64) -> Option<u64> {
    if reader.unmanaged.contains_key(&guid) {
        return Some(0);
    }
    if let Some(dynamic) = reader.dynamic.get(&guid) {
        return Some(dynamic.manager.unwrap_or(0));
    }
    if let Some(&(manager, _)) = reader.joined_managers.get(&guid) {
        return Some(manager);
    }
    let group = reader.world.get(reader.world.handle_for_guid(guid)?)?.group;
    (group == reader.global_object_group || reader.lot_ids.contains(&group)).then_some(group)
}

#[cfg(native_stubs)]
pub(crate) fn move_object_to_manager(guid: u64, destination: u64) {
    let Ok(mut readers) = READERS.lock() else {
        return;
    };
    let Some(reader) = readers.active.as_mut() else {
        return;
    };
    let Some(object) = reader
        .world
        .handle_for_guid(guid)
        .and_then(|handle| reader.world.get(handle))
    else {
        return;
    };
    let source = manager_of_object(reader, guid);
    if source == Some(destination) {
        return;
    }
    // An inventory item stays out of the world whichever manager holds it.
    let item = object.location.is_some_and(unplaced_location)
        && object.transform.is_some_and(|transform| {
            transform.parent.is_none() && transform.position == DETACHED_POSITION
        })
        && !reader.locations.contains_key(&guid);
    let saved = object.managed_record.is_some() && source.is_some_and(|manager| manager != 0);
    let known = destination == reader.global_object_group || reader.lot_ids.contains(&destination);
    // Slot children follow their owner to its manager.
    let children = motion::joining_children(reader, guid, destination);
    if let Some(children) = children.filter(|_| known) {
        let moved = if item && reader.dynamic.contains_key(&guid) {
            !reader.unmanaged.contains_key(&guid)
                && lot_roster::transfer_created(reader, guid, destination)
        } else if item && saved {
            lot_roster::transfer_saved(reader, guid, destination);
            true
        } else {
            destination == reader.global_object_group && lot_roster::return_to_global(reader, guid)
        };
        if moved {
            for child in children {
                lot_roster::transfer_child(reader, child, destination);
            }
            return;
        }
    }
    let count = reader
        .unimplemented
        .entry("World_MoveObjectToObjectManager")
        .or_default();
    *count = count.saturating_add(1);
}

#[cfg(native_stubs)]
pub(crate) fn reset_parent_visibility(guid: u64) {
    if let Ok(mut readers) = READERS.lock() {
        if let Some(reader) = readers.active.as_mut() {
            reader.world.reset_parent_visibility(guid);
        }
    }
}

#[cfg(native_stubs)]
pub(crate) fn set_object_hidden(guid: u64, flags: u32) {
    meteor_trace::hidden(guid, flags);
    let Ok(mut readers) = READERS.lock() else {
        return;
    };
    let Some(reader) = readers.active.as_mut() else {
        return;
    };
    if reader.world.set_object_visible(guid, flags & 5 == 0) {
        reader.touch(guid);
    }
    footprints::set_registered(reader, guid, flags & 2 == 0);
}

#[cfg(native_stubs)]
pub(crate) fn object_hidden_flags(guid: u64) -> u32 {
    let Ok(mut readers) = READERS.lock() else {
        return 0;
    };
    let Some(reader) = readers.active.as_mut() else {
        return 0;
    };
    let hidden = reader.world.object_hidden(guid);
    let unregistered =
        footprints::registered(reader, guid, "World_ObjectGetHiddenFlags") == Some(false);
    u32::from(hidden) | (u32::from(unregistered) << 1)
}

/// Objects created since the mount, published or not.
#[cfg(all(native_stubs, test))]
pub(crate) fn created_count() -> usize {
    let readers = READERS.lock().unwrap();
    readers
        .active
        .as_ref()
        .map_or(0, |reader| reader.dynamic.len())
}

/// The slot table, the rig and the dimmer of an object.
#[cfg(all(native_stubs, test))]
pub(crate) fn model_links(guid: u64) -> Option<(Option<Tgi>, Option<Tgi>, Option<f32>)> {
    let readers = READERS.lock().unwrap();
    let reader = readers.active.as_ref()?;
    let object = reader.world.get(reader.world.handle_for_guid(guid)?)?;
    Some((
        object.slot_resource,
        reader.animation_rigs.get(&guid).map(|&(rig, _)| rig),
        object.lighting_dimmer,
    ))
}

pub(crate) fn object_is_valid(guid: u64) -> i8 {
    i8::from(with_object(guid, |_| ()).is_some())
}

#[cfg(any(native_stubs, test))]
pub(crate) fn visible_for_los(guid: u64, set: Option<bool>) -> i8 {
    let Ok(mut readers) = READERS.lock() else {
        return 0;
    };
    let Some(reader) = readers.active.as_mut() else {
        return 0;
    };
    // The sight index builds each body from the component, so the changed
    // object needs no separate update of its ray mask.
    i8::from(match set {
        Some(visible) => reader.world.set_visible_for_los(guid, visible),
        None => reader.world.visible_for_los(guid),
    })
}

#[cfg(native_stubs)]
fn advance_sound_clock(reader: &mut Reader) {
    let nanos = reader.sound_epoch.elapsed().as_nanos();
    let frame = u64::try_from(nanos * u128::from(oh_audio::SAMPLE_RATE) / 1_000_000_000)
        .unwrap_or(u64::MAX);
    crate::recording::audio::advance(&mut reader.sounds, frame - reader.sound_frame);
    reader.sound_frame = frame;
    refuse_failed_samples(reader);
    music::poll(reader);
    continue_playlists(reader);
}

/// Counts each sample the mixer could not decode as one refusal, named by
/// its key. What the original answers then is not established. A sample that
/// only clips have sounded is reported once and not counted.
#[cfg(native_stubs)]
fn refuse_failed_samples(reader: &mut Reader) {
    // Nothing is refused before the initialization: the samples wait.
    if INITIALIZING_READER.load(Ordering::Acquire) != reader.handle {
        return;
    }
    for ((key, clip), detail) in crate::object_audio::take_failed_samples() {
        if let Some(clip) = clip {
            if !reader.failed_samples.contains(&key) {
                report_clip_sound(reader, clip, "sample", &key, &detail);
            }
        } else if reader.failed_samples.insert(key.clone()) {
            refuse_script_sound(reader, "Audio_Mixer", "sample", &key, &detail);
        }
    }
}

/// Playlist events whose sample ended continue on the same ID with the
/// next sample of their deck; one that cannot ends as its sample did. An
/// ambient voice carries the number of its event instead of a name, and
/// nothing about it is refused, as when it starts.
#[cfg(native_stubs)]
fn continue_playlists(reader: &mut Reader) {
    use crate::object_audio::Source;
    const ENTRY: &str = "Audio_Playlist";
    for (handle, event) in reader.sounds.take_restarts() {
        let number = ambience::event_number(&event);
        let (source, detail) = match number {
            Some(number) => {
                let source = ambience::source(&mut reader.ambient_sources, number);
                (source, String::new())
            }
            None => script_sound_source(reader, &event),
        };
        // Ambient voices share the IDs of object sounds.
        let clip = reader.clip_sounds.get(&handle).copied();
        let clip = clip.filter(|_| number.is_none());
        let failed = match source {
            Source::Resident(voice) => match voice.next_voice_for(clip) {
                Some((clip, gain)) => {
                    reader.sounds.restart(handle, clip, gain);
                    continue;
                }
                None => None,
            },
            Source::Unsupported(check) => Some((check, detail)),
            Source::Deleted | Source::QualityRejected | Source::Unplayable => None,
        };
        reader.sounds.end_restart(handle);
        match (failed, clip) {
            (Some((check, detail)), Some(clip)) => {
                report_clip_sound(reader, clip, check, &event, &detail);
            }
            (Some((check, detail)), None) if number.is_none() => {
                refuse_script_sound(reader, ENTRY, check, &event, &detail);
            }
            (Some((check, detail)), None) => trace_silent_sound(ENTRY, check, &event, &detail),
            (None, _) => {}
        }
    }
}

/// Under `OPENHOOD_QUERY_TRACE`, name a sound that stays silent because its
/// event or sample cannot be read, where no script call is there to refuse.
#[cfg(native_stubs)]
pub(crate) fn trace_silent_sound(entry: &str, check: &str, name: &str, detail: &str) {
    if sacs::query_trace() {
        eprintln!("AUDIO_SILENT entry={entry} check={check} name={name:?}{detail}");
    }
}

/// Drops the completed sounds from the script sound arrays that started
/// them, as their IDs may number other sounds now, and counts them.
#[cfg(native_stubs)]
fn forget_finished_sounds(reader: &mut Reader) -> usize {
    let finished = reader.sounds.finished();
    sound_arrays::forget_finished(&mut reader.sound_arrays, finished);
    finished.len()
}

/// Calls the finished callbacks of at most `count` completed sounds. The
/// rest stay in the mixer meanwhile: a callback that destroys an object
/// still finds the completions of its sounds there.
#[cfg(native_stubs)]
fn deliver_finished_sounds(count: usize) {
    for _ in 0..count {
        let next = READERS.lock().ok().and_then(|mut readers| {
            let reader = readers.active.as_mut()?;
            reader.sounds.take_first_finished()
        });
        let Some(next) = next else {
            return;
        };
        crate::sound_callbacks::deliver(&[next]);
    }
}

/// Calls the finished callbacks of the sounds that destroyed objects had.
/// The original does this while it destroys the object, before the script is
/// disposed; some callbacks set alarms that only `Dispose` takes back.
#[cfg(native_stubs)]
pub(crate) fn finish_destroyed_sounds(owners: &[u64]) {
    let finished = READERS.lock().ok().and_then(|mut readers| {
        let reader = readers.active.as_mut()?;
        Some(reader.sounds.take_finished_of(owners))
    });
    if let Some(finished) = finished {
        crate::sound_callbacks::deliver(&finished);
    }
}

#[cfg(native_stubs)]
pub(crate) fn loading_audio() {
    let finished = READERS.lock().ok().and_then(|mut readers| {
        let reader = readers.active.as_mut()?;
        advance_sound_clock(reader);
        Some(forget_finished_sounds(reader))
    });
    deliver_finished_sounds(finished.unwrap_or(0));
}

#[cfg(native_stubs)]
pub(crate) fn process_sound_completions() {
    crate::recording::dispatch_status();
    let pointer_delta = crate::windows::take_camera_delta();
    camera::map::close_for_player();
    let mut finished = 0;
    let mut completed_videos = Vec::new();
    let mut target_lost = false;
    let mut zoom_event = None;
    let mut flight_completed = None;
    let mut finished_effects = Vec::new();
    if let Ok(mut readers) = READERS.lock() {
        if let Some(reader) = readers.active.as_mut() {
            advance_sound_clock(reader);
            let now = std::time::Instant::now();
            let seconds = (now - reader.scene_clock).as_secs_f32();
            reader.world.advance_material_blends(seconds);
            reader.presentation.advance(seconds);
            for grid in reader.floor_features.get_mut().values_mut() {
                grid.advance_marks(seconds);
            }
            (target_lost, zoom_event) = camera::controller::advance(reader, seconds, pointer_delta);
            flight_completed = reader.camera_controls.flight.finished.take();
            swarm::attachment::refresh(reader);
            let global = reader.global_object_group;
            let (lots, routing) = (&reader.lot_ids, reader.routing.as_ref());
            let lot_at = |position: [f32; 3]| {
                let lot = manager_for_position(global, lots, routing, 0, position)?;
                Some(if lot == global { 0 } else { lot })
            };
            let clocks = swarm::FrameSeconds {
                game: crate::game_time::take_particle_seconds().unwrap_or(seconds),
                real: seconds,
            };
            // The ground query reads the whole reader, so the scene and the
            // mixer step out of it. A new mixer is costly, so its stand-in stays.
            let mut scene = std::mem::take(&mut reader.particle_scene);
            let mut sounds = reader.idle_sounds.take().unwrap_or_default();
            std::mem::swap(&mut reader.sounds, &mut sounds);
            let shared: &Reader = reader;
            let ground = |level, position| swarm::level_height(shared, level, position);
            scene.advance_over(clocks, &shared.world, &mut sounds, &lot_at, &ground);
            std::mem::swap(&mut reader.sounds, &mut sounds);
            reader.idle_sounds = Some(sounds);
            reader.particle_scene = scene;
            finished_effects = reader.particle_scene.take_finished();
            swarm::refuse_stalled(reader);
            ambience::update(reader, seconds);
            reader.scene_clock = now;
            report_unmanaged(reader);
            completed_videos = scene_media::collect_finished(reader);
            finished = forget_finished_sounds(reader);
        }
    }
    if let Some(id) = flight_completed {
        camera::flight::complete(id)
    }
    if let Some(at_max_zoom) = zoom_event {
        camera::map::notify_zoom(at_max_zoom);
    }
    if target_lost {
        camera::disable_object_follow();
    }
    for effect in finished_effects {
        crate::script_events::effect_finished(effect);
    }
    // The scripts' finished callbacks run on the host thread, outside the
    // reader lock: a callback may start the next sound.
    deliver_finished_sounds(finished);
    scene_media::deliver_finished(completed_videos);
}

/// `World_AddObjectToSceneImpl` posts event `0x0B` to the object's components,
/// as a manager does when it takes the object. Only Audio, Effect, Model and
/// Tree answer it. A saved object that never left its manager has active Audio
/// (flag `+0x4C`). Without Effect or Tree it only needs to revalidate its model
/// in the default scene. The frame reports unresolved handlers.
/// Manager removal (event `0x0C`) detaches the model from the scene and event 6
/// drops it. Scripts cannot read the scene between these steps, so destruction
/// before the next frame leaves nothing behind. The frame reports objects that
/// are still alive.
#[cfg(native_stubs)]
pub(crate) fn add_object_to_scene(guid: u64) {
    let Ok(mut readers) = READERS.lock() else {
        return;
    };
    let Some(reader) = readers.active.as_mut() else {
        return;
    };
    let pending = scene_entry::enter(reader, guid, "World_AddObjectToSceneImpl");
    let world = reader.handle;
    drop(readers);
    resume_object_sounds(world, guid, pending);
}

/// Model receives the event even when another component still needs support.
/// A tree takes the same message, so `reenter` answers for both.
#[cfg(any(native_stubs, test))]
fn deliver_scene_entry(
    components: oh_world::native_objects::NativeSpatialComponents,
    audio_ready: bool,
    reenter: impl FnOnce() -> bool,
) -> bool {
    let model_ready = !(components.model || components.tree) || reenter();
    audio_ready && !components.effect && model_ready
}

/// `World_RemoveObjectFromObjectManagerImpl` removes the object from its
/// manager and leaves it alive until destruction.
#[cfg(native_stubs)]
pub(crate) fn remove_object_from_manager(guid: u64) {
    let Ok(mut readers) = READERS.lock() else {
        return;
    };
    let Some(reader) = readers.active.as_mut() else {
        return;
    };
    if reader.world.handle_for_guid(guid).is_none() || reader.unmanaged.contains_key(&guid) {
        return;
    }
    // Both global and lot managers send the footprint exit (0x0A) before
    // scene exit (0x0C). A global object can still own shapes on a lot.
    let manager = manager_of_object(reader, guid);
    let sends_exit = manager.is_some_and(|id| {
        id != 0 && (id == reader.global_object_group || reader.lot_ids.contains(&id))
    });
    let created = motion::builds_shape(reader, guid);
    if !created {
        motion::remember_shape_poses(reader, guid);
    }
    let dynamic = reader.dynamic.contains_key(&guid);
    let stair = |reader: &Reader| reader.routing.as_ref().is_some_and(|r| r.has_stair(guid));
    if sends_exit && (created || dynamic || !stair(reader)) {
        // The lot that the object leaves takes its portals out.
        drop_portals(reader, guid);
    }
    if let Some(routing) = reader.routing.as_mut().filter(|routing| {
        if created {
            !dynamic && routing.has_transition(guid)
        } else {
            routing.has_owner(guid)
        }
    }) {
        if !sends_exit || !routing.remove_owner_shapes(guid) {
            let count = reader
                .unimplemented
                .entry("World_RemoveObjectFromObjectManagerImpl")
                .or_default();
            *count = count.saturating_add(1);
        }
    }
    reader.footprint_lag.remove(&guid);
    if let Some(dynamic) = reader.dynamic.get_mut(&guid) {
        dynamic.audio_active = false;
        reader.sounds.deactivate(guid);
    }
    reader.world.queue_model_scene_exit(guid);
    reader.spatial_guids.retain(|&candidate| candidate != guid);
    reader.object_tuning.forget(guid);
    reader.unmanaged.insert(guid, false);
    motion::place_created(reader, guid);
    reader.touch(guid);
}

/// An object outside its manager at a frame boundary still lacks the
/// audio stop and query exclusion. Report any scene receiver that could
/// not process an earlier entry if its owner survived until this frame.
#[cfg(native_stubs)]
fn report_unmanaged(reader: &mut Reader) {
    let fresh = take_unreported(&mut reader.unmanaged);
    if fresh != 0 {
        let count = reader
            .unimplemented
            .entry("World_RemoveObjectFromObjectManagerImpl")
            .or_default();
        *count = count.saturating_add(fresh);
    }
    for (&(guid, native), reported) in &mut reader.scene_entries {
        if !*reported {
            *reported = true;
            let prop = reader.prop_origins.remove(&guid);
            if sacs::query_trace() {
                let object = reader
                    .world
                    .handle_for_guid(guid)
                    .and_then(|handle| reader.world.get(handle));
                let parts = object.map(|o| (o.catalog, o.spatial.effect, o.spatial.tree));
                eprintln!(
                    "{} catalog/effect/tree={parts:?}",
                    sacs::scene_entry_line(native, guid, prop.as_ref())
                );
            }
            let count = reader.unimplemented.entry(native).or_default();
            *count = count.saturating_add(1);
        }
    }
}

/// Marks every unreported object as reported and counts them.
#[cfg_attr(not(native_stubs), allow(dead_code))]
fn take_unreported(objects: &mut BTreeMap<u64, bool>) -> usize {
    let mut fresh = 0;
    for reported in objects.values_mut().filter(|reported| !**reported) {
        *reported = true;
        fresh += 1;
    }
    fresh
}

#[cfg(native_stubs)]
fn has_audio(reader: &Reader, owner: u64) -> bool {
    reader
        .world
        .handle_for_guid(owner)
        .and_then(|handle| reader.world.get(handle))
        .is_some_and(|object| object.audio)
}

#[cfg(native_stubs)]
fn accepts_transient_sound(reader: &Reader, owner: u64) -> Option<bool> {
    // This test precedes ID allocation and uses the shown camera, even
    // for events that have no distance curve in the mixer.
    let object = reader.world.get(reader.world.handle_for_guid(owner)?)?;
    if let (Some(eye), Some(_)) = (camera::eye(reader), object.transform) {
        let [x, y, z] = reader.world.world_pose(owner)?.position;
        let [dx, dy, dz] = [x - eye[0], y - eye[1], z - eye[2]];
        if dz * dz + dy * dy + dx * dx > 40_000. {
            return Some(false);
        }
    }
    Some(true)
}

#[cfg(native_stubs)]
fn resume_object_sounds(world: u32, owner: u64, pending: Vec<(u32, String)>) {
    for (id, name) in pending {
        // The original starts the records anew one after another, so the
        // rule of triple speed sees the ones before this voice.
        if name.starts_with(VOICE_PREFIX) && crate::game_time::level() == TRIPLE_SPEED {
            let dropped = READERS.lock().is_ok_and(|mut readers| {
                readers
                    .active
                    .as_mut()
                    .filter(|reader| reader.handle == world)
                    .is_some_and(|reader| reader.sounds.drop_behind_another(owner, id))
            });
            if dropped {
                continue;
            }
        }
        submit_object_sound(
            world,
            sound_objects::Pair::new(owner, None),
            &name,
            RETAIN,
            Some(id),
            "Audio_StartObjectSoundImpl",
            None,
        );
    }
}

/// Start flag: the object keeps the event name for its return to the scene.
#[cfg(native_stubs)]
const RETAIN: u32 = 1;

/// Start flag: the sound plays on while its object is outside the scene.
#[cfg(native_stubs)]
const OUTSIDE_SCENE: u32 = 2;

/// Names of an object's own voice; the case matters.
#[cfg(native_stubs)]
const VOICE_PREFIX: &str = "vo_";

/// Speed levels at which a new voice ends the object's earlier ones.
#[cfg(native_stubs)]
const VOICE_REPLACING_SPEEDS: std::ops::RangeInclusive<i32> = 1..=2;

/// The speed level at which only an object without sounds gets a voice.
#[cfg(native_stubs)]
const TRIPLE_SPEED: i32 = 3;

/// The refused object sound request, for the `AUDIO_FAIL` trace line.
#[cfg(native_stubs)]
struct SoundRequest<'a> {
    entry: &'static str,
    owner: u64,
    target: Option<u64>,
    name: &'a str,
    flags: u32,
    /// The clip whose event asks, with [`CLIP_SOUND`] as the entry.
    clip: Option<Tgi>,
}

/// The entry of a sound that an event of a clip starts. No script knows of it
/// or waits for it, so one that cannot play only leaves a line.
#[cfg(native_stubs)]
const CLIP_SOUND: &str = "clip_event";

#[cfg(native_stubs)]
impl SoundRequest<'_> {
    /// Count the refused request and, under `OPENHOOD_QUERY_TRACE`, name
    /// the refusing check with the request's arguments.
    fn refuse(&self, reader: &mut Reader, check: &str, detail: impl FnOnce() -> String) {
        if INITIALIZING_READER.load(Ordering::Acquire) != reader.handle {
            return;
        }
        let shown = match self.clip {
            Some(_) => is_new_clip_failure(reader, check, self.name),
            None => sacs::query_trace(),
        };
        if shown {
            eprintln!("{}", self.refusal_line(check, &detail()));
        }
        if self.clip.is_none() {
            record_unimplemented_in(reader, self.entry);
        }
    }

    fn refusal_line(&self, check: &str, detail: &str) -> String {
        let target = self
            .target
            .map_or_else(|| "none".to_owned(), |id| format!("{id:016X}"));
        let clip = self.clip.map_or_else(String::new, clip_detail);
        format!(
            "AUDIO_FAIL entry={} check={check} object={:016X} target={target} \
             name={:?} flags={}{clip}{detail}",
            self.entry, self.owner, self.name, self.flags
        )
    }
}

#[cfg(native_stubs)]
fn clip_detail(clip: Tgi) -> String {
    format!(" clip={clip}")
}

/// Clips repeat, so each of their failures is reported once.
#[cfg(native_stubs)]
fn is_new_clip_failure(reader: &mut Reader, check: &str, name: &str) -> bool {
    let failure = (name.to_owned(), check.to_owned());
    reader.clip_failures.insert(failure)
}

/// Counts a clip's name that the audio tables do not have. The original
/// plays nothing then, so this is no failure. The log has the first time and
/// each further power of ten.
#[cfg(native_stubs)]
fn count_unresolved_clip_sound(reader: &mut Reader, name: &str) {
    let count = reader
        .unresolved_clip_sounds
        .entry(name.to_owned())
        .or_default();
    *count = count.saturating_add(1);
    if *count == 10_u32.pow(count.ilog10()) {
        eprintln!("CLIP_SOUND_UNRESOLVED name={name:?} count={count}");
    }
}

/// Reports a sound of a clip that failed after its start.
#[cfg(native_stubs)]
fn report_clip_sound(reader: &mut Reader, clip: Tgi, check: &str, name: &str, detail: &str) {
    if is_new_clip_failure(reader, check, name) {
        let detail = clip_detail(clip) + detail;
        eprintln!(
            "{}",
            script_sound_refusal_line(CLIP_SOUND, check, name, &detail)
        );
    }
}

/// Starts a sound that an event of `clip` asks for.
#[cfg(native_stubs)]
fn start_clip_sound(owner: u64, surface: Option<u64>, name: &str, clip: Tgi) -> u32 {
    start_sound_of(owner, surface, name, 0, CLIP_SOUND, Some(clip))
}

#[cfg(native_stubs)]
pub(crate) fn start_object_sound(owner: u64, name: &str, flags: u32, entry: &'static str) -> u32 {
    start_target_sound(owner, None, name, flags, entry)
}

#[cfg(native_stubs)]
pub(crate) fn start_target_sound(
    owner: u64,
    target: Option<u64>,
    name: &str,
    flags: u32,
    entry: &'static str,
) -> u32 {
    start_sound_of(owner, target, name, flags, entry, None)
}

#[cfg(native_stubs)]
fn start_sound_of(
    owner: u64,
    target: Option<u64>,
    name: &str,
    flags: u32,
    entry: &'static str,
    clip: Option<Tgi>,
) -> u32 {
    // The original reads no other flag. Either one lifts the camera range.
    let ranged = flags & (RETAIN | OUTSIDE_SCENE) == 0;
    let request = SoundRequest {
        entry,
        owner,
        target,
        name,
        flags,
        clip,
    };
    let none = String::new;
    let speed = crate::game_time::level();
    let world = {
        let Ok(mut readers) = READERS.lock() else {
            return 0;
        };
        let Some(reader) = readers.active.as_mut() else {
            return 0;
        };
        if !has_audio(reader, owner) {
            // A standalone effect does not pass through catalog setup.
            // Its Transform alone does not establish the Audio contract.
            if reader.world.effect(owner).is_some() {
                request.refuse(reader, "effect_audio", none);
            }
            return 0;
        }
        let check = if !name.is_ascii() {
            Some("name")
        } else if name.starts_with("base_tv") {
            Some("base_tv")
        } else {
            None
        };
        if let Some(check) = check {
            request.refuse(reader, check, none);
            return 0;
        }
        let vocal = name.starts_with(VOICE_PREFIX);
        if vocal && speed == TRIPLE_SPEED && reader.sounds.has_sounds(owner) {
            return 0;
        }
        // An inactive component saves the name for either flag and forgets
        // which one it was. Name modifiers and the mixer only run when the
        // scene activates it.
        if reader.dynamic.get(&owner).is_some_and(|d| !d.audio_active) {
            return if !ranged {
                advance_sound_clock(reader);
                let handle = reader.sounds.reserve_event(owner, name, true);
                if vocal {
                    reader.sounds.mark_vocal(owner, handle);
                }
                handle
            } else {
                0
            };
        }
        if ranged {
            if !reader.dynamic.contains_key(&owner) && reader.unmanaged.contains_key(&owner) {
                return 0;
            }
            match accepts_transient_sound(reader, owner) {
                Some(true) => {}
                Some(false) => return 0,
                None => {
                    request.refuse(reader, "camera_range_pose", none);
                    return 0;
                }
            }
        }
        reader.handle
    };
    submit_object_sound(
        world,
        sound_objects::Pair::new(owner, target),
        name,
        flags,
        None,
        entry,
        clip,
    )
}

#[cfg(native_stubs)]
fn submit_object_sound(
    world: u32,
    pair: sound_objects::Pair,
    name: &str,
    flags: u32,
    reserved: Option<u32>,
    entry: &'static str,
    clip: Option<Tgi>,
) -> u32 {
    let owner = pair.owner;
    let request = SoundRequest {
        entry,
        owner,
        target: pair.target,
        name,
        flags,
        clip,
    };
    let requested = name;
    let vocal = name.starts_with(VOICE_PREFIX);
    let speed = crate::game_time::level();
    // Name modifiers can reenter ScriptCore. Recheck the world and the
    // component after invoking the managed callback without the reader lock.
    let (modified, sim_voice) = crate::sound_modifiers::apply(owner, name, |key| pair.word(key));
    let name = modified.as_str();
    let event = || format!(" event={name:?}");
    let Ok(mut readers) = READERS.lock() else {
        return 0;
    };
    let Some(reader) = readers.active.as_mut() else {
        return 0;
    };
    if reader.handle != world
        || !has_audio(reader, owner)
        || reader.dynamic.get(&owner).is_some_and(|d| !d.audio_active)
        || reserved.is_some_and(|id| !reader.sounds.pending(owner).any(|(other, _)| id == other))
    {
        return 0;
    }
    if !name.is_ascii() {
        request.refuse(reader, "modified_name", event);
        return 0;
    }
    advance_sound_clock(reader);
    let handle = reserved.unwrap_or_else(|| {
        reader
            .sounds
            .reserve_event(owner, requested, flags & RETAIN != 0)
    });
    if handle == 0 {
        return 0;
    }
    reader.sounds.set_event(owner, handle, name);
    match clip {
        Some(clip) => reader.clip_sounds.insert(handle, clip),
        None => reader.clip_sounds.remove(&handle),
    };
    if flags & OUTSIDE_SCENE != 0 {
        reader.sounds.keep_outside_scene(owner, handle);
    }
    reader.sounds.start_muted(owner, handle);
    if vocal {
        reader.sounds.mark_vocal(owner, handle);
    }
    let mut error = None;
    let source = if name.is_empty() {
        // No event has the hash of an empty name.
        crate::object_audio::Source::Unplayable
    } else if let Some(source) = reader.sound_sources.get(name) {
        source.clone()
    } else {
        let resolved = crate::resources::player_vfs().and_then(|vfs| {
            crate::object_audio::resolve(vfs, name, crate::object_audio::mixer_quality())
        });
        match resolved {
            Ok(source) => {
                reader.sound_sources.insert(name.to_owned(), source.clone());
                source
            }
            Err(e) => {
                error = Some(e);
                crate::object_audio::Source::Unsupported("resolve_error")
            }
        }
    };
    advance_sound_clock(reader);
    let unknown = matches!(source, crate::object_audio::Source::Unplayable);
    // A modifier may silence a sound by an empty name.
    if clip.is_some() && unknown && !name.is_empty() {
        count_unresolved_clip_sound(reader, name);
    }
    match source {
        crate::object_audio::Source::Deleted
        | crate::object_audio::Source::QualityRejected
        | crate::object_audio::Source::Unplayable => {
            if !reader.sounds.submit_unavailable(owner, handle) {
                request.refuse(reader, "unavailable_completion", event);
            }
        }
        crate::object_audio::Source::Resident(voice) => {
            voice.declare(&mut reader.sounds, Some(owner), handle);
            if let Some(sim) = sim_voice {
                voice.declare_sim(&mut reader.sounds, owner, handle, sim);
            }
            match voice.next_voice_for(request.clip) {
                // A play its probability refuses, or whose sample is absent,
                // completes without a voice.
                None => {
                    if !reader.sounds.submit_unavailable(owner, handle) {
                        request.refuse(reader, "unavailable_completion", event);
                    }
                }
                Some((clip, gain)) => {
                    let started = match voice.spatial.clone() {
                        Some(spatial) => {
                            let position = reader
                                .world
                                .world_pose(owner)
                                .map(|pose| crate::object_audio::audio_position(pose.position));
                            position.is_some()
                                && reader.sounds.play_spatial(
                                    Some(owner),
                                    handle,
                                    clip,
                                    gain,
                                    spatial,
                                    position,
                                )
                        }
                        None => reader.sounds.play_resident(owner, handle, clip, gain),
                    };
                    if !started {
                        request.refuse(reader, "voice", event);
                    }
                }
            }
        }
        crate::object_audio::Source::Unsupported(check) => match error {
            Some(error) => request.refuse(reader, check, || event() + &error_detail(&error)),
            None => request.refuse(reader, check, event),
        },
    }
    // The new voice is submitted first, whatever becomes of it.
    if vocal && VOICE_REPLACING_SPEEDS.contains(&speed) {
        reader.sounds.end_other_voices(owner, handle);
    }
    handle
}

/// Count a refused script sound (one without an owner) and, under
/// `OPENHOOD_QUERY_TRACE`, name the refusing check with the event name.
#[cfg(native_stubs)]
fn refuse_script_sound(
    reader: &mut Reader,
    entry: &'static str,
    check: &str,
    name: &str,
    detail: &str,
) {
    if INITIALIZING_READER.load(Ordering::Acquire) != reader.handle {
        return;
    }
    if sacs::query_trace() {
        eprintln!("{}", script_sound_refusal_line(entry, check, name, detail));
    }
    record_unimplemented_in(reader, entry);
}

#[cfg(native_stubs)]
fn script_sound_refusal_line(entry: &str, check: &str, name: &str, detail: &str) -> String {
    format!("AUDIO_FAIL entry={entry} check={check} name={name:?}{detail}")
}

/// The event of a script sound, from the reader's cache or the player's
/// packages, with the detail of a failed resolution for the trace line.
#[cfg(native_stubs)]
fn script_sound_source(reader: &mut Reader, name: &str) -> (crate::object_audio::Source, String) {
    if let Some(source) = reader.sound_sources.get(name) {
        return (source.clone(), String::new());
    }
    let resolved = crate::resources::player_vfs().and_then(|vfs| {
        crate::object_audio::resolve(vfs, name, crate::object_audio::mixer_quality())
    });
    match resolved {
        Ok(source) => {
            reader.sound_sources.insert(name.to_owned(), source.clone());
            (source, String::new())
        }
        // Not cached, so that every refusal carries the error.
        Err(error) => (
            crate::object_audio::Source::Unsupported("resolve_error"),
            error_detail(&error),
        ),
    }
}

/// The part of a trace line that carries an error.
pub(crate) fn error_detail(error: &anyhow::Error) -> String {
    format!(" error={:?}", format!("{error:#}"))
}

/// `Audio_StartSoundAtPositionImpl` starts a script sound at a world
/// point. Its ID comes from the pool of script sounds, apart from object
/// sounds; zero when that pool is exhausted. An event the installation
/// closes or rejects, or one that cannot play, completes at once, as for
/// object sounds. An event that is not positional plays as a 2D voice.
#[cfg(native_stubs)]
pub(crate) fn start_sound_at_position(name: &str, position: [f32; 3]) -> u32 {
    const ENTRY: &str = "Audio_StartSoundAtPositionImpl";
    let Ok(mut readers) = READERS.lock() else {
        return 0;
    };
    let Some(reader) = readers.active.as_mut() else {
        return 0;
    };
    let place = || format!(" position={position:?}");
    if name.is_empty() || !name.is_ascii() {
        refuse_script_sound(reader, ENTRY, "name", name, &place());
        return 0;
    }
    advance_sound_clock(reader);
    let handle = reader
        .sounds
        .reserve_positioned(name, crate::object_audio::audio_position(position));
    if handle == 0 {
        return 0;
    }
    let (source, detail) = script_sound_source(reader, name);
    match source {
        crate::object_audio::Source::Deleted
        | crate::object_audio::Source::QualityRejected
        | crate::object_audio::Source::Unplayable => {
            reader.sounds.submit_positioned_unavailable(handle);
        }
        crate::object_audio::Source::Resident(voice) => {
            voice.declare(&mut reader.sounds, None, handle);
            let Some((clip, gain)) = voice.next_voice() else {
                reader.sounds.submit_positioned_unavailable(handle);
                return handle;
            };
            let started = match voice.spatial.clone() {
                Some(spatial) => reader
                    .sounds
                    .play_spatial(None, handle, clip, gain, spatial, None),
                // TS3W posts the point for any event, but only a positional
                // one reads it. The rest play as from `start_sound`.
                None => reader.sounds.play_global(handle, clip, gain),
            };
            if !started {
                refuse_script_sound(reader, ENTRY, "voice", name, &place());
            }
        }
        crate::object_audio::Source::Unsupported(check) => {
            refuse_script_sound(reader, ENTRY, check, name, &(place() + &detail));
        }
    }
    handle
}

/// `Audio_StartSoundImpl`: a script sound with no owner or position (music,
/// interface and other 2D sounds), played as a 2D voice; its ID comes from
/// the pool of [`start_sound_at_position`]. An event the installation closes
/// or rejects, an unknown event and a positional event (it has no position
/// here) keep the ID and complete at once. Zero when the pool is exhausted.
#[cfg(native_stubs)]
pub(crate) fn start_sound(name: &str) -> u32 {
    start_global(name, "Audio_StartSoundImpl", false)
}

/// `Audio_CreateSoundImpl`: a sound like [`start_sound`]'s that is made
/// but not started; `Audio_StartSoundByIdImpl` starts it. It keeps its ID
/// until it is stopped, which completes it. An event whose [`start_sound`]
/// would complete at once makes no sound here either, but the ID is returned
/// and nothing is sent for it until it is started.
#[cfg(native_stubs)]
pub(crate) fn create_sound(name: &str) -> u32 {
    start_global(name, "Audio_CreateSoundImpl", true)
}

/// `Audio_StartSoundByIdImpl`: start a sound made by [`create_sound`],
/// rolling its probability and random gain now. An ID without a sound (its
/// create made none, its sound has ended, or it was never given out)
/// completes without a voice. A second start of a sound that is still there
/// is refused: the original can restart its voice. The answer is always true.
#[cfg(native_stubs)]
pub(crate) fn start_sound_by_id(handle: u32) -> i8 {
    let Ok(mut readers) = READERS.lock() else {
        return 1;
    };
    let Some(reader) = readers.active.as_mut() else {
        return 1;
    };
    advance_sound_clock(reader);
    let Some(created) = reader.created_sounds.remove(&handle) else {
        if reader.sounds.is_active(handle) && !reader.sound_arrays.contains_key(&handle) {
            let detail = format!(" id={handle}");
            refuse_script_sound(
                reader,
                "Audio_StartSoundByIdImpl",
                "live_sound",
                "",
                &detail,
            );
        } else {
            reader.sounds.report_missing(handle);
        }
        return 1;
    };
    let Some((name, voice)) = created else {
        reader.sounds.submit_positioned_unavailable(handle);
        return 1;
    };
    match voice.next_voice() {
        Some((clip, gain)) => {
            if !reader.sounds.play_global(handle, clip, gain) {
                refuse_script_sound(reader, "Audio_StartSoundByIdImpl", "voice", &name, "");
            }
        }
        None => {
            reader.sounds.submit_positioned_unavailable(handle);
        }
    }
    1
}

#[cfg(native_stubs)]
fn start_global(name: &str, entry: &'static str, create: bool) -> u32 {
    let Ok(mut readers) = READERS.lock() else {
        return 0;
    };
    let Some(reader) = readers.active.as_mut() else {
        return 0;
    };
    if name.is_empty() || !name.is_ascii() {
        refuse_script_sound(reader, entry, "name", name, "");
        return 0;
    }
    advance_sound_clock(reader);
    let handle = reader.sounds.reserve_global(name);
    if handle == 0 {
        return 0;
    }
    let (source, detail) = script_sound_source(reader, name);
    // A positional event needs a position to play; a script sound made
    // here has none, so it fails like an event that cannot play.
    let source = match source {
        crate::object_audio::Source::Resident(voice) if voice.spatial.is_some() => {
            crate::object_audio::Source::Unplayable
        }
        other => other,
    };
    match source {
        crate::object_audio::Source::Deleted
        | crate::object_audio::Source::QualityRejected
        | crate::object_audio::Source::Unplayable => {
            if create {
                // A failed create sends nothing; the completion follows
                // the start of this ID, which then finds no sound.
                reader.created_sounds.insert(handle, None);
            } else {
                reader.sounds.submit_positioned_unavailable(handle);
            }
        }
        crate::object_audio::Source::Resident(voice) => {
            voice.declare(&mut reader.sounds, None, handle);
            if create {
                reader
                    .created_sounds
                    .insert(handle, Some((name.to_owned(), voice)));
                return handle;
            }
            let Some((clip, gain)) = voice.next_voice() else {
                reader.sounds.submit_positioned_unavailable(handle);
                return handle;
            };
            if !reader.sounds.play_global(handle, clip, gain) {
                refuse_script_sound(reader, entry, "voice", name, "");
            }
        }
        crate::object_audio::Source::Unsupported(check) => {
            refuse_script_sound(reader, entry, check, name, &detail);
        }
    }
    handle
}

/// `Audio_StopSoundImpl`: a script stop of the sound with the ID (a fade-out
/// where its event has one; a sound not started yet completes at once). An ID
/// without a sound is left as it is: a failed create still completes when
/// started, and a sound array keeps playing. ID 0 is ignored; the answer is
/// always true.
#[cfg(native_stubs)]
pub(crate) fn stop_sound(handle: u32) -> i8 {
    if handle == 0 {
        return 1;
    }
    if let Ok(mut readers) = READERS.lock() {
        if let Some(reader) = readers.active.as_mut() {
            advance_sound_clock(reader);
            stop_script_sound(reader, handle);
        }
    }
    1
}

#[cfg(native_stubs)]
fn stop_script_sound(reader: &mut Reader, handle: u32) {
    if matches!(reader.created_sounds.get(&handle), Some(None))
        || reader.sound_arrays.contains_key(&handle)
    {
        return;
    }
    reader.created_sounds.remove(&handle);
    reader.music.remove(&handle);
    reader.sounds.stop_handle(handle);
}

/// `Audio_MuteAllObjectSoundsImpl`: mute or unmute the object's sounds,
/// and its later object sounds while muted.
#[cfg(native_stubs)]
pub(crate) fn mute_all_object_sounds(owner: u64, mute: bool) {
    with_sounds(|sounds| sounds.mute_owner(owner, mute));
}

#[cfg(native_stubs)]
pub(crate) fn mute_sound_output(mute: bool) {
    with_sounds(|sounds| sounds.set_output_muted(mute));
}

#[cfg(native_stubs)]
pub(crate) fn apply_device_profile() {
    if let Ok(mut readers) = READERS.lock() {
        if let Some(reader) = readers.active.as_mut() {
            advance_sound_clock(reader);
            reader
                .sounds
                .set_output_mode(crate::object_audio::output_mode());
            crate::object_audio::apply_volume_options(&mut reader.sounds);
            reader.camera_visibility.reload_profile();
        }
    }
}

/// Run a change on the active mixer with its clock brought up to date.
#[cfg(native_stubs)]
fn with_sounds(change: impl FnOnce(&mut oh_audio::ObjectSounds)) {
    if let Ok(mut readers) = READERS.lock() {
        if let Some(reader) = readers.active.as_mut() {
            advance_sound_clock(reader);
            change(&mut reader.sounds);
        }
    }
}

/// `Audio_SetSoundPropertyImpl`: a script property of the sound with the
/// ID, or else of the mix group with the hash. The answer is always true.
#[cfg(native_stubs)]
pub(crate) fn set_sound_property(target: u32, key: u32, value: f32) -> i8 {
    with_sounds(|sounds| sounds.set_property(target, key, value));
    1
}

#[cfg(native_stubs)]
pub(crate) fn enable_sound_group(group: u32, enable: bool) {
    with_sounds(|sounds| sounds.enable_group(group, enable));
}

/// `Audio_PauseGroupImpl`: add or take away one pause of a mix group.
#[cfg(native_stubs)]
pub(crate) fn pause_sound_group(group: u32, pause: bool) {
    with_sounds(|sounds| sounds.pause_group(group, pause));
}

/// `Audio_StopGroupImpl`: stop the voices of a mix group, at once when
/// `hard` and otherwise with their events' fade-out.
#[cfg(native_stubs)]
pub(crate) fn stop_sound_group(group: u32, hard: bool) {
    with_sounds(|sounds| sounds.stop_group(group, hard));
}

#[cfg(native_stubs)]
pub(crate) fn stop_object_sound(owner: u64, handle: Option<u32>) {
    let Ok(mut readers) = READERS.lock() else {
        return;
    };
    let Some(reader) = readers.active.as_mut() else {
        return;
    };
    if has_audio(reader, owner) {
        advance_sound_clock(reader);
        if reader.dynamic.get(&owner).is_some_and(|d| !d.audio_active) {
            reader.sounds.stop_inactive(owner, handle);
        } else if let Some(handle) = handle {
            if !reader.sounds.stop(owner, handle) {
                stop_script_sound(reader, handle);
            }
        } else {
            reader.sounds.stop_all(owner);
        }
    }
}

/// The managed call submits at most nine values to VisualState. The
/// receiving scene can ignore a short payload without rejecting the call.
#[cfg(native_stubs)]
pub(crate) fn set_visual_override(owner: u64, kind: u32, values: Option<Option<Vec<f32>>>) -> i8 {
    let kind = kind as u16;
    if matches!(kind, 0 | 1) {
        meteor_trace::shadow(owner, u32::from(kind));
    }
    let timestamp = (kind == 1).then(crate::game_time::effect_seconds);
    let jet_time = (kind == 9).then(crate::game_time::shader_seconds);
    let Ok(mut readers) = READERS.lock() else {
        return 0;
    };
    let Some(reader) = readers.active.as_mut() else {
        return 0;
    };
    let Some(values) = values else {
        *reader
            .unimplemented
            .entry("World_ObjectSetVisualOverride")
            .or_default() += 1;
        return 0;
    };
    if values.as_ref().is_some_and(|v| v.len() > 9) || !reader.world.has_visual_state(owner) {
        return 0;
    }
    use oh_world::native_objects::appearance::{
        switchable_fixup, FROSTED_GLASS, METEOR_SHADOW, TAN_FIXUP,
    };
    if let Some(timestamp) = timestamp {
        if let Some(fields) = values.as_deref().and_then(|v| v.get(..6)) {
            let mut shadow = Vec::with_capacity(7);
            shadow.push(timestamp);
            shadow.extend_from_slice(fields);
            reader
                .world
                .set_visual_fixup(owner, METEOR_SHADOW, shadow, false);
        }
        return 1;
    }
    if let Some(now) = jet_time {
        if let Some(&[rate, duration]) = values.as_deref() {
            reader.world.set_jet_rate(owner, rate, duration, now);
        }
        return 1;
    }
    if let Some(property) = switchable_fixup(kind) {
        return reader
            .world
            .set_visual_fixup(owner, property, Vec::new(), false) as i8;
    }
    match (kind, &values) {
        (0, _) => return reader.world.reset_visual_overrides(owner) as i8,
        (7 | 10, Some(values)) if values.len() == 9 => {
            reader
                .world
                .set_visual_fixup(owner, TAN_FIXUP, values.clone(), kind == 10);
            return 1;
        }
        // The scene ignores a tan fixup without nine values.
        (7 | 10, _) => return 1,
        // Frosted glass is replaced only when no values are given.
        (8, values) => {
            if values.as_ref().map_or(true, Vec::is_empty) {
                reader
                    .world
                    .set_visual_fixup(owner, FROSTED_GLASS, Vec::new(), false);
            }
            return 1;
        }
        _ => {}
    }
    *reader
        .unimplemented
        .entry("World_ObjectSetVisualOverride")
        .or_default() += 1;
    1
}

#[cfg(any(native_stubs, test))]
pub(crate) fn light_dimmer(owner: u64) -> f32 {
    let Ok(mut readers) = READERS.lock() else {
        return 0.0;
    };
    let Some(reader) = readers.active.as_mut() else {
        return 0.0;
    };
    count_unknown_light(reader, "World_LightGetDimmerImpl", owner, String::new);
    reader.world.light_dimmer(owner)
}

/// A created object whose creation path does not establish its component
/// list may or may not have Lighting. Count the call and, under
/// `OPENHOOD_QUERY_TRACE`, write a `LIGHT_FAIL` line. The caller still
/// answers from the entity's own state.
#[cfg(any(native_stubs, test))]
fn count_unknown_light(
    reader: &mut Reader,
    entry: &'static str,
    owner: u64,
    detail: impl FnOnce() -> String,
) {
    if !reader
        .dynamic
        .get(&owner)
        .is_some_and(|d| !d.lighting_known)
    {
        return;
    }
    if std::env::var_os("OPENHOOD_QUERY_TRACE").is_some() {
        eprintln!("{}", light_refusal_line(entry, owner, &detail()));
    }
    *reader.unimplemented.entry(entry).or_default() += 1;
}

#[cfg(any(native_stubs, test))]
fn light_refusal_line(entry: &str, owner: u64, detail: &str) -> String {
    format!("LIGHT_FAIL entry={entry} check=created_components object={owner:016X}{detail}")
}

#[cfg(any(native_stubs, test))]
pub(crate) fn set_light_dimmer(owner: u64, value: f32) {
    let Ok(mut readers) = READERS.lock() else {
        return;
    };
    let Some(reader) = readers.active.as_mut() else {
        return;
    };
    count_unknown_light(reader, "World_LightSetDimmerImpl", owner, || {
        format!(" value={value:?}")
    });
    reader.world.set_light_dimmer(owner, value);
}

#[cfg(native_stubs)]
pub(crate) fn set_light_color(owner: u64, red: f32, green: f32, blue: f32) {
    let Ok(mut readers) = READERS.lock() else {
        return;
    };
    let Some(reader) = readers.active.as_mut() else {
        return;
    };
    count_unknown_light(reader, "World_LightSetColorImpl", owner, || {
        format!(" color={:?}", [red, green, blue])
    });
    reader.world.set_light_color(owner, [red, green, blue]);
}

/// The object group supplies the lot even for a staircase at its edge.
/// Only a missing lot interface permits the world position fallback.
#[cfg(native_stubs)]
pub(crate) fn is_stair_object(guid: u64) -> bool {
    let Ok(readers) = READERS.lock() else {
        return false;
    };
    let Some(reader) = readers.active.as_ref() else {
        return false;
    };
    let Some(routing) = reader.routing.as_ref() else {
        return false;
    };
    let Some(object) = reader
        .world
        .handle_for_guid(guid)
        .and_then(|h| reader.world.get(h))
    else {
        return false;
    };
    let group = reader
        .lot_ids
        .contains(&object.group)
        .then_some(object.group);
    routing.is_stair(guid, group, || {
        let position = reader.world.transform_pose(guid)?.position;
        manager_for_position(
            reader.global_object_group,
            &reader.lot_ids,
            Some(routing),
            0,
            position,
        )
    })
}

/// The lot lookup precedes every read of the native stair manager or staircase GUID.
#[cfg(any(native_stubs, test))]
pub(crate) fn change_stair_state(lot: u64, stair: u64, enabled: i8) {
    let Ok(mut readers) = READERS.lock() else {
        return;
    };
    let Some(reader) = readers.active.as_mut() else {
        return;
    };
    if lot == 0 || (lot != reader.global_object_group && !reader.lot_ids.contains(&lot)) {
        return;
    }
    #[cfg(native_stubs)]
    match tool_edit::structure::stair_state::change(reader, lot, stair, enabled != 0) {
        Ok(()) => return,
        Err(error) => eprintln!(
            "World_ChangeStairStateImpl: {error:#}, lot {lot:016X} stair {stair:016X} state {enabled}"
        ),
    }
    #[cfg(not(native_stubs))]
    let _ = (stair, enabled);
    let count = reader
        .unimplemented
        .entry("World_ChangeStairStateImpl")
        .or_default();
    *count = count.saturating_add(1);
}

/// Outer None means an unknown child. An unparented object returns Some(None).
#[cfg(any(native_stubs, test))]
pub(super) fn parent_attachment(
    guid: u64,
) -> Option<Option<oh_world::native_objects::NativeParent>> {
    with_object(guid, |object| object.transform.and_then(|t| t.parent))
}

/// Returns the immediate Transform parent's GUID, including before a script proxy is published.
#[cfg(any(native_stubs, test))]
pub(crate) fn parent_id(guid: u64) -> u64 {
    parent_attachment(guid)
        .flatten()
        .map_or(0, |parent| parent.guid)
}

/// Detaches a slot child while preserving its world transform.
#[cfg(any(native_stubs, test))]
pub(crate) fn detach_from_parent(guid: u64) -> u8 {
    let Ok(mut readers) = READERS.lock() else {
        return 0;
    };
    let Some(reader) = readers.active.as_mut() else {
        return 0;
    };
    if let Some(changed) = slot_links::detach(reader, guid) {
        return u8::from(changed);
    }
    if std::env::var_os("OPENHOOD_QUERY_TRACE").is_some() {
        let parent = reader
            .world
            .handle_for_guid(guid)
            .and_then(|h| reader.world.get(h)?.transform?.parent);
        eprintln!(
            "SLOTS_FAIL entry=Slots_DetachFromParentImpl child={guid:016X} dynamic={} parent={parent:?}",
            reader.dynamic.contains_key(&guid)
        );
    }
    let count = reader
        .unimplemented
        .entry("Slots_DetachFromParentImpl")
        .or_default();
    *count = count.saturating_add(1);
    0
}

#[cfg(native_stubs)]
pub(crate) fn rail_pose(owner: u64, start: i32, end: i32) -> Option<[[f32; 3]; 2]> {
    let mut readers = READERS.lock().ok()?;
    let reader = readers.active.as_mut()?;
    reader
        .world
        .set_rail_indices(owner, [start as u8, end as u8]);
    reader.routing.as_ref()?.rails.start(start, end)
}

#[cfg(native_stubs)]
pub(crate) fn add_stair_portals(guid: u64) -> i8 {
    refresh_slot_portals(guid, 3)
}

/// `RouteManager_AddPortal` finds the lot under the start and converts both
/// ends to lot coordinates. A matching portal for this owner, as on a saved
/// lot at load time, returns no handle. A new portal gets a non-zero handle.
#[cfg(native_stubs)]
pub(crate) fn add_portal(
    owner: u64,
    start: [f32; 3],
    end: [f32; 3],
    cost: f32,
    tag: u32,
    flags: i32,
    permissions: u64,
) -> u32 {
    let package = crate::save_resource_scope::active_package().ok().flatten();
    let Ok(mut readers) = READERS.lock() else {
        return 0;
    };
    let Some(reader) = readers.active.as_mut() else {
        return 0;
    };
    let Some(lot) = manager_for_position(
        reader.global_object_group,
        &reader.lot_ids,
        reader.routing.as_ref(),
        0,
        start,
    ) else {
        return 0;
    };
    if lot == reader.global_object_group {
        return 0;
    }
    let added = package.as_deref().and_then(|package| {
        let from = crate::save_handles::portal_endpoint_on_lot(package, lot, start).ok()?;
        let to = crate::save_handles::portal_endpoint_on_lot(package, lot, end).ok()?;
        let portal = oh_formats::lot_routing::PortalCost {
            owner,
            cost,
            start: from,
            end: to,
        };
        Some(
            reader
                .routing
                .as_mut()?
                .add_portal(lot, portal)
                .then_some(portal),
        )
    });
    match added {
        Some(Some(portal)) => reader
            .portal_edits
            .add(lot, portal, tag, flags, permissions),
        Some(None) => 0,
        None => {
            *reader
                .unimplemented
                .entry("RouteManager_AddPortal")
                .or_default() += 1;
            0
        }
    }
}

/// `RouteManager_DestroyPortalHandle` removes the handle and releases its
/// reference. The lot retains the portal.
#[cfg(native_stubs)]
pub(crate) fn destroy_portal_handle(handle: u32) {
    if let Ok(mut readers) = READERS.lock() {
        if let Some(reader) = readers.active.as_mut() {
            reader.portal_edits.destroy_handle(handle);
        }
    }
}

/// `RouteManager_AddPortalLocationVariation` resolves the handle, converts
/// all four points to coordinates of the lot under the first point and
/// adds the variation to the portal.
#[cfg(native_stubs)]
pub(crate) fn add_portal_location_variation(
    handle: u32,
    points: [[f32; 3]; 4],
    availability: u64,
) -> i8 {
    let package = crate::save_resource_scope::active_package().ok().flatten();
    let Ok(mut readers) = READERS.lock() else {
        return 0;
    };
    let Some(reader) = readers.active.as_mut() else {
        return 0;
    };
    let Some(handle_lot) = reader.portal_edits.handle_lot(handle) else {
        return 0;
    };
    let Some(lot) = manager_for_position(
        reader.global_object_group,
        &reader.lot_ids,
        reader.routing.as_ref(),
        0,
        points[0],
    ) else {
        return 0;
    };
    if lot != handle_lot {
        return 0;
    }
    let endpoints = package.as_deref().and_then(|package| {
        let mut endpoints = [oh_formats::lot_routing::PortalEndpoint::default(); 4];
        for (endpoint, point) in endpoints.iter_mut().zip(points) {
            *endpoint = crate::save_handles::portal_endpoint_on_lot(package, lot, point).ok()?;
        }
        Some(endpoints)
    });
    let Some(endpoints) = endpoints else {
        *reader
            .unimplemented
            .entry("RouteManager_AddPortalLocationVariation")
            .or_default() += 1;
        return 0;
    };
    i8::from(
        reader
            .portal_edits
            .add_variant(handle, endpoints, availability),
    )
}

#[cfg(native_stubs)]
pub(crate) fn remove_portals(guid: u64) -> i8 {
    let Ok(mut readers) = READERS.lock() else {
        return 0;
    };
    let Some(reader) = readers.active.as_mut() else {
        return 0;
    };
    if reader.world.handle_for_guid(guid).is_none() {
        return 0;
    }
    if reader.routing.is_none() {
        *reader
            .unimplemented
            .entry("RouteManager_RemovePortals")
            .or_default() += 1;
        return 0;
    }
    i8::from(drop_portals(reader, guid))
}

/// Takes all portals of the object out of the lot where it stands.
#[cfg(native_stubs)]
fn drop_portals(reader: &mut Reader, guid: u64) -> bool {
    let object = reader.world.handle_for_guid(guid);
    let Some(object) = object.and_then(|handle| reader.world.get(handle)) else {
        return false;
    };
    let lot = reader
        .locations
        .get(&guid)
        .map_or(object.group, |location| location.lot);
    let routing = reader.routing.as_mut();
    let removed = routing.is_some_and(|routing| routing.remove_portals(lot, guid));
    if removed {
        reader.portal_edits.remove(lot, guid);
    }
    removed
}

/// `RouteManager_SetOceanPortalOwner` stores the GUID in the world route
/// manager without validating it. The call always succeeds.
#[cfg(native_stubs)]
pub(crate) fn set_ocean_portal_owner(guid: u64) -> i8 {
    if let Ok(mut readers) = READERS.lock() {
        if let Some(reader) = readers.active.as_mut() {
            reader.ocean_portal_owner = Some(guid);
        }
    }
    1
}

/// `RouteManager_SetPortalLockStatus` updates the lot's routing record.
/// Lookup rejects 0, all ones and the global object manager. Without a
/// routing record the result is `false`.
#[cfg(native_stubs)]
pub(crate) fn set_portal_lock_status(lot: u64, locked: i8) -> i8 {
    let Ok(mut readers) = READERS.lock() else {
        return 0;
    };
    let Some(reader) = readers.active.as_mut() else {
        return 0;
    };
    if lot == 0 || lot == u64::MAX || lot == reader.global_object_group {
        return 0;
    }
    if let Some(routing) = reader.routing.as_mut() {
        return i8::from(routing.set_portal_lock(lot, locked != 0));
    }
    *reader
        .unimplemented
        .entry("RouteManager_SetPortalLockStatus")
        .or_default() += 1;
    0
}

#[cfg(native_stubs)]
pub(crate) fn set_portal_permissions(guid: u64, flags: u32) -> i8 {
    let Ok(mut readers) = READERS.lock() else {
        return 0;
    };
    let Some(reader) = readers.active.as_mut() else {
        return 0;
    };
    let Some(object) = reader
        .world
        .handle_for_guid(guid)
        .and_then(|handle| reader.world.get(handle))
    else {
        return 0;
    };
    let lot = object.group;
    let Some(routing) = reader.routing.as_ref() else {
        return 0;
    };
    if routing.portals_for_owner(lot, guid).next().is_none() {
        return 0;
    }
    reader.portal_edits.set_permissions(lot, guid, flags);
    1
}

#[cfg(native_stubs)]
pub(crate) fn set_portal_cost(guid: u64, cost: f32) -> i8 {
    let Ok(mut readers) = READERS.lock() else {
        return 0;
    };
    let Some(reader) = readers.active.as_mut() else {
        return 0;
    };
    let Some(object) = reader
        .world
        .handle_for_guid(guid)
        .and_then(|handle| reader.world.get(handle))
    else {
        return 0;
    };
    let lot = object.group;
    if let Some(routing) = reader.routing.as_mut() {
        let changed = routing.set_portal_cost(lot, guid, cost);
        if changed {
            reader.portal_edits.set_cost(lot, guid, cost);
        }
        return i8::from(changed);
    }
    *reader
        .unimplemented
        .entry("RouteManager_SetPortalCost")
        .or_default() += 1;
    0
}

#[cfg(any(native_stubs, test))]
pub(crate) fn change_footprint_lock(
    guid: u64,
    change: oh_world::native_objects::FootprintLockChange<'_>,
) {
    use oh_world::native_objects::FootprintLockChange::*;
    let Ok(mut readers) = READERS.lock() else {
        return;
    };
    let Some(reader) = readers.active.as_mut() else {
        return;
    };
    #[cfg(native_stubs)]
    let had_lock = reader.world.has_footprint_lock(guid);
    if !reader.world.change_footprint_lock(guid, change) {
        return;
    }
    #[cfg(native_stubs)]
    if footprints::bind_lock(reader, guid, !had_lock) {
        return;
    }
    #[cfg(not(native_stubs))]
    if reader.dynamic.contains_key(&guid) {
        return;
    }
    let entry = match change {
        Set(..) => "RouteManager_FootprintSetLockKeys",
        Add(..) => "RouteManager_FootprintAddLockKey",
        Remove(..) => "RouteManager_FootprintRemoveLockKey",
        Clear => "RouteManager_FootprintClearLockKeys",
    };
    let count = reader.unimplemented.entry(entry).or_default();
    *count = count.saturating_add(1);
}

#[cfg(native_stubs)]
pub(super) fn set_footprint_lock_keys(owner: u64, selector: u32, keys: &[u64]) {
    use oh_world::native_objects::FootprintLockChange::Set;
    change_footprint_lock(owner, Set(selector, keys));
}

#[cfg(any(native_stubs, test))]
pub(crate) fn footprint_has_lock_key(guid: u64, kind: u32, key: u64) -> i8 {
    let Ok(readers) = READERS.lock() else {
        return 0;
    };
    let Some(reader) = readers.active.as_ref() else {
        return 0;
    };
    i8::from(reader.world.footprint_has_lock_key(guid, kind, key))
}

#[cfg(native_stubs)]
pub(crate) use sacs::release::stop_all_animation;

/// Location flags of the running world: `0x409` is the enclosure, `0x10` asks
/// for a new angle. A record leaves them out, and a loader ignores them.
pub(crate) const RUNNING_LOCATION: u32 = 0x419;
/// Set for an object whose floor opening is turned off.
const NO_FLOOR_CUTOUT: u32 = 0x800;

/// Whether an object stands with the angle its Footprint component holds.
/// `0x80` says that the component keeps one; after a turn in place `0x10`
/// asks for a new one, which the game then works out from the pose.
#[cfg(native_stubs)]
pub(crate) fn keeps_angle(location: NativeLocation) -> bool {
    location.flags & 0x90 == 0x80
}

/// What a Location keeps when it leaves its lot for the world outside.
#[cfg_attr(not(native_stubs), allow(dead_code))]
pub(crate) fn clear_lot_place(location: &mut NativeLocation) {
    location.flags &= !0x3080;
    location.x = 0.;
    location.z = 0.;
    location.level = i32::MAX;
}

/// Whether the Location is empty: its object is on no lot and says so.
pub(crate) fn unplaced_location(location: NativeLocation) -> bool {
    // The loader may set bit 1. Setting a direction adds bit 4 without
    // assigning a lot, floor or room. Bit 2 says nothing about the place.
    matches!(
        location.flags & !(RUNNING_LOCATION | NO_FLOOR_CUTOUT),
        0 | 2 | 4 | 6
    ) && location.x == 0.0
        && location.z == 0.0
        && location.level == i32::MAX
}

/// Updates the room-marker seed map using the owner's resolved location.
#[cfg(native_stubs)]
pub(crate) fn set_room_marker_seed(guid: u64, kind: u32) {
    update_room_marker(guid, kind, true);
}

/// Removes the room-marker seed even if the source has moved or detached.
#[cfg(native_stubs)]
pub(crate) fn clear_room_marker_seed(guid: u64, kind: u32) {
    update_room_marker(guid, kind, false);
}

#[cfg(native_stubs)]
fn update_room_marker(guid: u64, kind: u32, set: bool) {
    let Ok(mut readers) = READERS.lock() else {
        return;
    };
    let Some(reader) = readers.active.as_mut() else {
        return;
    };
    if crate::room_markers::MODELLED_KINDS.contains(&kind) {
        world_weather::marker(reader, guid, kind, set);
    } else if reader.world.handle_for_guid(guid).is_some() {
        let entry = if set {
            "World_SetRoomMarkerSeed"
        } else {
            "World_ClearRoomMarkerSeed"
        };
        record_unimplemented_in(reader, entry);
    }
}

#[cfg(native_stubs)]
pub(crate) type PlacementState = ([u64; 4], Option<([u64; 5], u64)>);

#[cfg_attr(not(native_stubs), allow(dead_code))]
impl Reader {
    /// Steps the query revision for a change of `guid` and of what hangs
    /// from it. A change that concerns anything else steps the bare counter.
    fn touch(&mut self, guid: u64) {
        self.query_revision = self.query_revision.wrapping_add(1);
        self.query_changes.note(self.query_revision, Some(guid));
    }

    /// Steps the query revision for a change no range or sight record and
    /// no lot list depends on. A list depends on the manager an object joined,
    /// its place there and, for a global object, the lot and room it stands in.
    fn touch_none(&mut self) {
        self.query_revision = self.query_revision.wrapping_add(1);
        self.query_changes.note(self.query_revision, None);
    }

    /// World and reader revisions.
    #[cfg(native_stubs)]
    fn query_key(&self) -> (u64, u64) {
        (self.world.revision(), self.query_revision)
    }

    /// The objects changed since `key`, the `unsettled` ones and all that
    /// hang from them. `None` when some change did not name its object.
    #[cfg(native_stubs)]
    fn changed_since(&self, key: (u64, u64), unsettled: &HashSet<u64>) -> Option<HashSet<u64>> {
        let mut changed = self.world.changed_since(key.0)?;
        changed.extend(self.query_changes.objects(key.1, self.query_revision)?);
        changed.extend(unsettled);
        let mut pending: Vec<u64> = changed.iter().copied().collect();
        while let Some(owner) = pending.pop() {
            for child in self.world.children(owner) {
                if changed.insert(child.guid) {
                    pending.push(child.guid);
                }
            }
        }
        Some(changed)
    }
}

impl Reader {
    /// The mounted save, and everything the areas and slots of its placed
    /// objects are derived from: the object registry, the reader's own
    /// tables, their resources and the routing shapes. Equal values mean
    /// equal answers.
    #[cfg(native_stubs)]
    pub(crate) fn placement_state(&self) -> (u32, PlacementState) {
        let routing = self.routing.as_ref();
        let state = (
            [
                self.world.revision(),
                self.query_revision,
                self.locations.revision(),
                crate::save_resource_scope::revision(),
            ],
            routing.map(|routing| (routing.shape_revisions(), routing.reach_revision())),
        );
        (self.handle, state)
    }

    /// The resources read so far, empty again after an edit of the world.
    #[cfg(native_stubs)]
    pub(crate) fn resources(&self) -> &placement::Resources {
        self.resources.refresh();
        &self.resources
    }

    /// A saved placement may establish the lot and level before its room is known.
    fn own_location_fields(
        &self,
        object: &NativeObjectState,
        location: NativeLocation,
    ) -> Option<SavedPlacedLocation> {
        let guid = object.guid;
        if let Some(placed) = self.locations.get(&guid) {
            return Some(SavedPlacedLocation { ..*placed });
        }
        let outside = SavedPlacedLocation::outside(location.level);
        #[cfg(any(native_stubs, test))]
        if let Some(dynamic) = self.dynamic.get(&guid) {
            // An item out of the world takes the lot of its manager.
            #[cfg(native_stubs)]
            let lot = dynamic
                .manager
                .filter(|manager| unplaced_location(location) && self.lot_ids.contains(manager))
                .unwrap_or(0);
            #[cfg(not(native_stubs))]
            let (lot, _) = (0, dynamic);
            return Some(SavedPlacedLocation { lot, ..outside });
        }
        if unplaced_location(location) {
            #[cfg(native_stubs)]
            let lot = self
                .joined_managers
                .get(&guid)
                .filter(|&&(manager, _)| manager != self.global_object_group)
                .map_or(0, |&(lot, _)| lot);
            #[cfg(not(native_stubs))]
            let lot = 0;
            return Some(SavedPlacedLocation { lot, ..outside });
        }
        // Without Transform, the placement update cannot assign a lot or room.
        object.transform.is_none().then_some(outside)
    }

    fn location_fields(
        &self,
        object: &NativeObjectState,
        location: NativeLocation,
    ) -> Option<SavedPlacedLocation> {
        let root = location_root(self, object)?;
        let Some(root_location) = root.location.filter(|_| root.guid != object.guid) else {
            return self.own_location_fields(object, location);
        };
        let mut fields = self.own_location_fields(root, root_location)?;
        #[cfg(native_stubs)]
        if slot_links::beside::entry(self, object.guid, fields.lot)
            == Some(slot_links::beside::Beside::NoLot)
        {
            return Some(SavedPlacedLocation::outside(i32::MAX));
        }
        if fields.lot == 0 {
            // Leaving a lot resets the child's level. When both lot IDs
            // are already zero the child keeps its own level.
            fields.level = match self.locations.get(&object.guid) {
                Some(previous) if previous.lot != 0 => i32::MAX,
                Some(previous) => previous.level,
                None => location.level,
            };
        } else if fields.level == i32::MAX {
            fields.level = 0;
        }
        Some(fields)
    }

    /// Resolve the current location without re-entering the reader lock.
    pub(crate) fn resolved_location(
        &self,
        guid: u64,
        location: NativeLocation,
    ) -> Option<(u64, i32, i32)> {
        let object = self.world.get(self.world.handle_for_guid(guid)?)?;
        let placed = self.location_fields(object, location)?;
        Some((placed.lot, placed.level, i32::from(placed.room?)))
    }
}

#[cfg(native_stubs)]
fn location_field<T>(
    guid: u64,
    entry: &'static str,
    read: impl FnOnce(SavedPlacedLocation) -> Option<T>,
) -> Option<T> {
    let mut readers = READERS.lock().ok()?;
    let reader = readers.active.as_mut()?;
    let object = reader.world.get(reader.world.handle_for_guid(guid)?)?;
    let fields = reader.location_fields(object, object.location?);
    fields.and_then(read).or_else(|| {
        record_unimplemented_in(reader, entry);
        None
    })
}

#[cfg(native_stubs)]
pub(crate) fn object_lot_id(guid: u64) -> u64 {
    location_field(guid, "Objects_GetLotId", |p| Some(p.lot)).unwrap_or(0)
}

#[cfg(native_stubs)]
pub(crate) fn object_level(guid: u64) -> i32 {
    location_field(guid, "Objects_GetLevel", |p| Some(p.level)).unwrap_or(i32::MAX)
}

#[cfg(native_stubs)]
pub(crate) fn object_room_id(guid: u64) -> i32 {
    location_field(guid, "Objects_GetRoomId", |p| p.room.map(i32::from)).unwrap_or(-1)
}

/// Returns the verified saved lot, level and room in the native output format.
pub(crate) fn object_location(guid: u64) -> Option<(u64, i32, i32)> {
    let mut readers = READERS.lock().ok()?;
    let reader = readers.active.as_mut()?;
    let object = reader.world.get(reader.world.handle_for_guid(guid)?)?;
    let location = object.location?;
    if let Some(resolved) = reader.resolved_location(guid, location) {
        return Some(resolved);
    }
    {
        use std::io::Write;
        let parent = object.transform.and_then(|transform| transform.parent);
        let _ = writeln!(
            std::io::stdout().lock(),
            "BOOT_STAGE\tObjects_GetLocation for {guid:016X} unresolved: {location:?}, placed {:?}, parent {parent:?}",
            reader.locations.get(&guid)
        );
    }
    let count = reader
        .unimplemented
        .entry("Objects_GetLocation")
        .or_default();
    *count = count.saturating_add(1);
    None
}

/// Both spatial transitions reach the same catalog-selected wall or floor cutout service.
#[cfg(native_stubs)]
pub(crate) fn spatial_cutout_transition(guid: u64, entry: &'static str) {
    rooms::changes::spatial(guid, entry);
}

/// Writes the physical world transform and checks the separate Location update.
#[cfg(native_stubs)]
pub(crate) fn set_object_position(guid: u64, position: [f32; 3]) {
    let Ok(mut readers) = READERS.lock() else {
        return;
    };
    let Some(reader) = readers.active.as_mut() else {
        return;
    };
    let Some(handle) = reader.world.handle_for_guid(guid) else {
        return;
    };
    if motion::set_position(reader, guid, handle, position).is_none() {
        record_unimplemented_in(reader, "Objects_SetPosition");
    }
}

/// The quaternion `Objects_SetRotation` builds: half the angle in single
/// precision, then its sine and cosine rounded to single precision.
#[cfg(any(native_stubs, test))]
fn y_rotation(angle: f32) -> [f32; 4] {
    let half = angle / 2.;
    let sin = f64::from(half).sin() as f32;
    let cos = f64::from(half).cos() as f32;
    [0. * sin, sin, 0. * sin, cos]
}

#[cfg(native_stubs)]
fn record_unimplemented_in(reader: &mut Reader, entry: &'static str) {
    let count = reader.unimplemented.entry(entry).or_default();
    *count = count.saturating_add(1);
}

/// Walk only located children, in depth-first attachment order. The root's
/// own transfer (if any) was already prepared by the caller.
#[cfg(any(native_stubs, test))]
fn manager_joiners(
    guid: u64,
    children: impl Fn(u64, &mut Vec<u64>),
    joins: impl Fn(u64) -> Option<bool>,
) -> Option<Vec<u64>> {
    let mut stack = Vec::new();
    children(guid, &mut stack);
    stack.reverse();
    let mut joining = Vec::new();
    let mut seen = std::collections::HashSet::new();
    while let Some(child) = stack.pop() {
        if child == guid || !seen.insert(child) {
            return None;
        }
        if joins(child)? {
            joining.push(child);
        }
        let start = stack.len();
        children(child, &mut stack);
        stack[start..].reverse();
    }
    Some(joining)
}

/// Resolves the native position of a saved object.
#[cfg(native_stubs)]
pub(crate) fn object_position(guid: u64) -> [f32; 3] {
    let position = (|| {
        let readers = READERS.read().ok()?;
        let reader = readers.active.as_ref()?;
        if let Some(dynamic) = reader.dynamic.get(&guid) {
            return Some(Some(if dynamic.has_transform {
                reader
                    .world
                    .transform_pose(guid)
                    .map_or(DETACHED_POSITION, |pose| pose.position)
            } else {
                [0.; 3]
            }));
        }
        let world = &reader.world;
        let object = world.get(world.handle_for_guid(guid)?)?;
        if object.transform.is_none() {
            return Some(Some([0.0; 3]));
        }
        Some(world.transform_pose(guid).map(|pose| pose.position))
    })();
    match position {
        None => [0.0; 3],
        Some(Some(position)) => position,
        Some(None) => {
            record_unimplemented("Objects_GetPosition");
            [0.0; 3]
        }
    }
}

/// Transform pose of a saved or created object for the transform queries.
///
/// `Ok(None)` is an absent object or one without Transform, for which the
/// original returns its defaults. `Err` is a pose OpenHood cannot resolve.
#[cfg(native_stubs)]
pub(crate) fn queried_pose(
    guid: u64,
) -> Result<Option<oh_world::native_objects::NativeWorldPose>, ()> {
    let Ok(readers) = READERS.lock() else {
        return Ok(None);
    };
    let Some(reader) = readers.active.as_ref() else {
        return Ok(None);
    };
    display_pose(reader, guid)
}

/// The shown pose, which follows animated joints, with the results of
/// [`queried_pose`].
#[cfg(native_stubs)]
fn queried_pose_in(
    reader: &Reader,
    guid: u64,
) -> Result<Option<oh_world::native_objects::NativeWorldPose>, ()> {
    pose_in(reader, guid, NativeObjects::world_pose)
}

#[cfg(native_stubs)]
fn pose_in(
    reader: &Reader,
    guid: u64,
    pose: impl Fn(&NativeObjects, u64) -> Option<oh_world::native_objects::NativeWorldPose>,
) -> Result<Option<oh_world::native_objects::NativeWorldPose>, ()> {
    let world = &reader.world;
    let has_transform = match reader.dynamic.get(&guid) {
        Some(dynamic) => dynamic.has_transform,
        None => match world
            .handle_for_guid(guid)
            .and_then(|handle| world.get(handle))
        {
            Some(object) => object.transform.is_some(),
            None => return Ok(None),
        },
    };
    if !has_transform {
        return Ok(None);
    }
    pose(world, guid).map(Some).ok_or(())
}

/// The mounted world has no live lot-to-houseboat bindings. Only such a
/// binding can give a flagged Location an extra display frame. Neither the
/// saved lot type nor the flag alone changes the resolved world pose.
/// Like the plain query it reads the Transform, not an animated joint.
#[cfg(native_stubs)]
pub(crate) fn display_pose(
    reader: &Reader,
    guid: u64,
) -> Result<Option<oh_world::native_objects::NativeWorldPose>, ()> {
    pose_in(reader, guid, NativeObjects::transform_pose)
}

/// Translation of the display transform, including the object's parent slot.
#[cfg(native_stubs)]
pub(crate) fn object_display_position(guid: u64) -> [f32; 3] {
    let Ok(mut readers) = READERS.lock() else {
        return [0.; 3];
    };
    let Some(reader) = readers.active.as_mut() else {
        return [0.; 3];
    };
    match display_pose(reader, guid) {
        Ok(Some(pose)) => pose.position,
        Ok(None) => [0.; 3],
        Err(()) => {
            record_unimplemented_in(reader, "Objects_GetDisplayPosition");
            [0.; 3]
        }
    }
}

/// Returns the Location height above the floor, recomputed from the world position.
///
/// An attached object off the lot takes its root's height. Without a lot the
/// height stays zero, as for an object the placement service never updated.
#[cfg(native_stubs)]
pub(crate) fn object_height_above_floor(guid: u64) -> f32 {
    let measure = || -> Result<f32, String> {
        let mut current = guid;
        for _ in 0..64 {
            let Some(pose) = queried_pose(current).map_err(|()| "no_pose")? else {
                return Ok(0.0);
            };
            if let Some((package, lot)) = saved_frame_lot(pose.position)? {
                return crate::save_handles::height_above_floor_on_lot(
                    &package,
                    lot,
                    pose.position,
                )
                .map_err(|error| format!("lot_query lot={lot:016X} error=\"{error:#}\""));
            }
            let parent = with_object(current, |object| {
                object.transform.and_then(|transform| transform.parent)
            });
            match parent.ok_or("no_object")? {
                Some(parent) => current = parent.guid,
                None => return Ok(0.0),
            }
        }
        Err("parent_chain".into())
    };
    measure().unwrap_or_else(|check| {
        refuse_place("Objects_GetHeightAboveFloor", guid, &check);
        0.0
    })
}

/// Counts a refused answer about where an object stands. Under
/// `OPENHOOD_QUERY_TRACE` it names the object, its position and the check.
#[cfg(native_stubs)]
fn refuse_place(entry: &'static str, guid: u64, check: &str) {
    let mut readers = READERS.lock().ok();
    if let Some(reader) = readers.as_mut().and_then(|readers| readers.active.as_mut()) {
        refuse_place_in(reader, entry, guid, check);
    }
}

#[cfg(native_stubs)]
fn refuse_place_in(reader: &mut Reader, entry: &'static str, guid: u64, check: &str) {
    if sacs::query_trace() {
        let position = queried_pose_in(reader, guid).ok().flatten();
        let position = position.map(|pose| pose.position);
        eprintln!(
            "PLACE_FAIL entry={entry} object={guid:016X} position={position:?} check={check}"
        );
    }
    record_unimplemented_in(reader, entry);
}

/// Records a drop shadow request; objects without a Model component ignore it.
#[cfg(native_stubs)]
pub(crate) fn enable_drop_shadow(guid: u64, enabled: bool) {
    if let Ok(mut readers) = READERS.lock() {
        if let Some(reader) = readers.active.as_mut() {
            reader.world.set_drop_shadow(guid, enabled);
        }
    }
}

/// Adds or removes an owner's dynamic routing contour.
///
/// The routing service must be running and the owner valid. Adding needs at
/// least three vertices and an owner on a lot unless placement in the world is
/// allowed. Discourage contours also need the owner's Footprint component.
#[cfg(native_stubs)]
pub(crate) fn change_dynamic_footprint(
    owner: u64,
    kind: oh_world::native_objects::DynamicFootprintKind,
    add: Option<(Vec<[f32; 3]>, bool)>,
) -> bool {
    use oh_world::native_objects::DynamicFootprintKind;
    let Ok(mut readers) = READERS.lock() else {
        return false;
    };
    let Some(reader) = readers.active.as_mut() else {
        return false;
    };
    if reader.routing.is_none() {
        return false;
    }
    let Some((vertices, allow_world)) = add else {
        // A private removal reports whether a contour was registered.
        let had = reader.world.remove_dynamic_footprint(owner, kind);
        if let Some(had) = had {
            route_dynamic_footprint(reader, owner, kind, false, had);
        }
        return had.is_some_and(|had| had || kind != DynamicFootprintKind::Private);
    };
    let global = reader.global_object_group;
    let on_lot = |id| {
        let placed = reader.locations.get(&id).map(|placed| placed.lot);
        placed.filter(|&lot| lot != 0 && lot != global)
    };
    let object = reader.world.handle_for_guid(owner);
    let object = object.and_then(|handle| reader.world.get(handle));
    let parent = object.and_then(|object| object.transform?.parent);
    let lot = on_lot(owner).or_else(|| on_lot(parent?.guid));
    let own = object.and_then(|object| object.location);
    let level_offset = own.and_then(|own| contour_level(reader, lot, own, *vertices.first()?));
    let added = (lot.is_some() || allow_world)
        && reader
            .world
            .add_dynamic_footprint(owner, kind, &vertices, level_offset);
    if added {
        route_dynamic_footprint(reader, owner, kind, allow_world, true);
    }
    added
}

/// Takes a changed contour over into the routing tables: the one that keeps
/// others away from its owner, and the private one. `had` tells whether the
/// owner has or had such a contour.
#[cfg(native_stubs)]
fn route_dynamic_footprint(
    reader: &mut Reader,
    owner: u64,
    kind: oh_world::native_objects::DynamicFootprintKind,
    anywhere: bool,
    had: bool,
) {
    use oh_world::native_objects::DynamicFootprintKind;
    if kind == DynamicFootprintKind::Private {
        reader.touch(owner);
        if reader.world.dynamic_footprint(owner, true).is_some() {
            motion::place_private(reader, owner, anywhere);
        } else if let Some(routing) = reader.routing.as_mut() {
            routing.remove_private(owner);
        }
        return;
    }
    let object = reader.world.handle_for_guid(owner);
    let sim = object
        .and_then(|handle| reader.world.get(handle))
        .is_some_and(|object| object.spatial.sim);
    if !sim {
        motion::contour_changed(reader, owner, anywhere, had);
        return;
    }
    reader.touch(owner);
    // Either change shows a hidden footprint again.
    if footprints::is_hidden(reader, owner) {
        footprints::set_registered(reader, owner, true);
    }
    motion::place_contour(reader, owner, anywhere);
}

/// Levels from an owner up to its contour: the original takes the level of
/// the first vertex on the owner's lot, also when that vertex lies beside the
/// lot, and 0 for an owner outside every lot.
#[cfg(native_stubs)]
fn contour_level(
    reader: &Reader,
    lot: Option<u64>,
    own: NativeLocation,
    first: [f32; 3],
) -> Option<i8> {
    let Some(lot) = lot else {
        return Some(0);
    };
    // The lots already read answer for a vertex on the lot.
    let cached = reader.routes.cache.nearest_level(lot, first).flatten();
    let found = match cached {
        Some(found) => found,
        None => {
            let package = crate::save_resource_scope::active_package().ok()??;
            let view = crate::route_search::world_lot::LotView::read(&package, lot)?;
            lot_queries::nearest_level(reader, &package, &view, first).ok()?
        }
    };
    let own = if own.level == i32::MAX { 0 } else { own.level };
    Some(found.wrapping_sub(own) as i8)
}

/// Returns the world forward axis; `(0, 0, 1)` without an object or Transform.
#[cfg(native_stubs)]
pub(crate) fn object_forward(guid: u64) -> [f32; 3] {
    match queried_pose(guid) {
        Ok(pose) => pose.map_or([0.0, 0.0, 1.0], |pose| pose.z_axis()),
        Err(()) => {
            record_unimplemented("Objects_GetForward");
            [0.0, 0.0, 1.0]
        }
    }
}

/// Returns the world matrix rows right, up, forward and position, or identity.
#[cfg(native_stubs)]
pub(crate) fn object_transform(guid: u64) -> [u8; 64] {
    let rows = match queried_pose(guid) {
        Ok(pose) => pose.map(transform_rows),
        Err(()) => {
            record_unimplemented("Objects_GetTransform");
            None
        }
    }
    .unwrap_or([
        [1.0, 0.0, 0.0, 0.0],
        [0.0, 1.0, 0.0, 0.0],
        [0.0, 0.0, 1.0, 0.0],
        [0.0, 0.0, 0.0, 1.0],
    ]);
    let mut bytes = [0; 64];
    for (value, bytes) in rows.into_iter().flatten().zip(bytes.chunks_exact_mut(4)) {
        bytes.copy_from_slice(&value.to_le_bytes());
    }
    bytes
}

/// Native row-vector layout: axes with `w = 0`, then the position with `w = 1`.
#[cfg(any(native_stubs, test))]
fn transform_rows(pose: oh_world::native_objects::NativeWorldPose) -> [[f32; 4]; 4] {
    let row = |[x, y, z]: [f32; 3], w| [x, y, z, w];
    [
        row(pose.x_axis(), 0.0),
        row(pose.up, 0.0),
        row(pose.z_axis(), 0.0),
        row(pose.position, 1.0),
    ]
}

pub(crate) fn object_resource_key(guid: u64) -> [u8; 16] {
    let mut bytes = [0; 16];
    if let Some(key) = with_object(guid, |object| object.catalog).flatten() {
        bytes[..4].copy_from_slice(&key.type_id.to_le_bytes());
        bytes[4..8].copy_from_slice(&key.group.to_le_bytes());
        bytes[8..].copy_from_slice(&key.instance.to_le_bytes());
    }
    bytes
}

#[cfg(native_stubs)]
pub(crate) fn thumbnail_source(guid: u64) -> Option<(Option<Tgi>, Option<Tgi>)> {
    with_object(guid, |object| (object.catalog, object.visual))
}

/// Snapshot before calling managed preparation, which can query the lot again.
#[cfg(native_stubs)]
pub(crate) fn thumbnail_lots() -> Option<Vec<u64>> {
    let readers = READERS.lock().ok()?;
    Some(readers.active.as_ref()?.lot_ids.iter().copied().collect())
}

#[cfg(native_stubs)]
pub(crate) mod designer;

#[cfg(native_stubs)]
pub(crate) fn get_task(guid: u64, pre_init: i32) -> *mut c_void {
    if !can_get_proxy(guid, pre_init != 0) {
        // Standalone tasks have no world record. Both regular and pre-init
        // lookups see their proxies as soon as AddObject registers them.
        return crate::tasks::legacy_proxy(guid);
    }
    // The scoped world lock is released before entering managed code.
    PROXY_LOOKUP
        .get()
        .map_or(std::ptr::null_mut(), |lookup| lookup(guid, pre_init))
}

/// The body a Sim's Physics component builds when it joins its group.
#[cfg(native_stubs)]
#[derive(Clone, Copy, Debug, PartialEq)]
enum SavedSpatialShape {
    /// The human capsule, whatever the age.
    Human,
    /// The species box of a non-human Sim.
    Species(oh_formats::species_definitions::SpeciesBox),
}

/// CAS age and species flags of each saved Sim, from the outfit its Sim
/// component names; `None` when that outfit cannot be read. The game loads
/// the outfit before the Sim's body is built and picks the body from it.
#[cfg(native_stubs)]
static SAVED_SIM_FLAGS: Mutex<Option<HashMap<u64, Option<u32>>>> = Mutex::new(None);

/// Where the age and species flags of a Steering component come from.
#[cfg(native_stubs)]
#[derive(Clone, Copy)]
enum SteeringFlags {
    /// Stored in the saved component, or found by the rig.
    Known(u32),
    /// A saved component older than the stored flags, which finds them by
    /// this rig; looked up when first asked, once the table is mounted.
    Rig(Tgi),
    Refused(crate::resources::SteeringRefusal),
}

/// Flags of the Steering components that have any: every saved one and
/// each created Sim-kind one with a rig. The component never reads them
/// from the outfit; one without an entry keeps zero. A clone has no entry:
/// the game copies the component's kind, not its flags.
#[cfg(native_stubs)]
static STEERING_FLAGS: Mutex<BTreeMap<u64, SteeringFlags>> = Mutex::new(BTreeMap::new());

/// Records the CAS flags of the saved Sims of the world being loaded, and
/// drops the Steering flags of the previous world.
#[cfg(native_stubs)]
pub(crate) fn set_saved_sim_flags(flags: HashMap<u64, Option<u32>>) {
    if let Ok(mut saved) = SAVED_SIM_FLAGS.lock() {
        *saved = Some(flags);
    }
    STEERING_FLAGS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clear();
}

/// Records each saved Steering component of the world being loaded with the
/// flags it stores, if any, and the rig of the object's Animation component.
#[cfg(native_stubs)]
pub(crate) fn set_saved_steering_flags(
    components: impl IntoIterator<Item = (u64, Option<u32>, Option<Tgi>)>,
) {
    let components = components.into_iter().map(|(guid, stored, rig)| {
        let flags = match (stored, rig) {
            (Some(flags), _) => SteeringFlags::Known(flags),
            (None, Some(rig)) => SteeringFlags::Rig(rig),
            (None, None) => SteeringFlags::Known(0),
        };
        (guid, flags)
    });
    STEERING_FLAGS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .extend(components);
}

/// A Sim created during play takes its body flags from the outfit it was
/// built with, like a saved Sim; `None` is a Sim without an outfit.
#[cfg(native_stubs)]
pub(crate) fn set_sim_flags(guid: u64, flags: Option<u32>) {
    forget_sim_flags(guid);
    if let Ok(mut saved) = SAVED_SIM_FLAGS.lock() {
        saved.get_or_insert_with(HashMap::new).insert(guid, flags);
    }
}

/// A created Sim-kind Steering component, which reads the row of the
/// Animation component's rig and keeps zero without one. While the table
/// is not mounted the rig is kept and asked again on each request.
#[cfg(native_stubs)]
fn set_steering_flags(
    guid: u64,
    rig: Option<Tgi>,
    rig_flags: impl FnOnce(Tgi) -> Result<u32, crate::resources::SteeringRefusal>,
) {
    use crate::resources::SteeringRefusal;
    let flags = match rig.map(|rig| (rig, rig_flags(rig))) {
        None => SteeringFlags::Known(0),
        Some((_, Ok(flags))) => SteeringFlags::Known(flags),
        Some((rig, Err(SteeringRefusal::SpeciesTable))) => SteeringFlags::Rig(rig),
        Some((_, Err(refusal))) => SteeringFlags::Refused(refusal),
    };
    STEERING_FLAGS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .insert(guid, flags);
}

#[cfg(native_stubs)]
pub(crate) fn forget_sim_flags(guid: u64) {
    STEERING_FLAGS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .remove(&guid);
    if let Ok(mut saved) = SAVED_SIM_FLAGS.lock() {
        if let Some(all) = saved.as_mut() {
            all.remove(&guid);
        }
    }
}

/// The age and species flags of an object's Steering component, read
/// without reacquiring the reader lock.
#[cfg(native_stubs)]
pub(crate) fn steering_flags(guid: u64) -> Result<u32, crate::route_plan::Unsupported> {
    steering_source(guid).map_err(|refusal| {
        if std::env::var_os("OPENHOOD_ROUTE_TRACE").is_some() {
            let reason = refusal.reason();
            eprintln!("ROUTE_FAIL stage=steering reason={reason} guid={guid:016X}");
        }
        crate::route_plan::Unsupported
    })
}

/// [`steering_flags`] with the cause of a refusal and without a trace line.
#[cfg(native_stubs)]
pub(crate) fn steering_source(guid: u64) -> Result<u32, crate::resources::SteeringRefusal> {
    let all = || {
        STEERING_FLAGS
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    };
    let known = all().get(&guid).copied();
    match known {
        None => Ok(0),
        Some(SteeringFlags::Known(flags)) => Ok(flags),
        Some(SteeringFlags::Refused(refusal)) => Err(refusal),
        Some(SteeringFlags::Rig(rig)) => {
            // The first lookup may read the table, so it runs unlocked.
            let flags = crate::resources::rig_steering_flags(rig)?;
            if let Some(entry) = all().get_mut(&guid) {
                *entry = SteeringFlags::Known(flags);
            }
            Ok(flags)
        }
    }
}

/// The age, gender and species of the outfit a Sim component names; 0 without one.
#[cfg(native_stubs)]
fn outfit_sim_flags(guid: u64) -> Result<u32, crate::route_plan::Unsupported> {
    let saved = SAVED_SIM_FLAGS
        .lock()
        .map_err(|_| crate::route_plan::Unsupported)?;
    Ok(saved
        .as_ref()
        .and_then(|all| all.get(&guid).copied().flatten())
        .unwrap_or_default())
}

#[cfg(native_stubs)]
thread_local! {
    static UNSIZED_AGENT: std::cell::Cell<Option<u64>> = const { std::cell::Cell::new(None) };
}

/// Remember the idle agent whose size failed a point check on this thread,
/// so the refused follower step can name it.
#[cfg(native_stubs)]
pub(crate) fn mark_unsized_agent(guid: u64) {
    UNSIZED_AGENT.with(|agent| agent.set(Some(guid)));
}

/// The agent recorded by [`mark_unsized_agent`]; taking it clears it.
#[cfg(native_stubs)]
pub(crate) fn take_unsized_agent() -> Option<u64> {
    UNSIZED_AGENT.with(std::cell::Cell::take)
}

/// Humans and agents without an outfit use a fixed distance check.
#[cfg(native_stubs)]
pub(crate) fn steering_sides(
    guid: u64,
) -> Result<Option<[f32; 4]>, crate::route_plan::Unsupported> {
    let flags = outfit_sim_flags(guid)?;
    if oh_formats::species_definitions::is_human(flags) {
        return Ok(None);
    }
    crate::resources::steering_sides(flags)
        .map(Some)
        .map_err(|_| crate::route_plan::Unsupported)
}

/// The CAS flags (age, gender and species) a SIMO outfit names.
#[cfg(native_stubs)]
pub(crate) fn outfit_flags(bytes: &[u8]) -> Option<u32> {
    let outfit = oh_formats::sim_presets::parse_simo(bytes).ok()?;
    let appearance = outfit.appearance;
    Some(appearance.age | appearance.gender | appearance.species.unwrap_or(0))
}

/// The body of a Sim with these flags: the capsule for a missing outfit or
/// a human, the species box otherwise; `None` when the box cannot be read.
#[cfg(native_stubs)]
fn shape_for_flags(flags: Option<u32>) -> Option<SavedSpatialShape> {
    use oh_formats::species_definitions::{is_human, species_box, RESOURCE_KEY};
    let Some(flags) = flags.filter(|&flags| !is_human(flags)) else {
        return Some(SavedSpatialShape::Human);
    };
    static DEFINITIONS: OnceLock<Option<Vec<u8>>> = OnceLock::new();
    let bytes = DEFINITIONS
        .get_or_init(|| {
            crate::resources::read_installed_resource(RESOURCE_KEY)
                .ok()
                .map(std::borrow::Cow::into_owned)
        })
        .as_deref()?;
    species_box(bytes, flags)
        .ok()
        .flatten()
        .map(SavedSpatialShape::Species)
}

/// The body of a saved or created Sim chosen from its outfit, when the
/// world staged it; a Sim without an outfit gets the human capsule.
#[cfg(native_stubs)]
fn saved_sim_shape(guid: u64) -> Option<Option<SavedSpatialShape>> {
    let saved = SAVED_SIM_FLAGS.lock().ok()?;
    let flags = *saved.as_ref()?.get(&guid)?;
    Some(shape_for_flags(flags))
}

/// The Sim body of `guid` in the index, if it is a Sim: the shape the
/// managed side restored, or the one its saved outfit selects.
#[cfg(native_stubs)]
fn sim_shape(reader: &Reader, guid: u64) -> Option<SavedSpatialShape> {
    if let Some(shape) = reader.spatial_shapes.get(&guid) {
        return Some(*shape);
    }
    let object = reader.world.get(reader.world.handle_for_guid(guid)?)?;
    if !object.spatial.sim {
        return None;
    }
    saved_sim_shape(guid).flatten()
}

/// Associates the original managed Sim species with its staged spatial
/// components. A saved Sim keeps the body its outfit selects.
#[cfg(native_stubs)]
pub(super) fn set_human_spatial(guid: u64) -> i32 {
    match saved_sim_shape(guid) {
        Some(Some(shape)) => set_spatial_shape(guid, shape),
        Some(None) => 0,
        None => set_spatial_shape(guid, SavedSpatialShape::Human),
    }
}

#[cfg(native_stubs)]
pub(super) fn set_little_dog_spatial(guid: u64, flags: u32) -> i32 {
    let shape = match saved_sim_shape(guid) {
        Some(shape) => shape,
        None => shape_for_flags(Some(flags)),
    };
    match shape {
        Some(shape) => set_spatial_shape(guid, shape),
        None => 0,
    }
}

#[cfg(native_stubs)]
fn set_spatial_shape(guid: u64, shape: SavedSpatialShape) -> i32 {
    let Ok(mut readers) = READERS.lock() else {
        return -1;
    };
    let Some(reader) = readers.active.as_mut() else {
        return -1;
    };
    let Some(object) = reader
        .world
        .handle_for_guid(guid)
        .and_then(|handle| reader.world.get(handle))
    else {
        return 0;
    };
    if !object.spatial.sim
        || object.spatial.physics_visible_for_los.is_none()
        || (object.managed_record.is_none() && !reader.dynamic.contains_key(&guid))
    {
        return 0;
    }
    reader.touch(guid);
    reader.spatial_shapes.insert(guid, shape);
    1
}

/// `(guid, in range, VisualState bit 0, index node)`.
#[cfg(native_stubs)]
type RangeMatch = (u64, Option<bool>, bool, Option<IndexNode>);

#[cfg(native_stubs)]
#[derive(Clone, Copy, Default)]
enum QueryKind {
    Count,
    #[default]
    Collect,
}

#[cfg(native_stubs)]
#[derive(Clone, Default)]
struct QueryCandidates {
    kind: QueryKind,
    confirmed: Vec<u64>,
    uncertain: Vec<u64>,
}

#[cfg(native_stubs)]
impl QueryCandidates {
    fn from_reader(f: impl FnOnce(&Reader, &mut Self)) -> Option<Self> {
        let readers = READERS.lock().ok()?;
        let reader = readers.active.as_ref()?;
        let mut candidates = Self::default();
        f(reader, &mut candidates);
        Some(candidates)
    }

    /// Spatial searches pass their ordered GUID list to the simulator.
    fn from_roster(kind: QueryKind, walk: impl FnOnce(&Reader, &mut Self)) -> Option<Self> {
        Self::from_reader(|reader, candidates| {
            candidates.kind = kind;
            walk(reader, candidates);
            candidates.retain_queryable(reader);
        })
    }

    // Publication and removal can change without any placement changing.
    // Check the live table after the roster walk, outside the spatial cache.
    fn retain_queryable(&mut self, reader: &Reader) {
        let pending = matches!(self.kind, QueryKind::Collect);
        let available = crate::simulator_table::with(reader.handle, |tables| {
            self.confirmed.retain(|&id| tables.queryable(id, pending));
            self.uncertain.retain(|&id| tables.queryable(id, pending));
        });
        if available.is_none() && !pending {
            if reader.pending_adds_started {
                // Publication has begun but has not supplied the table yet.
                self.uncertain.append(&mut self.confirmed);
            } else {
                // The published table starts empty, even for registered proxies.
                self.confirmed.clear();
                self.uncertain.clear();
            }
        }
    }

    /// Sorts spatial matches into the traversal order of the native index.
    /// Each match is `(guid, in range, VisualState bit 0, index node)`, given
    /// in the order the records entered the index. A shape out of range or
    /// hidden from queries is skipped. Matches in distinct nodes follow the
    /// depth-first order of the tree. A node lists its records from the most
    /// recent insert or move. The reader moves a changed body to the end
    /// of the input sequence, so a later record comes first.
    /// Matches without a proven place follow as uncertain.
    fn add_range_matches(&mut self, matches: impl IntoIterator<Item = RangeMatch>) {
        let mut inside = Vec::new();
        let mut open = false;
        for (guid, range, query_visible, node) in matches {
            // A hidden body is ineligible even if its centre or index node
            // is unknown. It cannot affect the order of other matches.
            if !query_visible {
                continue;
            }
            match range {
                // A count needs no traversal order. Keep repeated hits, even
                // if the exact node of a known match is unavailable.
                Some(true) if matches!(self.kind, QueryKind::Count) => {
                    self.confirmed.push(guid);
                }
                Some(true) => inside.push((guid, node)),
                Some(false) => (),
                None => {
                    open = true;
                    self.uncertain.push(guid);
                }
            }
        }
        if inside.is_empty() {
            return;
        }
        // The manager pass loads children before their parent layer and
        // the global layer last. Both scans keep that same input order.
        // Every insert goes to the head, even across manager boundaries.
        let mut ordered = Vec::new();
        let mut unplaced = Vec::new();
        for (order, (guid, node)) in inside.into_iter().enumerate() {
            match node {
                Some(node) => ordered.push((node, std::cmp::Reverse(order), guid)),
                None => unplaced.push(guid),
            }
        }
        ordered.sort_unstable();
        // A lone member has its place whatever the walk.
        if !open && ordered.is_empty() && unplaced.len() == 1 {
            self.confirmed.append(&mut unplaced);
        }
        self.confirmed
            .extend(ordered.into_iter().map(|(_, _, guid)| guid));
        self.uncertain.extend(unplaced);
    }

    fn result<T>(
        self,
        type_token: *mut c_void,
        entry_point: &'static str,
        lookup: Option<QueryCallback<T>>,
        empty: T,
    ) -> T {
        self.result_with_status(type_token, entry_point, lookup, empty)
            .0
    }

    fn result_with_status<T>(
        mut self,
        type_token: *mut c_void,
        entry_point: &'static str,
        lookup: Option<QueryCallback<T>>,
        empty: T,
    ) -> (T, i32) {
        let confirmed = self.confirmed.len();
        self.confirmed.append(&mut self.uncertain);
        if self.confirmed.is_empty() {
            return (empty, 0);
        }
        if self.confirmed.len() > (i32::MAX as usize) / std::mem::size_of::<u64>() {
            record_unimplemented(entry_point);
            return (empty, -1);
        }
        let confirmed = confirmed as i32;
        let mut status = -1;
        let result = lookup.map_or(empty, |lookup| {
            lookup(
                type_token,
                self.confirmed.as_ptr(),
                self.confirmed.len() as i32,
                confirmed,
                &mut status,
            )
        });
        if status != 0 {
            if std::env::var_os("OPENHOOD_QUERY_TRACE").is_some() {
                eprintln!(
                    "QUERY_FAIL entry={entry_point} status={status} confirmed={confirmed} uncertain={:016X?}",
                    &self.confirmed[confirmed as usize..]
                );
            }
            record_unimplemented(entry_point);
        }
        (result, status)
    }
}

/// A slot child copies the root Location after loading or moving.
fn location_root<'r>(
    reader: &'r Reader,
    mut object: &'r NativeObjectState,
) -> Option<&'r NativeObjectState> {
    for _ in 0..reader.world.len() {
        let Some(parent) = object.transform.and_then(|t| t.parent) else {
            return Some(object);
        };
        object = reader
            .world
            .get(reader.world.handle_for_guid(parent.guid)?)?;
    }
    // A chain longer than the world is a cycle: no root to copy from.
    None
}

/// The lot field of a Location (`+0x8`) is not loaded and starts at 0. On a
/// move, attached objects copy their root's lot. Others take the lot under
/// their X/Z or 0 outside all lots. A transfer to the global manager sets 0.
/// A global object therefore holds either 0 or its root's lot. A root outside
/// the padded bounds of every lot leaves 0. A sim's root counts only after
/// its Location was reset off all lots (level `INT_MAX`).
#[cfg(native_stubs)]
fn excluded_from_lot(reader: &Reader, object: &NativeObjectState, lot: u64) -> bool {
    lot_exclusion(reader, object).excludes(lot)
}

/// Which lots a global object without a restored Location is known not to
/// stand on, as [`excluded_from_lot`] decides it for each lot.
#[cfg(native_stubs)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LotExclusion {
    /// Not excluded from any lot.
    No,
    /// Excluded from every lot.
    Yes,
    /// Excluded from every lot but this one.
    UnlessLot(u64),
}

#[cfg(native_stubs)]
impl LotExclusion {
    fn excludes(self, lot: u64) -> bool {
        match self {
            Self::No => false,
            Self::Yes => true,
            Self::UnlessLot(only) => only != lot,
        }
    }
}

#[cfg(native_stubs)]
fn lot_exclusion(reader: &Reader, object: &NativeObjectState) -> LotExclusion {
    let Some(root) = location_root(reader, object) else {
        return LotExclusion::No;
    };
    let Some(routing) = reader.routing.as_ref() else {
        return LotExclusion::No;
    };
    let attached = root
        .transform
        .and_then(|transform| transform.parent)
        .is_some();
    if off_lot_root(
        root.spatial.sim,
        root.location,
        attached,
        reader
            .world
            .transform_pose(root.guid)
            .map(|pose| pose.position),
        |position| {
            routing
                .lots
                .iter()
                .any(|lot| lot.contains_world_xz(position))
        },
    ) {
        return LotExclusion::Yes;
    }
    // The root's restored lot is the only other value the child can hold.
    if attached || root.guid == object.guid {
        return LotExclusion::No;
    }
    reader
        .locations
        .get(&root.guid)
        .map_or(LotExclusion::No, |placed| {
            LotExclusion::UnlessLot(placed.lot)
        })
}

/// The room filter of the global manager pass.
#[cfg_attr(not(native_stubs), allow(dead_code))]
fn global_room_matches(saved: i32, room: i32) -> bool {
    room == -1 || i32::from(saved == room) == room
}

#[cfg_attr(not(native_stubs), allow(dead_code))]
fn off_lot_root(
    sim: bool,
    location: Option<NativeLocation>,
    attached: bool,
    position: Option<[f32; 3]>,
    on_a_lot: impl Fn([f32; 3]) -> bool,
) -> bool {
    if attached || (sim && !location.is_some_and(|location| location.level == i32::MAX)) {
        return false;
    }
    position.is_some_and(|position| {
        position.iter().all(|value| value.is_finite()) && !on_a_lot(position)
    })
}

#[cfg(native_stubs)]
fn global_query_candidates(kind: QueryKind) -> Option<QueryCandidates> {
    QueryCandidates::from_roster(kind, |reader, candidates| {
        candidates.confirmed = lot_roster::global_members(reader);
    })
}

/// Query the current global object manager in its list order.
#[cfg(native_stubs)]
pub(crate) fn query_global(type_token: *mut c_void) -> *mut c_void {
    if type_token.is_null() {
        return std::ptr::null_mut();
    }
    global_query_candidates(QueryKind::Collect).map_or(std::ptr::null_mut(), |candidates| {
        candidates.result(
            type_token,
            "Query_GetGlobalObjects",
            QUERY_LOOKUP.get().copied(),
            std::ptr::null_mut(),
        )
    })
}

/// Count published objects in the global manager, using the same type
/// callback as the other count queries. Pending additions are not counted.
#[cfg(native_stubs)]
pub(crate) fn count_global(type_token: *mut c_void) -> u32 {
    if type_token.is_null() {
        return 0;
    }
    global_query_candidates(QueryKind::Count).map_or(0, |candidates| {
        candidates.result(
            type_token,
            "Query_CountGlobalObjects",
            QUERY_COUNT_LOOKUP.get().copied(),
            0,
        )
    })
}

/// The manager keeps saved objects in order and appends later joins.
#[cfg(any(native_stubs, test))]
fn manager_list(
    saved: impl Iterator<Item = u64>,
    added: impl Iterator<Item = (u64, u64)>,
) -> Vec<u64> {
    let mut added: Vec<_> = added.collect();
    added.sort_unstable();
    saved
        .chain(added.into_iter().map(|(_, guid)| guid))
        .collect()
}

/// Queries the restored ordinary lot roster in its saved order.
#[cfg(native_stubs)]
pub(crate) fn query_on_lot(type_token: *mut c_void, lot: u64, room: i32) -> *mut c_void {
    if type_token.is_null() {
        return std::ptr::null_mut();
    }
    lot_query_candidates(lot, room, QueryKind::Collect).map_or(std::ptr::null_mut(), |candidates| {
        candidates.result(
            type_token,
            "Query_GetObjectsOnLot",
            QUERY_LOOKUP.get().copied(),
            std::ptr::null_mut(),
        )
    })
}

/// `Query_GetObjects` asks the simulator (`+0xC0`)
/// without a candidate list. It walks its table of published objects
/// (`+0x1660`) and then its table of objects created since the last
/// `PendingAdds` (`+0x1680`), each in bucket order, skipping the objects
/// queued for removal. Before the loading `PendingAdds` the first table is
/// empty and the second holds the objects created so far. The order of an
/// object that the tables do not hold is unknown.
#[cfg(native_stubs)]
pub(crate) fn query_all(type_token: *mut c_void) -> *mut c_void {
    if type_token.is_null() {
        return std::ptr::null_mut();
    }
    table_query_candidates(SimulatorTables::all_objects).map_or(
        std::ptr::null_mut(),
        |candidates| {
            candidates.result(
                type_token,
                "Query_GetObjects",
                QUERY_LOOKUP.get().copied(),
                std::ptr::null_mut(),
            )
        },
    )
}

/// Orders the saved objects with a managed record and the published dynamic
/// objects by the simulator tables. `walk` lists the table entries; an
/// expected object missing from the tables stays uncertain.
#[cfg(native_stubs)]
fn table_query_candidates(walk: fn(&SimulatorTables) -> Vec<u64>) -> Option<QueryCandidates> {
    QueryCandidates::from_reader(|reader, candidates| {
        let saved = reader
            .world
            .iter()
            .filter(|object| {
                object.managed_record.is_some() && !reader.dynamic.contains_key(&object.guid)
            })
            .map(|object| object.guid);
        let added = reader
            .dynamic
            .iter()
            .filter(|(_, dynamic)| dynamic.published)
            .map(|(&guid, _)| guid);
        let expected: HashSet<u64> = saved
            .chain(added)
            .filter(|guid| !reader.disabled_scripts.contains(guid))
            .collect();
        let read = |tables: &SimulatorTables| {
            let held: HashSet<u64> = expected
                .iter()
                .copied()
                .filter(|&guid| tables.contains(guid))
                .collect();
            (walk(tables), held)
        };
        let loading = || {
            (!reader.pending_adds_started)
                .then(|| SimulatorTables::while_loading(&reader.created_while_loading))
                .flatten()
        };
        let Some((listed, held)) =
            crate::simulator_table::with(reader.handle, |tables| read(tables))
                .or_else(|| loading().map(|tables| read(&tables)))
        else {
            candidates.uncertain = expected.into_iter().collect();
            candidates.uncertain.sort_unstable();
            return;
        };
        candidates.confirmed = listed
            .into_iter()
            .filter(|guid| expected.contains(guid))
            .collect();
        candidates.uncertain = expected
            .into_iter()
            .filter(|guid| !held.contains(guid))
            .collect();
        candidates.uncertain.sort_unstable();
    })
}

/// `Query_CountObjects` counts the objects of the
/// type in the simulator's table of published objects (`+0x1660`), skipping
/// those queued for removal (`+0xBFC`). Objects created since the last
/// `PendingAdds` wait in the other table and are not counted.
#[cfg(native_stubs)]
pub(crate) fn count_all(type_token: *mut c_void) -> u32 {
    if type_token.is_null() {
        return 0;
    }
    table_query_candidates(SimulatorTables::published_objects).map_or(0, |candidates| {
        candidates.result(
            type_token,
            "Query_CountObjects",
            QUERY_COUNT_LOOKUP.get().copied(),
            0,
        )
    })
}

/// Count the published members of both manager lists that match the requested type.
#[cfg(native_stubs)]
pub(crate) fn count_on_lot(type_token: *mut c_void, lot: u64, room: i32) -> u32 {
    if type_token.is_null() {
        return 0;
    }
    lot_query_candidates(lot, room, QueryKind::Count).map_or(0, |candidates| {
        let confirmed = candidates.confirmed.len();
        let uncertain = candidates.uncertain.len();
        let (matched, status) = candidates.result_with_status(
            type_token,
            "Query_CountObjectsOnLot",
            QUERY_COUNT_LOOKUP.get().copied(),
            0,
        );
        if query_cache_mode() == QueryCacheMode::Check {
            crate::record_native_call(
                "OpenHoodQueryBridge",
                "oh_count_objects_on_lot_result",
                || {
                    vec![serde_json::json!({
                        "lot": lot,
                        "room": room,
                        "confirmed": confirmed,
                        "uncertain": uncertain,
                        "matched": matched,
                        "status": status,
                    })]
                },
            );
        }
        matched
    })
}

/// Queries supported spatial shapes and reports unresolved matching candidates.
#[cfg(native_stubs)]
pub(crate) fn query_in_range(
    type_token: *mut c_void,
    center: [f32; 3],
    radius: f32,
) -> *mut c_void {
    let empty = std::ptr::null_mut();
    if type_token.is_null() {
        return empty;
    }
    range_query_candidates(center, radius, QueryKind::Collect).map_or(empty, |candidates| {
        let (result, status) = candidates.result_with_status(
            type_token,
            "Query_GetObjectsInRange",
            QUERY_LOOKUP.get().copied(),
            empty,
        );
        if status != 0 && std::env::var_os("OPENHOOD_QUERY_TRACE").is_some() {
            eprintln!("QUERY_FAIL range center={center:?} radius={radius}");
        }
        result
    })
}

/// The simulator checks the requested managed type for each published hit.
#[cfg(native_stubs)]
pub(crate) fn count_in_range(type_token: *mut c_void, center: [f32; 3], radius: f32) -> u32 {
    if type_token.is_null() {
        return 0;
    }
    range_query_candidates(center, radius, QueryKind::Count).map_or(0, |candidates| {
        candidates.result(
            type_token,
            "Query_CountObjectsInRange",
            QUERY_COUNT_LOOKUP.get().copied(),
            0,
        )
    })
}

#[cfg(native_stubs)]
fn range_query_candidates(
    center: [f32; 3],
    radius: f32,
    kind: QueryKind,
) -> Option<QueryCandidates> {
    let entry = match kind {
        QueryKind::Collect => "Query_GetObjectsInRange",
        QueryKind::Count => "Query_CountObjectsInRange",
    };
    if radius < 0.0 {
        return None;
    }
    // An infinite centre with a finite squared radius is measured like any
    // other: the game tests each record of the root node at an infinite
    // distance and prunes every child square. A NaN centre, an infinite
    // radius and an overflowing square were not studied.
    let infinite = center.into_iter().any(f32::is_infinite);
    if !radius.is_finite()
        || center.into_iter().any(f32::is_nan)
        || (infinite && !(radius * radius).is_finite())
    {
        // How the index walks such a query circle is not known yet.
        if std::env::var_os("OPENHOOD_QUERY_TRACE").is_some() {
            eprintln!(
                "QUERY_FAIL entry={entry} reason=non_finite center={center:?} radius={radius}"
            );
        }
        record_unimplemented(entry);
        return None;
    }
    QueryCandidates::from_roster(kind, |reader, candidates| {
        match query_cache_mode() {
            QueryCacheMode::Off => range_candidates_reference(reader, center, radius, candidates),
            QueryCacheMode::On => range_candidates_cached(reader, center, radius, candidates),
            QueryCacheMode::Check => {
                let mut reference = candidates.clone();
                range_candidates_reference(reader, center, radius, &mut reference);
                range_candidates_cached(reader, center, radius, candidates);
                check_cached(candidates, reference, || {
                    format!("{entry} center={center:?} radius={radius}")
                });
            }
        }
        if std::env::var_os("OPENHOOD_QUERY_TRACE").is_some() {
            for &guid in &candidates.uncertain {
                let record = RangeRecord::new(reader, guid);
                let object = reader
                    .world
                    .handle_for_guid(guid)
                    .and_then(|handle| reader.world.get(handle));
                let hex = |guid: Option<u64>| {
                    guid.map_or_else(|| "none".to_owned(), |guid| format!("{guid:016X}"))
                };
                let current = object.and_then(|o| o.transform);
                let saved = reader.world.saved_transform(guid);
                let holder = current
                    .and_then(|t| reader.world.handle_for_guid(t.parent?.guid))
                    .and_then(|handle| reader.world.get(handle));
                eprintln!(
                    "QUERY_UNCERTAIN guid={guid:016X} answer={:?} indexed={} dynamic={:?} transform={:?} spatial={:?} record={record:?} parent={} saved_parent={} group={} saved_group={} local={:?} saved_local={:?} chain_gap={} link={:?} holder={:?}",
                    record.answer(center, radius),
                    reader.spatial_guids.contains(&guid),
                    reader.dynamic.get(&guid).map(|d| d.manager),
                    object.and_then(|o| o.world_transform()).map(|t| t.position),
                    object.map(|o| (o.spatial.sim, o.spatial.model, o.spatial.effect, o.spatial.tree)),
                    hex(current.and_then(|t| t.parent).map(|p| p.guid)),
                    hex(saved.and_then(|t| t.parent).map(|p| p.guid)),
                    hex(object.map(|o| o.group)),
                    hex(reader.world.saved_group(guid)),
                    current.map(|t| (t.position, t.rotation)),
                    saved.map(|t| (t.position, t.rotation)),
                    sight::chain_gap(reader, guid)
                        .map_or_else(|| "none".to_owned(), |gap| gap.to_string()),
                    current.and_then(|t| t.parent).map(|p| (p.slot_hash, p.flags)),
                    holder.map(|o| (o.catalog, o.slot_resource, o.transform.is_some())),
                );
            }
        }
    })
}

/// The range query over every spatial record, kept as the reference for
/// the cached path: each record is built afresh and measured.
#[cfg(native_stubs)]
fn range_candidates_reference(
    reader: &Reader,
    center: [f32; 3],
    radius: f32,
    candidates: &mut QueryCandidates,
) {
    candidates.add_range_matches(reader.spatial_guids.iter().map(|&guid| {
        let query_visible = reader
            .world
            .handle_for_guid(guid)
            .and_then(|handle| reader.world.get(handle))
            .is_some_and(|object| object.spatial.query_visible);
        let (range, node) = RangeRecord::new(reader, guid).answer(center, radius);
        (guid, range, query_visible, node)
    }));
    add_unindexed_range_candidates(reader, center, radius, candidates, |guid| {
        reader.spatial_guids.contains(&guid)
    });
}

/// A created object can join a manager before the reader knows its index
/// node. Its own VisualState gate still decides whether a query can see it.
#[cfg(native_stubs)]
fn add_unindexed_range_candidates(
    reader: &Reader,
    center: [f32; 3],
    radius: f32,
    candidates: &mut QueryCandidates,
    indexed: impl Fn(u64) -> bool,
) {
    let mut joined: Vec<_> = reader
        .dynamic
        .iter()
        .filter_map(|(&guid, dynamic)| {
            (dynamic.manager.is_some()
                && !indexed(guid)
                && !reader.unmanaged.contains_key(&guid)
                && !reader.world.object_hidden(guid)
                && has_physics(reader, guid))
            .then_some(guid)
        })
        .filter(|&guid| sight::unshaped_in_range(reader, guid, center, radius).is_none())
        .collect();
    joined.sort_unstable();
    candidates.uncertain.extend(joined);
}

/// Only a body with a Physics component gets an index record when its
/// manager accepts it. Without one, no range query can ever find it.
#[cfg(native_stubs)]
fn has_physics(reader: &Reader, guid: u64) -> bool {
    reader
        .world
        .handle_for_guid(guid)
        .and_then(|handle| reader.world.get(handle))
        .is_some_and(|object| object.spatial.physics_visible_for_los.is_some())
}

/// The range query over the cached records the spatial grid keeps for the
/// query sphere. Every record it leaves out is out of range, which the
/// reference drops anyway, so the candidates are the same.
#[cfg(native_stubs)]
fn range_candidates_cached(
    reader: &Reader,
    center: [f32; 3],
    radius: f32,
    candidates: &mut QueryCandidates,
) {
    with_query_cache(reader, |cache| {
        let range = cache.range(reader);
        let evaluate = |index: usize| range.evaluate(index, center, radius);
        match range.grid.candidates(center, radius) {
            Some(indices) => {
                candidates.add_range_matches(indices.into_iter().map(|i| evaluate(i as usize)))
            }
            None => candidates.add_range_matches((0..range.records.len()).map(evaluate)),
        }
        add_unindexed_range_candidates(reader, center, radius, candidates, |guid| {
            range.spatial.contains_key(&guid)
        });
    });
}

/// Whether the query paths and the placement search use their caches: `OPENHOOD_QUERY_CACHE`
/// `off` (or `0`) walks every object as before, `check` runs both and
/// reports any difference, anything else uses the cache.
#[cfg(native_stubs)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum QueryCacheMode {
    Off,
    On,
    Check,
}

#[cfg(native_stubs)]
pub(crate) fn query_cache_mode() -> QueryCacheMode {
    static MODE: OnceLock<QueryCacheMode> = OnceLock::new();
    *MODE.get_or_init(|| match std::env::var("OPENHOOD_QUERY_CACHE").as_deref() {
        Ok("off" | "0") => QueryCacheMode::Off,
        Ok("check") => QueryCacheMode::Check,
        _ => QueryCacheMode::On,
    })
}

/// Keeps the reference answer when the cached one differs, and says so.
/// `call` names the query and its place.
#[cfg(native_stubs)]
fn check_cached(
    cached: &mut QueryCandidates,
    reference: QueryCandidates,
    call: impl FnOnce() -> String,
) {
    if let Some(difference) = cache_difference(cached, &reference) {
        eprintln!("query cache mismatch in {}: {difference}", call());
        *cached = reference;
    }
}

/// The first object that differs between two answers, and their sizes.
#[cfg(native_stubs)]
fn cache_difference(cached: &QueryCandidates, reference: &QueryCandidates) -> Option<String> {
    let lists = [
        ("confirmed", &cached.confirmed, &reference.confirmed),
        ("uncertain", &cached.uncertain, &reference.uncertain),
    ];
    let (list, at, [kept, fresh]) = lists.into_iter().find_map(|(name, kept, fresh)| {
        (0..kept.len().max(fresh.len()))
            .map(|at| (name, at, [kept.get(at), fresh.get(at)]))
            .find(|(_, _, [kept, fresh])| kept != fresh)
    })?;
    let object =
        |guid: Option<&u64>| guid.map_or_else(|| "none".to_owned(), |guid| format!("{guid:016X}"));
    Some(format!(
        "first={list}[{at}] cached={} reference={}, cached {} confirmed / {} uncertain, reference {} / {}",
        object(kept),
        object(fresh),
        cached.confirmed.len(),
        cached.uncertain.len(),
        reference.confirmed.len(),
        reference.uncertain.len(),
    ))
}

/// Derived query data of the active reader, valid for one pair of world
/// and reader revisions. The range records, the lot lists and the sight
/// scenes have keys of their own.
#[cfg(native_stubs)]
#[derive(Default)]
struct QueryCache {
    range: Option<RangeCache>,
    lots: Option<LotCache>,
    // Point and sky probes have different physics admission rules.
    sight: [Option<route_candidates::RouteScene>; 2],
}

#[cfg(native_stubs)]
fn with_query_cache<R>(reader: &Reader, f: impl FnOnce(&mut QueryCache) -> R) -> R {
    f(&mut reader.query_cache.borrow_mut())
}

#[cfg(native_stubs)]
impl QueryCache {
    fn range(&mut self, reader: &Reader) -> &RangeCache {
        let kept = self.range.take().and_then(|range| range.refreshed(reader));
        self.range
            .insert(kept.unwrap_or_else(|| RangeCache::new(reader)))
    }

    fn lots(&mut self, reader: &Reader) -> &LotCache {
        let kept = self.lots.take().and_then(|lots| lots.refreshed(reader));
        self.lots
            .insert(kept.unwrap_or_else(|| LotCache::new(reader)))
    }
}

/// What a spatial record answers to a range query, with everything that
/// does not depend on the query worked out once.
#[cfg(native_stubs)]
#[derive(Clone, Debug)]
enum RangeRecord {
    /// Never in range: no index record, or one the index cannot hold.
    Never,
    /// A record measured from its centre and, for a capsule, also from the
    /// centre lowered by `drop`.
    Measured {
        centre: [f32; 3],
        drop: f32,
        /// Distance around the radius left open to rounding; zero when the
        /// centre is built exactly as the game builds it.
        margin: f32,
        /// The node fixes the traversal order, when known.
        node: Option<IndexNode>,
    },
    /// No record OpenHood can build: only a reach bound.
    Unshaped(sight::UnshapedReach),
}

#[cfg(native_stubs)]
impl RangeRecord {
    /// Builds the record the index holds for `guid`, choosing its shape as
    /// the body is built on joining a group: Sim, then Model, then the
    /// effect cube, then Tree, otherwise none.
    fn new(reader: &Reader, guid: u64) -> Self {
        let measured = |centre: [f32; 3], bound: Option<f32>, drop: f32, exact: bool| {
            let node = match bound {
                Some(bound) => match index_node(centre, bound) {
                    Some(node) => Some(node),
                    // The index never holds a shape outside its cube.
                    None if centre.into_iter().all(f32::is_finite) => return Self::Never,
                    None => None,
                },
                None => None,
            };
            Self::Measured {
                centre,
                drop,
                margin: if exact { 0.0 } else { rounding_margin(centre) },
                node,
            }
        };
        if let Some(shape) = sim_shape(reader, guid) {
            let Some((item, exact)) = sight::sim_record(reader, guid, shape) else {
                return Self::Unshaped(sight::UnshapedReach::Unknown);
            };
            let drop = match shape {
                SavedSpatialShape::Human => -HUMAN_HALF_HEIGHT,
                SavedSpatialShape::Species(_) => 0.0,
            };
            let bound = match shape {
                SavedSpatialShape::Human => HUMAN_BOUNDING_RADIUS,
                SavedSpatialShape::Species(_) => item.bound_squared.sqrt(),
            };
            return measured(item.center, Some(bound), drop, exact);
        }
        if let Some((centre, bound, exact)) = sight::model_box_record(reader, guid) {
            return measured(centre, Some(bound), 0.0, exact);
        }
        if let Some((centre, exact)) = sight::tree_record(reader, guid) {
            let reach = reader.tree_bounds.get(&guid).and_then(|group| group.reach);
            return measured(centre, reach, 0.0, exact);
        }
        Self::Unshaped(sight::unshaped_reach(reader, guid))
    }

    /// The answer for one query.
    fn answer(&self, center: [f32; 3], radius: f32) -> (Option<bool>, Option<IndexNode>) {
        match self {
            Self::Never => (Some(false), None),
            Self::Measured {
                centre,
                drop,
                margin,
                node,
            } => (
                record_in_range(*centre, *drop, center, radius, *margin),
                node.clone(),
            ),
            Self::Unshaped(reach) => (reach.in_range(center, radius), None),
        }
    }

    /// The distance from `query` to the segment between the centre and the
    /// lowered centre, when the record has a position. Diagnostics only.
    fn distance(&self, query: [f32; 3]) -> Option<f32> {
        let from = |centre: [f32; 3]| {
            let [dx, dy, dz] = [0, 1, 2].map(|i| centre[i] - query[i]);
            (dx * dx + dy * dy + dz * dz).sqrt()
        };
        match self {
            Self::Never
            | Self::Unshaped(sight::UnshapedReach::Unknown | sight::UnshapedReach::Absent) => None,
            Self::Measured { centre, drop, .. } => {
                // A non-finite centre has no measurable distance; `clamp`
                // would also panic on a NaN bound.
                if !centre.iter().all(|value| value.is_finite()) {
                    return None;
                }
                let [x, y, z] = *centre;
                let (low, high) = (y.min(y + drop), y.max(y + drop));
                Some(from([x, query[1].max(low).min(high), z]))
            }
            Self::Unshaped(sight::UnshapedReach::Point(point, _)) => Some(from(*point)),
        }
    }

    /// Where the record can answer anything but "out of range".
    fn reach(&self) -> query_index::Reach {
        use query_index::Reach;
        match self {
            Self::Never => Reach::Never,
            Self::Measured {
                centre,
                drop,
                margin,
                ..
            } => {
                if centre.iter().all(|value| value.is_finite()) {
                    Reach::Sphere {
                        centre: *centre,
                        extra: drop.abs() + margin,
                    }
                } else {
                    Reach::Always
                }
            }
            Self::Unshaped(reach) => reach.reach(),
        }
    }
}

/// The range records of the saved spatial objects in index order.
///
/// A record depends on its object, on the objects it hangs from and on saved
/// data, so after a change only the changed objects and what is attached to
/// them are built again.
#[cfg(native_stubs)]
struct RangeCache {
    /// World and reader revisions of the records.
    key: (u64, u64),
    /// [`Self::GONE`] where an object left its place in the order.
    guids: Vec<u64>,
    visible: Vec<bool>,
    records: Vec<RangeRecord>,
    grid: query_index::SpatialGrid,
    /// Where each object stands in the lists above.
    spatial: HashMap<u64, usize>,
    /// Objects whose resources could not be read. The next read may succeed
    /// without a change of the object, so they are built again each time.
    unsettled: HashSet<u64>,
}

#[cfg(native_stubs)]
impl RangeCache {
    const GONE: u64 = 0;

    fn new(reader: &Reader) -> Self {
        let mut cache = Self {
            key: reader.query_key(),
            guids: Vec::new(),
            visible: Vec::new(),
            records: Vec::new(),
            grid: query_index::SpatialGrid::default(),
            spatial: HashMap::new(),
            unsettled: HashSet::new(),
        };
        for &guid in &reader.spatial_guids {
            let built = cache.build(reader, guid);
            cache.push(guid, built);
        }
        cache
    }

    /// The cache brought up to the present revisions, or `None` when some
    /// change since did not name its object.
    fn refreshed(mut self, reader: &Reader) -> Option<Self> {
        let key = reader.query_key();
        if self.key == key {
            return Some(self);
        }
        let changed = reader.changed_since(self.key, &self.unsettled)?;

        // An insertion always goes to the end of the order. Undo can put an
        // object back in the middle: then all that follow it move behind it.
        let mut place = 0;
        let mut moved = HashMap::new();
        let mut last = Vec::new();
        for &guid in &reader.spatial_guids {
            while self.guids.get(place).is_some_and(|&kept| kept != guid) {
                moved.extend(self.take(place));
                place += 1;
            }
            if place == self.guids.len() {
                last.push(guid);
            }
            place = self.guids.len().min(place + 1);
        }
        for place in place..self.guids.len() {
            self.take(place);
        }
        for &guid in &changed {
            if let Some(&place) = self.spatial.get(&guid) {
                let (visible, record) = self.build(reader, guid);
                self.visible[place] = visible;
                let old = std::mem::replace(&mut self.records[place], record);
                let (old, new) = (old.reach(), self.records[place].reach());
                if old != new {
                    self.grid.remove(place, old);
                    self.grid.insert(place, new);
                }
            }
        }
        for guid in last {
            let kept = moved.remove(&guid).filter(|_| !changed.contains(&guid));
            let built = kept.unwrap_or_else(|| self.build(reader, guid));
            self.push(guid, built);
        }
        self.unsettled
            .retain(|guid| self.spatial.contains_key(guid));
        // Too many places left behind, or an object listed twice.
        let live = reader.spatial_guids.len();
        if self.guids.len() > 2 * live + 64 || self.spatial.len() != live {
            return None;
        }
        self.key = key;
        #[cfg(test)]
        query_speed::assert_rebuilt(&self, reader);
        Some(self)
    }

    fn build(&mut self, reader: &Reader, guid: u64) -> (bool, RangeRecord) {
        let object = reader
            .world
            .handle_for_guid(guid)
            .and_then(|handle| reader.world.get(handle));
        let record = RangeRecord::new(reader, guid);
        let settled = !matches!(record, RangeRecord::Unshaped(_))
            && object.map_or(true, |object| sight::settled_bounds(reader, object));
        if settled {
            self.unsettled.remove(&guid);
        } else {
            self.unsettled.insert(guid);
        }
        let visible = object.is_some_and(|object| object.spatial.query_visible);
        (visible, record)
    }

    fn push(&mut self, guid: u64, (visible, record): (bool, RangeRecord)) {
        let place = self.guids.len();
        self.grid.insert(place, record.reach());
        self.spatial.insert(guid, place);
        self.guids.push(guid);
        self.visible.push(visible);
        self.records.push(record);
    }

    /// Empties a place. What stays there is never in range.
    fn take(&mut self, place: usize) -> Option<(u64, (bool, RangeRecord))> {
        let guid = std::mem::replace(&mut self.guids[place], Self::GONE);
        if guid == Self::GONE {
            return None;
        }
        let record = std::mem::replace(&mut self.records[place], RangeRecord::Never);
        self.grid.remove(place, record.reach());
        self.spatial.remove(&guid);
        Some((guid, (self.visible[place], record)))
    }

    fn evaluate(&self, index: usize, center: [f32; 3], radius: f32) -> RangeMatch {
        let (range, node) = self.records[index].answer(center, radius);
        (self.guids[index], range, self.visible[index], node)
    }
}

/// Whether a record lies within `radius` of `query` as the index tests it
/// (`Query_GetObjectsInRange` with the record radius off): the squared
/// distance from the centre, summed as `(dz² + dy²) + dx²` in single
/// precision, and the same with `dy` moved by `drop` for a capsule; the
/// record is in range unless both exceed `radius²`, so a NaN counts as in
/// range. With a nonzero `margin` the answer stays open when the nearer
/// distance lies within `margin` of the radius, or is not finite.
fn record_in_range(
    centre: [f32; 3],
    drop: f32,
    query: [f32; 3],
    radius: f32,
    margin: f32,
) -> Option<bool> {
    record_within(centre, drop, query, radius * radius, radius, margin)
}

/// Queries that include the body radius supply a separately rounded
/// squared limit. The linear radius is only used for uncertain centres.
fn record_within(
    centre: [f32; 3],
    drop: f32,
    query: [f32; 3],
    limit: f32,
    radius: f32,
    margin: f32,
) -> Option<bool> {
    let dx = centre[0] - query[0];
    let dy = centre[1] - query[1];
    let dz = centre[2] - query[2];
    let squared = |dy: f32| (dz * dz + dy * dy) + dx * dx;
    let (upper, lower) = (squared(dy), squared(dy + drop));
    let inside = !(upper > limit && lower > limit);
    if margin == 0.0 {
        return Some(inside);
    }
    // An infinite query is infinitely far from a finite centre, however
    // the game rounds that centre, so only the limit decides.
    let infinite = query.iter().any(|value| value.is_infinite());
    if infinite && centre.iter().chain(&query).all(|value| !value.is_nan()) {
        return centre
            .iter()
            .all(|value| value.is_finite())
            .then_some(inside);
    }
    let nearest = f64::from(upper.min(lower)).sqrt();
    if !nearest.is_finite() || !radius.is_finite() {
        return None;
    }
    ((nearest - f64::from(radius)).abs() > f64::from(margin)).then_some(inside)
}

/// Rounding room for a record centre OpenHood composes differently from the
/// game (slot children): four units in the last place of its largest
/// coordinate.
fn rounding_margin(centre: [f32; 3]) -> f32 {
    let largest = centre.into_iter().map(f32::abs).fold(0.0, f32::max);
    if !largest.is_finite() {
        return f32::INFINITY;
    }
    let ulp = f32::from_bits(largest.to_bits() + 1) - largest;
    4.0 * ulp
}

const HUMAN_HALF_HEIGHT: f32 = 0.9;
const HUMAN_CAPSULE_RADIUS: f32 = 0.35;
/// The capsule's bounding radius is its radius plus half its height.
/// The native shape stores the square of that sum.
const HUMAN_BOUNDING_RADIUS: f32 = HUMAN_HALF_HEIGHT + HUMAN_CAPSULE_RADIUS;
/// Side length of the spatial index initialized during world construction.
const INDEX_SIZE: f32 = 4096.0;
const INDEX_DEPTHS: i16 = 11;

/// The node of the TS3W loose quadtree that holds a shape,
/// as the child quadrants from the root. Child `k` is `2 * (z > cz) + (x > cx)`;
/// a query visits a node's own list before its children in that order.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
struct IndexNode(Vec<u8>);

/// Index insertion rejects a shape whose centre is outside the index or whose
/// radius reaches the size of the index. Starting at the root, descend while
/// the child's loose square (half size `0.75 * size / 2^depth`) contains the
/// shape's bounding circle, up to depth 10.
fn index_node(center: [f32; 3], radius: f32) -> Option<IndexNode> {
    let inside = center
        .into_iter()
        .all(|value| (0.0..=INDEX_SIZE).contains(&value));
    if !inside || radius * radius >= INDEX_SIZE * INDEX_SIZE {
        return None;
    }
    let [x, _, z] = center;
    let (mut node_x, mut node_z) = (INDEX_SIZE * 0.5, INDEX_SIZE * 0.5);
    let mut path = Vec::new();
    let mut depth: i16 = 0;
    while depth + 1 < INDEX_DEPTHS {
        let span = INDEX_SIZE / f32::from(2_i16 << depth);
        let offset = span * 0.5;
        let loose = span * 1.5 * 0.5;
        let right = (node_x - x).is_sign_negative();
        let far = (node_z - z).is_sign_negative();
        let side = |positive: bool| if positive { 1.0 } else { -1.0 };
        let child_x = side(right) * offset + node_x;
        let child_z = side(far) * offset + node_z;
        if loose - radius < (x - child_x).abs().max((z - child_z).abs()) {
            break;
        }
        path.push(u8::from(far) * 2 + u8::from(right));
        (node_x, node_z) = (child_x, child_z);
        depth += 1;
    }
    Some(IndexNode(path))
}

#[cfg(all(test, native_stubs))]
mod object_sound_tests;

#[cfg(test)]
mod light_tests;

#[cfg(test)]
mod tests {
    #[test]
    fn an_empty_place_does_not_depend_on_flags_that_say_nothing_about_it() {
        let empty = |flags| {
            super::unplaced_location(super::NativeLocation {
                flags,
                x: 0.0,
                z: 0.0,
                level: i32::MAX,
            })
        };
        for flags in [0, 2, 4, 6, 9, 0x10, 0x400, 0x41f, 0x800, 0x802] {
            assert!(empty(flags), "{flags:#x}");
        }
        for flags in [0x20, 0x80, 0x1000] {
            assert!(!empty(flags), "{flags:#x}");
        }
    }

    #[test]
    fn only_an_object_definition_answers_the_catalog_snow_reason() {
        use super::catalog_snow_block;
        use oh_formats::types::{OBJD, OBJK};
        let key = |type_id| {
            Some(oh_dbpf::Tgi {
                type_id,
                group: 0,
                instance: 1,
            })
        };
        let effect = oh_world::native_objects::effect::EFFECT_OBJECT;
        for catalog in [None, key(OBJK), key(effect)] {
            let read = |_| -> anyhow::Result<_> { panic!("nothing to read") };
            assert_eq!(catalog_snow_block(catalog, read).unwrap(), None);
        }
        // A definition that is named but missing stays a refusal.
        assert!(catalog_snow_block(key(OBJD), |_| Ok(None)).is_err());
    }

    #[test]
    fn rotations_turn_about_y_by_the_angle() {
        use super::y_rotation;
        assert_eq!(y_rotation(0.), [0., 0., 0., 1.]);
        let [x, y, z, w] = y_rotation(std::f32::consts::PI);
        assert_eq!((x, z), (0., 0.));
        assert!((y - 1.).abs() < 1e-7 && w.abs() < 1e-7);
        // A negative sine gives negative zeros, as the native product does.
        let [x, _, z, _] = y_rotation(-1.);
        assert!(x.is_sign_negative() && z.is_sign_negative());
    }

    #[cfg(native_stubs)]
    #[test]
    fn a_capsule_measures_to_the_segment_between_its_centres() {
        use super::{sight::UnshapedReach, RangeRecord};
        let capsule = RangeRecord::Measured {
            centre: [0., 2.5, 0.],
            drop: -1.,
            margin: 0.,
            node: None,
        };
        assert_eq!(capsule.distance([0., 0., 0.]), Some(1.5));
        assert_eq!(capsule.distance([0., 3., 0.]), Some(0.5));
        // Beside the segment the vertical offset does not count.
        assert_eq!(capsule.distance([0.75, 2., 0.]), Some(0.75));
        let lost = RangeRecord::Measured {
            centre: [0., f32::NAN, 0.],
            drop: -1.,
            margin: f32::INFINITY,
            node: None,
        };
        assert_eq!(lost.distance([0.; 3]), None);
        let unknown = RangeRecord::Unshaped(UnshapedReach::Unknown);
        assert_eq!(unknown.distance([0.; 3]), None);
    }

    #[test]
    fn records_measure_in_single_precision_and_children_keep_a_margin() {
        use super::{record_in_range, rounding_margin};
        // A counter whose box centre lies just past a one-metre query.
        let centre = [969.414_6, 12.697_051, 1_705.765_4];
        let query = [970.414_4, 12.722_595, 1_705.750_4];
        assert_eq!(record_in_range(centre, 0.0, query, 1.0, 0.0), Some(false));
        let query = [10.0, 0.0, 10.0];
        assert_eq!(
            record_in_range([13.0, 0.0, 10.0], 0.0, query, 3.0, 0.0),
            Some(true)
        );
        assert_eq!(
            record_in_range([13.1, 0.0, 10.0], 0.0, query, 3.0, 0.0),
            Some(false)
        );
        // A capsule also measures from its centre lowered by the half height.
        assert_eq!(
            record_in_range([10.0, 3.5, 10.0], -0.9, query, 3.0, 0.0),
            Some(true)
        );
        assert_eq!(
            record_in_range([10.0, 3.5, 10.0], 0.0, query, 3.0, 0.0),
            Some(false)
        );
        // NaN counts as in range for an exact record.
        assert_eq!(
            record_in_range([f32::NAN, 0.0, 10.0], 0.0, query, 3.0, 0.0),
            Some(true)
        );
        // A composed centre leaves the edge open.
        let margin = rounding_margin([13.0, 0.0, 10.0]);
        assert!(margin > 0.0 && margin < 1e-5);
        assert_eq!(
            record_in_range([13.0, 0.0, 10.0], 0.0, query, 3.0, margin),
            None
        );
        assert_eq!(
            record_in_range([13.1, 0.0, 10.0], 0.0, query, 3.0, margin),
            Some(false)
        );
        assert_eq!(
            record_in_range([f32::NAN, 0.0, 10.0], 0.0, query, 3.0, margin),
            None
        );
        // An infinite query is infinitely far from any finite centre,
        // whatever the rounding of that centre.
        let infinite = [f32::INFINITY, 0.0, f32::NEG_INFINITY];
        assert_eq!(
            record_in_range([13.0, 0.0, 10.0], -0.9, infinite, 3.0, margin),
            Some(false)
        );
        assert_eq!(
            record_in_range([f32::NAN, 0.0, 10.0], 0.0, infinite, 3.0, margin),
            None
        );
        assert_eq!(
            record_in_range([13.0, 0.0, 10.0], 0.0, [f32::NAN; 3], 3.0, margin),
            None
        );
    }

    #[test]
    fn scene_entry_requires_every_component_to_be_supported() {
        use super::deliver_scene_entry;
        use oh_world::native_objects::NativeSpatialComponents;
        let sim = NativeSpatialComponents {
            sim: true,
            footprint: true,
            ..Default::default()
        };
        assert!(deliver_scene_entry(sim, true, || unreachable!()));
        assert!(!deliver_scene_entry(sim, false, || unreachable!()));
        let model = NativeSpatialComponents { model: true, ..sim };
        let tree = NativeSpatialComponents { tree: true, ..sim };
        for drawn in [model, tree] {
            assert!(deliver_scene_entry(drawn, true, || true));
            assert!(!deliver_scene_entry(drawn, true, || false));
        }
        let effect = NativeSpatialComponents {
            effect: true,
            ..model
        };
        let mut requeued = false;
        assert!(!deliver_scene_entry(effect, true, || {
            requeued = true;
            true
        }));
        assert!(requeued, "Model and the other handlers are independent");
    }

    #[test]
    fn the_global_room_filter_compares_the_match_flag_with_the_room() {
        use super::global_room_matches;
        assert!(global_room_matches(7, -1));
        assert!(global_room_matches(3, 0));
        assert!(!global_room_matches(0, 0));
        assert!(global_room_matches(1, 1));
        assert!(!global_room_matches(2, 1));
        assert!(!global_room_matches(2, 2));
    }

    #[test]
    fn only_a_root_off_every_lot_is_known_to_have_no_lot() {
        use super::off_lot_root;
        use oh_world::native_objects::NativeLocation;
        let reset = NativeLocation {
            flags: 0,
            x: 0.0,
            z: 0.0,
            level: i32::MAX,
        };
        let placed = NativeLocation { level: 0, ..reset };
        let lot = |position: [f32; 3]| position[0] < 10.0;
        let outside = Some([20.0, 1.0, 5.0]);
        assert!(off_lot_root(false, Some(placed), false, outside, lot));
        assert!(!off_lot_root(
            false,
            Some(placed),
            false,
            Some([5.0, 1.0, 5.0]),
            lot
        ));
        assert!(!off_lot_root(false, Some(placed), false, None, lot));
        assert!(!off_lot_root(
            false,
            Some(placed),
            false,
            Some([f32::NAN, 0.0, 0.0]),
            lot
        ));
        assert!(!off_lot_root(false, Some(placed), true, outside, lot));
        assert!(off_lot_root(true, Some(reset), false, outside, lot));
        assert!(!off_lot_root(true, Some(placed), false, outside, lot));
    }

    use super::*;

    #[test]
    fn lot_cells_hold_managed_located_objects_from_the_lowest_level() {
        use oh_world::native_objects::NativeLocation;
        let at = |level| {
            Some(NativeLocation {
                flags: 0,
                x: 1.0,
                z: 1.0,
                level,
            })
        };
        assert_eq!(in_lot_cells(true, at(0), Some(-1)), Some(true));
        assert_eq!(in_lot_cells(true, at(-2), Some(-1)), Some(false));
        assert_eq!(in_lot_cells(false, at(0), Some(0)), Some(false));
        assert_eq!(in_lot_cells(true, None, Some(0)), Some(false));
        assert_eq!(in_lot_cells(true, at(0), None), None);
        assert_eq!(in_lot_cells(false, at(0), None), Some(false));
    }

    #[test]
    fn a_frame_reports_each_unmanaged_object_once() {
        let mut objects = BTreeMap::from([(1, false), (2, true), (3, false)]);
        assert_eq!(take_unreported(&mut objects), 2);
        assert_eq!(take_unreported(&mut objects), 0);
        objects.insert(4, false);
        assert_eq!(take_unreported(&mut objects), 1);
    }

    #[cfg(native_stubs)]
    #[test]
    fn range_matches_follow_the_index_traversal() {
        let sort = |matches: Vec<RangeMatch>| {
            let mut candidates = QueryCandidates::default();
            candidates.add_range_matches(matches);
            (candidates.confirmed, candidates.uncertain)
        };
        let node = |path: &[u8]| Some(IndexNode(path.to_vec()));
        assert_eq!(
            sort(vec![
                (1, Some(false), true, node(&[0])),
                (2, Some(true), true, node(&[1])),
                (3, Some(true), false, node(&[2])),
            ]),
            (vec![2], vec![])
        );
        // The parent's own list comes before its children, then child order.
        assert_eq!(
            sort(vec![
                (1, Some(true), true, node(&[0, 3])),
                (2, Some(true), true, node(&[0, 1, 2])),
                (3, Some(true), true, node(&[0])),
            ]),
            (vec![3, 2, 1], vec![])
        );
        // A shared node lists the later record first.
        assert_eq!(
            sort(vec![
                (1, Some(true), true, node(&[2])),
                (2, Some(true), true, node(&[2])),
                (3, Some(true), true, node(&[2, 0])),
                (4, Some(true), true, node(&[2])),
            ]),
            (vec![4, 2, 1, 3], vec![])
        );
        // Groups load in manager traversal order, so a later group is
        // already ahead of an earlier group in their shared node.
        assert_eq!(
            sort(vec![
                (1, Some(true), true, node(&[2])),
                (2, Some(true), true, node(&[2])),
                (3, Some(true), true, node(&[3])),
            ]),
            (vec![2, 1, 3], vec![])
        );
        assert_eq!(
            sort(vec![
                (1, Some(true), true, None),
                (2, Some(true), true, node(&[2]))
            ]),
            (vec![2], vec![1])
        );
        assert_eq!(
            sort(vec![
                (1, None, true, None),
                (2, Some(true), true, node(&[2]))
            ]),
            (vec![2], vec![1])
        );
    }

    #[test]
    fn index_nodes_follow_the_loose_quadtree() {
        // Two Aurora Skies sims 1.6 m apart part at the 16 m node.
        let first = index_node([759.7178, 17.6, 1222.4166], HUMAN_BOUNDING_RADIUS).unwrap();
        let second = index_node([761.2871, 17.6, 1222.3741], HUMAN_BOUNDING_RADIUS).unwrap();
        assert_eq!(first.0.len(), 10);
        assert_eq!(second.0.len(), 10);
        assert_eq!(first.0[..7], second.0[..7]);
        assert!(first < second);
        // The root's first quadrant is the low x, low z one.
        assert_eq!(index_node([10.0, 0.0, 10.0], 1.0).unwrap().0[0], 0);
        assert_eq!(index_node([3000.0, 0.0, 10.0], 1.0).unwrap().0[0], 1);
        assert_eq!(index_node([10.0, 0.0, 3000.0], 1.0).unwrap().0[0], 2);
        // The loose bound takes a shape on the centre line into the low child.
        assert_eq!(index_node([2048.0, 0.0, 2048.0], 2.0).unwrap().0[0], 0);
        assert_eq!(
            index_node([2048.0, 0.0, 2048.0], 1000.0).unwrap().0,
            Vec::<u8>::new()
        );
        // A larger bounding circle stops higher in the tree.
        let wide = index_node([759.7178, 17.6, 1222.4166], 2.0).unwrap();
        assert!(wide.0.len() < first.0.len() && first.0.starts_with(&wide.0));
        assert_eq!(index_node([-1.0, 0.0, 10.0], 1.0), None);
        assert_eq!(index_node([10.0, 5000.0, 10.0], 1.0), None);
        assert_eq!(index_node([10.0, 0.0, 10.0], 4096.0), None);
    }
    use oh_dbpf::Tgi;
    use oh_world::native_objects::NativeSpatialComponents;

    #[test]
    fn transform_rows_follow_the_native_row_layout() -> Result<()> {
        use anyhow::Context as _;
        use oh_world::native_objects::{NativeObjectState, NativeObjects, NativeTransform};
        let half = std::f32::consts::FRAC_1_SQRT_2;
        // A quarter turn about Y maps local +Z to world +X.
        let world = NativeObjects::from_saved([NativeObjectState {
            guid: 11,
            group: 99,
            group_origin: [0.; 3],
            group_heading: 0.,
            destination_frame: Some(oh_world::native_objects::NativeGroupFrame::default()),
            spatial: NativeSpatialComponents::default(),
            sacs: false,
            audio: false,
            lighting_dimmer: None,
            catalog: None,
            preset: None,
            visual: None,
            slot_resource: None,
            managed_record: None,
            location: None,
            transform: Some(NativeTransform {
                position: [1.0, 2.0, 3.0],
                rotation: [0.0, half, 0.0, half],
                parent: None,
            }),
        }])?;
        let rows = transform_rows(world.world_pose(11).context("pose")?);
        let expected = [
            [0.0, 0.0, -1.0, 0.0],
            [0.0, 1.0, 0.0, 0.0],
            [1.0, 0.0, 0.0, 0.0],
            [1.0, 2.0, 3.0, 1.0],
        ];
        for (row, expected) in rows.iter().zip(expected) {
            for (value, expected) in row.iter().zip(expected) {
                assert!((value - expected).abs() < 1e-5, "{rows:?}");
            }
        }
        Ok(())
    }

    #[test]
    fn box_query_uses_only_the_shape_center_and_includes_the_boundary() {
        assert_eq!(
            record_in_range([1.0, 1.0, 1.0], 0.0, [2.0, 1.0, 1.0], 1.0, 0.0),
            Some(true)
        );
        assert_eq!(
            record_in_range([1.0, 1.0, 1.0], 0.0, [2.0, 1.25, 1.0], 1.0, 0.0),
            Some(false)
        );
    }

    #[test]
    fn human_query_uses_the_shape_center_and_lower_point() {
        // Capsule centre 0.9 above the feet at (25, 0, 16).
        let centre = [25.0, 0.9, 16.0];
        let drop = -HUMAN_HALF_HEIGHT;
        assert_eq!(
            record_in_range(centre, drop, [26.0, 0.9, 16.0], 1.0, 0.0),
            Some(true)
        );
        assert_eq!(
            record_in_range(centre, drop, [26.01, 0.9, 16.0], 1.0, 0.0),
            Some(false)
        );
        // The lower point lies a half height below the centre, at the feet.
        assert_eq!(
            record_in_range(centre, drop, [25.0, -0.01, 16.0], 0.02, 0.0),
            Some(true)
        );
        assert_eq!(
            record_in_range(centre, drop, [25.0, 0.45, 16.0], 0.4, 0.0),
            Some(false)
        );
    }

    #[test]
    fn exposes_placed_objects_but_rejects_unrestored_native_payloads() -> Result<()> {
        let _fixture = super::TEST_WORLD
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let guid = 0x1234_5678_8765_4321;
        let unplaced = NativeLocation {
            flags: 0,
            x: 0.0,
            z: 0.0,
            level: i32::MAX,
        };
        let placed = NativeLocation {
            flags: 2,
            x: 2.5,
            z: 1.5,
            level: -2,
        };
        let fixture = |sacs, steering, location| {
            let root = NativeObjectState {
                guid,
                group: 99,
                group_origin: [0.; 3],
                group_heading: 0.,
                destination_frame: None,
                spatial: NativeSpatialComponents {
                    steering,
                    footprint: true,
                    physics_visible_for_los: Some(false),
                    ..Default::default()
                },
                sacs,
                audio: false,
                lighting_dimmer: Some(1.5),
                catalog: Some(Tgi {
                    type_id: 0x1122_3344,
                    group: 0x5566_7788,
                    instance: 0x0102_0304_0506_0708,
                }),
                preset: None,
                visual: None,
                slot_resource: None,
                managed_record: Some(11),
                location: Some(location),
                transform: None,
            };
            let child = NativeObjectState {
                guid: guid + 2,
                managed_record: None,
                spatial: NativeSpatialComponents {
                    model: true,
                    ..root.spatial
                },
                transform: Some(oh_world::native_objects::NativeTransform {
                    position: [0.; 3],
                    rotation: [0., 0., 0., 1.],
                    parent: Some(oh_world::native_objects::NativeParent {
                        guid,
                        slot_hash: 9,
                        flags: [1, 0],
                    }),
                }),
                location: Some(NativeLocation {
                    flags: location.flags | 2,
                    ..location
                }),
                ..root.clone()
            };
            let inventory = NativeObjectState {
                guid: guid + 4,
                group: 59,
                destination_frame: Some(Default::default()),
                managed_record: Some(12),
                location: Some(unplaced),
                transform: Some(oh_world::native_objects::NativeTransform {
                    position: [-20_000.0; 3],
                    rotation: [0.0, 0.0, 0.0, 1.0],
                    parent: None,
                }),
                ..root.clone()
            };
            NativeObjects::from_saved([root, child].into_iter().chain(sacs.then_some(inventory)))
        };
        let binding = SavedScriptBinding {
            guid,
            managed_record: 11,
            task_stack_index: 12,
        };
        let world = fixture(false, false, unplaced)?;
        let reader = SavedNativeReader::mount(
            world,
            [binding],
            vec![
                Some(SavedPayload::Unsupported(0x1122)),
                None,
                Some(SavedPayload::Unsupported(0x3344)),
            ],
            57,
            vec![
                SavedLotBinding {
                    id: 99,
                    editable: 1,
                    reserved: 0,
                },
                SavedLotBinding {
                    id: 98,
                    editable: 1,
                    reserved: 0,
                },
            ],
            HashMap::new(),
            #[cfg(native_stubs)]
            None,
        )?;
        let handle = reader.handle();
        assert!(can_post_load(handle));
        #[cfg(native_stubs)]
        {
            use oh_world::native_objects::appearance::Appearance;
            let model = guid + 2;
            READERS
                .lock()
                .unwrap()
                .active
                .as_mut()
                .unwrap()
                .world
                .restore_appearance(model, Appearance::from_catalog(true, true));
            add_object_to_scene(model);
            add_object_to_scene(guid + 9);
            let mut readers = READERS.lock().unwrap();
            let active = readers.active.as_mut().unwrap();
            assert_eq!(active.world.model_draw_state(model).unwrap().revision, 0);
            active.world.advance_material_blends(0.);
            report_unmanaged(active);
            assert_eq!(active.world.model_draw_state(model).unwrap().revision, 1);
            assert!(!active
                .unimplemented
                .contains_key("World_AddObjectToSceneImpl"));
        }
        #[cfg(native_stubs)]
        #[allow(unsafe_code)]
        let mut camera_view = {
            use crate::saved_camera::SavedCameraView;
            use camera::{openhood_get_saved_camera_v1, set_position_and_target};

            let eye = [5.0, 4.0, 3.0];
            let target = [7.0, 6.0, 8.0];
            let mut pose = SavedCameraView {
                eye: [0.0; 3],
                target: [0.0; 3],
            };
            assert_eq!(unsafe { openhood_get_saved_camera_v1(&mut pose) }, 0);
            assert_eq!(camera::is_map_view_mode_enabled(), 0);
            set_position_and_target(eye, target);
            assert_eq!(unsafe { openhood_get_saved_camera_v1(&mut pose) }, 1);
            assert_eq!(pose, SavedCameraView { eye, target });
            set_position_and_target(target, target);
            assert_eq!(unsafe { openhood_get_saved_camera_v1(&mut pose) }, 1);
            assert_eq!(pose, SavedCameraView { eye, target });

            use camera::{load_tuning, tuning, CameraTuning};
            load_tuning(2, Some(Some(vec![1.0, 2.5])), 1);
            load_tuning(0, Some(None), 0);
            load_tuning(4, Some(Some(vec![9.0])), 1);
            assert_eq!(
                tuning(2),
                Some(CameraTuning {
                    values: vec![1.0, 2.5],
                    flag: true
                })
            );
            assert_eq!(
                tuning(0),
                Some(CameraTuning {
                    values: Vec::new(),
                    flag: false
                })
            );
            assert_eq!(tuning(4), None);
            assert!(can_post_load(handle));
            pose
        };
        assert_eq!(
            oh_saved_lot_spatial_readiness(99),
            LotDetailStatus::Unknown as i32
        );
        assert_eq!(
            oh_saved_lot_spatial_readiness(98),
            LotDetailStatus::Complete as i32
        );
        assert_eq!(
            oh_saved_lot_spatial_readiness(97),
            LotDetailStatus::Unknown as i32
        );
        assert_eq!(global_object_manager_id(), 57);
        change_stair_state(0, guid, 1);
        change_stair_state(u64::MAX, guid, 0);
        change_stair_state(guid, 99, 1); // A placed object ID cannot substitute for the lot ID.
        assert!(can_post_load(handle));
        let jazz = Tgi {
            type_id: oh_formats::save_native::sacs::GRAPH_TYPE,
            group: 2,
            instance: 1,
        };
        assert_eq!(
            acquire_driver_with(0, jazz, -2, |_| unreachable!()),
            (-9_i32) as u32
        );
        assert_eq!(
            acquire_driver_with(guid, jazz, -2, |_| unreachable!()),
            (-8_i32) as u32
        );
        assert_eq!(object_is_valid(guid), 1);
        assert_eq!(light_dimmer(guid), 1.5);
        assert_eq!(light_dimmer(guid + 1), 0.0);
        set_light_dimmer(guid, 1.5);
        set_light_dimmer(guid, 2.0);
        assert_eq!(light_dimmer(guid), 2.0);
        assert_eq!(parent_id(guid), 0);
        assert_eq!(parent_id(guid + 1), 0);
        assert_eq!(parent_id(guid + 2), guid);
        #[cfg(native_stubs)]
        for id in [0, guid + 1, guid] {
            assert_eq!(slot_obstruction(id, 0, true, [0, 0], 17, 0, false), 8);
            assert_eq!(
                idle_at_current_location(id, || panic!("unexpected array read"), 0.25, 0x2110),
                0
            );
        }
        assert_eq!(object_location(guid), Some((0, i32::MAX, -1)));
        assert_eq!(object_location(guid + 2), Some((0, i32::MAX, -1)));
        assert_eq!(object_location(0), None);
        #[cfg(native_stubs)]
        {
            assert_eq!(object_manager_id(guid), 99);
            move_object_to_manager(guid + 2, 99);
            move_object_to_manager(0, 99);
            assert_eq!(parent_id(guid + 2), guid);
            assert_eq!(object_manager_id(guid + 2), 99);
        }
        assert!(can_post_load(handle));
        assert_eq!(
            object_resource_key(guid),
            [0x44, 0x33, 0x22, 0x11, 0x88, 0x77, 0x66, 0x55, 8, 7, 6, 5, 4, 3, 2, 1]
        );
        assert_eq!(reader.bindings(), [binding]);
        assert_eq!(
            reader.lots().iter().map(|lot| lot.id).collect::<Vec<_>>(),
            [99, 98]
        );
        assert_eq!(reader.object_count(), 2);
        assert_eq!(handle >> 24, 0x41);
        assert_eq!(load_object(handle, 0), INVALID_NATIVE_OBJECT);
        assert_eq!(load_object(handle, 0), INVALID_NATIVE_OBJECT);
        assert_eq!(load_object(handle, 1), INVALID_NATIVE_OBJECT);
        assert_eq!(load_object(handle, 2), INVALID_NATIVE_OBJECT);
        assert_eq!(load_object(handle, 17), INVALID_NATIVE_OBJECT);
        assert_eq!(load_object(handle, -1), INVALID_NATIVE_OBJECT);
        assert_eq!(load_object(0, 17), INVALID_NATIVE_OBJECT);
        let unresolved = reader.unresolved()?;
        assert_eq!(unresolved.missing, 2);
        assert_eq!(unresolved.unrestored, [(0x1122, 2), (0x3344, 1)].into());
        assert!(!can_post_load(handle));
        change_stair_state(99, guid, 1);
        change_stair_state(57, guid, 0);
        assert_eq!(
            reader
                .unsupported_calls()?
                .get("World_ChangeStairStateImpl"),
            Some(&2)
        );
        #[cfg(native_stubs)]
        {
            use oh_dbpf::{Package, PackageWriter};
            let model = guid + 2;
            let key = model_key(7, 0x0800_0000, |_| unreachable!());
            let proxy = Tgi {
                type_id: oh_formats::types::VPXY,
                ..key
            };
            let mut package = PackageWriter::new();
            package.add(key, b"invalid model", false)?;
            package.add(proxy, b"invalid bounds", false)?;
            let alternate = Tgi {
                instance: 0x8000_0bad_0102_0304,
                group: 0,
                ..key
            };
            package.add(alternate, b"invalid alternate", false)?;
            package.add(
                Tgi {
                    type_id: oh_formats::types::VPXY,
                    ..alternate
                },
                b"invalid alternate bounds",
                false,
            )?;
            let package = std::sync::Arc::new(Package::from_bytes(package.finish()?)?);
            let _mount = crate::save_resource_scope::mount_saved_world(package, None, None)?;
            let catalog = object_resource_key(model);
            let raw = crate::resources::managed_key_bytes(Some(alternate));
            object_set_model_key(model, crate::resources::managed_key(raw));
            object_set_model_key(model, alternate);
            assert_eq!(
                reader.unsupported_calls()?.get("World_ObjectSetModelKey"),
                Some(&1)
            );
            assert_eq!(object_resource_key(model), catalog);
            assert_eq!(
                READERS
                    .lock()
                    .unwrap()
                    .active
                    .as_ref()
                    .unwrap()
                    .world
                    .saved_model_source(model),
                Some(alternate)
            );
            object_set_model(model, 7, 0x0800_0000);
            object_set_model(model, 7, 0x0800_0000);
            object_set_model_key(model, key);
            assert_eq!(
                reader.unsupported_calls()?.get("World_ObjectSetModelKey"),
                Some(&1)
            );
            assert_eq!(
                reader.unsupported_calls()?.get("World_ObjectSetModel"),
                Some(&1)
            );
            let readers = READERS.lock().unwrap();
            let world = &readers.active.as_ref().unwrap().world;
            assert_eq!(world.saved_model_source(model), Some(key));
            assert_eq!(world.model_bounds_source(model), None);
        }
        #[cfg(native_stubs)]
        {
            move_object_to_manager(guid + 2, 57);
            assert_eq!(object_manager_id(guid + 2), 99);
            assert_eq!(
                reader
                    .unsupported_calls()?
                    .get("World_MoveObjectToObjectManager"),
                Some(&1)
            );
        }
        use oh_world::native_objects::FootprintLockChange::{Add, Clear, Remove};
        let high_key = 0x880f_00e0_9464_10b0;
        change_footprint_lock(guid + 1, Add(0, high_key));
        change_footprint_lock(guid, Remove(0, high_key));
        change_footprint_lock(guid, Clear);
        assert!(!reader
            .unsupported_calls()?
            .contains_key("RouteManager_FootprintAddLockKey"));
        change_footprint_lock(guid, Add(7, high_key)); // allocates the lock
        assert_eq!(footprint_has_lock_key(guid, 7, high_key), 0);
        change_footprint_lock(guid, Add(0, high_key));
        change_footprint_lock(guid, Add(0, high_key)); // duplicate
        change_footprint_lock(guid, Add(1, 0));
        assert_eq!(footprint_has_lock_key(guid, 0, high_key), 1);
        assert_eq!(footprint_has_lock_key(guid + 2, 0, high_key), 0);
        assert_eq!(footprint_has_lock_key(guid, 1, high_key), 0);
        assert_eq!(
            reader
                .unsupported_calls()?
                .get("RouteManager_FootprintAddLockKey"),
            Some(&3)
        );
        change_footprint_lock(guid, Remove(1, high_key));
        change_footprint_lock(guid, Remove(0, high_key));
        assert_eq!(footprint_has_lock_key(guid, 0, high_key), 0);
        assert_eq!(footprint_has_lock_key(guid, 1, 0), 1);
        change_footprint_lock(guid, Add(0, high_key));
        change_footprint_lock(guid, Clear);
        assert_eq!(footprint_has_lock_key(guid, 1, 0), 0);
        assert_eq!(footprint_has_lock_key(guid, 0, high_key), 0);
        change_footprint_lock(guid, Clear);
        assert_eq!(
            reader
                .unsupported_calls()?
                .get("RouteManager_FootprintClearLockKeys"),
            Some(&1)
        );
        drop(reader);
        #[cfg(native_stubs)]
        #[allow(unsafe_code)]
        {
            assert_eq!(
                unsafe { camera::openhood_get_saved_camera_v1(&mut camera_view) },
                0
            );
            assert_eq!(camera::is_map_view_mode_enabled(), 0);
        }
        assert_eq!(global_object_manager_id(), 0);
        assert_eq!(object_is_valid(guid), 0);
        assert_eq!(object_resource_key(guid), [0; 16]);
        assert_eq!(load_object(handle, 17), INVALID_NATIVE_OBJECT);
        use oh_formats::save_native::{
            route::{Filter, Route},
            sacs::{Driver, GraphDefinitions},
        };
        use std::sync::Arc;
        let route = SavedRoute::from_payloads(
            Route {
                initial_arrays: Default::default(),
                object_fields: [0; 2],
                following_array: Vec::new(),
                routing_words: [0; 3],
                filter_words: [0; 4],
                filter: Filter {
                    leading_objects: [0x10, 0, 0],
                    leading_lists: Default::default(),
                    trailing_object: 0,
                    trailing_list: Vec::new(),
                },
                flags: 0,
                matrix: None,
                goal_ordinal: None,
                positions: Vec::new(),
                position_objects: Vec::new(),
                position_flag: None,
                final_word: 0,
            },
            None,
        );
        let graph = Arc::new(GraphDefinitions {
            flags: 0,
            clip_names: Default::default(),
            transitions: Default::default(),
            priority: 0,
            overlay: 0,
            name: 1,
            actors: [2].into(),
            parameters: [(3, 4)].into(),
            states: Default::default(),
            empty_states: Default::default(),
            play_states: Default::default(),
        });
        let driver = SavedDriver::new(
            Driver {
                graph: Tgi {
                    type_id: oh_formats::save_native::sacs::GRAPH_TYPE,
                    group: 0,
                    instance: 1,
                },
                priority: None,
                header_reserved: 0,
                extra_options: Vec::new(),
                actors: Vec::new(),
                selected_actor: 0,
                parameter_flags: [0; 2],
                parameters: vec![(3, 7)],
                text_parameters: Vec::new(),
            },
            Arc::clone(&graph),
        )?;
        let replacement = SavedNativeReader::mount(
            fixture(true, false, placed)?,
            [binding],
            vec![
                Some(SavedPayload::Route(Box::new(route).into())),
                Some(SavedPayload::Driver(Box::new(driver))),
            ],
            59,
            vec![SavedLotBinding {
                id: 99,
                editable: 1,
                reserved: 0,
            }],
            HashMap::from([(
                guid,
                SavedPlacedLocation {
                    lot: 99,
                    level: placed.level,
                    room: Some(-1),
                },
            )]),
            #[cfg(native_stubs)]
            None,
        )?;
        let replacement_handle = replacement.handle();
        assert_ne!(replacement_handle, handle);
        assert_eq!(object_location(guid), Some((99, -2, -1)));
        assert_eq!(load_object(handle, 17), INVALID_NATIVE_OBJECT);
        assert!(replacement.unresolved()?.is_empty());
        #[cfg(native_stubs)]
        {
            let book = guid + 4;
            assert_eq!(object_manager_id(book), 59);
            assert_eq!(object_location(book), Some((0, i32::MAX, -1)));
            move_object_to_manager(book, 99);
            move_object_to_manager(book, 99);
            assert_eq!(object_manager_id(book), 99);
            assert_eq!(object_location(book), Some((99, i32::MAX, -1)));
            assert_eq!(object_lot_id(book), 99);
            assert_eq!(object_level(book), i32::MAX);
            assert_eq!(object_room_id(book), -1);
            assert_eq!(parent_id(book), 0);
            let object = with_object(book, |state| (state.group, state.transform)).unwrap();
            assert_eq!(object.0, 59);
            assert_eq!(object.1.unwrap().position, DETACHED_POSITION);
            assert!(!replacement
                .unsupported_calls()?
                .contains_key("World_MoveObjectToObjectManager"));
            // Identical XYZ still refresh Location after an inventory manager change.
            set_object_position(book, DETACHED_POSITION);
            assert_eq!(object_manager_id(book), 59);
            assert_eq!(object_location(book), Some((0, i32::MAX, -1)));
            assert_eq!(with_object(book, |state| state.transform), Some(object.1));
            let revisions = || {
                let readers = READERS.lock().unwrap();
                let reader = readers.active.as_ref().unwrap();
                (
                    reader.manager_adds,
                    reader.query_revision,
                    reader.world.revision(),
                )
            };
            let after_return = revisions();
            set_object_position(book, DETACHED_POSITION);
            assert_eq!(revisions(), after_return);
            assert!(!replacement
                .unsupported_calls()?
                .contains_key("Objects_SetPosition"));
        }

        let route = load_object(replacement_handle, 0);
        let other_route = load_object(replacement_handle, 0);
        let driver = load_object(replacement_handle, 1);
        assert_eq!(route >> 24, 0x25);
        assert_eq!(driver >> 24, 0x20);
        assert_ne!(route, other_route);
        assert_eq!(
            with_route(route, |item| item.get_option(0x10, false)),
            Some(true)
        );
        assert_eq!(
            with_route(route, |item| item.set_option(0x10, false, false)),
            Some(true)
        );
        assert_eq!(
            with_route(other_route, |item| item.get_option(0x10, false)),
            Some(false)
        );
        #[cfg(native_stubs)]
        {
            let mut readers = READERS.lock().unwrap();
            routes::tests::check_mounted_search(readers.active.as_mut().unwrap(), route, guid);
            drop(readers);
            routes::follow::check_mounted_motion(route, guid);
            routes::tests::check_reentrant_portal_event(route);
            routes::tests::check_portal_query();
            routes::tests::check_batch_stops_on_a_world_change(guid);
        }
        assert_eq!(with_driver(driver, |item| item.param(3)), Some(7));
        let appearance =
            oh_world::native_objects::appearance::Appearance::from_catalog(false, false);
        #[cfg(native_stubs)]
        let description = crate::download_content::generate_guid();
        let first = stage_object(jazz, None, None, None, false, appearance)?;
        #[cfg(native_stubs)]
        {
            assert_eq!(first.guid, description + 16);
            assert_eq!(crate::download_content::generate_guid(), first.guid + 16);
        }
        #[cfg(native_stubs)]
        let script = CreatedScript {
            class_name: "Sample".into(),
            allow_catalog_class_update: false,
        };
        #[cfg(native_stubs)]
        {
            stage_script(first, script.clone())?;
            assert!(stage_script(first, script.clone()).is_err());
            assert_eq!(object_position(first.guid), [0.; 3]);
            assert_eq!(object_display_position(first.guid), [0.; 3]);
            assert_eq!(object_forward(first.guid), [0., 0., 1.]);
            assert_eq!(&object_transform(first.guid)[48..60], &[0; 12]);
            assert_eq!(slot_enabled(first.guid, 5), 0);
            assert_eq!(enable_slot(first.guid, 5, 0), 0);
            let empty = stage_object(jazz, None, Some(None), None, true, appearance)?;
            assert_eq!(enable_slot(empty.guid, 5, 0), 1);
            assert_eq!(slot_enabled(empty.guid, 5), 1);
            assert_eq!(enable_slot(empty.guid, 0, 0), 1);
            assert_eq!(slot_enabled(empty.guid, 0), 1);
            rollback_object(empty);
            assert_eq!(slot_enabled(empty.guid, 0), 0);
        }
        assert_eq!(detach_from_parent(first.guid), 0);
        assert_eq!(parent_id(first.guid), 0);
        assert_eq!(first.guid & 15, 0);
        assert!(can_get_proxy(first.guid, true));
        assert!(!can_get_proxy(first.guid, false));
        assert_eq!(object_location(first.guid), Some((0, i32::MAX, -1)));
        #[cfg(native_stubs)]
        {
            assert_eq!(object_lot_id(first.guid), 0);
            assert_eq!(object_level(first.guid), i32::MAX);
            assert_eq!(object_room_id(first.guid), -1);
        }
        rollback_object(first);
        assert_eq!(object_is_valid(first.guid), 0);
        assert!(!publish_object(first));

        let slot_resource = Tgi {
            type_id: oh_formats::lot::RSLT_TYPE,
            ..jazz
        };
        let created = stage_object(
            jazz,
            None,
            Some(Some(slot_resource)),
            None,
            true,
            appearance,
        )?;
        assert_ne!(created.guid, first.guid);
        #[cfg(native_stubs)]
        {
            assert!(stage_script(first, script.clone()).is_err());
            stage_script(created, script.clone())?;
            assert_eq!(object_position(created.guid), DETACHED_POSITION);
            assert_eq!(object_display_position(created.guid), DETACHED_POSITION);
            assert_eq!(object_forward(created.guid), [0., 0., 1.]);
            let matrix = object_transform(created.guid);
            let matrix: [f32; 16] = std::array::from_fn(|i| {
                f32::from_le_bytes(matrix[4 * i..4 * i + 4].try_into().unwrap())
            });
            assert_eq!(
                &matrix[..12],
                &[1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1., 0.]
            );
            assert_eq!(&matrix[12..15], &DETACHED_POSITION);
            assert_eq!(matrix[15], 1.);
            assert!(replacement.unsupported_calls()?.is_empty());
        }
        assert_eq!(
            crate::saved_native_reader::initialization_complete(first.guid),
            1
        );
        assert_eq!(
            crate::saved_native_reader::initialization_complete(created.guid),
            0
        );
        assert!(publish_object(created));
        assert_eq!(
            crate::saved_native_reader::initialization_complete(created.guid),
            1
        );
        assert_eq!(detach_from_parent(created.guid), 0);
        assert_eq!(
            with_object(created.guid, |object| object.slot_resource),
            Some(Some(slot_resource))
        );
        assert!(can_post_load(replacement_handle));
        assert!(can_get_proxy(created.guid, false));
        #[cfg(native_stubs)]
        {
            let readers = READERS.lock().unwrap();
            let dynamic = &readers.active.as_ref().unwrap().dynamic[&created.guid];
            assert_eq!(dynamic.script.as_ref(), Some(&script));
            drop(readers);
            assert_eq!(object_manager_id(created.guid), 0);
            // A created inventory item joins the manager of its owner and
            // follows it from lot to lot without entering the world.
            let item = stage_object(jazz, None, None, None, true, appearance)?;
            stage_script(item, script.clone())?;
            assert!(publish_object(item));
            let item = item.guid;
            {
                let mut readers = READERS.lock().unwrap();
                let reader = readers.active.as_mut().unwrap();
                reader.lot_ids.insert(98);
                location_events::start(reader);
            }
            for (manager, lot) in [(99, 99), (98, 98), (59, 0), (99, 99)] {
                move_object_to_manager(item, manager);
                assert_eq!(object_manager_id(item), manager);
                assert_eq!(object_location(item), Some((lot, i32::MAX, -1)));
                assert_eq!(object_position(item), DETACHED_POSITION);
                let mut readers = READERS.lock().unwrap();
                let update = location_events::next(readers.active.as_mut().unwrap());
                assert_eq!(update.map(|u| (u.object, u.lot)), Some((item, lot)));
            }
            assert!(replacement.unsupported_calls()?.is_empty());
            assert_eq!(destroy_dynamic(item), Some(true));
            let position = [33.0, 9.0, 12.0];
            assert_eq!(
                add_object_to_managers(created.guid, 59, position, [-1.0, 0.0, 0.0],),
                1
            );
            assert_eq!(object_manager_id(created.guid), 59);
            assert!((object_forward(created.guid)[0] + 1.).abs() < 1.0e-6);
            assert_eq!(
                &object_transform(created.guid)[48..52],
                &position[0].to_le_bytes()
            );
            // This prototype has neither VisualState nor Footprint.
            set_object_hidden(created.guid, u32::MAX);
            assert_eq!(object_hidden_flags(created.guid), 0);
            assert_eq!(object_position(created.guid), position);
            assert_eq!(object_display_position(created.guid), position);
            static FOLLOW_EVENTS: std::sync::Mutex<Vec<(u64, u32, u64)>> =
                std::sync::Mutex::new(Vec::new());
            extern "system" fn follow_event(guid: u64, enabled: u32) {
                // Script handlers can ask for the current target again.
                let current = camera::object_follow_id();
                FOLLOW_EVENTS.lock().unwrap().push((guid, enabled, current));
            }
            assert_eq!(
                camera::oh_camera_enable_follow_events(Some(follow_event)),
                1
            );
            assert_eq!(camera::object_follow_id(), 0);
            camera::set_position_and_target([35., 10., 15.], [32., 9., 12.]);
            camera::enable_object_follow(created.guid, [0., 0., 1.]);
            assert_eq!(camera::object_follow_id(), created.guid);
            {
                let mut readers = READERS.lock().unwrap();
                let reader = readers.active.as_mut().unwrap();
                assert_eq!(reader.applied_camera.unwrap().target, [32., 9., 12.]);
                assert!(reader
                    .world
                    .set_dynamic_position(created.handle, [35., 9., 12.]));
                assert!(!camera::update_follow(reader));
                assert_eq!(reader.applied_camera.unwrap().target, [34., 9., 12.]);
                assert_eq!(reader.applied_camera.unwrap().eye, [37., 10., 15.]);
                assert!(reader.world.set_dynamic_position(created.handle, position));
                assert!(!camera::update_follow(reader));
            }
            camera::enable_object_follow(0xdead_beef, [0.; 3]);
            assert_eq!(camera::object_follow_id(), 0);
            camera::enable_object_follow(created.guid, [0.; 3]);
            camera::disable_object_follow();
            assert_eq!(camera::object_follow_id(), 0);
            camera::disable_object_follow();
            assert_eq!(
                *FOLLOW_EVENTS.lock().unwrap(),
                [
                    (created.guid, 1, created.guid),
                    (created.guid, 0, created.guid),
                    (created.guid, 1, created.guid),
                    (created.guid, 0, created.guid),
                ]
            );
            // The route manager keeps whatever owner it is given, even an unknown GUID.
            assert_eq!(set_ocean_portal_owner(0xdead_beef), 1);
            assert_eq!(set_ocean_portal_owner(guid), 1);
            let readers = READERS.lock().unwrap();
            assert_eq!(
                readers.active.as_ref().unwrap().ocean_portal_owner,
                Some(guid)
            );
            let world = &readers.active.as_ref().unwrap().world;
            let pose = world.world_pose(created.guid).unwrap();
            assert_eq!(pose.position, position);
            assert_eq!(pose.transform_point([0.0, 0.0, 1.0]), [32.0, 9.0, 12.0]);
        }
        assert_eq!(
            acquire_driver_with(guid, jazz, -2, |_| Ok(None)),
            (-9_i32) as u32
        );
        let fresh = acquire_driver_with(guid, jazz, -2, |key| {
            assert_eq!(key, jazz);
            Ok(Some(graph))
        });
        let other = acquire_driver_with(guid, jazz, -2, |_| unreachable!());
        assert_eq!(fresh >> 24, 0x20);
        assert_ne!(fresh, other);
        assert_ne!(fresh, driver);
        assert_eq!(with_driver(fresh, |item| item.param(3)), Some(4));
        with_driver(fresh, |item| item.set_param(3, 5));
        assert_eq!(with_driver(other, |item| item.param(3)), Some(4));
        assert_eq!(with_driver(driver, |item| item.param(3)), Some(7));
        release_object(fresh, 0x25);
        assert!(with_driver(fresh, |_| ()).is_some());
        release_object(fresh, 0x20);
        assert!(with_driver(fresh, |_| ()).is_none());

        let facial_idle = Tgi {
            type_id: jazz.type_id,
            group: 0,
            instance: 0xf145_7201_34d0_738e,
        };
        let actor = 0x050c_5d67;
        let enter = 0x8d31_b469;
        let facial = acquire_driver_with(guid, facial_idle, -2, |_| {
            Ok(Some(Arc::new(GraphDefinitions {
                flags: 0,
                clip_names: Default::default(),
                transitions: Default::default(),
                priority: 0,
                overlay: 0,
                name: 1,
                actors: [actor].into(),
                parameters: BTreeMap::new(),
                states: [enter].into(),
                empty_states: [enter].into(),
                play_states: Default::default(),
            })))
        });
        let cancelled = acquire_driver_with(guid, facial_idle, -2, |_| unreachable!());
        with_driver(facial, |item| item.set_actor(actor, guid));
        with_driver(cancelled, |item| item.set_actor(actor, guid));
        assert!(!has_pending_sacs());
        enter_sacs_state(cancelled, actor, enter);
        assert!(has_pending_sacs());
        release_object(cancelled, 0x20);
        // The host's component still carries the entry out.
        assert!(has_pending_sacs());
        assert_eq!(update_sacs(), 1);
        assert!(!has_pending_sacs());
        assert_eq!(sacs::request_state(cancelled, actor, enter, 0, 0, 0, 0), -2);
        assert_eq!(sacs::request_state(facial, actor, enter, 0, 0, 0, 0), -1);
        enter_sacs_state(facial, actor, enter);
        enter_sacs_state(facial, actor, enter);
        assert!(has_pending_sacs());
        assert_eq!(update_sacs(), 1);
        assert!(!has_pending_sacs());
        assert_eq!(update_sacs(), 0);
        assert_eq!(
            sacs::request_state(facial, actor.wrapping_add(1), enter, 0, 0, 0, 0),
            -5
        );
        assert_eq!(sacs::request_state(facial, actor, 19, 0, 0, 0, 0), -3);

        assert!(replacement.unresolved()?.is_empty());
        assert!(can_post_load(replacement_handle));
        assert_eq!(detach_from_parent(guid + 1), 0);
        assert!(can_post_load(replacement_handle));
        // This fixture has no resolved Transform on the parent. Keep the child attached.
        assert_eq!(detach_from_parent(guid + 2), 0);
        assert_eq!(parent_id(guid + 2), guid);
        assert_eq!(
            replacement
                .unsupported_calls()?
                .get("Slots_DetachFromParentImpl"),
            Some(&1)
        );
        record_unimplemented("SACS_PauseImpl");
        assert!(!can_post_load(replacement_handle));
        release_object(route, 0x20);
        assert!(with_route(route, |_| ()).is_some());
        release_object(route, 0x25);
        assert!(with_route(route, |_| ()).is_none());
        assert!(with_route(other_route, |_| ()).is_some());
        #[cfg(native_stubs)]
        {
            // Destroying a SACS owner releases the saved drivers its component
            // lists and the runtime drivers acquired on it, and nothing else.
            let mut readers = READERS.lock().unwrap();
            let reader = readers.active.as_mut().unwrap();
            reader.sacs_drivers.insert(guid, vec![-1, 1]);
            release_sacs_drivers(reader, guid + 1);
            assert!(reader.runtime_drivers.contains_key(&other));
            assert!(reader.object_handles.contains_key(&driver));
            release_sacs_drivers(reader, guid);
            assert!(reader.runtime_drivers.is_empty());
            assert!(reader.runtime_driver_hosts.is_empty());
            assert!(!reader.object_handles.contains_key(&driver));
            assert!(reader.object_handles.contains_key(&other_route));
            assert!(!reader.sacs_drivers.contains_key(&guid));
        }
        #[cfg(native_stubs)]
        {
            assert_eq!(disable_script(0)?, None);
            assert_eq!(disable_script(created.guid)?, Some(true));
            assert_eq!(disable_script(created.guid)?, Some(false));
            assert!(!can_get_proxy(created.guid, true));
            assert!(!can_get_proxy(created.guid, false));
            assert_eq!(object_manager_id(created.guid), 59);
            assert_eq!(object_position(created.guid), [33.0, 9.0, 12.0]);
            assert_eq!(destroy_dynamic(created.guid), Some(false));
            assert_eq!(disable_script(created.guid)?, None);
            assert_eq!(disable_script(guid)?, Some(true));
            assert!(!can_get_proxy(guid, false));
            assert_eq!(object_is_valid(guid), 1);
        }
        let mut next = None;
        let uncached = Tgi { group: 3, ..jazz };
        assert_eq!(
            acquire_driver_with(guid, uncached, -2, |_| {
                drop(replacement);
                next = Some(SavedNativeReader::mount(
                    fixture(true, true, placed)?,
                    [binding],
                    vec![],
                    60,
                    vec![],
                    HashMap::new(),
                    #[cfg(native_stubs)]
                    None,
                )?);
                Err(anyhow!("invalid graph from the retired world"))
            }),
            (-9_i32) as u32
        );
        let next = next.context("replacement world was not mounted")?;
        record_initialization_stub("unimplemented test import");
        assert!(can_post_load(next.handle()));
        assert!(!begin_initialization(replacement_handle));
        assert!(begin_initialization(next.handle()));
        assert_eq!(visible_for_los(guid, Some(false)), 1);
        assert_eq!(visible_for_los(guid, None), 0);
        assert!(can_post_load(next.handle()));
        assert_eq!(visible_for_los(guid, Some(true)), 1);
        assert_eq!(visible_for_los(guid, None), 1);
        assert!(next.unsupported_calls()?.is_empty());
        record_initialization_stub("unimplemented test import");
        assert_eq!(
            next.unsupported_calls()?.get("unimplemented test import"),
            Some(&1)
        );
        #[cfg(native_stubs)]
        assert_eq!(
            idle_at_current_location(guid, || Some(None), 0.25, 0x2110),
            0
        );
        assert!(!can_post_load(next.handle()));
        drop(next);
        assert!(with_route(other_route, |_| ()).is_none());
        assert!(with_driver(driver, |_| ()).is_none());
        assert!(with_driver(other, |_| ()).is_none());
        assert_eq!(object_location(guid), None);
        Ok(())
    }

    #[test]
    fn script_binding_layout_matches_managed_probe() {
        use std::mem::{offset_of, size_of};

        assert_eq!(size_of::<SavedScriptBinding>(), 16);
        assert_eq!(offset_of!(SavedScriptBinding, guid), 0);
        assert_eq!(offset_of!(SavedScriptBinding, managed_record), 8);
        assert_eq!(offset_of!(SavedScriptBinding, task_stack_index), 12);
        assert_eq!(size_of::<SavedLotBinding>(), 16);
        assert_eq!(offset_of!(SavedLotBinding, id), 0);
        assert_eq!(offset_of!(SavedLotBinding, editable), 8);
        assert_eq!(offset_of!(SavedLotBinding, reserved), 12);
    }

    #[test]
    fn model_keys_carry_the_product_group() {
        let key = |instance: u64, group| Tgi {
            type_id: MODEL,
            group,
            instance,
        };
        let base = key(0x57_f589, 1);
        let expansion = key(0x0857_f589, 0x0800_0001);
        assert_eq!(model_key(0x57_f589, 0, |_| false), base);
        assert_eq!(model_key(0x57_f589, 0, |k| *k == base), base);
        assert_eq!(model_key(0x57_f589, 0, |k| *k == expansion), expansion);
        // An explicit expansion group is used without a lookup.
        assert_eq!(
            model_key(0x57_f589, 0x1000_0000, |_| unreachable!()),
            key(0x1057_f589, 0x1000_0001)
        );
    }

    #[cfg(native_stubs)]
    #[test]
    #[ignore = "requires the Aurora Skies save and installed world"]
    fn an_aurora_sidewalk_can_be_a_route_goal_when_roads_are_forbidden() -> anyhow::Result<()> {
        use crate::save_slot::IndexedSaveSlot;
        use crate::saved_world_routing::SavedWorldRouting;
        let path = std::env::var_os("OPENHOOD_BOOT_SAVE").unwrap();
        let slot = IndexedSaveSlot::open(std::path::Path::new(&path))?;
        let routing = SavedWorldRouting::open(&slot)?;
        let point = [1428.8386, 1519.505];
        let roads = routing.roads.as_ref().unwrap();
        assert!(roads.on_sidewalk(point, true));
        assert!(!roads.on_road(point));
        let _guard = super::TEST_WORLD
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let _mounted = super::SavedNativeReader::mount(
            oh_world::native_objects::NativeObjects::from_saved([])?,
            [],
            vec![],
            0x99,
            vec![],
            Default::default(),
            Some(routing),
        )?;
        let kind = {
            let readers = super::READERS.lock().unwrap();
            super::terrain_type_at(
                readers.active.as_ref().unwrap(),
                Some(slot.active_world()),
                point[0],
                point[1],
                0,
            )
        };
        assert_eq!(kind, Some(1));
        Ok(())
    }

    #[cfg(native_stubs)]
    #[test]
    fn terrain_off_lots_distinguishes_water_driving_lanes_and_sidewalks() {
        use oh_formats::world_roads::{Spline, WorldRoads};
        let mut routing = crate::saved_world_routing::routing_fixture(0, false);
        let ground = routing.heightmap.sample_height(8., 7.).unwrap();
        routing.sea_level = Some(ground);
        routing.roads = Some(crate::road_network::Roads::new(WorldRoads {
            roads: vec![Spline {
                points: [[2., 7.], [6., 7.], [10., 7.], [14., 7.]],
                texture_set: 0,
                flag: false,
                flag_b: false,
                flag_c: false,
                links: vec![],
            }],
            version: 13,
            ..Default::default()
        }));
        assert!(routing.roads.as_ref().unwrap().on_sidewalk([8., 12.], true));
        let _guard = super::TEST_WORLD
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let _mounted = super::SavedNativeReader::mount(
            oh_world::native_objects::NativeObjects::from_saved([]).unwrap(),
            [],
            vec![],
            0x99,
            vec![],
            Default::default(),
            Some(routing),
        )
        .unwrap();
        let at = |x, z, level| {
            let readers = super::READERS.lock().unwrap();
            super::terrain_type_at(readers.active.as_ref().unwrap(), None, x, z, level)
        };
        let set_sea = |sea| {
            let mut readers = super::READERS.lock().unwrap();
            readers
                .active
                .as_mut()
                .unwrap()
                .routing
                .as_mut()
                .unwrap()
                .sea_level = sea;
        };
        assert_eq!(at(8., 7., 0), Some(4));
        // Beyond both the heightmap and the width of the road.
        assert_eq!(at(-10., 7., 0), Some(2));
        assert_eq!(at(-10., 7., 1), Some(1));
        set_sea(Some(ground + 1.));
        assert_eq!(at(8., 7., 0), Some(2));
        assert_eq!(at(8., 7., -1), Some(4));
        set_sea(None);
        assert_eq!(at(8., 7., 0), Some(4));
        // Five metres from the road axis is a sidewalk.
        assert_eq!(at(8., 12., 0), Some(1));
        {
            let mut readers = super::READERS.lock().unwrap();
            readers
                .active
                .as_mut()
                .unwrap()
                .routing
                .as_mut()
                .unwrap()
                .roads = None;
        }
        assert_eq!(at(8., 7., 0), Some(1));
    }

    #[test]
    fn located_children_join_in_attachment_order_and_stop_at_missing_locations() {
        let children = |parent, out: &mut Vec<u64>| match parent {
            1 => out.extend([2, 3]),
            2 => out.push(4),
            _ => (),
        };
        assert_eq!(
            manager_joiners(1, children, |_| Some(true)),
            Some(vec![2, 4, 3])
        );
        assert_eq!(
            manager_joiners(1, children, |id| Some(id != 2)),
            Some(vec![4, 3])
        );
        assert_eq!(
            manager_joiners(1, children, |id| (id != 4).then_some(true)),
            None
        );
        assert_eq!(manager_joiners(5, children, |_| Some(true)), Some(vec![]));
        assert_eq!(
            manager_joiners(1, |_, out| out.push(1), |_| Some(true)),
            None
        );
    }

    #[test]
    fn a_manager_lists_loaded_objects_then_additions_in_join_order() {
        let list = manager_list([5, 3].into_iter(), [(2, 40), (1, 90)].into_iter());
        assert_eq!(list, [5, 3, 90, 40]);
    }
}

/// Differential tests of the cached query paths against the reference walk.
#[cfg(all(test, native_stubs))]
mod query_cache_tests {
    mod lot;
    mod range;
    use super::*;
    use oh_world::native_objects::{NativeObjectState, NativeSpatialComponents, NativeTransform};

    const GLOBAL: u64 = 57;
    const LOTS: [u64; 2] = [99, 98];

    struct Lcg(u64);

    impl Lcg {
        fn next(&mut self) -> u32 {
            self.0 = self
                .0
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            (self.0 >> 32) as u32
        }

        fn float(&mut self, low: f32, high: f32) -> f32 {
            low + (high - low) * (self.next() as f32 / u32::MAX as f32)
        }
    }

    /// Kinds of objects the world holds, by guid.
    struct Fixture {
        sims: Vec<u64>,
        dogs: Vec<u64>,
        objects: Vec<u64>,
    }

    fn world(
        rng: &mut Lcg,
        count: usize,
        span: f32,
    ) -> (NativeObjects, Fixture, HashMap<u64, SavedPlacedLocation>) {
        let mut states = Vec::new();
        let mut fixture = Fixture {
            sims: Vec::new(),
            dogs: Vec::new(),
            objects: Vec::new(),
        };
        let mut locations = HashMap::new();
        let origin = 700.0;
        for index in 0..count {
            let guid = 0x1000 + index as u64;
            let kind = rng.next() % 8;
            let group = match rng.next() % 4 {
                0 => LOTS[0],
                1 => LOTS[1],
                _ => GLOBAL,
            };
            let position = [
                rng.float(origin, origin + span),
                rng.float(0.0, 20.0),
                rng.float(origin, origin + span),
            ];
            // Some kind-6 objects sit in a slot of an earlier object.
            let parent = (kind == 6 && index > 0 && rng.next() % 2 == 0).then(|| {
                oh_world::native_objects::NativeParent {
                    guid: 0x1000 + u64::from(rng.next()) % index as u64,
                    slot_hash: 1,
                    flags: [0, 0],
                }
            });
            let transform = (kind != 7).then_some(NativeTransform {
                position,
                rotation: [0.0, 0.0, 0.0, 1.0],
                parent,
            });
            let sim = kind == 1 || kind == 2;
            let location = (rng.next() % 3 != 0).then_some(NativeLocation {
                flags: 0,
                x: 1.0,
                z: 1.0,
                level: 0,
            });
            if group == GLOBAL && location.is_some() && parent.is_none() && rng.next() % 2 == 0 {
                locations.insert(
                    guid,
                    SavedPlacedLocation {
                        lot: LOTS[(rng.next() % 2) as usize],
                        level: 0,
                        room: (rng.next() % 2 == 0).then_some((rng.next() % 3) as i16),
                    },
                );
            }
            states.push(NativeObjectState {
                guid,
                group,
                group_origin: [0.0; 3],
                group_heading: 0.0,
                // Most objects are placed; the rest have no known pose.
                destination_frame: (rng.next() % 8 != 0)
                    .then(oh_world::native_objects::NativeGroupFrame::default),
                spatial: NativeSpatialComponents {
                    physics_visible_for_los: (rng.next() % 10 != 0).then_some(true),
                    sim,
                    model: kind == 3 || kind == 4,
                    steering: kind == 4,
                    tree: kind == 5 || (kind == 3 && rng.next() % 4 == 0),
                    query_visible: rng.next() % 5 != 0,
                    ..Default::default()
                },
                lighting_dimmer: None,
                sacs: false,
                audio: false,
                catalog: None,
                preset: None,
                visual: (kind == 3 || kind == 4).then_some(Tgi {
                    type_id: 0x736884F1,
                    group: 0,
                    instance: 0,
                }),
                slot_resource: None,
                managed_record: (rng.next() % 12 != 0).then_some(index as u32),
                transform,
                location,
            });
            match kind {
                1 => fixture.sims.push(guid),
                2 => fixture.dogs.push(guid),
                _ => fixture.objects.push(guid),
            }
        }
        (
            NativeObjects::from_saved(states).expect("synthetic world"),
            fixture,
            locations,
        )
    }

    fn mount(
        world: NativeObjects,
        locations: HashMap<u64, SavedPlacedLocation>,
    ) -> SavedNativeReader {
        let lots = LOTS
            .iter()
            .map(|&id| SavedLotBinding {
                id,
                editable: 1,
                reserved: 0,
            })
            .collect::<Vec<_>>();
        SavedNativeReader::mount(world, [], Vec::new(), GLOBAL, lots, locations, None)
            .expect("mount synthetic world")
    }

    fn compare(rng: &mut Lcg, span: f32, queries: usize) {
        for _ in 0..queries {
            let center = [
                rng.float(650.0, 750.0 + span),
                rng.float(-5.0, 25.0),
                rng.float(650.0, 750.0 + span),
            ];
            let radius = match rng.next() % 4 {
                0 => 0.0,
                1 => rng.float(0.0, 8.0),
                2 => rng.float(0.0, 60.0),
                _ => rng.float(0.0, 2000.0),
            };
            let reference = QueryCandidates::from_reader(|reader, candidates| {
                range_candidates_reference(reader, center, radius, candidates)
            })
            .expect("reader");
            let cached = QueryCandidates::from_reader(|reader, candidates| {
                range_candidates_cached(reader, center, radius, candidates)
            })
            .expect("reader");
            assert_eq!(
                cached.confirmed, reference.confirmed,
                "{center:?} r {radius}"
            );
            assert_eq!(
                cached.uncertain, reference.uncertain,
                "{center:?} r {radius}"
            );
        }
        for lot in [LOTS[0], LOTS[1], GLOBAL, 1234] {
            for room in [-1, 0, 1, 2, 15, -2, 65_551] {
                let reference = QueryCandidates::from_reader(|reader, candidates| {
                    lot_candidates_reference(reader, lot, room, candidates)
                })
                .expect("reader");
                let cached = QueryCandidates::from_reader(|reader, candidates| {
                    lot_candidates_cached(reader, lot, room, candidates)
                })
                .expect("reader");
                assert_eq!(
                    cached.confirmed, reference.confirmed,
                    "lot {lot} room {room}"
                );
                assert_eq!(
                    cached.uncertain, reference.uncertain,
                    "lot {lot} room {room}"
                );
            }
        }
    }

    /// A global object with the given components, position and parent.
    fn placed(
        guid: u64,
        position: [f32; 3],
        spatial: NativeSpatialComponents,
        parent: Option<u64>,
    ) -> NativeObjectState {
        NativeObjectState {
            guid,
            group: GLOBAL,
            group_origin: [0.0; 3],
            group_heading: 0.0,
            destination_frame: Some(oh_world::native_objects::NativeGroupFrame::default()),
            spatial,
            lighting_dimmer: None,
            sacs: false,
            audio: false,
            catalog: None,
            preset: None,
            visual: None,
            slot_resource: None,
            managed_record: Some(guid as u32),
            transform: Some(NativeTransform {
                position,
                rotation: [0.0, 0.0, 0.0, 1.0],
                parent: parent.map(|guid| oh_world::native_objects::NativeParent {
                    guid,
                    slot_hash: 1,
                    flags: [0, 0],
                }),
            }),
            location: Some(NativeLocation {
                flags: 0,
                x: 1.0,
                z: 1.0,
                level: 0,
            }),
        }
    }

    fn ranged(center: [f32; 3], radius: f32) -> (QueryCandidates, QueryCandidates) {
        let reference = QueryCandidates::from_reader(|reader, candidates| {
            range_candidates_reference(reader, center, radius, candidates)
        })
        .expect("reader");
        let cached = QueryCandidates::from_reader(|reader, candidates| {
            range_candidates_cached(reader, center, radius, candidates)
        })
        .expect("reader");
        assert_eq!(cached.confirmed, reference.confirmed);
        assert_eq!(cached.uncertain, reference.uncertain);
        (reference, cached)
    }

    #[test]
    fn plants_are_points_and_bare_objects_have_no_record() {
        let _fixture = super::TEST_WORLD
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        // Both have a physics component, so both are spatial objects.
        let shown = NativeSpatialComponents {
            physics_visible_for_los: Some(true),
            query_visible: true,
            ..Default::default()
        };
        let tree = NativeSpatialComponents {
            tree: true,
            ..shown
        };
        let world = NativeObjects::from_saved([
            placed(0x10, [710.0, 2.0, 720.0], tree, None),
            placed(0x11, [710.5, 2.0, 720.0], shown, None),
        ])
        .expect("world");
        let _reader = mount(world, HashMap::new());
        // The plant is measured at its position, exactly.
        let (inside, _) = ranged([711.0, 2.0, 720.0], 1.0);
        assert_eq!((inside.confirmed, inside.uncertain), (vec![0x10], vec![]));
        let (outside, _) = ranged([711.0, 2.0, 720.0], 0.999);
        assert!(outside.confirmed.is_empty() && outside.uncertain.is_empty());
        // An object with none of the shaped components is never found.
        let (bare, _) = ranged([710.5, 2.0, 720.0], 0.25);
        assert!(bare.confirmed.is_empty() && bare.uncertain.is_empty());
    }

    #[test]
    fn slot_children_answer_lot_queries_as_their_root() {
        let _fixture = super::TEST_WORLD
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let shown = NativeSpatialComponents::default();
        let world = NativeObjects::from_saved([
            placed(0x20, [710.0, 0.0, 710.0], shown, None),
            placed(0x21, [710.0, 1.0, 710.0], shown, Some(0x20)),
            placed(0x22, [710.0, 2.0, 710.0], shown, Some(0x21)),
            placed(0x23, [740.0, 0.0, 740.0], shown, None),
        ])
        .expect("world");
        let locations = HashMap::from([
            (
                0x20,
                SavedPlacedLocation {
                    lot: LOTS[0],
                    level: 0,
                    room: Some(1),
                },
            ),
            (
                0x23,
                SavedPlacedLocation {
                    lot: LOTS[1],
                    level: 0,
                    room: Some(0),
                },
            ),
        ]);
        let _reader = mount(world, locations);
        let lot = |lot, room| {
            let reference = QueryCandidates::from_reader(|reader, candidates| {
                lot_candidates_reference(reader, lot, room, candidates)
            })
            .expect("reader");
            let cached = QueryCandidates::from_reader(|reader, candidates| {
                lot_candidates_cached(reader, lot, room, candidates)
            })
            .expect("reader");
            assert_eq!(cached.confirmed, reference.confirmed);
            assert_eq!(cached.uncertain, reference.uncertain);
            (reference.confirmed, reference.uncertain)
        };
        assert_eq!(lot(LOTS[0], -1), (vec![0x20, 0x21, 0x22], vec![]));
        assert_eq!(lot(LOTS[0], 1), (vec![0x20, 0x21, 0x22], vec![]));
        // Room 0 keeps objects whose room is not 0, as for the root.
        assert_eq!(lot(LOTS[0], 0), (vec![0x20, 0x21, 0x22], vec![]));
        assert_eq!(lot(LOTS[1], -1), (vec![0x23], vec![]));
        assert_eq!(lot(LOTS[1], 1), (vec![], vec![]));
    }

    #[test]
    fn humans_and_unknown_outfits_take_the_capsule() {
        assert_eq!(shape_for_flags(None), Some(SavedSpatialShape::Human));
        // Age 0x20 with no species, and with the human species.
        assert_eq!(shape_for_flags(Some(0x20)), Some(SavedSpatialShape::Human));
        assert_eq!(shape_for_flags(Some(0x120)), Some(SavedSpatialShape::Human));
        assert_eq!(
            shape_for_flags(Some(0x1120)),
            Some(SavedSpatialShape::Human)
        );
    }

    #[test]
    fn global_count_waits_for_publication_even_with_loaded_objects() {
        let _fixture = super::TEST_WORLD
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let (world, _, locations) = world(&mut Lcg(42), 180, 100.);
        let _mounted = mount(world, locations);
        let collected = global_query_candidates(QueryKind::Collect).unwrap();
        assert!(!collected.confirmed.is_empty());
        let counted = global_query_candidates(QueryKind::Count).unwrap();
        assert!(counted.confirmed.is_empty() && counted.uncertain.is_empty());
        assert_eq!(count_global(std::ptr::null_mut()), 0);
    }

    #[test]
    fn cached_queries_answer_like_the_full_walk_before_and_after_changes() {
        let _fixture = super::TEST_WORLD
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut rng = Lcg(11);
        let span = 300.0;
        let (world, fixture, locations) = world(&mut rng, 1500, span);
        let reader = mount(world, locations);
        for &guid in &fixture.sims {
            set_human_spatial(guid);
        }
        for &guid in &fixture.dogs {
            set_spatial_shape(
                guid,
                SavedSpatialShape::Species(oh_formats::species_definitions::SpeciesBox {
                    centre: [0.0, 0.25, -0.0375],
                    half: [0.1, 0.25, 0.2625],
                }),
            );
        }
        let lists_of = || {
            let readers = READERS.lock().unwrap();
            let cache = readers.active.as_ref().unwrap().query_cache.borrow();
            cache.lots.as_ref().map(LotCache::key)
        };
        compare(&mut rng, span, 300);
        // The cache is kept between queries while nothing changes.
        let key = lists_of();
        assert!(key.is_some());
        compare(&mut rng, span, 20);
        let same = lists_of();
        assert_eq!(key, same);
        // Changes: a shape restored later, a removed Location, hidden
        // physics, and an object created after load.
        {
            let mut readers = READERS.lock().unwrap();
            let reader = readers.active.as_mut().unwrap();
            let guid = fixture.objects[3];
            reader.query_revision = reader.query_revision.wrapping_add(1);
            reader.locations.remove(&guid);
            reader.world.set_visible_for_los(fixture.objects[5], false);
        }
        if let Some(&guid) = fixture.objects.get(7) {
            set_human_spatial(guid);
        }
        compare(&mut rng, span, 200);
        drop(reader);
    }

    /// Times the range query on a world the size of a saved neighbourhood.
    #[test]
    #[ignore = "timing only"]
    fn cached_range_queries_are_faster() {
        let _fixture = super::TEST_WORLD
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut rng = Lcg(5);
        let span = 1500.0;
        let (world, fixture, locations) = world(&mut rng, 14_000, span);
        let reader = mount(world, locations);
        for &guid in &fixture.sims {
            set_human_spatial(guid);
        }
        let queries: Vec<([f32; 3], f32)> = (0..840)
            .map(|_| {
                (
                    [
                        rng.float(700.0, 700.0 + span),
                        10.0,
                        rng.float(700.0, 700.0 + span),
                    ],
                    8.0,
                )
            })
            .collect();
        let time = |cached: bool| {
            let start = std::time::Instant::now();
            for &(center, radius) in &queries {
                QueryCandidates::from_reader(|reader, candidates| {
                    if cached {
                        range_candidates_cached(reader, center, radius, candidates)
                    } else {
                        range_candidates_reference(reader, center, radius, candidates)
                    }
                })
                .expect("reader");
            }
            start.elapsed()
        };
        let reference = time(false);
        let cached = time(true);
        let lots = |cached: bool| {
            let start = std::time::Instant::now();
            for _ in 0..600 {
                QueryCandidates::from_reader(|reader, candidates| {
                    if cached {
                        lot_candidates_cached(reader, LOTS[0], -1, candidates)
                    } else {
                        lot_candidates_reference(reader, LOTS[0], -1, candidates)
                    }
                })
                .expect("reader");
            }
            start.elapsed()
        };
        let lot_reference = lots(false);
        let lot_cached = lots(true);
        eprintln!(
            "840 range queries: reference {reference:?}, cached {cached:?}; \
             600 lot queries: reference {lot_reference:?}, cached {lot_cached:?}"
        );
        drop(reader);
    }
}
