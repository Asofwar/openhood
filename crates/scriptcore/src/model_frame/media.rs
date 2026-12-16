//! Borrowed scene resources for a single lot. Exposed by the mounted runtime
//! and consumed synchronously, equally by the main scene and its probes.
use std::ffi::c_void;

pub const PRELOAD: u32 = 1;
pub const PAINTING: u32 = 2;
pub const VIDEO: u32 = 3;
pub const GLASS: u32 = 4;
pub const SCULPTURE: u32 = 5;
pub const MODEL: u32 = 6;
pub const SCULPTURE_NORMAL: u32 = 7;
#[cfg(native_stubs)]
#[allow(unsafe_code)]
#[no_mangle]
pub extern "system" fn oh_saved_lot_compositor_revision_v1(lot: u64) -> u64 {
    crate::saved_native_reader::scene_media::compositor_revision(lot)
}

#[repr(C)]
pub struct SceneMediaV1 {
    pub owner: u64,
    pub revision: u64,
    pub kind: u32,
    pub value: u32,
    /// Opaque normal decoding or ice tint and noise scale from SPKG.
    pub parameters: [f32; 4],
    pub instance: u64,
    pub type_id: u32,
    pub group: u32,
    pub width: u32,
    pub height: u32,
    /// RGBA8, MODL, or empty depending on kind. Valid until the sink returns.
    pub bytes: *const u8,
    pub len: usize,
}

pub type MediaSinkV1 = extern "system" fn(*mut c_void, *const SceneMediaV1);
pub type VisitSceneMediaV1 =
    unsafe extern "system" fn(*const u64, usize, Option<MediaSinkV1>, *mut c_void) -> i32;

/// # Safety
/// Owners is a readable list of `count` GUIDs for the duration of the call.
/// The sink may copy the bytes but must never retain the supplied pointers.
#[cfg(native_stubs)]
#[allow(unsafe_code)]
#[no_mangle]
pub unsafe extern "system" fn oh_saved_visit_scene_media_v1(
    owners: *const u64,
    count: usize,
    sink: Option<MediaSinkV1>,
    context: *mut c_void,
) -> i32 {
    let Some(sink) = sink else { return -1 };
    if count > (isize::MAX as usize) / std::mem::size_of::<u64>()
        || (count != 0 && owners.is_null())
    {
        return -1;
    }
    let owners = if count == 0 {
        &[][..]
    } else {
        // SAFETY: the caller supplies the borrow described above.
        unsafe { std::slice::from_raw_parts(owners, count) }
    };
    let Some(rows) = crate::saved_native_reader::scene_media::snapshot(owners) else {
        return -1;
    };
    let Ok(count) = i32::try_from(rows.len()) else {
        return -1;
    };
    for row in rows {
        sink(context, &row.borrow());
    }
    count
}
