use crate::saved_camera::{
    ManualCameraView, SavedCameraFrame, SavedCameraView, ScreenCameraPlanes,
};

use super::{record_initialization_stub, record_unimplemented_in, Reader, READERS};
use std::sync::OnceLock;

pub(crate) mod cas;
pub(crate) mod controller;
pub(crate) mod flight;
pub(crate) mod map;
pub(crate) mod motion;
pub(crate) mod photo;
pub(super) mod roof;
pub(crate) mod shake;
pub(crate) mod tether;
pub(super) mod transition;
pub(crate) mod travel;
mod visibility;
pub(crate) use visibility::{distant_clip_planes, position as screen_position};
pub(super) use visibility::{sphere_on_screen, Visibility};

type FollowSink = extern "system" fn(u64, u32);
static FOLLOW_EVENTS: OnceLock<FollowSink> = OnceLock::new();

/// The managed bridge keeps this callback rooted for the host lifetime.
#[allow(unsafe_code)]
#[no_mangle]
pub extern "system" fn oh_camera_enable_follow_events(sink: Option<FollowSink>) -> i32 {
    i32::from(sink.is_some_and(|sink| FOLLOW_EVENTS.set(sink).is_ok()))
}

fn notify(guid: u64, enabled: bool) {
    if let Some(sink) = FOLLOW_EVENTS.get() {
        sink(guid, u32::from(enabled));
    }
}

/// A follow offset is expressed in the target object's local frame.
#[derive(Clone, Copy)]
pub(super) struct ObjectFollow {
    guid: u64,
    pub(in crate::saved_native_reader) offset: [f32; 3],
    closing: bool,
    /// What a lot under the eye adds to the height of the view.
    lot: Option<crate::saved_camera::CameraRaise>,
}

impl ObjectFollow {
    fn target(self, reader: &Reader) -> Option<[f32; 3]> {
        let point = reader
            .world
            .world_pose(self.guid)?
            .transform_point(self.offset);
        point.into_iter().all(f32::is_finite).then_some(point)
    }
}

pub(super) const MAIN_CONTROLLER: u32 = 1;

/// The camera manager selects Main at startup. Map view and manual navigation
/// change this controller's view without selecting another controller.
pub(crate) fn controller_type() -> u32 {
    READERS
        .lock()
        .ok()
        .and_then(|readers| {
            readers
                .active
                .as_ref()
                .map(|reader| reader.camera_controller_type)
        })
        .unwrap_or(MAIN_CONTROLLER)
}

/// The original getter reads the mode flag on the active controller. Neither
/// the eye-target distance nor the object being followed determines this mode.
pub(crate) fn is_map_view_mode_enabled() -> i8 {
    i8::from(READERS.lock().is_ok_and(|readers| {
        readers
            .active
            .as_ref()
            .is_some_and(|reader| reader.camera_map)
    }))
}

pub(crate) fn object_follow_id() -> u64 {
    READERS
        .lock()
        .ok()
        .and_then(|readers| Some(readers.active.as_ref()?.camera_follow?.guid))
        .unwrap_or(0)
}

/// Writes the eye and the target of the scripts' camera, and the object it
/// follows or 0. The result is 1, 0 without a camera and -1 without a world.
///
/// Reads only. It leaves no trace line and records no unsupported call.
#[allow(unsafe_code)]
#[no_mangle]
pub extern "system" fn oh_script_camera_v1(
    pose: Option<&mut [f32; 6]>,
    followed: Option<&mut u64>,
) -> i32 {
    let (Some(pose), Some(followed)) = (pose, followed) else {
        return -1;
    };
    *pose = [f32::NAN; 6];
    *followed = 0;
    let Ok(readers) = READERS.read() else {
        return -1;
    };
    let Some(reader) = readers.active.as_ref() else {
        return -1;
    };
    *followed = reader
        .camera_follow
        .filter(|follow| !follow.closing)
        .map_or(0, |follow| follow.guid);
    let Some(view) = reader.applied_camera else {
        return 0;
    };
    pose[..3].copy_from_slice(&view.eye);
    pose[3..].copy_from_slice(&view.target);
    1
}

pub(crate) fn disable_object_follow() {
    // The old id remains readable during the off notification. A callback
    // can call back into the controller and install a new target.
    let guid = {
        let Ok(mut readers) = READERS.lock() else {
            return;
        };
        let Some(follow) = readers
            .active
            .as_mut()
            .and_then(|reader| reader.camera_follow.as_mut())
        else {
            return;
        };
        if follow.closing {
            return;
        }
        follow.closing = true;
        follow.guid
    };
    notify(guid, false);
    if let Ok(mut readers) = READERS.lock() {
        if let Some(reader) = readers.active.as_mut() {
            if reader
                .camera_follow
                .is_some_and(|follow| follow.closing && follow.guid == guid)
            {
                reader.camera_follow = None;
            }
        }
    }
}

