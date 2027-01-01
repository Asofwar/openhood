//! Queries the first loaded Sim makes about its components, slots and lot.
//!
//! The rules are described in `docs/scriptcore/Animation.md`, `CASUtils.md`,
//! `Slots.md` and `World.md`.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::c_void;
use std::sync::{Arc, OnceLock};

use oh_dbpf::Tgi;
use oh_world::native_objects::NativeGroupFrame;

use super::{record_unimplemented, saved_frame_lot, READERS};
use crate::saved_world_objects::SavedWorldObject;
use crate::sim_frame::SimSampleV1;

pub(crate) mod outfit;
pub(crate) mod playback;
#[cfg(native_stubs)]
pub(crate) mod texture;
pub(crate) mod transform;

const SIM_POSE_PROCESSING: u32 = 1 << 10;
pub(super) const PIE_MENU_POSE: u32 = 1 << 12;
pub(super) const LOOK_ATS_HIDDEN: u32 = 1 << 13;
pub(super) const RUNS_IN_REALTIME: u32 = 1 << 31;
const DISCONTINUOUS_PARENTING_OFF: u32 = 1 << 17;
pub(super) const LARGE_ANIMAL_OFF: u32 = 1 << 18;
pub(super) const SCUBA: u32 = 1 << 19;
pub(super) const SCUBA_ROUTE: u32 = 1 << 20;
pub(super) const SCUBA_NON_SIMPLE_BODY: u32 = 1 << 21;

/// Track state of a native Animation component.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct AnimationTracks {
    /// A non-null controller need not itself contribute a CLIP.
    occupied: BTreeSet<u32>,
    samples: Arc<[SimSampleV1]>,
    playback: playback::Playback,
    transform: Option<Box<transform::Controller>>,
    // The renderer can reset the current skeleton independently of its controllers.
    bind_pose: bool,
    /// Live flags initialized when the Animation component is constructed.
    flags: u32,
}

impl Default for AnimationTracks {
    fn default() -> Self {
        Self {
            occupied: BTreeSet::new(),
            samples: Arc::default(),
            playback: playback::Playback::default(),
            transform: None,
            bind_pose: false,
            flags: 8,
        }
    }
}

impl AnimationTracks {
    fn has(&self, priority: u32) -> bool {
        self.occupied.contains(&priority)
    }

    pub(super) fn stop_all(&mut self) {
        self.occupied.clear();
        self.samples = Arc::default();
        self.cancel_playback();
        self.flags |= 0x40;
    }

    fn set_flag(&mut self, flag: u32, enabled: bool) {
        if enabled {
            self.flags |= flag;
        } else {
            self.flags &= !flag;
        }
    }

    fn force_discontinuous_on_parenting(&mut self, enabled: bool) {
        self.set_flag(DISCONTINUOUS_PARENTING_OFF, !enabled);
    }
}

/// Saved component state of one placement.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct SavedComponents {
    #[cfg(native_stubs)]
    pub(super) rig_request: Option<Tgi>,
    pub(super) elevation: f32,
    pub(super) script_class: Option<Arc<str>>,
    pub(super) tree: Option<Box<super::route_candidates::Tree>>,
    /// Present when the placement has an Animation component.
    animation: Option<AnimationTracks>,
    /// Present when the placement has a Sim component; `None` inside is a null outfit key.
    pub(super) sim_outfit: Option<Option<Tgi>>,
    pub(super) transfer: Option<Box<super::inventory::Extras>>,
    /// Kept independently of the active outfit, including across save/load.
    pub(super) delayed_outfit: Option<Tgi>,
    /// The whole component list is known, from the catalog OBJK or from the
    /// saved record, so a missing Animation is known too.
    pub(super) components_known: bool,
}

impl SavedComponents {
    // Component constructors run first. The copy only imports the rig's
    // two creation options, the active Sim outfit and static resources.
    pub(crate) fn copy_for_clone(&self) -> Self {
        let mut fresh = Self {
            elevation: self.elevation,
            #[cfg(native_stubs)]
            rig_request: self.rig_request,
            tree: self.tree.clone(),
            transfer: self.transfer.clone(),
            sim_outfit: self.sim_outfit,
            components_known: self.components_known,
            ..Self::created_object(self.animation.is_some())
        };
        if let Some(flags) = self.animation_flags() {
            fresh.apply_animation_options(
                flags & RUNS_IN_REALTIME != 0,
                flags & SIM_POSE_PROCESSING != 0,
            );
        }
        fresh
    }

    pub(super) fn created_object(animation: bool) -> Self {
        Self {
            animation: animation.then(AnimationTracks::default),
            ..Self::default()
        }
    }

    /// Components of an object the catalog factory built from its OBJK.
    pub(super) fn from_catalog(animation: bool) -> Self {
        Self {
            components_known: true,
            ..Self::created_object(animation)
        }
    }

    /// Whether the object is known to have no Animation component.
    pub(crate) fn lacks_animation(&self) -> bool {
        self.components_known && self.animation.is_none()
    }

