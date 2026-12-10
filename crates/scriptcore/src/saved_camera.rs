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
