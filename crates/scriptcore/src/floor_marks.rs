//! Lot-local geometry and the current burn strength on its floor tile grid.

use std::ffi::c_void;

/// A supported tile under a mark or its one-tile border. The strength is the
/// unfiltered mask value, including the values on tiles cut by a diagonal wall.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BurntTileV1 {
    pub x: u8,
    pub z: u8,
    pub level: i8,
    pub strength: u8,
    pub raised: u8,
    pub diagonal_wall: u8,
    pub reserved: [u8; 2],
    /// Local floor heights around the tile, starting at the low X/Z corner
    /// and following +Z, +X, -Z.
    pub heights: [f32; 4],
}

pub type FloorMarksSinkV1 = extern "system" fn(*mut c_void, *const BurntTileV1, usize);
pub type VisitFloorMarksV1 = extern "system" fn(u64, Option<FloorMarksSinkV1>, *mut c_void) -> i32;
pub const VISIT_FLOOR_MARKS_V1: &[u8] = b"oh_saved_visit_floor_marks_v1\0";

/// The slice lives for the duration of the synchronous callback. The world
/// lock is released before calling out, including for an empty slice.
#[cfg(native_stubs)]
#[allow(unsafe_code)]
#[no_mangle]
pub extern "system" fn oh_saved_visit_floor_marks_v1(
    lot: u64,
    sink: Option<FloorMarksSinkV1>,
    context: *mut c_void,
) -> i32 {
    let Some(sink) = sink else { return -1 };
    let Ok(tiles) = crate::saved_native_reader::rooms::features::frame(lot) else {
        return -1;
    };
    sink(context, tiles.as_ptr(), tiles.len());
    0
}