    /// Names why the object has no Animation component to work on. It is not
    /// certain for a saved object whose catalog could not be asked.
    pub(crate) fn missing_animation(&self) -> &'static str {
        if self.components_known {
            "no_animation"
        } else {
            "animation_unknown"
        }
    }

    /// Creation properties only add flags to a receiving Animation component.
    pub(super) fn apply_animation_options(&mut self, realtime: bool, sim_pose: bool) {
        if let Some(tracks) = self.animation_mut() {
            if realtime {
                tracks.flags |= RUNS_IN_REALTIME;
            }
            if sim_pose {
                tracks.flags |= SIM_POSE_PROCESSING;
            }
        }
    }

    pub(super) fn created_sim(outfit: impl Into<Option<Tgi>>, animation: bool) -> Self {
        Self {
            sim_outfit: Some(outfit.into()),
            ..Self::created_object(animation)
        }
    }

    /// A Sim the catalog factory built from its OBJK.
    pub(super) fn catalog_sim(outfit: impl Into<Option<Tgi>>, animation: bool) -> Self {
        Self {
            components_known: true,
            ..Self::created_sim(outfit, animation)
        }
    }

    pub(crate) fn from_saved(object: &SavedWorldObject) -> Self {
        use crate::saved_world_objects::AnimationComponent;
        Self {
            animation: (object.animation == AnimationComponent::Present).then(|| {
                crate::saved_sacs::reserve_serial(object.animation_serial);
                let samples = object.animation_samples.iter().copied();
                AnimationTracks::restored(
                    object.animation_tracks.iter().copied().collect(),
                    samples.map(Into::into).collect(),
                    &object.animation_motions,
                )
            }),
            sim_outfit: object.sim_component.then_some(object.sim_outfit),
            delayed_outfit: object.delayed_outfit,
            components_known: object.animation != AnimationComponent::Unknown,
            elevation: object.elevation,
            #[cfg(native_stubs)]
            rig_request: None,
            script_class: object.script_class.clone(),
            transfer: object.transfer.clone(),
            tree: object
                .plants
                .as_ref()
                .map(|plants| Box::new(super::route_candidates::Tree::from_group(plants))),
        }
    }

    /// Animation as `from_saved` leaves it for a clip a save caught playing.
    #[cfg(all(test, native_stubs))]
    pub(super) fn restore_sample(&mut self, clip: Tgi, seconds: f32) {
        let sample = SimSampleV1 {
            clip_group: clip.group,
            clip_instance: clip.instance,
            seconds,
            weight: 1.,
            ..Default::default()
        };
        self.animation = Some(AnimationTracks {
            occupied: [sample.priority].into(),
            samples: [sample].into(),
            ..Default::default()
        });
    }

    pub(crate) fn has_pose(&self) -> bool {
        self.animation
            .as_ref()
            .is_some_and(AnimationTracks::has_live_pose)
    }

    #[cfg(native_stubs)]
    pub(crate) fn has_animation_component(&self) -> bool {
        self.animation.is_some()
    }

    pub(super) fn animation_mut(&mut self) -> Option<&mut AnimationTracks> {
        self.animation.as_mut()
    }

    pub(super) fn tracks(&self) -> Option<&AnimationTracks> {
        self.animation.as_ref()
    }

    pub(super) fn install_menu_pose(&mut self) {
        if let Some(tracks) = self.animation_mut() {
            tracks.set_flag(PIE_MENU_POSE, true);
        }
    }

    /// `Err` names the check that refused a clip.
    pub(super) fn apply_sacs(
        &mut self,
        change: crate::saved_sacs::TrackChange,
        listener: crate::saved_sacs::Listener,
    ) -> Result<(), &'static str> {
        use crate::saved_sacs::TrackChange;
        let Some(tracks) = self.animation.as_mut() else {
            return match change {
                TrackChange::Play { .. } => Err(self.missing_animation()),
                _ => Ok(()),
            };
        };
        match change {
            TrackChange::StopAll { .. } => tracks.stop_all(),
            TrackChange::Stop { priority, turn, .. } => tracks.stop_in_turn(priority, turn),
            TrackChange::StopClip {
                priority, ticket, ..
            } => tracks.stop_clip(priority, &ticket),
            TrackChange::Play {
                clip,
                priority,
                speed,
                ticket,
                turn,
                ..
            } => {
                return tracks.start_sacs(clip, priority, speed, turn, ticket, listener);
            }
        }
        Ok(())
    }

    fn set_scuba(&mut self, enabled: bool) {
        if let Some(tracks) = self.animation.as_mut() {
            tracks.set_flag(SCUBA, enabled);
        }
    }

    fn set_look_ats_hidden(&mut self, hidden: bool) {
        if let Some(tracks) = self.animation_mut() {
            tracks.set_flag(LOOK_ATS_HIDDEN, hidden);
        }
    }

    fn scuba_tracks(&mut self) -> Option<&mut AnimationTracks> {
        self.animation
            .as_mut()
            .filter(|tracks| tracks.flags & SCUBA != 0)
    }

    pub(super) fn set_route_body(&mut self, simple: bool) {
        if let Some(tracks) = self.scuba_tracks() {
            tracks.flags |= SCUBA_ROUTE;
            tracks.set_flag(SCUBA_NON_SIMPLE_BODY, !simple);
        }
    }

    pub(super) fn clear_route_body(&mut self) {
        if let Some(tracks) = self.scuba_tracks() {
            tracks.flags &= !(SCUBA_ROUTE | SCUBA_NON_SIMPLE_BODY);
        }
    }

    pub(super) fn animation_flags(&self) -> Option<u32> {
        self.animation.as_ref().map(|tracks| tracks.flags)
    }

    #[cfg(native_stubs)]
    pub(super) fn reset_bind_pose(&mut self) {
        if let Some(tracks) = self.animation.as_mut() {
            tracks.bind_pose = true;
        }
    }

    /// Whether [`Self::samples`] has any, without taking them.
    #[cfg(native_stubs)]
    pub(super) fn plays_clip(&self) -> bool {
        (self.animation.as_ref()).is_some_and(|t| !t.bind_pose && !t.samples.is_empty())
    }

    pub(super) fn samples(&self) -> Option<Arc<[SimSampleV1]>> {
        self.animation.as_ref().map(|tracks| {
            if tracks.bind_pose {
                Arc::default()
            } else {
                Arc::clone(&tracks.samples)
            }
        })
    }

    #[cfg(native_stubs)]
    pub(super) fn is_sim(&self) -> bool {
        self.sim_outfit.is_some()
    }
}

/// Native layout of a resource key: type, group, then instance.
pub(in crate::saved_native_reader) fn key_bytes(key: Option<Tgi>) -> [u8; 16] {
    let mut bytes = [0; 16];
    if let Some(key) = key {
        bytes[..4].copy_from_slice(&key.type_id.to_le_bytes());
        bytes[4..8].copy_from_slice(&key.group.to_le_bytes());
        bytes[8..].copy_from_slice(&key.instance.to_le_bytes());
    }
    bytes
}

fn key_from_bytes(bytes: [u8; 16]) -> Tgi {
    Tgi {
        type_id: u32::from_le_bytes(bytes[..4].try_into().expect("resource type")),
        group: u32::from_le_bytes(bytes[4..8].try_into().expect("resource group")),
        instance: u64::from_le_bytes(bytes[8..].try_into().expect("resource instance")),
    }
}

/// What the reader knows about an object's components.
enum Known<T> {
    /// No such object: the original returns its default.
    Missing,
    /// An object created after the load, whose components are not modelled.
    Unmodelled,
    Saved(T),
}

/// The objects of the mounted world with an Animation component, without one,
/// and those where that is not known.
#[cfg(all(test, native_stubs))]
pub(crate) fn count_animations() -> [usize; 3] {
    let readers = READERS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut counts = [0; 3];
    for components in readers.active.iter().flat_map(|r| r.components.values()) {
        let answer = if components.has_animation_component() {
            0
        } else if components.lacks_animation() {
            1
        } else {
            2
        };
        counts[answer] += 1;
    }
    counts
}

fn with_components<R>(guid: u64, read: impl FnOnce(&mut SavedComponents) -> R) -> Known<R> {
    let Ok(mut readers) = READERS.lock() else {
        return Known::Missing;
    };
    let Some(reader) = readers.active.as_mut() else {
        return Known::Missing;
    };
    if reader.world.handle_for_guid(guid).is_none() {
        return Known::Missing;
    }
    match reader.components.get_mut(&guid) {
        Some(components) => Known::Saved(read(components)),
        None => Known::Unmodelled,
    }
}

/// Counts a refused call of `ScriptCore.Animation` and names the object and
/// the refusing check under `OPENHOOD_QUERY_TRACE`.
fn refuse_animation(entry: &'static str, guid: u64, check: &str) {
    if super::sacs::query_trace() {
        eprintln!("ANIMATION_FAIL entry={entry} object={guid:016X} check={check}");
    }
    record_unimplemented(entry);
}

pub(crate) fn measure_displacement(id: u64, bytes: [u8; 16]) -> [f32; 3] {
    let component = with_components(id, |c| c.has_animation_component());
    if !matches!(component, Known::Saved(true)) {
        return [0.; 3];
    }
    // Resource resolution is outside READERS and does not install a track.
    super::route_animation::displacement(key_from_bytes(bytes)).unwrap_or([0.; 3])
}

/// `Animation_HasAnimation`: a present controller on the track with this priority.
pub(crate) fn has_animation(guid: u64, priority: u32) -> u8 {
    match with_components(guid, |components| {
        components
            .animation
            .as_ref()
            .is_some_and(|tracks| tracks.has(priority))
    }) {
        Known::Missing => 0,
        Known::Saved(present) => u8::from(present),
        Known::Unmodelled => {
            refuse_animation("Animation_HasAnimation", guid, "no_components");
            0
        }
    }
}

/// Detaches every controller from this object's Animation component.
/// SACS drivers keep their current state and can schedule new controllers.
pub(crate) fn stop_all_animation(guid: u64) {
    let known = with_components(guid, |components| {
        if let Some(tracks) = components.animation.as_mut() {
            tracks.stop_all();
        }
    });
    if matches!(known, Known::Unmodelled) {
        refuse_animation("Animation_StopAllAnimation", guid, "no_components");
    } else if !playback::dispatch_finished(guid) {
        refuse_animation("Animation_StopAllAnimation", guid, "finished_callback");
    }
}

/// `Animation_PlayPose`: holds the clip on the track with this priority. A
/// clip that no package has takes the place of the old pose and shows none.
pub(crate) fn play_pose(guid: u64, priority: u32, clip: [u8; 16]) {
    let clip = playback::clip_key(key_from_bytes(clip));
    let absent = playback::clip_absent(clip);
    if absent && super::sacs::query_trace() {
        eprintln!("POSE_CLIP_ABSENT object={guid:016X} priority={priority} clip={clip}");
    }
    let known = with_components(guid, |components| {
        if let Some(tracks) = components.animation_mut() {
            if absent {
                tracks.hold_nothing(priority);
            } else {
                tracks.hold(priority, clip);
            }
        }
    });
    if matches!(known, Known::Unmodelled) {
        refuse_animation("Animation_PlayPose", guid, "no_components");
    } else if !playback::dispatch_finished(guid) {
        refuse_animation("Animation_PlayPose", guid, "finished_callback");
    }
}

