//! Borrowed saved Sim draw data. Only C records and primitive arrays cross the DLL boundary.
//! All arrays and pointers expire as soon as the synchronous visitor returns.

use std::ffi::c_void;

use oh_dbpf::Tgi;

mod model;
pub mod pose;
pub use crate::clip_ids::clip_instance_from_name;
pub use model::with_model;

/// Key in native type, group and instance order. All zeroes denote no resource.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SimKeyV1 {
    pub type_id: u32,
    pub group: u32,
    pub instance: u64,
}

impl From<Tgi> for SimKeyV1 {
    fn from(key: Tgi) -> Self {
        Self {
            type_id: key.type_id,
            group: key.group,
            instance: key.instance,
        }
    }
}

impl SimKeyV1 {
    /// Decodes a nullable key without discarding the resource's group.
    pub fn key(self) -> Option<Tgi> {
        (self.type_id != 0).then_some(Tgi {
            type_id: self.type_id,
            group: self.group,
            instance: self.instance,
        })
    }
}

/// A read-only array borrowed for the duration of one callback.
#[repr(C)]
pub struct SimArrayV1<T> {
    pub data: *const T,
    pub len: usize,
}

impl<T> From<&[T]> for SimArrayV1<T> {
    fn from(values: &[T]) -> Self {
        Self {
            data: values.as_ptr(),
            len: values.len(),
        }
    }
}

/// A CLIP contributing to a track of the current pose.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct SimSampleV1 {
    pub priority: u32,
    pub clip_group: u32,
    pub clip_instance: u64,
    pub mask: SimKeyV1,
    pub seconds: f32,
    pub weight: f32,
}

impl From<oh_formats::lot::AnimationSample> for SimSampleV1 {
    fn from(sample: oh_formats::lot::AnimationSample) -> Self {
        Self {
            priority: sample.priority,
            clip_group: sample.clip.group,
            clip_instance: sample.clip.instance,
            mask: sample.mask.map(Into::into).unwrap_or_default(),
            seconds: sample.seconds,
            weight: sample.weight,
        }
    }
}

/// An outfit's weighted local BOND adjustment.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct SimDeltaV1 {
    pub hash: u32,
    pub translation: [f32; 3],
    pub rotation: [f32; 4],
    pub scale: [f32; 3],
    pub weight: f32,
}

/// A selected GEOM stream with its own indices, influence palette and material.
#[repr(C)]
pub struct SimMeshV1 {
    pub part: SimKeyV1,
    pub category: u32,
    pub diffuse: SimKeyV1,
    pub overlay: SimKeyV1,
    pub positions: SimArrayV1<[f32; 3]>,
    pub normals: SimArrayV1<[f32; 3]>,
    pub uv: SimArrayV1<[f32; 2]>,
    pub indices: SimArrayV1<u32>,
    pub palette: SimArrayV1<u32>,
    pub joints: SimArrayV1<[u8; 4]>,
    pub weights: SimArrayV1<[f32; 4]>,
}

/// Immutable selection, transmitted only on a renderer cache miss.
#[repr(C)]
pub struct SimModelV2 {
    pub rig: SimKeyV1,
    pub outfit: SimKeyV1,
    /// Original SIMO body. Preserves material order and its embedded keys
    /// without sharing Rust allocations or owning pointers across the DLL.
    pub outfit_bytes: SimArrayV1<u8>,
    pub meshes: SimArrayV1<SimMeshV1>,
    pub deltas: SimArrayV1<SimDeltaV1>,
}

pub const BUILDING: u32 = 0;
pub const READY: u32 = 1;
pub const FAILED: u32 = 2;
pub const UNPLACED: u32 = 3;

/// Scene readiness derived from the same assembly status sent to the lot renderer.
pub fn model_node(status: u32) -> oh_world::lot_detail::ModelNode {
    use oh_world::lot_detail::{ModelNode, PrimaryModel};

    ModelNode {
        primary: match status {
            BUILDING => Some(PrimaryModel::Loading),
            READY | UNPLACED => Some(PrimaryModel::Assigned {
                geometry_ready: true,
            }),
            // A failed Sim assembly has no assigned primary resource.
            _ => None,
        },
        ..ModelNode::default()
    }
}

/// A snapshot of the authoritative native placement and current animation tracks.
#[repr(C)]
pub struct SimActorV2 {
    pub guid: u64,
    /// Identifies immutable geometry when ready. Replaced with each new model.
    pub handle: u32,
    pub level: i32,
    /// World-space X axis, Y axis, Z axis and translation, in column order.
    pub world: [[f32; 3]; 4],
    pub status: u32,
    pub samples: SimArrayV1<SimSampleV1>,
    /// Null for an unready node or a model the renderer already holds.
    pub model: *const SimModelV2,
}

/// Returns one to request the immutable streams for the given GUID and model handle.
pub type NeedSimModelV1 = extern "system" fn(*mut c_void, u64, u32) -> i32;
/// Called once per placement on the requested lot, in GUID order.
pub type SimSinkV2 = extern "system" fn(*mut c_void, *const SimActorV2);
/// Returns the number of visited placements or a negative value on error.
pub type VisitSimFrameV2 =
    extern "system" fn(u64, Option<NeedSimModelV1>, Option<SimSinkV2>, *mut c_void) -> i32;
pub const SYMBOL_V2: &[u8] = b"oh_saved_visit_sim_frame_v2\0";

#[cfg(any(native_stubs, test))]
pub(crate) mod publish;
