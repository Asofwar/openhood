//! Created catalog models in the default scene. Sims use their own skinned frame.
use std::ffi::c_void;

/// A borrowed world-space transform and the current Model component resource.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CreatedModelV1 {
    pub guid: u64,
    pub instance: u64,
    pub handle: u32,
    pub type_id: u32,
    pub group: u32,
    pub level: i32,
    pub room: i32,
    pub allow_hiding: u32,
    /// Right, up, forward and translation columns.
    pub world: [[f32; 3]; 4],
}

pub type ModelSinkV1 = extern "system" fn(*mut c_void, *const CreatedModelV1);
pub type VisitModelFrameV1 = extern "system" fn(u64, Option<ModelSinkV1>, *mut c_void) -> i32;

/// Every call is a complete snapshot for the requested lot. The callback may
/// re-enter ScriptCore, so no world lock can be held while the slice is visited.
#[cfg(native_stubs)]
#[allow(unsafe_code)]
#[no_mangle]
pub extern "system" fn oh_saved_visit_model_frame_v1(
    lot: u64,
    sink: Option<ModelSinkV1>,
    context: *mut c_void,
) -> i32 {
    let Some(sink) = sink.filter(|_| lot != 0) else {
        return -1;
    };
    let Some(nodes) = crate::saved_native_reader::scene_entry::frame(lot) else {
        return -1;
    };
    let Ok(count) = i32::try_from(nodes.len()) else {
        return -1;
    };
    for node in &nodes {
        sink(context, node);
    }
    count
}