/// `Animation_EnableDisableForceDiscontinuousOnParenting` clears flag `0x20000`
/// for true and sets it for false. It does nothing without the component.
pub(crate) fn force_discontinuous_on_parenting(guid: u64, enabled: bool) {
    let known = with_components(guid, |components| {
        if let Some(tracks) = components.animation.as_mut() {
            tracks.force_discontinuous_on_parenting(enabled);
        }
    });
    if matches!(known, Known::Unmodelled) {
        refuse_animation(
            "Animation_EnableDisableForceDiscontinuousOnParenting",
            guid,
            "no_components",
        );
    }
}

/// Disabling this evaluator sets the negative bit in Animation, independently
/// of the adjacent parenting and diving options.
pub(crate) fn large_animal_node(guid: u64, enabled: bool) {
    let Ok(mut readers) = READERS.lock() else {
        return;
    };
    let Some(reader) = readers.active.as_mut() else {
        return;
    };
    if let Some(anim) = reader
        .components
        .get_mut(&guid)
        .and_then(SavedComponents::animation_mut)
    {
        anim.set_flag(LARGE_ANIMAL_OFF, !enabled);
    }
}

/// Reset the skeleton without cancelling a controller or its pending
/// completion. The variant with rotation also levels the Transform, even
/// when the object has no Animation component.
pub(crate) fn reset_bind_pose(guid: u64, level: bool) {
    let Ok(mut readers) = READERS.lock() else {
        return;
    };
    let Some(reader) = readers.active.as_mut() else {
        return;
    };
    let Some(handle) = reader.world.handle_for_guid(guid) else {
        return;
    };
    if level
        && reader
            .world
            .get(handle)
            .is_some_and(|o| o.transform.is_some())
        && super::motion::level_pose(reader, guid).is_none()
    {
        super::record_unimplemented_in(reader, "World_ObjectResetBindPoseWithRotation");
    }
    if let Some(c) = reader.components.get_mut(&guid) {
        c.reset_bind_pose();
        super::slot_links::refresh_owner(reader, guid);
    }
}

/// Suppress the look-at target when evaluating the pose. The target and
/// the playing controllers stay attached to the component.
pub(crate) fn set_look_ats_hidden(guid: u64, hidden: bool) {
    let known = with_components(guid, |components| components.set_look_ats_hidden(hidden));
    if matches!(known, Known::Unmodelled) {
        refuse_animation("Animation_SetLookAtsHidden", guid, "no_components");
    }
}

/// Only the first boolean supplied to this method changes the component.
pub(crate) fn scuba_diving(guid: u64, enabled: bool) {
    let known = with_components(guid, |components| components.set_scuba(enabled));
    if matches!(known, Known::Unmodelled) {
        refuse_animation(
            "Animation_EnableDisableScubaDivingMode",
            guid,
            "no_components",
        );
    }
}

/// Cancel the Sim resource and the scene's separate delayed model by full GUID.
/// The scene message is sent even if no Sim component was found.
pub(crate) fn abort_delayed_model_swap(guid: u64) {
    let Ok(mut readers) = READERS.lock() else {
        return;
    };
    let Some(reader) = readers.active.as_mut() else {
        return;
    };
    if let Some(sim) = reader.components.get_mut(&guid).filter(|c| c.is_sim()) {
        sim.delayed_outfit = None;
    }
    crate::sim_models::abort_delayed(reader.handle, guid);
}

/// `CASUtils_GetOutfitInGameObjectImpl`: the Sim component's current outfit key.
pub(crate) fn outfit(guid: u64) -> [u8; 16] {
    match with_components(guid, |components| components.sim_outfit) {
        Known::Missing => key_bytes(None),
        Known::Saved(outfit) => key_bytes(outfit.flatten()),
        Known::Unmodelled => {
            record_unimplemented("CASUtils_GetOutfitInGameObjectImpl");
            key_bytes(None)
        }
    }
}

/// Source for a UI thumbnail in the current world.
pub(crate) enum ThumbnailTemplate {
    Direct,
    Missing,
    Sim(Option<Tgi>),
    Object(Option<Tgi>),
}

/// An object without a Sim component supplies its catalog description.
/// A null outfit still belongs to a Sim. Objects with unknown components
/// must remain distinguishable from objects that no longer exist.
pub(crate) fn thumbnail_template(guid: u64) -> Option<(u32, ThumbnailTemplate)> {
    let readers = READERS.lock().ok()?;
    let owner = readers.active.as_ref().map_or(0, |reader| reader.handle);
    if guid == 0 {
        return Some((owner, ThumbnailTemplate::Direct));
    }
    let Some(reader) = readers.active.as_ref() else {
        return Some((owner, ThumbnailTemplate::Missing));
    };
    let Some(handle) = reader.world.handle_for_guid(guid) else {
        return Some((owner, ThumbnailTemplate::Missing));
    };
    let template = match reader.components.get(&guid)?.sim_outfit {
        Some(outfit) => ThumbnailTemplate::Sim(outfit),
        None => ThumbnailTemplate::Object(reader.world.get(handle)?.catalog),
    };
    Some((owner, template))
}

/// Returns the live holder of the named slot, if any.
pub(crate) fn contained_object(parent: u64, slot: u32) -> u64 {
    if slot == 0 {
        return 0;
    }
    let Ok(readers) = READERS.lock() else {
        return 0;
    };
    let Some(reader) = readers.active.as_ref() else {
        return 0;
    };
    reader.world.slot_occupant(parent, slot).unwrap_or(0)
}

/// `LotLocation` as the managed structure lays it out.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct LotLocation {
    pub(crate) x: i32,
    pub(crate) z: i32,
    pub(crate) level: i8,
    pub(crate) room: i16,
}

/// Fills the location without touching the room when no lot is found.
#[allow(unsafe_code)]
fn write_lot_location(out: *mut c_void, location: LotLocation, with_room: bool) {
    let out = out.cast::<u8>();
    if out.is_null() {
        return;
    }
    unsafe {
        out.cast::<[u8; 4]>()
            .write_unaligned(location.x.to_le_bytes());
        out.add(4)
            .cast::<[u8; 4]>()
            .write_unaligned(location.z.to_le_bytes());
        out.add(8).write(location.level as u8);
        if with_room {
            out.add(10)
                .cast::<[u8; 2]>()
                .write_unaligned(location.room.to_le_bytes());
        }
    }
}

/// `World_GetLotLocationImpl`: the lot under a world position and the tile on it.
pub(crate) fn lot_location(position: [f32; 3], out: *mut c_void, definition: i32) -> u64 {
    locate_on_lot(position, out, definition, false)
}

/// `World_GetLotLocationAtFloorImpl` uses the same lookup as [`lot_location`]
/// with the highest level that has a floor under the point.
pub(crate) fn lot_location_at_floor(position: [f32; 3], out: *mut c_void, definition: i32) -> u64 {
    locate_on_lot(position, out, definition, true)
}

/// The height the level search compares for a `World_GetLotLocationImpl`
/// position. TS3W picks the lot from X and Z alone, and a height that is not
/// finite fails every floor comparison, which leaves the lot's lowest level.
/// A finite height below every floor takes the same path here.
fn level_query_height(y: f32) -> f32 {
    if y.is_finite() {
        y
    } else {
        f32::MIN
    }
}

pub(super) fn lot_fail_line(
    entry: &str,
    check: impl std::fmt::Display,
    [x, y, z]: [f32; 3],
    definition: i32,
) -> String {
    format!("LOT_FAIL entry={entry} check={check} position={x},{y},{z} definition={definition}")
}