pub(crate) fn unlock() {
    if controller::main_mode(|state| state.locked = false) {
        disable_object_follow();
    }
}

pub(crate) fn lock(guid: u64, offset: [f32; 3], zoom: f32, pitch: f32, yaw: f32, duration: f32) {
    if !controller::main_mode(|state| state.locked = false) {
        return;
    }
    begin_follow(guid, offset, duration);
    map::lerp(zoom, pitch, yaw, duration);
    let changed = READERS.lock().is_ok_and(|mut readers| {
        let Some(r) = readers
            .active
            .as_mut()
            .filter(|r| r.camera_controller_type == MAIN_CONTROLLER)
        else {
            return false;
        };
        r.camera_controls.locked = true;
        std::mem::take(&mut r.camera_map)
    });
    if changed {
        map::notify_mode(false);
    }
}

pub(crate) fn enable_object_follow(guid: u64, offset: [f32; 3]) {
    begin_follow(guid, offset, FOLLOW_SECONDS);
}

/// How long the original moves its camera to an object that it begins to
/// follow. A move that already goes there keeps its own time.
const FOLLOW_SECONDS: f32 = 1.;

fn begin_follow(guid: u64, offset: [f32; 3], duration: f32) {
    disable_object_follow();
    {
        let Ok(mut readers) = READERS.lock() else {
            return;
        };
        let Some(reader) = readers.active.as_mut() else {
            return;
        };
        if reader.world.handle_for_guid(guid).is_none()
            || reader.camera_follow.is_some_and(|follow| !follow.closing)
        {
            return;
        }
        take_player_view(reader);
        reader.camera_follow = Some(ObjectFollow {
            guid,
            offset,
            closing: false,
            lot: None,
        });
        count_request(reader);
    }
    notify(guid, true);
    // Follow callbacks can detach the camera or select a different object.
    let target = READERS.lock().ok().and_then(|readers| {
        let r = readers.active.as_ref()?;
        let follow = r.camera_follow.filter(|f| !f.closing && f.guid == guid)?;
        Some(follow.target(r))
    });
    match target {
        Some(Some(point)) => travel::to_follow(point, duration),
        Some(None) => disable_object_follow(),
        None => {}
    }
}

/// Metres that a height of a view may differ by for its rounding alone.
const ROUNDING: f32 = 1e-3;

/// True when the current target became invalid and needs a stop event
/// after the reader lock is released.
pub(super) fn update_follow(reader: &mut Reader) -> bool {
    step_follow(reader, 0.)
}

/// As [`update_follow`], and the height for a roof goes on by this time.
fn step_follow(reader: &mut Reader, seconds: f32) -> bool {
    let Some(follow) = reader.camera_follow else {
        return false;
    };
    let Some(target) = follow.target(reader) else {
        return true;
    };
    let Some(camera) = reader.applied_camera else {
        return false;
    };
    // A view of the sky has its target above the centre that follows.
    let centre = reader.camera_transition.centre(camera);
    if follow.closing
        || !reader.camera_controls.stairs && travel::redirect_to(reader, target, seconds)
    {
        return false;
    }
    let sight = std::array::from_fn(|i| camera.eye[i] - centre[i]);
    // On stairs a move of its own smooths the height.
    let stairs = reader.camera_controls.stairs;
    let seconds = if stairs { f32::INFINITY } else { seconds };
    let mut target = travel::follow_centre(reader, target, sight, seconds);
    let rest = SavedCameraView {
        eye: std::array::from_fn(|i| target[i] + sight[i]),
        target,
    };
    let held = roof::held(reader);
    let raise = roof::go_on(reader, held, &rest, seconds);
    target[1] += raise.height;
    // The height comes from a sum that rounds anew at each step.
    let there = [centre[0], centre[2]] == [target[0], target[2]]
        && (centre[1] - target[1]).abs() <= ROUNDING;
    if there && raise == held && reader.camera_travel.is_none() {
        return false;
    }
    let moved = |point: [f32; 3]| std::array::from_fn(|i| target[i] + (point[i] - centre[i]));
    let (eye, target) = (moved(camera.eye), moved(camera.target));
    if reader.camera_controls.stairs
        && travel::step_follow(
            reader,
            [camera, SavedCameraView { eye, target }],
            [held, raise],
        )
    {
        return false;
    }
    if !apply_pose(reader, eye, target) {
        record_unimplemented_in(reader, "Camera_EnableObjectFollow");
        return true;
    }
    roof::hold(reader, raise);
    false
}

/// Tells the window that the scripts want their view seen, even when the
/// request does not move the camera. What the player chose before is over.
fn count_request(reader: &mut Reader) {
    reader.camera_requests = reader.camera_requests.wrapping_add(1);
    reader.camera_visibility.forget_player();
    place_observers(reader);
}

