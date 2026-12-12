use crate::saved_camera::SavedCameraView;

use super::{record_initialization_stub, record_unimplemented_in, Reader, READERS};
use std::sync::OnceLock;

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
    offset: [f32; 3],
    closing: bool,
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

pub(crate) fn enable_object_follow(guid: u64, offset: [f32; 3]) {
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
        reader.camera_follow = Some(ObjectFollow {
            guid,
            offset,
            closing: false,
        });
    }
    notify(guid, true);
    let lost = READERS
        .lock()
        .is_ok_and(|mut readers| readers.active.as_mut().is_some_and(update_follow));
    if lost {
        disable_object_follow();
    }
}

/// True when the current target became invalid and needs a stop event
/// after the reader lock is released.
pub(super) fn update_follow(reader: &mut Reader) -> bool {
    let Some(follow) = reader.camera_follow else {
        return false;
    };
    let Some(target) = follow.target(reader) else {
        return true;
    };
    let Some(camera) = reader.applied_camera else {
        return false;
    };
    if follow.closing || camera.target == target {
        return false;
    }
    let eye = std::array::from_fn(|axis| target[axis] + (camera.eye[axis] - camera.target[axis]));
    if !apply_pose(reader, eye, target) {
        record_unimplemented_in(reader, "Camera_EnableObjectFollow");
        return true;
    }
    false
}

fn apply_pose(reader: &mut Reader, eye: [f32; 3], target: [f32; 3]) -> bool {
    let forward = std::array::from_fn(|axis| target[axis] - eye[axis]);
    if !reader.particle_scene.set_view(eye, forward) {
        return false;
    }
    // The script camera is the audio listener; its right axis is
    // forward x up in the Y-up world.
    let right = [-forward[2], 0., forward[0]];
    reader.sounds.set_listener(
        crate::object_audio::audio_position(eye),
        crate::object_audio::audio_position(right),
        crate::object_audio::audio_position(forward),
    );
    reader.applied_camera = Some(SavedCameraView { eye, target });
    true
}

pub(crate) fn set_position_and_target(eye: [f32; 3], target: [f32; 3]) {
    let accepted = READERS.lock().is_ok_and(|mut readers| {
        let Some(reader) = readers.active.as_mut() else {
            return true;
        };
        apply_pose(reader, eye, target)
    });
    if !accepted {
        record_initialization_stub("Camera_SetPositionAndTarget");
    }
}

/// Values one camera mode controller received from `Camera_LoadTuning`.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct CameraTuning {
    pub(crate) values: Vec<f32>,
    pub(crate) flag: bool,
}

/// `Camera_LoadTuning` (`0x73D5B0` -> `0x96B580`) passes the script's values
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
        if let Some(reader) = readers.active.as_mut() {
            reader.camera_tuning.insert(
                kind,
                CameraTuning {
                    values: values.unwrap_or_default(),
                    flag: flag != 0,
                },
            );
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

/// `World_IsObjectOnScreenImpl` (`0x78AAB0`) tests the object's bounding sphere
/// against the active view frustum (`0x68D130`). Before
/// `Camera.RestorePersistedState` places the camera, no view looks at the saved
/// world, so the answer is false; afterwards the frustum is not modelled.
pub(crate) fn object_on_screen(guid: u64) -> i8 {
    let placed = READERS.lock().ok().and_then(|readers| {
        let reader = readers.active.as_ref()?;
        reader.world.handle_for_guid(guid)?;
        Some(reader.applied_camera.is_some())
    });
    if placed == Some(true) {
        super::record_unimplemented("World_IsObjectOnScreenImpl");
    }
    0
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
    let Ok(readers) = READERS.lock() else {
        return 0;
    };
    let Some(view) = readers
        .active
        .as_ref()
        .and_then(|reader| reader.applied_camera)
    else {
        return 0;
    };
    unsafe { out.write_unaligned(view) };
    1
}