fn locate_on_lot(position: [f32; 3], out: *mut c_void, definition: i32, at_floor: bool) -> u64 {
    let entry = if at_floor {
        "World_GetLotLocationAtFloorImpl"
    } else {
        "World_GetLotLocationImpl"
    };
    let outside = LotLocation {
        x: -1,
        z: -1,
        level: 0,
        room: 0,
    };
    // Counts the refusal and names its check under `OPENHOOD_QUERY_TRACE`.
    let refuse = |check: std::fmt::Arguments<'_>| {
        if crate::saved_native_reader::sacs::query_trace() {
            eprintln!("{}", lot_fail_line(entry, check, position, definition));
        }
        record_unimplemented(entry);
        write_lot_location(out, outside, false);
        0
    };
    let [x, y, z] = position;
    let query = if at_floor {
        position
    } else {
        [x, level_query_height(y), z]
    };
    let (package, lot) = match saved_frame_lot(query) {
        Ok(Some(found)) => found,
        Ok(None) => {
            write_lot_location(out, outside, false);
            return 0;
        }
        Err(check) => return refuse(format_args!("{check}")),
    };
    let located = if at_floor {
        crate::save_handles::lot_location_at_floor_on_lot(&package, lot, query, definition)
    } else {
        crate::save_handles::lot_location_on_lot(&package, lot, query, definition)
    };
    match located {
        Ok(([x, z], level, room)) => match i8::try_from(level) {
            Ok(level) => {
                write_lot_location(out, LotLocation { x, z, level, room }, true);
                lot
            }
            Err(_) => refuse(format_args!("level_byte lot={lot:016X} level={level}")),
        },
        Err(error) => refuse(format_args!("lot_query lot={lot:016X} error=\"{error:#}\"")),
    }
}

#[cfg(native_stubs)]
fn tile_position(id: u64, location: [u8; 12]) -> Result<[f32; 3], crate::route_plan::Unsupported> {
    use crate::route_plan::Unsupported;
    use crate::route_search::world::SavedSearchWorld;

    if id == 0 || id == u64::MAX {
        return Ok([0.; 3]);
    }
    let Some(package) = crate::save_resource_scope::active_package().map_err(|_| Unsupported)?
    else {
        return Ok([0.; 3]);
    };
    let readers = READERS.lock().map_err(|_| Unsupported)?;
    let Some(reader) = readers.active.as_ref().filter(|r| r.lot_ids.contains(&id)) else {
        return Ok([0.; 3]);
    };
    let routing = reader.routing.as_ref().ok_or(Unsupported)?;
    let ground = |x, z| super::ground_height(reader, &package, x, z);
    let world = SavedSearchWorld::for_lot_queries(reader, &package, &reader.routes.cache, &ground)
        .ok_or(Unsupported)?;
    let lot = world.lot(id).ok_or(Unsupported)?;
    let [a, b, c, d, e, f, g, h, level, ..] = location;
    let tile = [
        i32::from_le_bytes([a, b, c, d]),
        i32::from_le_bytes([e, f, g, h]),
    ];
    lot.world_tile_center(tile, level as i8, |[x, z]| {
        routing
            .heightmap
            .sample_height(x, z)
            .unwrap_or(super::OUTSIDE_WORLD_HEIGHT)
    })
}

/// `World_GetWorldPositionImpl` always fills the output, including an unknown lot.
#[cfg(native_stubs)]
#[allow(unsafe_code)]
pub(crate) fn world_position(id: u64, location: [u8; 12], out: *mut c_void) {
    if out.is_null() {
        return;
    }
    let point = tile_position(id, location).unwrap_or_else(|_| {
        record_unimplemented("World_GetWorldPositionImpl");
        [0.; 3]
    });
    // SAFETY: the managed out Vector3 spans exactly three consecutive floats.
    unsafe {
        out.cast::<[u8; 12]>()
            .write_unaligned(crate::native::write_vector3(point));
    }
}

/// `World_GetLotMainEntranceLocationImpl`: writes the entrance point only when
/// the lot has one.
#[cfg(native_stubs)]
#[allow(unsafe_code)]
pub(crate) fn lot_main_entrance_location(lot: u64, out: *mut c_void) -> i8 {
    let Some(point) = super::lot_main_entrance(lot) else {
        return 0;
    };
    if !out.is_null() {
        unsafe {
            out.cast::<[u8; 12]>()
                .write_unaligned(crate::native::write_vector3(point));
        }
    }
    1
}

/// `World_GetObjectTombRoomIdImpl`: room of definition zero at the object's floor point.
pub(crate) fn tomb_room(guid: u64) -> i16 {
    const ENTRY: &str = "World_GetObjectTombRoomIdImpl";
    let placed = super::with_object(guid, |object| {
        object.location.is_some() && object.transform.is_some()
    });
    if placed != Some(true) {
        return -1;
    }
    let [x, y, z] = super::object_position(guid);
    let floor = [x, y - super::object_height_above_floor(guid), z];
    let room = || -> Result<i16, String> {
        let Some((package, lot)) = saved_frame_lot(floor)? else {
            return Ok(-1);
        };
        crate::save_handles::room_at_lot_position(&package, lot, floor, 0)
            .map_err(|error| format!("lot_query lot={lot:016X} error=\"{error:#}\""))
    };
    room().unwrap_or_else(|check| {
        super::refuse_place(ENTRY, guid, &check);
        -1
    })
}

/// Location flag (`+0x2C` bit 5) that routing sets when a Sim stands on a roof.
const ON_ROOF: u32 = 0x20;

/// `World_IsOnRoofImpl` reads the roof flag of the object's Location component.
/// The loader preserves the saved flags. Only routing changes this bit later.
pub(crate) fn is_on_roof(guid: u64) -> bool {
    super::with_object(guid, |object| on_roof(object.location)).unwrap_or(false)
}

pub(super) fn on_roof(location: Option<oh_world::native_objects::NativeLocation>) -> bool {
    location.is_some_and(|location| location.flags & ON_ROOF != 0)
}

/// `World_LotWasRefreshedImpl`: whether loading the lot refreshed its catalog objects.
pub(crate) fn lot_was_refreshed(lot: u64) -> bool {
    let Ok(readers) = READERS.lock() else {
        return false;
    };
    let Some(reader) = readers.active.as_ref() else {
        return false;
    };
    if !reader.lot_ids.contains(&lot) {
        return false;
    }
    match reader.refreshed_lots.get(&lot) {
        // A lot without a saved object group is never marked.
        None => false,
        Some(Some(refreshed)) => *refreshed,
        Some(None) => {
            drop(readers);
            record_unimplemented("World_LotWasRefreshedImpl");
            false
        }
    }
}

/// Which text a lot query returns.
#[derive(Clone, Copy)]
pub(crate) enum LotText {
    /// The localized name, or its key when the locale has no string for it.
    Name,
    NameKey,
    Description,
    DescriptionKey,
    Address,
    AddressKey,
}

/// 64-bit FNV-1 over the lowercase UTF-16 units of a localization key.
pub(super) fn localization_hash(key: &[u16]) -> u64 {
    key.iter()
        .copied()
        .fold(0xcbf2_9ce4_8422_2325_u64, |hash, unit| {
            let lower = char::from_u32(u32::from(unit))
                .filter(char::is_ascii_uppercase)
                .map_or(unit, |c| c.to_ascii_lowercase() as u16);
            hash.wrapping_mul(0x0100_0000_01b3) ^ u64::from(lower)
        })
}

/// An unknown lot has no value. Keep it distinct from an unreadable descriptor
/// of a known lot so each query can report the latter under its own name.
fn known_lot_value<T>(
    lot: u64,
    read: impl FnOnce(&oh_dbpf::Package, u64) -> anyhow::Result<T>,
) -> Option<Option<T>> {
    let known = READERS
        .lock()
        .ok()?
        .active
        .as_ref()
        .is_some_and(|reader| reader.lot_ids.contains(&lot));
    known.then(|| {
        crate::save_resource_scope::active_package()
            .ok()
            .flatten()
            .and_then(|package| read(&package, lot).ok())
    })
}