/// How far the player may be beside a followed object and still be on it.
const ON_FOLLOWED: f32 = 0.1;

/// The game has one camera, so a command goes on from the view the player
/// sees. Returns whether the player has left the followed object, which the
/// caller then releases without the reader lock.
fn take_player_view(reader: &mut Reader) -> bool {
    let Some(player) = reader.camera_visibility.player().filter(|_| {
        reader.camera_controller_type == MAIN_CONTROLLER && reader.camera_travel.is_none()
    }) else {
        return false;
    };
    let mut transition = reader.camera_transition;
    transition.see(player.pose, reader.camera_tuning.get(&0));
    let mut pose = player.pose;
    let mut left = false;
    if let Some((beside, now)) = player
        .beside
        .zip(reader.applied_camera)
        .filter(|_| reader.camera_follow.is_some())
        .map(|(beside, view)| (beside, reader.camera_transition.centre(view)))
    {
        let seen = transition.centre(pose);
        left = (seen[0] - beside[0]).hypot(seen[2] - beside[2]) > ON_FOLLOWED;
        if !left {
            // The object has moved on since the player's last frame.
            for i in 0..3 {
                let step = now[i] - beside[i];
                pose.eye[i] += step;
                pose.target[i] += step;
            }
            transition.see(pose, reader.camera_tuning.get(&0));
        }
    }
    if !apply_pose(reader, pose.eye, pose.target) {
        return false;
    }
    reader.camera_transition = transition;
    roof::hold(reader, player.raised);
    // The scripts still have to hear where the player brought the camera.
    reader.camera_controls.limit.by_player = true;
    count_request(reader);
    left
}

/// During a travel the player's input goes on from the turn and the distance
/// the player sees, and the target stays where the travel has brought it.
fn take_player_orbit(reader: &mut Reader) {
    let Some((player, view)) = reader.camera_visibility.player().zip(reader.applied_camera) else {
        return;
    };
    let tuning = reader.camera_tuning.get(&0);
    let centre = reader.camera_transition.centre(view);
    let mut transition = reader.camera_transition;
    transition.see(player.pose, tuning);
    let seen = transition.centre(player.pose);
    let moved = |point: [f32; 3]| std::array::from_fn(|i| centre[i] + (point[i] - seen[i]));
    let (eye, target) = (moved(player.pose.eye), moved(player.pose.target));
    transition.see(SavedCameraView { eye, target }, tuning);
    // The player has changed this view, so a curve of the scripts would throw
    // it back.
    transition.cancel();
    if apply_pose(reader, eye, target) {
        reader.camera_transition = transition;
        reader.camera_controls.limit.by_player = true;
        count_request(reader);
    }
}

pub(super) fn apply_pose(reader: &mut Reader, eye: [f32; 3], target: [f32; 3]) -> bool {
    let forward = std::array::from_fn(|axis| target[axis] - eye[axis]);
    if !reader.particle_scene.set_view(eye, forward) {
        return false;
    }
    reader.applied_camera = Some(SavedCameraView { eye, target });
    place_observers(reader);
    true
}

/// Sets the listener and the view of the particles to the shown camera. The
/// original has one camera for the scripts, the sound and the picture.
fn place_observers(reader: &mut Reader) {
    let Some(SavedCameraView { eye, target }) = shown(reader) else {
        return;
    };
    let forward: [f32; 3] = std::array::from_fn(|axis| target[axis] - eye[axis]);
    reader.particle_scene.set_view(eye, forward);
    // The right axis is forward x up in the Y-up world.
    let right = [-forward[2], 0., forward[0]];
    reader.sounds.set_listener(
        crate::object_audio::audio_position(eye),
        crate::object_audio::audio_position(right),
        crate::object_audio::audio_position(forward),
    );
}

pub(crate) fn set_position_and_target(eye: [f32; 3], target: [f32; 3]) {
    let mut closed = false;
    let accepted = READERS.lock().is_ok_and(|mut readers| {
        let Some(reader) = readers.active.as_mut() else {
            return true;
        };
        if !apply_pose(reader, eye, target) {
            return false;
        }
        // A restored or scripted pose replaces even an off-axis sky focus.
        reader.camera_transition = transition::Transition::default();
        reader.camera_travel = None;
        count_request(reader);
        closed = map::leave_for(reader, SavedCameraView { eye, target });
        true
    });
    if !accepted {
        record_initialization_stub("Camera_SetPositionAndTarget");
    }
    if closed {
        map::notify_mode(false);
    }
}

/// Values one camera mode controller received from `Camera_LoadTuning`.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct CameraTuning {
    pub(crate) values: Vec<f32>,
    pub(crate) flag: bool,
}

