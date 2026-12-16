//! Synchronous snapshot of a CAS outfit. No identity or resident actor is required.
use crate::sim_frame::SimKeyV1;

#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct PortraitV1 {
    pub outfit: SimKeyV1,
    pub pose: SimKeyV1,
    pub rig: SimKeyV1,
    pub age_gender: u32,
    pub index: i32,
    pub camera: i32,
    pub technique: u8,
    pub extent: [u32; 2],
}

/// The request, SIMO and output are borrowed for one callback. The return
/// value is the number of PNG bytes written, or zero on failure.
#[allow(unsafe_code)]
pub type RenderPortraitV1 = unsafe extern "system" fn(
    request: *const PortraitV1,
    bytes: *const u8,
    length: usize,
    model: *const crate::sim_frame::SimModelV2,
    png: *mut u8,
    capacity: usize,
) -> usize;
pub type SetPortraitProducerV1 = extern "system" fn(Option<RenderPortraitV1>) -> i32;
pub const SET_PORTRAIT_PRODUCER_V1: &[u8] = b"oh_set_portrait_producer_v1\0";