/// Text of a lot, or `None` for an unknown lot.
pub(crate) fn lot_text(lot: u64, text: LotText) -> Option<Vec<u16>> {
    let (index, translate, entry) = match text {
        LotText::Name => (0, true, "World_GetLotName"),
        LotText::NameKey => (0, false, "World_GetLotNameKey"),
        LotText::Description => (1, true, "World_GetLotDescription"),
        LotText::DescriptionKey => (1, false, "World_GetLotDescriptionKey"),
        LotText::Address => (2, true, "World_GetLotAddress"),
        LotText::AddressKey => (2, false, "World_GetLotAddressKey"),
    };
    let (hash, units) = if let Some(value) = super::lot_state::text(lot, index) {
        value
    } else {
        let Some(keys) = known_lot_value(lot, crate::save_handles::lot_text_keys)? else {
            record_unimplemented(entry);
            return None;
        };
        let (hash, value) = &keys[index];
        (*hash, value.encode_utf16().collect())
    };
    if translate && !units.is_empty() {
        match localized(hash) {
            Some(Some(value)) => return Some(value.encode_utf16().collect()),
            Some(None) => {}
            None => record_unimplemented(entry),
        }
    }
    Some(units)
}

/// The native query returns the stored float directly, or zero for an unknown lot.
pub(crate) fn lot_beautiful_vista(lot: u64) -> f32 {
    super::lot_state::kind(lot, "World_GetLotBeautifulVistaBuf", |kind| {
        kind.beautiful_vista
    })
    .flatten()
    .unwrap_or_default()
}

/// Which descriptor value a lot query returns.
#[derive(Clone, Copy)]
pub(crate) enum LotKindQuery {
    Class,
    ResidentialSubtype,
    CommercialSubtype,
    BuildBuyEnabled,
    Houseboat,
}

/// A subtype is available only for the matching lot class (0 residential,
/// 1 commercial). An unknown lot returns 0 except for build and buy access,
/// which defaults to enabled.
pub(crate) fn lot_kind(lot: u64, query: LotKindQuery) -> u32 {
    let entry = match query {
        LotKindQuery::Class => "World_GetLotType",
        LotKindQuery::ResidentialSubtype => "World_GetResidentialLotSubType",
        LotKindQuery::CommercialSubtype => "World_GetCommercialLotSubType",
        LotKindQuery::BuildBuyEnabled => "World_GetLotBuildBuyEnabledFlag",
        LotKindQuery::Houseboat => "World_IsHouseboatLotImpl",
    };
    super::lot_state::kind(lot, entry, |kind| match query {
        LotKindQuery::Class => kind.class,
        LotKindQuery::ResidentialSubtype if kind.class == 0 => kind.subtype,
        LotKindQuery::CommercialSubtype if kind.class == 1 => kind.subtype,
        LotKindQuery::ResidentialSubtype | LotKindQuery::CommercialSubtype => 0,
        LotKindQuery::BuildBuyEnabled => u32::from(kind.build_buy_enabled),
        LotKindQuery::Houseboat => u32::from(kind.houseboat),
    })
    .unwrap_or(Some(u32::from(matches!(
        query,
        LotKindQuery::BuildBuyEnabled
    ))))
    .unwrap_or_default()
}

/// The frame of a known lot; `None` for an unknown lot, `Some(None)` when its
/// descriptor cannot be read.
pub(super) fn known_lot_frame(lot: u64) -> Option<Option<(NativeGroupFrame, [u32; 2])>> {
    known_lot_value(lot, crate::save_handles::lot_frame)
}

/// Converts lot-local X/Z to world X/Z. Round the sine and cosine of the
/// heading to `f32`, then apply `origin + (c·x + s·z, c·z − s·x)`.
#[cfg(native_stubs)]
fn lot_to_world(frame: NativeGroupFrame, [x, z]: [f32; 2]) -> [f32; 2] {
    let heading = f64::from(frame.heading);
    let (s, c) = (heading.sin() as f32, heading.cos() as f32);
    [
        frame.origin[0] + (s * z + c * x),
        frame.origin[2] + (-s * x + c * z),
    ]
}

/// `World_LotGetCornersImpl` returns four world points in local corner order
/// (0, 0), (0, depth), (width, depth), (width, 0). Each height sample includes
/// lots and excludes objects. The result is a `LotCorners` of four `Vector3`
/// values, all zero for an unknown lot.
#[cfg(native_stubs)]
pub(crate) fn lot_corners(lot: u64) -> [u8; 48] {
    let mut bytes = [0; 48];
    let Some(frame) = known_lot_frame(lot) else {
        return bytes;
    };
    let Some((frame, [width, depth])) = frame else {
        record_unimplemented("World_LotGetCornersImpl");
        return bytes;
    };
    let (width, depth) = (width as f32, depth as f32);
    let local = [[0.0, 0.0], [0.0, depth], [width, depth], [width, 0.0]];
    for (corner, out) in local.into_iter().zip(bytes.chunks_exact_mut(12)) {
        let [x, z] = lot_to_world(frame, corner);
        let y = super::terrain_height(x, z, false);
        for (value, out) in [x, y, z].into_iter().zip(out.chunks_exact_mut(4)) {
            out.copy_from_slice(&value.to_le_bytes());
        }
    }
    bytes
}

/// `World_LotGetWorldToLotTransformImpl` returns the inverse of the lot's Y
/// rotation by its heading followed by translation to its origin. The result
/// is a row-vector `Matrix44`, or the identity for an unknown lot.
pub(crate) fn world_to_lot_transform(lot: u64) -> [u8; 64] {
    let mut rows = [
        [1.0, 0.0, 0.0, 0.0],
        [0.0, 1.0, 0.0, 0.0],
        [0.0, 0.0, 1.0, 0.0],
        [0.0, 0.0, 0.0, 1.0],
    ];
    match known_lot_frame(lot) {
        None => {}
        Some(None) => record_unimplemented("World_LotGetWorldToLotTransformImpl"),
        Some(Some((frame, _))) => {
            let heading = f64::from(frame.heading);
            let (s, c) = (heading.sin() as f32, heading.cos() as f32);
            let [x, y, z] = frame.origin;
            rows = [
                [c, 0.0, s, 0.0],
                [0.0, 1.0, 0.0, 0.0],
                [-s, 0.0, c, 0.0],
                [-(c * x - s * z), -y, -(s * x + c * z), 1.0],
            ];
        }
    }
    let mut bytes = [0; 64];
    for (value, out) in rows.into_iter().flatten().zip(bytes.chunks_exact_mut(4)) {
        out.copy_from_slice(&value.to_le_bytes());
    }
    bytes
}

/// `World_GetLotSaveFileName` returns the part after the last backslash of
/// `SaveFilePath` (`ObjectGroup+0x60`) as a native-owned wide string. When
/// loading a lot descriptor the engine records the first mounted package
/// that contains it. For saved lots this is the save's `.nhd`. An unknown
/// lot returns null, which the managed side converts to an empty string.
#[cfg(native_stubs)]
pub(crate) fn lot_save_file_name(lot: u64) -> *const u16 {
    static NAMES: std::sync::Mutex<BTreeMap<String, Box<[u16]>>> =
        std::sync::Mutex::new(BTreeMap::new());
    let known = READERS
        .lock()
        .ok()
        .and_then(|readers| {
            readers
                .active
                .as_ref()
                .map(|reader| reader.lot_ids.contains(&lot))
        })
        .unwrap_or(false);
    if !known {
        return std::ptr::null();
    }
    let Some(name) = crate::save_resource_scope::file_name() else {
        record_unimplemented("World_GetLotSaveFileName");
        return std::ptr::null();
    };
    let Ok(mut names) = NAMES.lock() else {
        record_unimplemented("World_GetLotSaveFileName");
        return std::ptr::null();
    };
    names
        .entry(name)
        .or_insert_with_key(|name| name.encode_utf16().chain([0]).collect())
        .as_ptr()
}

/// Looks a key up in the game's locale; `None` when the tables cannot be loaded.
pub(crate) fn localized(key: u64) -> Option<Option<String>> {
    static STRINGS: OnceLock<Option<oh_assets::catalog::Localization>> = OnceLock::new();
    let strings = STRINGS.get_or_init(|| {
        let locale = oh_formats::stbl::locale_id(&crate::game_locale::configured())?;
        let vfs = crate::resources::player_vfs().ok()?;
        Some(
            oh_assets::catalog::Catalog::new(vfs, locale)
                .ok()?
                .localization(),
        )
    });
    Some(strings.as_ref()?.text(key).map(str::to_owned))
}

