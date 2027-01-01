//! Synchronous window snapshots shared by the script DLL and the saved-world renderer.
use std::ffi::c_void;

/// Physical render size, display refresh rate in Hz and fullscreen status.
/// Four zeroes detach the rendering device.
pub type SetDisplayModeV1 = extern "system" fn(u32, u32, u32, u8);
pub const SET_DISPLAY_MODE_SYMBOL_V1: &[u8] = b"oh_set_display_mode_v1\0";

/// Ends one live frame for `OPENHOOD_NATIVE_PROFILE`: the wall time of its
/// simulation step in microseconds. Does nothing when the profile is off.
pub type NativeProfileFrameV1 = extern "system" fn(u64);
pub const NATIVE_PROFILE_FRAME_SYMBOL_V1: &[u8] = b"oh_native_profile_frame_v1\0";
/// Writes the native profile's table and frame lines now.
pub type NativeProfileFlushV1 = extern "system" fn();
pub const NATIVE_PROFILE_FLUSH_SYMBOL_V1: &[u8] = b"oh_native_profile_flush_v1\0";

/// Script requests for the presentation owner. Width zero means no
/// outstanding mode change. Refresh is the preferred frequency in Hz.
#[repr(C)]
#[derive(Default, Clone, Copy, Debug, Eq, PartialEq)]
pub struct UiControlV1 {
    pub quit: u32,
    pub width: u32,
    pub height: u32,
    pub refresh: u32,
    pub fullscreen: u32,
}
/// Drain at most one coalesced request on the window thread.
pub type TakeUiControlV1 = extern "system" fn() -> UiControlV1;
/// The full screen mode the window starts with. Width zero means a window.
pub type StartDisplayV1 = extern "system" fn() -> UiControlV1;
pub const START_DISPLAY_SYMBOL_V1: &[u8] = b"oh_start_display_v1\0";

/// Rendering flags and the screen effect selected by the active world.
#[repr(C)]
#[derive(Default, Clone, Copy, Debug, Eq, PartialEq)]
pub struct SceneSettingsV1 {
    pub no_render: u32,
    pub no_fill: u32,
    pub style: u32,
}
pub type GetSceneSettingsV1 = extern "system" fn() -> SceneSettingsV1;

/// Nonzero if mirrors show the scene and not only their environment probe:
/// `RenderReflectionsEnabled` of the graphics options applied last.
pub type MirrorReflectionsV1 = extern "system" fn() -> i8;
pub const MIRROR_REFLECTIONS_SYMBOL_V1: &[u8] = b"oh_mirror_reflections_v1\0";

/// Nonzero if the scene casts dynamic shadows: `RenderShadowsEnabled` of the
/// graphics options applied last.
pub type SceneShadowsV1 = extern "system" fn() -> i8;
pub const SCENE_SHADOWS_SYMBOL_V1: &[u8] = b"oh_scene_shadows_v1\0";

/// Samples per pixel that smooth the edges of the scene, 0 for none: `FSAALevel`
/// of the graphics options applied last.
pub type SceneSamplesV1 = extern "system" fn() -> u32;
pub const SCENE_SAMPLES_SYMBOL_V1: &[u8] = b"oh_scene_samples_v1\0";

/// What an open lot takes over from the graphics options applied last.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SceneDetailV1 {
    /// `ShadowMapSize` in texels, 0 if the rules do not name one.
    pub shadow_map: u32,
    /// The `TreeQuality` option from 1 to 4, 0 if the rules do not have it.
    pub tree_quality: u32,
    /// Nonzero if the scene may bloom: `RenderPostProcessEnabled`.
    pub post_process: u32,
}

pub type GetSceneDetailV1 = extern "system" fn() -> SceneDetailV1;
pub const SCENE_DETAIL_SYMBOL_V1: &[u8] = b"oh_scene_detail_v1\0";

pub const TAKE_UI_CONTROL_SYMBOL_V1: &[u8] = b"oh_take_ui_control_v1\0";

/// Whether a request to quit waits. It takes nothing, so a window that draws
/// no frame can ask at any time and leaves a mode change for the next frame.
pub type UiQuitRequestedV1 = extern "system" fn() -> u32;
pub const UI_QUIT_REQUESTED_SYMBOL_V1: &[u8] = b"oh_ui_quit_requested_v1\0";