// Mode values can arrive while the startup scripts run, before any
// Reader exists. Preserve the current domain's controller configuration.
type Modes = std::collections::BTreeMap<u32, CameraTuning>;
static MODES: std::sync::Mutex<Modes> = std::sync::Mutex::new(Modes::new());

pub(super) fn initial_tuning() -> Modes {
    MODES
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone()
}

/// `Camera_LoadTuning` passes the script's values
/// to the controller of camera mode `kind`: 0, 1 and 3 have one controller,
/// 2 feeds two controllers the same values, and other kinds are ignored. A
/// null array reaches the controller as zero values.
pub(crate) fn load_tuning(kind: u32, values: Option<Option<Vec<f32>>>, flag: i8) {
    let Some(values) = values else {
        record_initialization_stub("Camera_LoadTuning");
        return;
    };
    if kind > 3 {
        return;
    }
    let accepted = READERS.lock().is_ok_and(|mut readers| {
        let tuning = CameraTuning {
            values: values.unwrap_or_default(),
            flag: flag != 0,
        };
        MODES
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(kind, tuning.clone());
        if let Some(reader) = readers.active.as_mut() {
            reader.camera_tuning.insert(kind, tuning);
        }
        true
    });
    if !accepted {
        record_initialization_stub("Camera_LoadTuning");
    }
}

#[cfg(test)]
pub(super) fn tuning(kind: u32) -> Option<CameraTuning> {
    READERS
        .lock()
        .ok()?
        .active
        .as_ref()?
        .camera_tuning
        .get(&kind)
        .cloned()
}

/// Tests the unscaled bounding sphere against the active screen camera.
pub(crate) fn object_on_screen(guid: u64) -> i8 {
    let Ok(mut readers) = READERS.lock() else {
        return 0;
    };
    let Some(reader) = readers.active.as_mut() else {
        return 0;
    };
    match visibility::on_screen(reader, guid) {
        Ok(value) => i8::from(value),
        Err(_) => {
            record_unimplemented_in(reader, "World_IsObjectOnScreenImpl");
            0
        }
    }
}

pub(super) fn steering_at(
    reader: &Reader,
    guid: u64,
    point: [f32; 3],
) -> Result<bool, crate::route_plan::Unsupported> {
    visibility::steering_at(reader, guid, Some(point))
}

/// Body selection uses a larger sphere and the simulation camera only.
pub(super) fn steering_visible(
    reader: &Reader,
    guid: u64,
) -> Result<bool, crate::route_plan::Unsupported> {
    visibility::steering_visible(reader, guid)
}

/// # Safety
///
/// A non-null pointer must be readable for one `ScreenCameraPlanes` during
/// this call. The active reader keeps a copy and never retains the pointer.
#[allow(unsafe_code)]
#[no_mangle]
pub unsafe extern "C" fn openhood_set_manual_camera_v1(view: *const ScreenCameraPlanes) -> i32 {
    let planes = (!view.is_null()).then(|| unsafe { view.read_unaligned() });
    publish_manual(planes, None, Default::default())
}

/// # Safety
///
/// A non-null pointer must be readable for one `ManualCameraView` for this
/// call. Both the current pose and its clipping planes are copied together.
#[allow(unsafe_code)]
#[no_mangle]
pub unsafe extern "C" fn openhood_set_manual_camera_v3(view: *const ManualCameraView) -> i32 {
    if view.is_null() {
        return publish_manual(None, None, Default::default());
    }
    let view = unsafe { view.read_unaligned() };
    publish_manual(Some(view.frustum), Some(view.pose), view.raised)
}

/// Set by the window, which never waits for the simulation here.
static PLAYER_WALKS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

#[allow(unsafe_code)]
#[no_mangle]
pub extern "system" fn openhood_walk_camera_v1() {
    PLAYER_WALKS.store(true, std::sync::atomic::Ordering::Release);
}

/// Returns whether the player has walked since the last call.
fn forget_walk() -> bool {
    PLAYER_WALKS.swap(false, std::sync::atomic::Ordering::AcqRel)
}

/// As in the original, a walk ends the move to a place and the follow, but not
/// a change of the distance or the turn. Returns whether a follow has to end.
fn take_walk(reader: &mut Reader) -> bool {
    if !forget_walk() || reader.camera_controls.locked {
        return false;
    }
    reader.camera_travel = None;
    reader.camera_follow.is_some()
}

fn publish_manual(
    planes: Option<ScreenCameraPlanes>,
    pose: Option<SavedCameraView>,
    raised: crate::saved_camera::CameraRaise,
) -> i32 {
    let Ok(mut readers) = READERS.lock() else {
        return 0;
    };
    let Some(reader) = readers.active.as_mut() else {
        return 0;
    };
    let beside = reader
        .applied_camera
        .map(|view| reader.camera_transition.centre(view));
    let accepted = reader
        .camera_visibility
        .set_manual(planes, pose, (beside, raised));
    if accepted {
        place_observers(reader);
    }
    i32::from(accepted)
}

