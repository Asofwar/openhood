//! Versioned request shared by the script DLL and saved-world renderer.

/// One independent lot view. A zero vector leaves the installed camera unchanged.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct LotThumbnailV1 {
    pub lot: u64,
    pub group: u32,
    pub extent: [u32; 2],
    pub view: [f32; 3],
    /// Begin a new snapshot even if the previous series used the same lot.
    pub first: u32,
    /// Release the offscreen lot after this image.
    pub last: u32,
}

/// The callback borrows a request and output for a single synchronous PNG.
#[allow(unsafe_code)]
pub type RenderLotThumbnailV1 = unsafe extern "system" fn(
    request: *const LotThumbnailV1,
    png: *mut u8,
    capacity: usize,
) -> usize;

/// Replacing a live producer is rejected. Passing None detaches it.
pub type SetLotThumbnailProducerV1 = extern "system" fn(Option<RenderLotThumbnailV1>) -> i32;

/// Registration symbol in the native API library.
pub const SET_LOT_THUMBNAIL_PRODUCER_V1: &[u8] = b"oh_set_lot_thumbnail_producer_v1\0";