/// Live client area in physical pixels. May enter script handlers synchronously.
/// Call from the script owner before admitting pointer events for this frame.
pub type ResizeUiV1 = extern "system" fn(u32, u32);
pub const RESIZE_UI_SYMBOL_V1: &[u8] = b"oh_resize_ui_v1\0";

/// One visible window. Both UTF-8 strings are borrowed until the sink returns.
/// Positions are in root UI units. Colours use packed ARGB, straight alpha.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct UiWindowV1 {
    /// Use the window handle to visit its drawable in the same frame.
    pub handle: u32,
    pub class: u32,
    pub id: u32,
    pub flags: u32,
    pub state: u32,
    /// Top left, top right, bottom right, bottom left, after ancestor transforms.
    pub corners: [[f32; 2]; 4],
    /// Left, top, right, bottom, in root coordinates.
    pub clip: [f32; 4],
    pub root_size: [f32; 2],
    /// Local extents before animation and scaling.
    pub size: [f32; 2],
    /// Shade including inherited window colour.
    pub color: u32,
    pub text: *const u8,
    pub text_len: usize,
    pub font_id: u32,
    pub font_pixels: f32,
    pub line_spacing: f32,
    pub bold: u8,
    pub italic: u8,
    /// Text colour before applying the inherited shade.
    pub text_color: u32,
    pub text_border: [f32; 4],
    pub horizontal_align: u32,
    pub vertical_align: u32,
    pub word_wrap: u32,
    pub overflow: u32,
    pub font_family: *const u8,
    pub font_family_len: usize,
    /// Optional fill, drawn underneath a window's drawable.
    pub fill_color: u32,
    /// Clip before transforming to root coordinates.
    pub local_clip: [f32; 4],
}

pub type UiFrameSinkV1 = extern "system" fn(*mut c_void, *const UiWindowV1);
/// Windows arrive back to front. A successful call returns their count, including zero.
pub type VisitUiFrameV1 = extern "system" fn(Option<UiFrameSinkV1>, *mut c_void) -> i32;

pub const UI_FRAME_SYMBOL_V1: &[u8] = b"oh_visit_ui_frame_v1\0";

/// Each font file (face zero) is borrowed for the duration of the callback.
pub type UiFontSinkV1 = extern "system" fn(*mut c_void, *const u8, usize);
/// Given a window's font_id, return the one-based primary face index, zero
/// for an unknown style or -1 on error. A supplied sink receives every face
/// in stylesheet order. That order stays fixed across calls in one session.
pub type VisitUiFontV1 = extern "system" fn(u32, Option<UiFontSinkV1>, *mut c_void) -> i32;
pub const UI_FONT_SYMBOL_V1: &[u8] = b"oh_visit_ui_font_v1\0";

/// The selected pointer. A window and a bitmap are mutually exclusive.
/// An empty provider hides the pointer, as does the invisible standard id.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct UiCursorV1 {
    pub id: u32,
    pub window: u32,
    pub image: crate::ui_image_frame::UiImageKeyV1,
    pub hotspot: [i32; 2],
}

/// Reports the window below the pointer and receives the resulting cursor.
/// A zero window means the pointer lies outside the UI.
pub type UpdateUiCursorV1 = unsafe extern "C" fn(u32, *mut UiCursorV1) -> i32;
pub const UI_CURSOR_SYMBOL_V1: &[u8] = b"oh_update_ui_cursor_v1\0";

/// A normalized pointer in the live viewport. The visitor sees all HUD layers
/// including a registered cursor window. A bitmap cursor is drawn by the host.
pub type VisitUiPointerFrameV1 =
    unsafe extern "C" fn(f32, f32, Option<UiFrameSinkV1>, *mut c_void, *mut UiCursorV1) -> i32;
pub const UI_POINTER_FRAME_SYMBOL_V1: &[u8] = b"oh_visit_ui_pointer_frame_v1\0";

/// Last interactive pointer in root coordinates, together with its hit window.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct LivePointerV1 {
    pub handle: u32,
    pub root_size: [f32; 2],
    pub position: [f32; 2],
    /// One when the scene owns the hit, zero over a HUD control or empty area.
    pub scene: u32,
}

pub type GetLivePointerV1 = unsafe extern "C" fn(*mut LivePointerV1) -> i32;
pub const LIVE_POINTER_SYMBOL_V1: &[u8] = b"oh_get_live_pointer_v1\0";

