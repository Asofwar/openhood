//! Catalog models and saved material bindings. Sims use their own skinned frame.
use std::ffi::c_void;

pub mod materials;
pub mod media;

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

/// Version 4 carries both animation vectors, the current shader clock, the
/// object's catalog key, whose type is zero when the key is unknown, and the
/// object whose slot it stands in, or zero.
/// The presence flag distinguishes a removed effect from a zeroed payload.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CreatedModelV4 {
    pub model: CreatedModelV1,
    pub has_meteor: u32,
    pub meteor: [f32; 8],
    pub catalog_type: u32,
    pub catalog_group: u32,
    pub catalog_instance: u64,
    pub parent: u64,
}

pub type ModelSinkV4 = extern "system" fn(*mut c_void, *const CreatedModelV4);
pub type VisitModelFrameV4 = extern "system" fn(u64, Option<ModelSinkV4>, *mut c_void) -> i32;

/// Visible model attached to a live actor, including persisted non-occupying slots.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct SlotModelV1 {
    pub actor: u64,
    pub guid: u64,
    pub instance: u64,
    pub type_id: u32,
    pub group: u32,
    pub level: i32,
    pub argb: u32,
    pub shader_seconds: f32,
    /// Right, up, forward and translation columns of the resolved world pose.
    pub world: [[f32; 3]; 4],
}

pub type SlotModelSinkV1 = extern "system" fn(*mut c_void, *const SlotModelV1);
pub type VisitSlotModelsV1 = extern "system" fn(u64, Option<SlotModelSinkV1>, *mut c_void) -> i32;

/// An object that lights the rooms of a lot or stands in their light.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LotLightV1 {
    pub guid: u64,
    pub lite_instance: u64,
    pub lite_type: u32,
    pub lite_group: u32,
    pub level: i32,
    pub visible: u32,
    /// Right, up, forward and translation columns.
    pub world: [[f32; 3]; 4],
    pub dimmer: f32,
    /// Below zero in a channel: the light resource names the colours.
    pub color: [f32; 3],
}

pub type LotLightSinkV1 = extern "system" fn(*mut c_void, *const LotLightV1);
pub type VisitLotLightsV1 = extern "system" fn(u64, Option<LotLightSinkV1>, *mut c_void) -> i32;

/// Every call is a complete snapshot for the lot, in an order that stays. Lot 0
/// stands for the lamps outside every lot.
#[cfg(native_stubs)]
#[allow(unsafe_code)]
#[no_mangle]
pub extern "system" fn oh_saved_visit_lot_lights_v1(
    lot: u64,
    sink: Option<LotLightSinkV1>,
    context: *mut c_void,
) -> i32 {
    visit_lights(
        crate::saved_native_reader::scene_entry::lights(lot),
        sink,
        context,
    )
}

/// Every call is a complete snapshot of the lamps that stand outdoors on the
/// other lots round `lot`, in an order that stays.
#[cfg(native_stubs)]
#[allow(unsafe_code)]
#[no_mangle]
pub extern "system" fn oh_saved_visit_near_lights_v1(
    lot: u64,
    sink: Option<LotLightSinkV1>,
    context: *mut c_void,
) -> i32 {
    visit_lights(
        crate::saved_native_reader::scene_entry::near_lights(lot),
        sink,
        context,
    )
}

/// Every call is a complete snapshot of the lamps of all other lots that light
/// the ground, without those outside every lot, in an order that stays.
#[cfg(native_stubs)]
#[allow(unsafe_code)]
#[no_mangle]
pub extern "system" fn oh_saved_visit_ground_lights_v1(
    lot: u64,
    sink: Option<LotLightSinkV1>,
    context: *mut c_void,
) -> i32 {
    visit_lights(
        crate::saved_native_reader::scene_entry::ground_lights(lot),
        sink,
        context,
    )
}

#[cfg(native_stubs)]
fn visit_lights(
    lights: Option<Vec<LotLightV1>>,
    sink: Option<LotLightSinkV1>,
    context: *mut c_void,
) -> i32 {
    let (Some(lights), Some(sink)) = (lights, sink) else {
        return -1;
    };
    let Ok(count) = i32::try_from(lights.len()) else {
        return -1;
    };
    for light in &lights {
        sink(context, light);
    }
    count
}

/// Shader clock and optional rate override for one resident ParticleJet owner.
/// A zero enable flag selects the authored material, even after a previous edit.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ParticleJetFrameV1 {
    pub seconds: f32,
    pub enabled: u32,
    pub control: [f32; 4],
}

/// Synchronous per-model lookup for authored and newly created placements.
pub type GetParticleJetV1 = extern "system" fn(u64) -> ParticleJetFrameV1;

/// Snapshot the current override by full GUID without retaining a scene lock.
#[cfg(native_stubs)]
#[allow(unsafe_code)]
#[no_mangle]
pub extern "system" fn oh_saved_particle_jet_v1(guid: u64) -> ParticleJetFrameV1 {
    crate::saved_native_reader::scene_entry::particle_jet(guid)
}

/// Snapshot slot attachments separately from the upright lot placement stream.
#[cfg(native_stubs)]
#[allow(unsafe_code)]
#[no_mangle]
pub extern "system" fn oh_saved_visit_slot_models_v1(
    lot: u64,
    sink: Option<SlotModelSinkV1>,
    context: *mut c_void,
) -> i32 {
    let Some(sink) = sink.filter(|_| lot != 0) else {
        return -1;
    };
    let Some(nodes) = crate::saved_native_reader::scene_entry::slot_models(lot) else {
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
    visit_models(lot, |node| sink(context, &node.model))
}

/// Like V1, V4 lends the node only for the duration of the callback.
#[cfg(native_stubs)]
#[allow(unsafe_code)]
#[no_mangle]
pub extern "system" fn oh_saved_visit_model_frame_v4(
    lot: u64,
    sink: Option<ModelSinkV4>,
    context: *mut c_void,
) -> i32 {
    let Some(sink) = sink.filter(|_| lot != 0) else {
        return -1;
    };
    visit_models(lot, |node| sink(context, node))
}

#[cfg(native_stubs)]
fn visit_models(lot: u64, sink: impl Fn(&CreatedModelV4)) -> i32 {
    let Some(nodes) = crate::saved_native_reader::scene_entry::frame(lot) else {
        return -1;
    };
    let Ok(count) = i32::try_from(nodes.len()) else {
        return -1;
    };
    for node in &nodes {
        sink(node);
    }
    count
}
