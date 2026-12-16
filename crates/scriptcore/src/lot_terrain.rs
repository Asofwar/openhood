//! Transfer of a changed lot heightfield to its resident scene.

/// Arguments are lot, last revision, number of cells in X and Z, and a buffer
/// of (width + 1) * (depth + 1) floats. X varies fastest. Returns the previous
/// revision without writing when unchanged, or u64::MAX for a size mismatch.
pub type CopyLotTerrainV1 = unsafe extern "C" fn(u64, u64, u32, u32, *mut f32) -> u64;
pub const COPY_LOT_TERRAIN_SYMBOL_V1: &[u8] = b"openhood_copy_lot_terrain_v1\0";

/// A borrowed decoded stream, or (null, 0) for a resource removed in memory.
/// The instance is supplied by the enclosing synchronous visitor.
pub type LotEditV1 =
    unsafe extern "system" fn(*mut std::ffi::c_void, u32, u32, *const u8, usize) -> i32;
pub type VisitLotEditsV1 =
    unsafe extern "system" fn(u64, *mut std::ffi::c_void, Option<LotEditV1>) -> i32;
pub const VISIT_LOT_EDITS_V1: &[u8] = b"oh_saved_visit_lot_edits_v1\0";
