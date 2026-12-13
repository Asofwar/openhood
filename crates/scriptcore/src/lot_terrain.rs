//! Transfer of a changed lot heightfield to its resident scene.

/// Arguments are lot, last revision, number of cells in X and Z, and a buffer
/// of (width + 1) * (depth + 1) floats. X varies fastest. Returns the previous
/// revision without writing when unchanged, or u64::MAX for a size mismatch.
pub type CopyLotTerrainV1 = unsafe extern "C" fn(u64, u64, u32, u32, *mut f32) -> u64;
pub const COPY_LOT_TERRAIN_SYMBOL_V1: &[u8] = b"openhood_copy_lot_terrain_v1\0";
