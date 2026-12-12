//! Applied world-space camera pose for the live game renderer.

#[derive(Clone, Copy, Debug, PartialEq)]
#[repr(C)]
pub struct SavedCameraView {
    pub eye: [f32; 3],
    pub target: [f32; 3],
}

/// Writes the applied pose and returns 1, or returns 0 until a pose exists.
pub type GetSavedCameraV1 = unsafe extern "C" fn(*mut SavedCameraView) -> i32;

pub const GET_SAVED_CAMERA_SYMBOL_V1: &[u8] = b"openhood_get_saved_camera_v1\0";

/// Inward-facing unit planes in world coordinates. A point is inside a plane
/// when the dot product with its first three entries plus the fourth is nonnegative.
#[derive(Clone, Copy, Debug, PartialEq)]
#[repr(C)]
pub struct ScreenCameraPlanes {
    pub planes: [[f32; 4]; 6],
}

/// Publishes the interactive free camera for screen queries. Null restores
/// the script view. Returns one if the active world accepted the change.
pub type SetManualCameraV1 = unsafe extern "C" fn(*const ScreenCameraPlanes) -> i32;

pub const SET_MANUAL_CAMERA_SYMBOL_V1: &[u8] = b"openhood_set_manual_camera_v1\0";
