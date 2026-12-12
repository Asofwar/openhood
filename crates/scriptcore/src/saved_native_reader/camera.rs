use crate::saved_camera::SavedCameraView;

use super::{record_initialization_stub, READERS};

pub(crate) fn set_position_and_target(eye: [f32; 3], target: [f32; 3]) {
    let accepted = READERS.lock().is_ok_and(|mut readers| {
        let Some(reader) = readers.active.as_mut() else {
            return true;
        };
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
