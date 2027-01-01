//! Applied world-space camera pose for the live game renderer.

#[derive(Clone, Copy, Debug, Default, PartialEq)]
#[repr(C)]
pub struct SavedCameraView {
    pub eye: [f32; 3],
    pub target: [f32; 3],
}

/// How far a shown roof has moved the eye and the target of a view up, in
/// metres, and how fast that height still changes.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
#[repr(C)]
pub struct CameraRaise {
    pub height: f32,
    pub speed: f32,
}

impl CameraRaise {
    /// After a longer frame the original does not smooth the height.
    const LONGEST_STEP: f32 = 0.1;

    /// Goes on to the height `end`. The spring is `kMainHeightSpringConstant`,
    /// `kMainHeightDampingConstant` and `kMainHeightSpringMinClamp` of the scripts.
    #[must_use]
    pub fn toward(self, end: f32, [pull, damping, slowest]: [f32; 3], seconds: f32) -> Self {
        let left = end - self.height;
        // The sums behind `end` round anew at each step.
        let there = self.speed == 0. && left.abs() <= 0.001;
        if there || seconds.is_nan() || seconds <= 0. {
            return self;
        }
        let end = Self {
            height: end,
            speed: 0.,
        };
        if seconds >= Self::LONGEST_STEP {
            return end;
        }
        let force = left * pull - self.speed * damping;
        let mut speed = self.speed + force * seconds;
        if speed.abs() < slowest && force * left > 0. && speed * left >= 0. {
            speed = slowest.copysign(left);
        }
        let way = speed * seconds;
        // A roof that is gone again finds the height still on its way up.
        if left == 0. || way * left > 0. && way.abs() >= left.abs() {
            return end;
        }
        Self {
            height: self.height + way,
            speed,
        }
    }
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
/// player. `followed` is the object that the camera follows, or 0. The pose of
/// `view` contains the height of `raised`. `travel` is one of `CAMERA_STAYS`,
/// `CAMERA_TRAVELS` and `CAMERA_CARRIES_EYE`.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
#[repr(C)]
pub struct SavedCameraScene {
    pub view: SavedCameraProjection,
    pub requests: u32,
    pub followed: u64,
    pub raised: CameraRaise,
    pub travel: u32,
}

pub type GetSavedCameraV10 = unsafe extern "C" fn(*mut SavedCameraScene) -> i32;
pub const GET_SAVED_CAMERA_SYMBOL_V10: &[u8] = b"openhood_get_saved_camera_v10\0";

/// No travel of the scripts goes on beside the input of the player. A locked
/// camera and the way to or from the map do not give way to it either.
pub const CAMERA_STAYS: u32 = 0;
/// The scripts move the target, the distance or the turn. The player's input
/// takes over the distance or the turn and leaves the rest.
pub const CAMERA_TRAVELS: u32 = 1;
/// The scripts move the eye too. Any input of the player leaves them only the
/// target.
pub const CAMERA_CARRIES_EYE: u32 = 2;

/// Tells the camera that the player walks away with it. The window calls it for
/// every frame of such a walk, and the next step of the camera hears of it.
pub type WalkCameraV1 = extern "system" fn();
pub const WALK_CAMERA_SYMBOL_V1: &[u8] = b"openhood_walk_camera_v1\0";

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
/// The pose contains the height of `raised`.
#[derive(Clone, Copy, Debug, PartialEq)]
#[repr(C)]
pub struct ManualCameraView {
    pub frustum: ScreenCameraPlanes,
    pub pose: SavedCameraView,
    pub raised: CameraRaise,
}

/// A null pointer gives control back to the most recent scripted pose.
pub type SetManualCameraV3 = unsafe extern "C" fn(*const ManualCameraView) -> i32;

pub const SET_MANUAL_CAMERA_SYMBOL_V3: &[u8] = b"openhood_set_manual_camera_v3\0";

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

/// What holds the window's own camera, by the tuning of the main camera.
#[derive(Clone, Copy, Debug, PartialEq)]
#[repr(C)]
pub struct CameraBoundsV5 {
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
    /// How far the shown roof under the eye moves this view up in the end.
    pub roof: f32,
    /// The spring that moves it there, see [`CameraRaise::toward`].
    pub spring: [f32; 3],
    /// How the keys walk this view: metres a second alone and with Shift, by
    /// how much they grow at the distance of this view, and what is left of the
    /// speed a second after the last input. Zero stops the view at once.
    pub walk: [f32; 4],
    /// Whether this is the rule of the main camera, where each axis adds its
    /// own speed. Otherwise a diagonal is as fast as one axis.
    pub main: u32,
    /// The speeds of the mouse at the edge of the screen, alone and with Shift.
    /// The growth and the rest are those of `walk`. Zeros when it is off.
    pub edge: [f32; 2],
}

impl Default for CameraBoundsV5 {
    /// The distances and the wheel of the scripts before any tuning. Their slopes depend on
    /// the distance, so a view without tuning only stays off the vertical.
    /// The speeds of the walk are our own.
    fn default() -> Self {
        Self {
            distances: [2.5, 30.],
            pitch: [-1.5, 1.5, 1.5],
            wheel: [0.4915, 0.4915, 0.2849],
            lowest: f32::NEG_INFINITY,
            roof: 0.,
            spring: [30., 10., 0.3],
            walk: [6., 16., 1., 0.],
            main: 0,
            edge: [0.; 2],
        }
    }
}

/// Writes the bounds of a camera at this world pose. Returns 1, or 0 without a world.
pub type GetCameraBoundsV5 =
    extern "system" fn(Option<&SavedCameraView>, Option<&mut CameraBoundsV5>) -> i32;
pub const GET_CAMERA_BOUNDS_SYMBOL_V5: &[u8] = b"openhood_camera_bounds_v5\0";

pub type GetWallCutawayFocusV1 = extern "C" fn() -> WallCutawayFocus;

pub const GET_WALL_CUTAWAY_FOCUS_SYMBOL_V1: &[u8] = b"openhood_get_wall_cutaway_focus_v1\0";
