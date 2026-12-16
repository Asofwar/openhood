//! Synchronous scene readback and ticketed asynchronous viewport readback.
use std::ffi::c_void;

/// A tightly packed top-down RGBA8 image is borrowed until the sink returns.
pub type ScenePixelsV1 = unsafe extern "system" fn(*mut c_void, u32, u32, *const u8, usize) -> i32;
/// The app can keep a GPU texture until the first request for its pixels.
pub type ReadSceneV1 = extern "system" fn(ScenePixelsV1, *mut c_void) -> i32;
pub type SetSceneReaderV1 = extern "system" fn(Option<ReadSceneV1>) -> i32;
pub const SET_SCENE_READER_V1: &[u8] = b"oh_set_scene_reader_v1\0";

/// Publish one completed frame. The flag is set for a target with a separate HUD.
pub type PresentSceneV1 = extern "system" fn(u8);
pub const PRESENT_SCENE_V1: &[u8] = b"oh_present_recording_scene_v1\0";

/// Ask whether the current display requires a readback. Zero means none.
pub type RequestViewportV1 = extern "system" fn() -> u64;
pub const REQUEST_VIEWPORT_V1: &[u8] = b"oh_request_recording_viewport_v1\0";
/// A null pointer means the window discarded this request without rendering.
pub type SubmitViewportV1 = unsafe extern "system" fn(u64, u32, u32, *const u8, usize);
pub const SUBMIT_VIEWPORT_V1: &[u8] = b"oh_submit_recording_viewport_v1\0";