fn with_controller<T>(read: impl FnOnce(SavedCameraView, [f32; 3]) -> T) -> Option<T> {
    let readers = READERS.read().ok()?;
    controller_pose(readers.active.as_ref()?).map(|(pose, centre)| read(pose, centre))
}

/// As [`with_controller`]. While a save is written the scripts keep the answer
/// in it, so the height for a roof is left out: a load finds it anew.
fn with_kept_controller<T>(read: impl Fn(SavedCameraView, [f32; 3]) -> T) -> Option<T> {
    let saving = super::writer::saving();
    let readers = READERS.read().ok()?;
    let reader = readers.active.as_ref()?;
    let (mut pose, mut centre) = controller_pose(reader)?;
    if saving == Some(reader.handle) {
        let raise = match reader.camera_visibility.player() {
            Some(player) => player.raised,
            None => roof::held(reader),
        };
        for point in [&mut pose.eye, &mut pose.target, &mut centre] {
            point[1] -= raise.height;
        }
    }
    Some(read(pose, centre))
}

/// The view for the sound, the particles and the surroundings. Unlike [`seen`]
/// it leaves the view of the player at a command of the scripts, before the
/// window has drawn the new one.
pub(super) fn shown(reader: &Reader) -> Option<SavedCameraView> {
    reader
        .camera_visibility
        .player()
        .filter(|_| reader.camera_controller_type != cas::CONTROLLER)
        .map(|player| player.pose)
        .or(reader.applied_camera)
}

/// Position of the eye, for a caller that already holds the readers.
pub(super) fn eye(reader: &Reader) -> Option<[f32; 3]> {
    shown(reader).map(|pose| pose.eye)
}

/// The pose of the active controller and the centre of its orbit.
fn controller_pose(reader: &Reader) -> Option<(SavedCameraView, [f32; 3])> {
    if reader.camera_controller_type == cas::CONTROLLER {
        let pose = reader.applied_camera?;
        return Some((pose, pose.target));
    }
    if let Some(pose) = reader.camera_visibility.manual_pose() {
        // The free camera has no scripted orbit or independent sky projection.
        return Some((pose, pose.target));
    }
    let pose = reader.applied_camera?;
    Some((pose, reader.camera_transition.centre(pose)))
}

pub(super) fn pitch_limits(tuning: &CameraTuning, view: &SavedCameraView) -> Option<[f32; 3]> {
    transition::pitch_limits(tuning, view)
}

pub(crate) fn orientation() -> [f32; 2] {
    with_controller(transition::orientation)
        .flatten()
        .unwrap_or_default()
}

pub(crate) fn inverted(key: &str) -> i8 {
    i8::from(crate::device_config::get_property(Some(key.into()), 0) != 0)
}

/// # Safety
/// The script supplies two writable float outputs. Leave them unchanged
/// before the main controller has received its limits.
#[allow(unsafe_code)]
pub(crate) unsafe fn regular_limits(low: *mut std::ffi::c_void, high: *mut std::ffi::c_void) {
    let Ok(readers) = READERS.lock() else {
        return;
    };
    let Some(values) = readers
        .active
        .as_ref()
        .and_then(|r| r.camera_tuning.get(&0))
        .and_then(|t| t.values.get(49..=51))
    else {
        return;
    };
    for (out, value) in [(low, values[0]), (high, values[2])] {
        if !out.is_null() {
            // SAFETY: the caller supplies one writable float at each address.
            unsafe { out.cast::<f32>().write_unaligned(value) };
        }
    }
}

/// Project the sight line onto the horizontal plane at the object's
/// elevation. A sky-facing camera mirrors its vertical component. For
/// a level camera the plane intersection is undefined.
fn projected_distance(view: SavedCameraView, point: [f32; 3]) -> f32 {
    let [x, y, z]: [f32; 3] = std::array::from_fn(|i| view.target[i] - view.eye[i]);
    if y == 0. {
        return f32::MAX;
    }
    let scale = (point[1] - view.eye[1]) / -y.abs();
    let dx = point[0] - (view.eye[0] + x * scale);
    let dz = point[2] - (view.eye[2] + z * scale);
    (dz * dz + dx * dx).sqrt()
}

pub(crate) fn distance_to_object(guid: u64) -> f32 {
    let Ok(readers) = READERS.lock() else {
        return 0.;
    };
    let Some(reader) = readers.active.as_ref() else {
        return 0.;
    };
    let Some(view) = reader
        .camera_visibility
        .manual_pose()
        .or(reader.applied_camera)
    else {
        return 0.;
    };
    reader.world.world_pose(guid).map_or(f32::MAX, |pose| {
        projected_distance(view, pose.transform_point([0.; 3]))
    })
}

