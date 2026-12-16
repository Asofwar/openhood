//! Original ObjectDesigner imports borrow Automation byte arrays.
//! A malformed descriptor must not replace the last valid compositor.
use super::{channel, create_thumbnail, set_compositor, user_presets, Tgi};
use crate::{native::safearray, saved_native_reader::record_unimplemented};
use oh_formats::character_materials::parse_recipe;
use std::ffi::c_void;

/// # Safety
/// The non-null argument is a SAFEARRAY borrowed for this call.
pub(crate) unsafe fn color(key: Tgi, data: *mut c_void) {
    // SAFETY: the original caller supplies a live byte array.
    match unsafe { safearray::read::<u8>(data) } {
        Some(Some(bytes)) => {
            if !user_presets::put_color(key, bytes) {
                record_unimplemented("World_ObjectDesigner_AddColorInfoPresetImpl");
            }
        }
        Some(None) => {}
        None => record_unimplemented("World_ObjectDesigner_AddColorInfoPresetImpl"),
    }
}

/// # Safety
/// The non-null argument is a SAFEARRAY borrowed for this call.
pub(crate) unsafe fn compositor(data: *mut c_void) {
    // SAFETY: the original caller supplies a live byte array.
    let Some(bytes) = (unsafe { safearray::read::<u8>(data) }) else {
        record_unimplemented("World_ObjectDesigner_SetDesignPresetCompositorImpl");
        return;
    };
    set_compositor(bytes.as_deref().and_then(|v| parse_recipe(v).ok()));
}

/// # Safety
/// Both non-null descriptors remain valid until this import returns.
pub(crate) unsafe fn thumbnail(index: u32, data: [*mut c_void; 2]) {
    // SAFETY: both arrays are borrowed, even if they share the same descriptor.
    let [Some(left), Some(right)] = data.map(|p| unsafe { safearray::read::<u8>(p) }) else {
        record_unimplemented("World_ObjectDesigner_CreateDesignPresetThumbnailImpl");
        return;
    };
    create_thumbnail(
        index,
        [left, right].map(|v| channel(v.as_deref().unwrap_or_default())),
    );
}
