//! Synchronous window snapshots shared by the script DLL and the saved-world renderer.
use std::ffi::c_void;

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