#[cfg(test)]
#[test]
fn object_plane_changes_camera_distance_even_with_the_same_horizontal_point() {
    let mut view = SavedCameraView {
        eye: [1., 12., 14.],
        target: [1., 2., 4.],
    };
    assert_eq!(projected_distance(view, [4., 2., 8.]), 5.);
    assert_eq!(projected_distance(view, [4., 6., 8.]), 3.);
    view.target[1] = 22.;
    assert_eq!(projected_distance(view, [4., 6., 8.]), 3.);
    view.target[1] = 12.;
    assert_eq!(projected_distance(view, [4., 6., 8.]), f32::MAX);
}

/// Position of the active controller's eye in world space.
pub(crate) fn position() -> [f32; 3] {
    with_kept_controller(|view, _| view.eye).unwrap_or_default()
}

/// Current controller target, independent of the sky projection and any
/// future destination of the interpolation.
pub(crate) fn target() -> [f32; 3] {
    with_kept_controller(|_, centre| centre).unwrap_or_default()
}

/// The main controller publishes its visual focus for scene detail selection.
pub(crate) fn lod_interest_position() -> [f32; 3] {
    with_controller(|view, _| view.target).unwrap_or_default()
}

/// Distance to the camera's orbit centre, even when looking above the horizon.
pub(crate) fn zoom() -> f32 {
    with_controller(|view, centre| transition::separation(view.eye, centre)).unwrap_or_default()
}

/// Read one consistent pose before taking a dependent scene or UI lock.
pub(crate) fn view() -> Option<SavedCameraView> {
    // The renderer needs the script pose even while it displays a manual one.
    // Sending its own override back would reset the free camera at each frame.
    READERS.lock().ok()?.active.as_ref()?.applied_camera
}

/// The view on the screen: the one the player moved in the window, otherwise
/// the script pose. What is drawn over the scene follows this one.
pub(crate) fn seen() -> Option<SavedCameraView> {
    with_controller(|view, _| view)
}

/// # Safety
///
/// A non-null `out` must be writable for one `SavedCameraView`.
#[allow(unsafe_code)]
#[no_mangle]
pub unsafe extern "C" fn openhood_get_saved_camera_v1(out: *mut SavedCameraView) -> i32 {
    if out.is_null() {
        return 0;
    }
    let Some(view) = view() else {
        return 0;
    };
    unsafe { out.write_unaligned(view) };
    1
}

/// Copies the script pose and the current lens displacement atomically.
///
/// # Safety
///
/// A non-null `out` must be writable for one `SavedCameraFrame`.
#[allow(unsafe_code)]
#[no_mangle]
pub unsafe extern "C" fn openhood_get_saved_camera_v2(out: *mut SavedCameraFrame) -> i32 {
    if out.is_null() {
        return 0;
    }
    let Ok(readers) = READERS.lock() else {
        return 0;
    };
    let Some(reader) = readers.active.as_ref() else {
        return 0;
    };
    let Some(pose) = reader.applied_camera else {
        return 0;
    };
    let frame = SavedCameraFrame {
        pose,
        projection_offset: reader.camera_shake.offset,
    };
    unsafe { out.write_unaligned(frame) };
    1
}

/// Reads a pose, displacement and controller field of view in one lock.
///
/// # Safety
/// A non-null output is writable for one SavedCameraOptics.
#[allow(unsafe_code)]
#[no_mangle]
pub unsafe extern "C" fn openhood_get_saved_camera_v3(
    out: *mut crate::saved_camera::SavedCameraOptics,
) -> i32 {
    if out.is_null() {
        return 0;
    }
    let Some(frame) = projection() else { return 0 };
    unsafe { out.write_unaligned(frame.optics) }
    1
}

fn projection() -> Option<crate::saved_camera::SavedCameraProjection> {
    scene().map(|scene| scene.view)
}

fn scene() -> Option<crate::saved_camera::SavedCameraScene> {
    let readers = READERS.lock().ok()?;
    let r = readers.active.as_ref()?;
    let cas = r.cas_scene.camera();
    let (up, depths) = cas
        .then(|| r.camera_controls.cas.projection())
        .flatten()
        .unwrap_or(([0., 1., 0.], [0.; 2]));
    let view = crate::saved_camera::SavedCameraProjection {
        optics: crate::saved_camera::SavedCameraOptics {
            pose: r.applied_camera?,
            projection_offset: if cas { [0.; 2] } else { r.camera_shake.offset },
            horizontal_fov: photo::lens(r).unwrap_or(0.),
        },
        cas: u32::from(cas),
        up,
        depths,
    };
    Some(crate::saved_camera::SavedCameraScene {
        view,
        requests: r.camera_requests,
        followed: r
            .camera_follow
            .filter(|follow| !follow.closing)
            .map_or(0, |follow| follow.guid),
        raised: roof::held(r),
        travel: travel_beside_player(r),
    })
}

