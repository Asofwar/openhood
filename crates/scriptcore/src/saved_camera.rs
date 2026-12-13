//! Applied world-space camera pose for the live game renderer.

#[derive(Clone, Copy, Debug, Default, PartialEq)]
#[repr(C)]
pub struct SavedCameraView {
    pub eye: [f32; 3],
    pub target: [f32; 3],
}

/// Writes the applied pose and returns 1, or returns 0 until a pose exists.
pub type GetSavedCameraV1 = unsafe extern "C" fn(*mut SavedCameraView) -> i32;

pub const GET_SAVED_CAMERA_SYMBOL_V1: &[u8] = b"openhood_get_saved_camera_v1\0";

/// One coherent scene sample. Offset is the position of the projection
/// window's centre in the camera plane at unit depth, in right/up order.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
#[repr(C)]
pub struct SavedCameraFrame {
    pub pose: SavedCameraView,
    pub projection_offset: [f32; 2],
}

pub type GetSavedCameraV2 = unsafe extern "C" fn(*mut SavedCameraFrame) -> i32;

pub const GET_SAVED_CAMERA_SYMBOL_V2: &[u8] = b"openhood_get_saved_camera_v2\0";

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

/// The planes and actual focus of one displayed frame in world space.
/// Planes alone identify a viewing direction but not the distance to its target.
#[derive(Clone, Copy, Debug, PartialEq)]
#[repr(C)]
pub struct ManualCameraView {
    pub frustum: ScreenCameraPlanes,
    pub pose: SavedCameraView,
}

/// A null pointer gives control back to the most recent scripted pose.
pub type SetManualCameraV2 = unsafe extern "C" fn(*const ManualCameraView) -> i32;

pub const SET_MANUAL_CAMERA_SYMBOL_V2: &[u8] = b"openhood_set_manual_camera_v2\0";

/// Last cutaway point and the lot and signed floor that received it.
/// A zero lot means that no building is in focus.
#[derive(Clone, Copy, Debug, PartialEq)]
#[repr(C)]
pub struct WallCutawayFocus {
    pub lot: u64,
    pub world: [f32; 3],
    pub local: [f32; 2],
    pub level: i32,
}

pub type GetWallCutawayFocusV1 = extern "C" fn() -> WallCutawayFocus;

pub const GET_WALL_CUTAWAY_FOCUS_SYMBOL_V1: &[u8] = b"openhood_get_wall_cutaway_focus_v1\0";