/// Returns a lot text as a Mono-owned wide string, or null.
pub(crate) fn lot_text_string(lot: u64, text: LotText) -> *mut c_void {
    let Some(units) = lot_text(lot, text) else {
        return std::ptr::null_mut();
    };
    crate::resources::task_string(&units, 0u16).map_or(std::ptr::null_mut(), |value| value.cast())
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::saved_native_reader::{SavedNativeReader, TEST_WORLD};

    pub(super) fn mount<const N: usize>(guids: [u64; N]) -> anyhow::Result<SavedNativeReader> {
        use oh_world::native_objects::{NativeObjectState, NativeObjects};
        let objects = NativeObjects::from_saved(guids.map(|guid| NativeObjectState {
            guid,
            group: 13,
            group_origin: [0.; 3],
            group_heading: 0.,
            destination_frame: None,
            spatial: Default::default(),
            sacs: false,
            audio: false,
            lighting_dimmer: None,
            catalog: None,
            preset: None,
            visual: None,
            slot_resource: None,
            managed_record: None,
            location: None,
            transform: None,
        }))?;
        SavedNativeReader::mount(objects, [], vec![], 13, vec![], Default::default(), None)
    }

    #[test]
    fn a_missing_animation_is_certain_only_when_the_component_list_is_known() {
        let created = SavedComponents {
            components_known: true,
            ..SavedComponents::created_object(false)
        };
        assert_eq!(created.missing_animation(), "no_animation");
        let saved = SavedComponents {
            components_known: false,
            ..created
        };
        assert_eq!(saved.missing_animation(), "animation_unknown");
    }

    #[test]
    #[ignore = "requires the Aurora Skies P01 saved world"]
    fn mounted_world_returns_the_original_vista_of_each_lot() -> anyhow::Result<()> {
        use anyhow::Context;
        use oh_formats::{lot, types};

        let _serial = TEST_WORLD
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let path =
            std::env::var_os("OPENHOOD_TEST_SAVE_WORLD").context("missing P01 save world")?;
        let package = Arc::new(oh_dbpf::Package::open(std::path::PathBuf::from(path))?);
        let _world = crate::save_resource_scope::mount_saved_world(package.clone(), None, None)?;
        let _mounted = mount([])?;
        let mut positive = false;
        for entry in package
            .entries()
            .iter()
            .filter(|entry| entry.tgi.type_id == types::LDES && entry.tgi.group == 0)
        {
            let id = entry.tgi.instance;
            let data = package.read(entry)?;
            let description = lot::parse_description(&data)?;
            let expected = description.beautiful_vista;
            READERS
                .lock()
                .unwrap()
                .active
                .as_mut()
                .unwrap()
                .lot_ids
                .insert(id);
            assert_eq!(lot_beautiful_vista(id), expected);
            assert_eq!(
                super::super::lot_state::additional(id).to_bits(),
                description.additional_property_value.to_bits()
            );
            positive |= expected > 0.0;
        }
        assert!(positive);
        Ok(())
    }

    #[test]
    fn speedtree_count_distinguishes_unknown_and_non_tree_owners() -> anyhow::Result<()> {
        use crate::saved_native_reader::plant_bounds::tree_count;
        let _serial = TEST_WORLD
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let _mounted = mount([31])?;
        assert_eq!(tree_count(30), 0);
        assert_eq!(tree_count(31), 1);
        Ok(())
    }

    #[test]
    fn unknown_lots_have_no_vista_text_or_frame_but_allow_build_buy() -> anyhow::Result<()> {
        let _serial = TEST_WORLD
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let _mounted = mount([])?;
        let lot = 0x1_0000_0009;
        assert_eq!(lot_beautiful_vista(lot), 0.0);
        assert_eq!(lot_text(lot, LotText::Name), None);
        assert_eq!(lot_text(lot, LotText::DescriptionKey), None);
        super::super::lot_state::set_name(lot, true, Some(vec![3]));
        assert_eq!(lot_text(lot, LotText::Description), None);
        assert!(known_lot_frame(lot).is_none());
        assert_eq!(lot_kind(lot, LotKindQuery::BuildBuyEnabled), 1);
        assert_eq!(lot_kind(lot, LotKindQuery::Class), 0);
        super::super::lot_state::set_class(lot, 1);
        assert_eq!(lot_kind(lot, LotKindQuery::Class), 0);
        Ok(())
    }

    #[test]
    fn abort_delayed_swap_preserves_active_outfit_and_other_sims() -> anyhow::Result<()> {
        let _serial = TEST_WORLD
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let guids = [0x1_0000_0057, 0x2_0000_0057, 8];
        let _mounted = mount(guids)?;
        let key = Tgi {
            type_id: oh_formats::types::SIMO,
            group: 2,
            instance: 3,
        };
        let next = Tgi { instance: 4, ..key };
        {
            let mut readers = READERS.lock().unwrap();
            let reader = readers.active.as_mut().unwrap();
            for &guid in &guids[..2] {
                let mut sim = SavedComponents::created_sim(key, true);
                sim.delayed_outfit = Some(next);
                reader.components.insert(guid, sim);
            }
            reader.components.insert(8, SavedComponents::default());
        }
        for guid in [guids[0], guids[0], 8, 9] {
            abort_delayed_model_swap(guid);
        }
        assert_eq!(outfit(guids[0]), key_bytes(Some(key)));
        assert_eq!(outfit(guids[1]), key_bytes(Some(key)));
        let readers = READERS.lock().unwrap();
        let reader = readers.active.as_ref().unwrap();
        assert_eq!(reader.components[&guids[0]].delayed_outfit, None);
        assert_eq!(reader.components[&guids[1]].delayed_outfit, Some(next));
        assert!(!reader.components[&8].is_sim());
        assert!(reader.unimplemented.is_empty());
        Ok(())
    }

    #[test]
    fn created_objects_without_components_answer_like_missing_components() -> anyhow::Result<()> {
        let _serial = TEST_WORLD
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let _mounted = mount([])?;
        let catalog = Tgi {
            type_id: oh_formats::types::OBJD,
            group: 0,
            instance: 0x57,
        };
        let created = crate::saved_native_reader::stage_object(
            catalog,
            None,
            None,
            None,
            true,
            oh_world::native_objects::appearance::Appearance::from_catalog(false, false),
        )?
        .guid;
        stop_all_animation(created);
        set_look_ats_hidden(created, true);
        scuba_diving(created, true);
        force_discontinuous_on_parenting(created, false);
        play_pose(created, 1, [0; 16]);
        assert_eq!(has_animation(created, 1), 0);
        assert_eq!(outfit(created), key_bytes(None));
        let unsupported = READERS
            .lock()
            .unwrap()
            .active
            .as_ref()
            .unwrap()
            .unimplemented
            .clone();
        assert!(unsupported.is_empty(), "{unsupported:?}");
        Ok(())
    }

    #[cfg(native_stubs)]
    #[test]
    fn a_play_node_is_refused_only_while_the_animation_component_is_unknown() -> anyhow::Result<()>
    {
        use crate::saved_sacs::{ActiveClip, Listener, TrackChange};
        let _serial = TEST_WORLD
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let saved = 0x51;
        let _mounted = mount([saved])?;
        let catalog = Tgi {
            type_id: oh_formats::types::OBJD,
            group: 0,
            instance: 0x59,
        };
        let created = crate::saved_native_reader::stage_object(
            catalog,
            None,
            None,
            None,
            true,
            oh_world::native_objects::appearance::Appearance::from_catalog(false, false),
        )?
        .guid;
        // The catalog of this saved object could not be asked for Animation.
        READERS
            .lock()
            .unwrap()
            .active
            .as_mut()
            .unwrap()
            .components
            .insert(saved, SavedComponents::created_object(false));
        let saved_clone = crate::saved_native_reader::object_clone::Preview::new(saved).unwrap();
        let created_clone =
            crate::saved_native_reader::object_clone::Preview::new(created).unwrap();
        let mut readers = READERS.lock().unwrap();
        let reader = readers.active.as_mut().unwrap();
        assert!(reader.lacks_animation(created));
        assert!(reader.lacks_animation(created_clone.guid()));
        assert!(!reader.lacks_animation(saved));
        assert!(!reader.lacks_animation(saved_clone.guid()));
        let clone_components = reader.components.get_mut(&saved_clone.guid()).unwrap();
        let play = TrackChange::Play {
            object: created,
            priority: 1,
            clip: Tgi {
                type_id: oh_formats::types::CLIP,
                group: 0,
                instance: 1,
            },
            speed: 1.,
            turn: crate::saved_sacs::Turn::AtOnce,
            ticket: std::sync::Arc::new(ActiveClip {
                ..ActiveClip::default()
            }),
        };
        // Its Play node therefore still reaches the refusal.
        assert_eq!(
            clone_components.apply_sacs(play, Listener::Live(1)),
            Err("animation_unknown")
        );
        drop(readers);
        drop((saved_clone, created_clone));
        Ok(())
    }

    #[test]
    fn a_created_object_the_world_cannot_release_is_not_reported_destroyed() -> anyhow::Result<()> {
        let _serial = TEST_WORLD
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let _mounted = mount([])?;
        let catalog = Tgi {
            type_id: oh_formats::types::OBJD,
            group: 0,
            instance: 0x58,
        };
        let created = crate::saved_native_reader::stage_object(
            catalog,
            None,
            None,
            None,
            true,
            oh_world::native_objects::appearance::Appearance::from_catalog(false, false),
        )?;
        {
            let mut readers = READERS.lock().unwrap();
            let world = &mut readers.active.as_mut().unwrap().world;
            assert!(world.remove_dynamic(created.handle));
        }
        assert_eq!(
            crate::saved_native_reader::destroy_dynamic(created.guid),
            None
        );
        let unsupported = READERS
            .lock()
            .unwrap()
            .active
            .as_ref()
            .unwrap()
            .unimplemented
            .clone();
        assert_eq!(
            unsupported.get("Simulator_DestroyObjectImpl").copied(),
            Some(1)
        );
        Ok(())
    }

    #[cfg(native_stubs)]
    #[test]
    fn lot_points_turn_by_the_heading_about_the_origin() {
        let frame = |heading| NativeGroupFrame {
            origin: [10.0, 2.0, -15.0],
            heading,
        };
        assert_eq!(lot_to_world(frame(0.0), [1.0, 2.0]), [11.0, -13.0]);
        let [x, z] = lot_to_world(frame(std::f32::consts::FRAC_PI_2), [1.0, 2.0]);
        assert!((x - 12.0).abs() < 1e-5 && (z + 16.0).abs() < 1e-5);
    }

    #[test]
    fn only_the_roof_flag_puts_an_object_on_a_roof() {
        use oh_world::native_objects::NativeLocation;
        let at = |flags| {
            Some(NativeLocation {
                flags,
                x: 1.0,
                z: 2.0,
                level: 1,
            })
        };
        assert!(on_roof(at(0x20)));
        assert!(on_roof(at(0x32)));
        assert!(!on_roof(at(0x92)));
        assert!(!on_roof(None));
    }

    #[cfg(native_stubs)]
    #[test]
    fn reset_entries_leave_the_controller_and_other_flags_intact() -> anyhow::Result<()> {
        let _serial = TEST_WORLD
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mounted = mount([11, 12])?;
        {
            let mut readers = READERS.lock().unwrap();
            let state = &mut readers.active.as_mut().unwrap().components;
            state.insert(11, SavedComponents::created_object(true));
            state.insert(12, SavedComponents::created_object(false));
        }
        let hold = |c: &mut SavedComponents| {
            let tracks = c.animation_mut().unwrap();
            tracks.hold(7, key_from_bytes([1; 16]));
        };
        assert!(matches!(with_components(11, hold), Known::Saved(())));
        large_animal_node(11, false);
        large_animal_node(12, false);
        reset_bind_pose(11, true);
        reset_bind_pose(12, false);
        assert_eq!(has_animation(11, 7), 1);
        let inspect = || {
            let readers = READERS.lock().unwrap();
            let state = &readers.active.as_ref().unwrap().components;
            assert_eq!(state[&12].animation_flags(), None);
            (
                state[&11].animation_flags(),
                state[&11].samples().unwrap().len(),
            )
        };
        assert_eq!(inspect(), (Some(8 | LARGE_ANIMAL_OFF), 0));
        large_animal_node(11, true);
        reset_bind_pose(99, true);
        assert_eq!(inspect(), (Some(8), 0));
        assert!(mounted.unsupported_calls()?.is_empty());
        Ok(())
    }

    #[test]
    fn a_bind_pose_reset_retains_the_controller_for_the_next_update() {
        let mut actor = SavedComponents::created_object(true);
        actor
            .animation_mut()
            .unwrap()
            .hold(5, key_from_bytes([1; 16]));
        let initial = actor.samples().unwrap();
        assert_eq!(initial.len(), 1);
        actor.reset_bind_pose();
        assert!(actor.samples().unwrap().is_empty());
        assert!(actor.animation_mut().unwrap().has(5));
        actor.animation_mut().unwrap().advance(0.125);
        assert_eq!(actor.samples(), Some(initial));
    }

    #[test]
    fn stopping_all_animation_detaches_saved_controllers_and_held_poses() {
        let mut tracks = AnimationTracks {
            occupied: [6, 17].into(),
            flags: 8 | SCUBA | SCUBA_ROUTE,
            ..Default::default()
        };
        tracks.hold(5, key_from_bytes([1; 16]));
        let previous = Arc::clone(&tracks.samples);
        tracks.stop_all();
        tracks.stop_all();
        assert!(!tracks.has_live_pose());
        assert!(tracks.occupied.is_empty());
        assert!(tracks.samples.is_empty());
        assert_eq!(tracks.flags, 8 | SCUBA | SCUBA_ROUTE | 0x40);
        assert_eq!(previous.len(), 1);
        tracks.hold(6, key_from_bytes([2; 16]));
        assert!(tracks.has(6));
        assert_eq!(tracks.samples.len(), 1);
    }

    #[test]
    fn tracks_saved_controllers_and_poses_by_priority() {
        let mut tracks = AnimationTracks {
            occupied: [10_000].into(),
            samples: [SimSampleV1 {
                priority: 10_000,
                seconds: 1.,
                ..Default::default()
            }]
            .into(),
            ..Default::default()
        };
        assert!(tracks.has(10_000));
        assert!(!tracks.has(5));
        let saved = Arc::clone(&tracks.samples);
        tracks.hold(5, key_from_bytes([1; 16]));
        assert!(tracks.has(5));
        assert_eq!(tracks.samples.len(), 2);
        assert_eq!(tracks.samples[1].seconds, 1.);
        tracks.hold(10_000, key_from_bytes([2; 16]));
        assert!(tracks.has_live_pose());
        assert_eq!(tracks.samples.len(), 2);
        assert_eq!(tracks.samples[1].seconds, 0.);
        assert_eq!(tracks.samples[1].clip_instance, 0x0202_0202_0202_0202);
        assert_eq!(saved[0].seconds, 1.);
    }

    #[test]
    fn scuba_body_choice_only_updates_the_two_conditional_bits() {
        let mut object = SavedComponents::default();
        object.set_scuba(true);
        object.set_route_body(false);
        assert_eq!(object.animation_flags(), None);
        let mut tracks = AnimationTracks::default();
        tracks.force_discontinuous_on_parenting(false);
        tracks.hold(5, key_from_bytes([7; 16]));
        let initial = 8 | (1 << 17);
        object.animation = Some(tracks);
        object.set_route_body(false);
        assert_eq!(object.animation_flags(), Some(initial));
        object.set_scuba(true);
        assert_eq!(object.animation_flags(), Some(initial | (1 << 19)));
        object.set_route_body(false);
        assert_eq!(object.animation_flags(), Some(initial | (7 << 19)));
        object.set_scuba(false);
        object.set_route_body(true);
        assert_eq!(object.animation_flags(), Some(initial | (6 << 19)));
        object.set_scuba(true);
        object.set_route_body(true);
        assert_eq!(object.animation_flags(), Some(initial | (3 << 19)));
        assert!(object.has_pose());
        assert!(object.animation.unwrap().has(5));
    }

    #[test]
    fn route_stop_reads_the_current_scuba_flag_before_clearing_both_body_bits() {
        let mut object = SavedComponents::default();
        object.clear_route_body();
        assert_eq!(object.animation_flags(), None);
        let mut tracks = AnimationTracks::default();
        tracks.force_discontinuous_on_parenting(false);
        object.animation = Some(tracks);
        object.set_scuba(true);
        object.set_route_body(false);
        object.set_scuba(false);
        object.clear_route_body();
        assert_eq!(object.animation_flags(), Some(8 | (1 << 17) | (6 << 19)));
        object.set_scuba(true);
        object.clear_route_body();
        assert_eq!(object.animation_flags(), Some(8 | (1 << 17) | (1 << 19)));
    }

    #[test]
    fn clone_does_not_inherit_tracks_or_deferred_swaps() {
        let outfit = key_from_bytes([8; 16]);
        let mut source = SavedComponents::created_sim(outfit, true);
        source.apply_animation_options(true, true);
        source.set_look_ats_hidden(true);
        source
            .animation_mut()
            .unwrap()
            .hold(17, key_from_bytes([9; 16]));
        source.delayed_outfit = Some(key_from_bytes([7; 16]));
        let copy = source.copy_for_clone();
        assert_eq!(copy.sim_outfit, Some(Some(outfit)));
        assert_eq!(copy.delayed_outfit, None);
        assert_eq!(
            copy.animation_flags(),
            Some(8 | RUNS_IN_REALTIME | SIM_POSE_PROCESSING)
        );
        assert!(!copy.has_pose());
        assert!(source.has_pose());
    }

    #[test]
    fn look_at_visibility_only_changes_bit_thirteen_of_an_existing_animation() {
        let mut object = SavedComponents::default();
        object.set_look_ats_hidden(true);
        assert_eq!(object.animation_flags(), None);

        let mut tracks = AnimationTracks::default();
        tracks.force_discontinuous_on_parenting(false);
        tracks.hold(5, key_from_bytes([7; 16]));
        object.animation = Some(tracks);
        object.set_scuba(true);
        object.set_route_body(false);
        let original = object.clone();
        let flags = object.animation_flags().unwrap();
        assert_eq!(flags & 0x2000, 0);
        object.set_look_ats_hidden(false);
        assert_eq!(object, original);
        object.set_look_ats_hidden(true);
        object.set_look_ats_hidden(true);
        assert_eq!(object.animation_flags(), Some(flags | 0x2000));
        assert_eq!(object.samples(), original.samples());
        assert!(object.has_pose());
        object.set_look_ats_hidden(false);
        assert_eq!(object, original);
        object.set_look_ats_hidden(true);
        object.animation_mut().unwrap().stop_all();
        assert_eq!(object.animation_flags(), Some(flags | 0x2000 | 0x40));
    }

    #[test]
    fn disabling_forced_discontinuity_sets_the_component_flag() {
        let mut tracks = AnimationTracks::default();
        assert_eq!(tracks.flags, 8);
        tracks.force_discontinuous_on_parenting(false);
        assert_eq!(tracks.flags, 8 | (1 << 17));
        tracks.force_discontinuous_on_parenting(true);
        assert_eq!(tracks.flags, 8);
    }

    #[test]
    fn round_trips_the_native_resource_key_layout() {
        let key = Tgi {
            type_id: 0x0102_0304,
            group: 0x0506_0708,
            instance: 0x090a_0b0c_0d0e_0f10,
        };
        let bytes = key_bytes(Some(key));
        assert_eq!(bytes[..4], [4, 3, 2, 1]);
        assert_eq!(key_from_bytes(bytes), key);
        assert_eq!(key_bytes(None), [0; 16]);
    }

    #[test]
    fn changed_names_and_descriptions_preserve_utf16_and_empty_values() -> anyhow::Result<()> {
        let _serial = TEST_WORLD
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let _mounted = mount([])?;
        let id = 0x1_0000_0102;
        READERS
            .lock()
            .unwrap()
            .active
            .as_mut()
            .unwrap()
            .lot_ids
            .insert(id);
        let write = super::super::lot_state::set_name;
        write(id, false, Some(vec![0x41, 0xd800]));
        write(id, true, Some(vec![0x42]));
        assert_eq!(lot_text(id, LotText::NameKey), Some(vec![0x41, 0xd800]));
        assert_eq!(lot_text(id, LotText::DescriptionKey), Some(vec![0x42]));
        write(id, true, None);
        assert_eq!(lot_text(id, LotText::Description), Some(Vec::new()));
        write(id, false, Some(Vec::new()));
        assert_eq!(lot_text(id, LotText::Name), Some(Vec::new()));
        Ok(())
    }

    #[test]
    fn hashes_localization_keys_case_insensitively() {
        assert_eq!(
            localization_hash(
                &"DOT08_World/Occupied/LotName:Lot12"
                    .encode_utf16()
                    .collect::<Vec<_>>()
            ),
            0xa3bc_80f0_84ad_ab21
        );
        assert_eq!(
            localization_hash(
                &"dot08_world/occupied/lotname:lot12"
                    .encode_utf16()
                    .collect::<Vec<_>>()
            ),
            0xa3bc_80f0_84ad_ab21
        );
    }

    #[cfg(native_stubs)]
    #[test]
    fn world_tile_center_missing_lot_zeros_only_the_output_vector() {
        for id in [0, u64::MAX] {
            let mut bytes = [0xaau8; 14];
            world_position(id, [0xff; 12], bytes[1..].as_mut_ptr().cast());
            assert_eq!(bytes[1..13], [0; 12]);
            assert_eq!([bytes[0], bytes[13]], [0xaa; 2]);
        }
    }

    #[test]
    fn a_lot_refusal_line_names_the_check_and_the_inputs() {
        assert_eq!(
            lot_fail_line(
                "World_GetLotLocationImpl",
                format_args!("two_lots lots={:016X},{:016X}", 7, 9),
                [1.5, f32::NAN, -2.0],
                2
            ),
            "LOT_FAIL entry=World_GetLotLocationImpl check=two_lots \
             lots=0000000000000007,0000000000000009 position=1.5,NaN,-2 definition=2"
        );
    }

    #[test]
    fn a_height_that_is_not_finite_selects_the_lowest_level() {
        for y in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            assert_eq!(level_query_height(y), f32::MIN);
        }
        assert_eq!(level_query_height(3.25), 3.25);
    }

    #[test]
    fn a_routing_rectangle_without_the_half_tile_margin_leaves_the_lot_to_its_frame() {
        use crate::saved_native_reader::{frame_side, FrameSide};

        let whole = [-0.5, -0.5, 30.5, 20.5];
        for (x, side) in [
            (15., FrameSide::Inside),
            (0.02, FrameSide::Inside),
            (0.005, FrameSide::Open(Some(true))),
            (-0.005, FrameSide::Open(Some(false))),
            (30.005, FrameSide::Open(Some(false))),
            (30.02, FrameSide::Outside),
        ] {
            assert_eq!(frame_side(whole, [x, 5., 10.]), side, "{x}");
        }
        for odd in [
            [0.0, -0.5, 30.5, 20.5],
            [-0.5, 0.0, 30.5, 20.5],
            [-0.5, -0.5, 30.0, 20.5],
            [-0.5, -0.5, 30.5, 20.25],
        ] {
            for x in [15., 400.] {
                assert_eq!(frame_side(odd, [x, 5., 10.]), FrameSide::Open(None));
            }
        }
    }

    #[test]
    fn writes_the_managed_lot_location_layout() {
        let mut bytes = [0xaau8; 12];
        let location = LotLocation {
            x: 3,
            z: -1,
            level: -2,
            room: 0x0102,
        };
        write_lot_location(bytes.as_mut_ptr().cast(), location, false);
        assert_eq!(
            bytes,
            [3, 0, 0, 0, 0xff, 0xff, 0xff, 0xff, 0xfe, 0xaa, 0xaa, 0xaa]
        );
        write_lot_location(bytes.as_mut_ptr().cast(), location, true);
        assert_eq!(bytes[10..], [2, 1]);
    }
}