/// What the scripts still move while the player's input is heard.
fn travel_beside_player(r: &Reader) -> u32 {
    use crate::saved_camera::{CAMERA_CARRIES_EYE, CAMERA_STAYS, CAMERA_TRAVELS};
    if r.camera_controller_type != MAIN_CONTROLLER
        || r.camera_controls.locked
        || r.camera_transition.changes_mode()
    {
        return CAMERA_STAYS;
    }
    match r.camera_travel {
        Some(travel) if travel.carries_eye() => CAMERA_CARRIES_EYE,
        None if !r.camera_transition.active() => CAMERA_STAYS,
        _ => CAMERA_TRAVELS,
    }
}

/// Reads the lens, pose, clip range and active channel from one world snapshot.
///
/// # Safety
/// A non-null output is writable for one SavedCameraProjection.
#[allow(unsafe_code)]
#[no_mangle]
pub unsafe extern "C" fn openhood_get_saved_camera_v4(
    out: *mut crate::saved_camera::SavedCameraProjection,
) -> i32 {
    if out.is_null() {
        return 0;
    }
    let Some(frame) = projection() else { return 0 };
    unsafe { out.write_unaligned(frame) }
    1
}

/// Reads the view, the scripts' requests and the followed object in one lock.
///
/// # Safety
/// A non-null output is writable for one SavedCameraScene.
#[allow(unsafe_code)]
#[no_mangle]
pub unsafe extern "C" fn openhood_get_saved_camera_v10(
    out: *mut crate::saved_camera::SavedCameraScene,
) -> i32 {
    if out.is_null() {
        return 0;
    }
    let Some(scene) = scene() else { return 0 };
    unsafe { out.write_unaligned(scene) }
    1
}

