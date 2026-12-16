//! Synchronous snapshot of a CAS outfit. No identity or resident actor is required.
use crate::sim_frame::SimKeyV1;

/// Internal camera selector for a catalog attachment, distinct from the
/// managed head and bust indices. Zero body type frames the entire outfit.
pub fn cas_camera(body_type: u32) -> Option<i32> {
    Some(i32::MIN + i32::from(u8::try_from(body_type).ok()?))
}

pub fn cas_camera_body(selector: i32) -> Option<u32> {
    Some(u32::from(
        u8::try_from(selector.checked_sub(i32::MIN)?).ok()?,
    ))
}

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

/// Transform in the local frame of the prepared group.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct PortraitPlacementV1 {
    pub offset: [f32; 3],
    pub yaw: f32,
}

/// The receiver must copy all borrowed model data before returning.
#[repr(C)]
pub struct PortraitMemberV1 {
    pub model: *const crate::sim_frame::SimModelV2,
    pub pose: SimKeyV1,
    pub placement: PortraitPlacementV1,
}

#[allow(unsafe_code)]
pub type ReceiveMemberV1 =
    unsafe extern "system" fn(*mut std::ffi::c_void, *const PortraitMemberV1) -> i32;

/// Visit models one at a time, keeping each model's morph buffers alive
/// for exactly one invocation of the receiver. Returns the visited count
/// (zero for object-only scenes) or a negative number on failure.
#[allow(unsafe_code)]
pub type VisitGroupV1 = unsafe extern "system" fn(
    *const std::ffi::c_void,
    *mut std::ffi::c_void,
    ReceiveMemberV1,
) -> i32;

/// All pointers are borrowed synchronously on the original calling thread.
#[repr(C)]
pub struct GroupPortraitV1 {
    pub kind: u32,
    pub camera: u32,
    pub extent: [u32; 2],
    pub backdrop: SimKeyV1,
    pub geometry_id: u32,
    pub material_id: u32,
    pub placement: PortraitPlacementV1,
    pub context: *const std::ffi::c_void,
    pub visit: VisitGroupV1,
}

/// Writes a base level of RGBA8 for the world texture and a separate PNG
/// for the UI. The returned count is the PNG length, or zero on failure.
#[allow(unsafe_code)]
pub type RenderGroupPortraitV1 = unsafe extern "system" fn(
    request: *const GroupPortraitV1,
    rgba: *mut u8,
    bytes: usize,
    png: *mut u8,
    capacity: usize,
) -> usize;
pub type SetGroupPortraitProducerV1 = extern "system" fn(Option<RenderGroupPortraitV1>) -> i32;
pub const SET_GROUP_PORTRAIT_PRODUCER_V1: &[u8] = b"oh_set_group_portrait_producer_v1\0";