/// Take the pending cursor target in physical client pixels. Returns one
/// when both coordinates have been written, zero if no request is pending.
pub type TakeCursorPositionV1 = unsafe extern "C" fn(*mut [i32; 2]) -> i32;
pub const TAKE_CURSOR_POSITION_SYMBOL_V1: &[u8] = b"oh_take_cursor_position_v1\0";

/// Ordered input from an interactive viewport, in fractions of its width and height.
/// Positions outside the viewport are meaningful while a control holds capture.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct UiMouseV1 {
    pub kind: u32,
    pub position: [f32; 2],
    /// Button code for edges, signed vertical delta for WHEEL, otherwise zero.
    pub key: i32,
    pub modifiers: i32,
}

impl UiMouseV1 {
    pub const CANCEL: u32 = 0;
    pub const DOWN: u32 = 6;
    pub const UP: u32 = 7;
    pub const MOVE: u32 = 8;
    pub const WHEEL: u32 = 9;
}

/// Zero rejects an invalid packet. A press or a wheel notch returning two is on
/// the HUD and must not also turn or move the manual camera. Other accepted
/// packets return one.
pub type QueueUiMouseV1 = extern "C" fn(UiMouseV1) -> i32;
pub const QUEUE_UI_MOUSE_SYMBOL_V1: &[u8] = b"oh_queue_ui_mouse_v1\0";

/// What a text field shows besides its text, in characters of that text.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct UiEditV1 {
    /// The first selected character and the one after the last.
    pub selection: [u32; 2],
    /// The character behind the caret. `u32::MAX` draws no caret.
    pub caret: u32,
    pub caret_color: u32,
    pub selected_text_color: u32,
    pub selection_color: u32,
    /// Nonzero when every character of the text is the sign of a hidden one.
    pub hidden: u32,
    /// How far the text is moved to the left and up.
    pub scroll: [f32; 2],
}
/// Returns one after a write for a text field, zero for another window. The
/// frame sink may call it for the window it receives.
pub type GetUiEditV1 = unsafe extern "C" fn(u32, *mut UiEditV1) -> i32;
pub const UI_EDIT_SYMBOL_V1: &[u8] = b"oh_ui_edit_v1\0";
pub const TEXT_EDIT_CLASS: u32 = 0x6f42_b4f0;

/// Where one character of a drawn text field begins, in units of its window and
/// without the scrolling.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct UiEditPlaceV1 {
    pub left: f32,
    pub top: f32,
    pub bottom: f32,
}
/// A window and one place more than its text has characters. The DLL keeps them
/// until the next call for that window. The last argument is the width of the
/// caret.
pub type SetUiEditPlacesV1 = unsafe extern "C" fn(u32, *const UiEditPlaceV1, usize, f32);
pub const UI_EDIT_PLACES_SYMBOL_V1: &[u8] = b"oh_ui_edit_places_v1\0";

/// Writes the selected text of the active field in UTF-8 and returns its
/// length, zero without one. A first argument of one cuts it. Text that does
/// not fit is neither written nor cut.
pub type CopyUiTextV1 = unsafe extern "C" fn(u8, *mut u8, usize) -> usize;
pub const COPY_UI_TEXT_SYMBOL_V1: &[u8] = b"oh_ui_copy_text_v1\0";

/// Typed characters, or with a last argument of one the pasted clipboard, in
/// UTF-8. Returns 0 on invalid text, 1 on admission, 2 when a text field takes
/// it.
pub type QueueUiTextV1 = unsafe extern "C" fn(*const u8, usize, u8) -> i32;
pub const QUEUE_UI_TEXT_SYMBOL_V1: &[u8] = b"oh_queue_ui_text_v1\0";

/// Windows virtual key, modifier mask, state: 0 released, 1 pressed, 2 repeated
/// while held, which only a text field hears. Key zero on release
/// cancels held keyboard triggers after a focus loss. Returns 0 on invalid
/// input, 1 on admission, 2 when the live UI owns the key press.
pub type QueueUiKeyV1 = extern "C" fn(i32, i32, u8) -> i32;
pub const QUEUE_UI_KEY_SYMBOL_V1: &[u8] = b"oh_queue_ui_key_v1\0";