#[cfg(test)]
#[test]
fn camera_getters_use_the_last_applied_view_of_the_mounted_world() {
    use super::{SavedNativeReader, TEST_WORLD};
    use oh_world::native_objects::NativeObjects;

    let _guard = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let world = NativeObjects::from_saved([]).unwrap();
    let mount =
        SavedNativeReader::mount(world, [], vec![], 13, vec![], Default::default(), None).unwrap();
    assert_eq!(position(), [0.; 3]);
    assert_eq!(target(), [0.; 3]);
    assert_eq!(lod_interest_position(), [0.; 3]);
    assert_eq!(zoom(), 0.);
    let eye = [4., 7., 14.];
    let focus = [1., 3., 2.];
    set_position_and_target(eye, focus);
    assert_eq!(position(), eye);
    assert_eq!(target(), focus);
    assert_eq!(lod_interest_position(), focus);
    assert_eq!(zoom(), 13.);
    set_position_and_target([0., 1., 0.], [0., 1., 1.]);
    assert_eq!(position(), [0., 1., 0.]);
    assert_eq!(target(), [0., 1., 1.]);
    assert_eq!(lod_interest_position(), [0., 1., 1.]);
    assert_eq!(zoom(), 1.);
    drop(mount);
    assert_eq!(position(), [0.; 3]);
    assert_eq!(target(), [0.; 3]);
    assert_eq!(lod_interest_position(), [0.; 3]);
    assert_eq!(zoom(), 0.);
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::saved_native_reader::{SavedNativeReader, TEST_WORLD};
    use oh_world::native_objects::{
        NativeGroupFrame, NativeObjectState, NativeObjects, NativeTransform,
    };

    #[test]
    fn controller_type_belongs_to_the_world_and_is_independent_of_map_mode() -> anyhow::Result<()> {
        let _guard = TEST_WORLD
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        assert_eq!(controller_type(), 1);
        let world = NativeObjects::from_saved([])?;
        let mount =
            SavedNativeReader::mount(world, [], vec![], 13, vec![], Default::default(), None)?;
        assert_eq!(controller_type(), 1);
        READERS.lock().unwrap().active.as_mut().unwrap().camera_map = true;
        assert_eq!(controller_type(), 1);
        for kind in [5, 8, 0] {
            READERS
                .lock()
                .unwrap()
                .active
                .as_mut()
                .unwrap()
                .camera_controller_type = kind;
            assert_eq!(controller_type(), kind);
        }
        drop(mount);
        assert_eq!(controller_type(), 1);
        Ok(())
    }

    /// The window shows the view of the player and publishes it, or takes it
    /// back.
    #[allow(unsafe_code)]
    pub(in crate::saved_native_reader) fn publish(pose: Option<SavedCameraView>) {
        let view = pose.map(|pose| ManualCameraView {
            frustum: ScreenCameraPlanes {
                planes: [[0., 0., -1., 0.]; 6],
            },
            pose,
            raised: Default::default(),
        });
        let view = view.as_ref().map_or(std::ptr::null(), std::ptr::from_ref);
        // SAFETY: the setter borrows the view for this call only.
        let status = unsafe { openhood_set_manual_camera_v3(view) };
        assert_eq!(status, 1);
    }

    pub(in crate::saved_native_reader) fn object(
        guid: u64,
        position: Option<[f32; 3]>,
    ) -> NativeObjectState {
        NativeObjectState {
            guid,
            group: 1,
            group_origin: [0.; 3],
            group_heading: 0.,
            destination_frame: Some(NativeGroupFrame::default()),
            spatial: Default::default(),
            lighting_dimmer: None,
            sacs: false,
            audio: false,
            catalog: None,
            preset: None,
            visual: None,
            slot_resource: None,
            managed_record: None,
            transform: position.map(|position| NativeTransform {
                position,
                rotation: [0., 0., 0., 1.],
                parent: None,
            }),
            location: None,
        }
    }

    #[test]
    fn follow_lock_releases_the_old_object_and_leaves_map_view() -> anyhow::Result<()> {
        let _guard = TEST_WORLD.lock().unwrap_or_else(|e| e.into_inner());
        let world = NativeObjects::from_saved([object(14, Some([20., 8., 5.]))])?;
        let _mount =
            SavedNativeReader::mount(world, [], vec![], 1, vec![], Default::default(), None)?;
        set_position_and_target([0., 4., 8.], [1., 0., 2.]);
        READERS.lock().unwrap().active.as_mut().unwrap().camera_map = true;
        lock(14, [0., 1., 0.], 4., -20., 30., 0.3);
        assert_eq!(object_follow_id(), 14);
        assert_eq!(is_map_view_mode_enabled(), 0);
        assert!(
            READERS
                .lock()
                .unwrap()
                .active
                .as_ref()
                .unwrap()
                .camera_controls
                .locked
        );
        unlock();
        assert_eq!(object_follow_id(), 0);
        assert!(
            !READERS
                .lock()
                .unwrap()
                .active
                .as_ref()
                .unwrap()
                .camera_controls
                .locked
        );
        Ok(())
    }

    #[test]
    fn target_changes_with_the_applied_follow_frame_only() -> anyhow::Result<()> {
        let _serial = TEST_WORLD.lock().unwrap_or_else(|error| error.into_inner());
        let world = NativeObjects::from_saved([object(11, Some([7., 2., 1.]))])?;
        let mount =
            SavedNativeReader::mount(world, [], vec![], 1, vec![], Default::default(), None)?;
        set_position_and_target([0., 4., 8.], [1., 0., 2.]);
        READERS
            .lock()
            .unwrap()
            .active
            .as_mut()
            .unwrap()
            .camera_follow = Some(ObjectFollow {
            guid: 11,
            offset: [0., 1., -2.],
            closing: false,
            lot: None,
        });
        assert_eq!(target(), [1., 0., 2.]);
        assert!(!update_follow(
            READERS.lock().unwrap().active.as_mut().unwrap()
        ));
        assert_eq!(target(), [7., 3., -1.]);
        assert_eq!(position(), [6., 7., 5.]);
        let (mut pose, mut followed) = ([0.; 6], 0);
        let mut read = || oh_script_camera_v1(Some(&mut pose), Some(&mut followed));
        assert_eq!(read(), 1);
        assert_eq!((pose, followed), ([6., 7., 5., 7., 3., -1.], 11));
        disable_object_follow();
        assert_eq!(oh_script_camera_v1(Some(&mut pose), Some(&mut followed)), 1);
        assert_eq!(followed, 0);
        assert!(super::super::can_post_load(mount.handle()));
        Ok(())
    }

    #[test]
    fn a_missing_view_object_or_transform_is_a_supported_negative() -> anyhow::Result<()> {
        let _serial = TEST_WORLD.lock().unwrap_or_else(|error| error.into_inner());
        let world = NativeObjects::from_saved([object(11, None), object(12, Some([0., 0., 4.]))])?;
        let reader =
            SavedNativeReader::mount(world, [], vec![], 1, vec![], Default::default(), None)?;
        assert_eq!(object_on_screen(12), 0);
        let (mut pose, mut followed) = ([0.; 6], 7);
        assert_eq!(oh_script_camera_v1(Some(&mut pose), Some(&mut followed)), 0);
        assert!(pose[0].is_nan() && followed == 0);
        set_position_and_target([0.; 3], [0., 0., 1.]);
        assert_eq!(object_on_screen(13), 0);
        assert_eq!(object_on_screen(11), 0);
        assert!(super::super::can_post_load(reader.handle()));
        Ok(())
    }
}
