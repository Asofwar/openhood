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

/// Horizontal angle is in radians. Zero selects the normal world profile.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
#[repr(C)]
pub struct SavedCameraOptics {
    pub pose: SavedCameraView,
    pub projection_offset: [f32; 2],
    pub horizontal_fov: f32,
}
impl SavedCameraOptics {
    pub fn lens(self) -> Option<f32> {
        (self.horizontal_fov > 0.).then_some(self.horizontal_fov)
    }
}
pub type GetSavedCameraV3 = unsafe extern "C" fn(*mut SavedCameraOptics) -> i32;
pub const GET_SAVED_CAMERA_SYMBOL_V3: &[u8] = b"openhood_get_saved_camera_v3\0";

/// A CAS camera selects a different scene channel. Its interpolated up axis
/// can tilt away from world up. A zero depth pair retains the world profile.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
#[repr(C)]
pub struct SavedCameraProjection {
    pub optics: SavedCameraOptics,
    pub cas: u32,
    pub up: [f32; 3],
    pub depths: [f32; 2],
}

pub type GetSavedCameraV4 = unsafe extern "C" fn(*mut SavedCameraProjection) -> i32;
pub const GET_SAVED_CAMERA_SYMBOL_V4: &[u8] = b"openhood_get_saved_camera_v4\0";

/// `requests` counts what the scripts have asked of the camera. It also changes
/// for a request that leaves the pose as it is, such as a look at a Sim that
/// the camera is already on, and when a camera key goes on from the view of the
/// player. `orders` leaves these keys out. `map` is 1 while the town map is open.
/// `aim` is the place that the last order moves the camera to when it leaves the
/// distance and the turn alone, and zero for every other order.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
#[repr(C)]
pub struct SavedCameraScene {
    pub view: SavedCameraProjection,
    pub requests: u32,
    pub orders: u32,
    pub map: u32,
    pub aim: [f32; 3],
}

pub type GetSavedCameraV7 = unsafe extern "C" fn(*mut SavedCameraScene) -> i32;
pub const GET_SAVED_CAMERA_SYMBOL_V7: &[u8] = b"openhood_get_saved_camera_v7\0";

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

/// Writes where the view ray from an eye through a target first meets the
/// terrain, a floor of a shown level or a wall. Returns 1, or 0 when it meets
/// nothing within the main camera's greatest distance.
pub type GetGroundInViewV1 =
    extern "system" fn(Option<&SavedCameraView>, Option<&mut [f32; 3]>) -> i32;
pub const GET_GROUND_IN_VIEW_SYMBOL_V1: &[u8] = b"openhood_ground_in_view_v1\0";

/// Writes the world position of an object. Returns 1, or 0 without one.
pub type GetObjectPositionV1 = extern "system" fn(u64, Option<&mut [f32; 3]>) -> i32;
pub const GET_OBJECT_POSITION_SYMBOL_V1: &[u8] = b"openhood_object_position_v1\0";

/// What holds the window's own camera, by the tuning of the main camera.
#[derive(Clone, Copy, Debug, PartialEq)]
#[repr(C)]
pub struct CameraBoundsV2 {
    /// Nearest and farthest distance to the target. Both are the distance of
    /// the map while the view is there or on its way.
    pub distances: [f32; 2],
    /// Lowest and highest slope of the view at its distance, in radians, and
    /// the one from which on only the view goes up and the eye stays.
    pub pitch: [f32; 3],
    /// How far one click of the wheel goes in and out at the nearest distance,
    /// and how much farther for each metre beyond it.
    pub wheel: [f32; 3],
    /// Least world height of the eye, or minus infinity where no ground is known.
    pub lowest: f32,
}

impl Default for CameraBoundsV2 {
    /// The distances and the wheel of the scripts before any tuning. Their slopes depend on
    /// the distance, so a view without tuning only stays off the vertical.
    fn default() -> Self {
        Self {
            distances: [2.5, 30.],
            pitch: [-1.5, 1.5, 1.5],
            wheel: [0.4915, 0.4915, 0.2849],
            lowest: f32::NEG_INFINITY,
        }
    }
}

/// Writes the bounds of a camera at this world pose. Returns 1, or 0 without a world.
pub type GetCameraBoundsV2 =
    extern "system" fn(Option<&SavedCameraView>, Option<&mut CameraBoundsV2>) -> i32;
pub const GET_CAMERA_BOUNDS_SYMBOL_V2: &[u8] = b"openhood_camera_bounds_v2\0";

pub type GetWallCutawayFocusV1 = extern "C" fn() -> WallCutawayFocus;

pub const GET_WALL_CUTAWAY_FOCUS_SYMBOL_V1: &[u8] = b"openhood_get_wall_cutaway_focus_v1\0";
