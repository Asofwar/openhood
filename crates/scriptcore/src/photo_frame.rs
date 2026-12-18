//! Synchronous renderer boundary for memory photos. The script worker
//! releases its execution permit while this request is in flight.

/// The camera sees a 4:3 region, stored as a square RGBA8 image.
pub const PHOTO_BYTES: usize = 512 * 512 * 4;

/// All pointers are borrowed for one call. The renderer writes a complete
/// top-down RGBA8 frame on success (1). Any other status leaves no valid
/// image: [`PHOTO_WAIT_EXPIRED`], [`PHOTO_WAIT_ABORTED`], or 0 for the rest.
pub type PhotoProducerV1 = unsafe extern "system" fn(
    style: u32,
    subjects: *const u64,
    count: usize,
    rgba: *mut u8,
    size: usize,
) -> i32;

/// No model of a subject arrived within the frames the scene waits.
pub const PHOTO_WAIT_EXPIRED: i32 = 2;
/// The scene stopped serving frames while the photo waited for a model.
pub const PHOTO_WAIT_ABORTED: i32 = 3;

pub type SetPhotoProducerV1 = extern "system" fn(Option<PhotoProducerV1>) -> i32;
pub const SET_PHOTO_PRODUCER_V1: &[u8] = b"oh_set_photo_producer_v1\0";

pub const PHOTO_VIEWS: usize = 12;

/// Lot-local segments from a group's common focus towards prospective eyes.
/// A zero fraction means open space. A positive fraction is the first entry
/// strictly between the endpoints, measured from the focus.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct PhotoRaysV1 {
    pub focus: [f32; 3],
    pub eyes: [[f32; 3]; PHOTO_VIEWS],
    pub fractions: [f32; PHOTO_VIEWS],
}

/// The input GUIDs and the in/out record are borrowed for a single call.
pub type TracePhotoV1 = unsafe extern "system" fn(
    lot: u64,
    subjects: *const u64,
    count: usize,
    rays: *mut PhotoRaysV1,
) -> i32;
pub const TRACE_PHOTO_V1: &[u8] = b"oh_trace_photo_v1\0";
