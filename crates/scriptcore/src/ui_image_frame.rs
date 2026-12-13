//! Borrowed UI image descriptors and on-demand encoded resources for the HUD.
use std::ffi::c_void;

/// The producer requested a private primary thumbnail for this image handle.
pub const PRIVATE_THUMBNAIL: u32 = 1 << 31;

/// The all-zero key denotes an empty field.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct UiImageKeyV1 {
    pub type_id: u32,
    pub group: u32,
    pub instance: u64,
}

/// One active drawable layer, in paint order. Colors are AARRGGBB.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct UiImageV1 {
    /// Handles can be zero when no script has asked for this drawable or image.
    pub drawable: u32,
    pub image: u32,
    pub class_id: u32,
    pub property: u32,
    pub index: u32,
    pub state: u32,
    pub key: UiImageKeyV1,
    pub mask: UiImageKeyV1,
    pub hit_mask: UiImageKeyV1,
    /// A second, centered pass after the base layer. Empty when inactive.
    pub glow_mask: UiImageKeyV1,
    pub glow_color: u32,
    pub glow_scale: [f32; 2],
    pub color: u32,
    /// Bits 0/1 request intrinsic width/height, bit 31 is `PRIVATE_THUMBNAIL`.
    pub flags: u32,
    /// Horizontal and vertical: 1 near, 2 far, 3 center.
    pub alignment: [u32; 2],
    pub tiling: u32,
    /// Standard drawables: 1 stretch, 2 nine-slice, 3 repeat, 4 tiled nine-slice.
    pub scale_type: u32,
    pub scale: [f32; 2],
    /// Fractional insets from the left, top, right and bottom edges.
    pub scale_area: [f32; 4],
    /// Source rectangle [u0, v0, u1, v1] within the texture.
    pub uv: [f32; 4],
    /// 0 regular image, 1 pending, 2 packed, 3 needs rendering, 4 failed.
    pub thumbnail_state: u32,
    pub world: u32,
    pub source: UiImageKeyV1,
    pub placeholder: UiImageKeyV1,
    pub template: u64,
    pub pose: i32,
    pub camera: i32,
    pub technique: i32,
    pub age_gender: u32,
    pub geometry: u32,
    pub material: u32,
    pub live_update: u32,
    pub extent: [u32; 2],
    pub texture: [u32; 2],
    pub background_color: u32,
    pub control_flags: u32,
    /// Local coordinates [left, top, right, bottom]. All zero means the entire window.
    pub region: [f32; 4],
}

pub type UiImageSinkV1 = extern "system" fn(*mut c_void, *const UiImageV1);
pub type VisitUiImageV1 = extern "system" fn(u32, Option<UiImageSinkV1>, *mut c_void) -> i32;

pub type UiImageBytesSinkV1 = extern "system" fn(*mut c_void, *const u8, usize);
pub type VisitUiImageBytesV1 =
    extern "system" fn(u32, u32, u64, Option<UiImageBytesSinkV1>, *mut c_void) -> i32;

/// Visits one window, drawable or image by handle. The registry lock is released
/// before the callback. Returns the number of layers or -1 on an invalid request.
#[cfg(native_stubs)]
#[allow(unsafe_code)]
#[no_mangle]
pub extern "system" fn oh_visit_ui_image_v1(
    handle: u32,
    sink: Option<UiImageSinkV1>,
    context: *mut c_void,
) -> i32 {
    let Some(sink) = sink else { return -1 };
    let Some(layers) = crate::windows::image_layers(handle) else {
        return -1;
    };
    let Ok(count) = i32::try_from(layers.len()) else {
        return -1;
    };
    for layer in &layers {
        sink(context, layer);
    }
    count
}

/// Encoded bytes remain valid only for the duration of the callback.
/// Returns 1 when delivered, 0 for a missing key, -1 for an error.
#[cfg(native_stubs)]
#[allow(unsafe_code)]
#[no_mangle]
pub extern "system" fn oh_visit_ui_image_bytes_v1(
    type_id: u32,
    group: u32,
    instance: u64,
    sink: Option<UiImageBytesSinkV1>,
    context: *mut c_void,
) -> i32 {
    let Some(sink) = sink else { return -1 };
    let key = oh_dbpf::Tgi {
        type_id,
        group,
        instance,
    };
    let send = |bytes: &[u8]| sink(context, bytes.as_ptr(), bytes.len());
    match crate::windows::visit_image_bytes(key, send) {
        Ok(Some(())) => 1,
        Ok(None) => 0,
        Err(_) => -1,
    }
}
