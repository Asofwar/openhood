//! Borrowed saved Sim draw data. Only C records and primitive arrays cross the DLL boundary.
//! All arrays and pointers expire as soon as the synchronous visitor returns.

use std::ffi::c_void;

use oh_dbpf::Tgi;

mod model;
pub mod pose;
pub use crate::clip_ids::clip_instance_from_name;
#[cfg(native_stubs)]
pub(crate) use model::with_adjustments;
pub use model::with_model;

/// Returns the active pool surface in world coordinates, or NaN for a
/// scene node without a pool clip plane.
pub type GetPoolSurfaceV1 = extern "system" fn(u64) -> f32;
pub const GET_POOL_SURFACE_V1: &[u8] = b"oh_sim_pool_surface_v1\0";

/// The CAS compositor's per-frame index uniforms and body slot map.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CasMaterialV1 {
    pub mode: u32,
    pub highlight: f32,
    pub selection: f32,
    pub pick_slots: [u8; 61],
    pub reserved: [u8; 3],
}

pub const CAS_MATERIAL_SYMBOL_V1: &[u8] = b"oh_cas_material_v1\0";
#[allow(unsafe_code)]
pub type ReadCasMaterialV1 = unsafe extern "system" fn(u64, u32, *mut CasMaterialV1) -> i32;

/// Queue a SIMO snapshot, finish the lower-resolution levels, or query the queue.
pub const TCC_BUILD: u32 = 1;
pub const TCC_GENERATE: u32 = 2;
pub const TCC_PENDING: u32 = 3;
pub const SET_CAS_TEXTURES_V1: &[u8] = b"oh_set_cas_textures_v1\0";
/// The worker must copy the SIMO before returning. The other operations take no bytes.
#[allow(unsafe_code)]
pub type CasTexturesV1 = unsafe extern "system" fn(u32, SimKeyV1, *const u8, usize) -> i32;
pub type SetCasTexturesV1 = extern "system" fn(Option<CasTexturesV1>) -> i32;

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
    /// Nonzero to exchange the left and right sides of the sampled pose.
    pub mirror: u32,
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
            mirror: sample.mirrored.into(),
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
    /// GEOM surface family, in the existing alignment space before diffuse.
    pub shader: u32,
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
pub const SYMBOL_V2: &[u8] = b"oh_saved_visit_sim_pose_v2\0";

/// Visits the models of the named Sims wherever they are, for their portraits.
pub type VisitPortraitSimsV1 = unsafe extern "system" fn(
    *const u64,
    usize,
    Option<NeedSimModelV1>,
    Option<SimSinkV2>,
    *mut c_void,
) -> i32;
pub const PORTRAIT_SIMS_SYMBOL_V1: &[u8] = b"oh_visit_portrait_sims_v1\0";

/// Final parent-local XYZW rotation after CLIP and BOND.
/// The index is the zero-based joint slot in RIG file order.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct JointRotationV1 {
    pub index: u32,
    pub rotation: [f32; 4],
}

/// V2 placement and model streams, plus the current procedural pose.
/// Rotations are borrowed on every frame, even when the model is cached.
#[repr(C)]
pub struct SimActorV3 {
    pub base: SimActorV2,
    pub rotations: SimArrayV1<JointRotationV1>,
}

pub type SimSinkV3 = extern "system" fn(*mut c_void, *const SimActorV3);
pub type VisitSimFrameV3 =
    extern "system" fn(u64, Option<NeedSimModelV1>, Option<SimSinkV3>, *mut c_void) -> i32;
pub const SYMBOL_V3: &[u8] = b"oh_saved_visit_sim_pose_v3\0";

/// Final parent-local XYZ position after CLIP and BOND, in RIG file order.
/// This replaces the sampled translation rather than adding a displacement.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct JointTranslationV1 {
    pub index: u32,
    pub translation: [f32; 3],
}

/// V3 placement, model and rotations with independently selected joint positions.
/// Both arrays belong to the current model handle and expire with the callback.
#[repr(C)]
pub struct SimActorV4 {
    pub base: SimActorV3,
    pub translations: SimArrayV1<JointTranslationV1>,
}

/// Receives one borrowed V4 snapshot.
pub type SimSinkV4 = extern "system" fn(*mut c_void, *const SimActorV4);
/// Returns the placement count or a negative value on error.
pub type VisitSimFrameV4 =
    extern "system" fn(u64, Option<NeedSimModelV1>, Option<SimSinkV4>, *mut c_void) -> i32;
pub const SYMBOL_V4: &[u8] = b"oh_saved_visit_sim_pose_v4\0";

/// V4 and how much of the model its scripts let through: 0 is transparent,
/// 1 is solid. V5 also visits the transparent Sims, which V2 to V4 leave out:
/// they are not drawn, but their effects and props still need their place.
#[repr(C)]
pub struct SimActorV5 {
    pub base: SimActorV4,
    pub opacity: f32,
}

/// Receives one borrowed V5 snapshot.
pub type SimSinkV5 = extern "system" fn(*mut c_void, *const SimActorV5);
/// Returns the placement count or a negative value on error.
pub type VisitSimFrameV5 =
    extern "system" fn(u64, Option<NeedSimModelV1>, Option<SimSinkV5>, *mut c_void) -> i32;
pub const SYMBOL_V5: &[u8] = b"oh_saved_visit_sim_pose_v5\0";

/// V5 with the ghost look of the Sim and the clock its material moves by.
#[repr(C)]
pub struct SimActorV6 {
    pub base: SimActorV5,
    /// The type of the ghost, then the age, gender and species the scripts
    /// passed along with it. A living Sim has type zero.
    pub ghost: [u32; 2],
    /// Scaled game time of the frame, which stands still while paused.
    pub shader_seconds: f32,
}

/// Receives one borrowed V6 snapshot.
pub type SimSinkV6 = extern "system" fn(*mut c_void, *const SimActorV6);
/// Returns the placement count or a negative value on error.
pub type VisitSimFrameV6 =
    extern "system" fn(u64, Option<NeedSimModelV1>, Option<SimSinkV6>, *mut c_void) -> i32;
pub const SYMBOL_V6: &[u8] = b"oh_saved_visit_sim_pose_v6\0";

/// One target of an IK chain of the clip with this priority, which is the
/// only sample there.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct SimIkTargetV1 {
    pub priority: u32,
    /// The ordinal of the chain in the rig and in the clip.
    pub chain: u32,
    /// The information bone of the chain that weights the target.
    pub index: u32,
    /// Name hash of the slot. The renderer finds it on the Sim itself unless
    /// the target is `external`.
    pub slot: u32,
    /// Nonzero for a slot of another object, which the pose below places.
    pub external: u32,
    /// In the frame of the Sim, without its scale.
    pub translation: [f32; 3],
    pub rotation: [f32; 4],
}

/// The bits of [`SimActorV7::occult`].
pub const VAMPIRE: u32 = 1;
pub const GENIE: u32 = 2;
pub const WEREWOLF: u32 = 4;
pub const ALIEN: u32 = 8;

/// V6 with what the hands, feet and root of the Sim hold on to and the occult
/// looks the scripts gave to the living Sim.
#[repr(C)]
pub struct SimActorV7 {
    pub base: SimActorV6,
    /// Only a Sim whose clips reach for another object has any.
    pub ik_targets: SimArrayV1<SimIkTargetV1>,
    /// [`VAMPIRE`], [`GENIE`], [`WEREWOLF`] and [`ALIEN`], none for most.
    pub occult: u32,
}

/// Receives one borrowed V7 snapshot.
pub type SimSinkV7 = extern "system" fn(*mut c_void, *const SimActorV7);
/// Returns the placement count or a negative value on error.
pub type VisitSimFrameV7 =
    extern "system" fn(u64, Option<NeedSimModelV1>, Option<SimSinkV7>, *mut c_void) -> i32;
pub const SYMBOL_V7: &[u8] = b"oh_saved_visit_sim_pose_v7\0";

#[cfg(target_pointer_width = "64")]
#[test]
fn actor_records_extend_the_previous_abi_without_reordering_it() {
    use std::mem::offset_of;
    // A change here needs new names for every visitor that lends samples.
    assert_eq!(size_of::<SimSampleV1>(), 48);
    assert_eq!(offset_of!(SimSampleV1, mirror), 40);
    assert_eq!(size_of::<SimActorV2>(), 96);
    assert_eq!(offset_of!(SimActorV3, base), 0);
    assert_eq!(offset_of!(SimActorV3, rotations), 96);
    assert_eq!(size_of::<SimActorV3>(), 112);
    assert_eq!(offset_of!(SimActorV4, base), 0);
    assert_eq!(offset_of!(SimActorV4, translations), 112);
    assert_eq!(size_of::<SimActorV4>(), 128);
    assert_eq!(offset_of!(SimActorV5, base), 0);
    assert_eq!(offset_of!(SimActorV5, opacity), 128);
    assert_eq!(size_of::<SimActorV5>(), 136);
    assert_eq!(offset_of!(SimActorV6, base), 0);
    assert_eq!(offset_of!(SimActorV6, ghost), 136);
    assert_eq!(offset_of!(SimActorV6, shader_seconds), 144);
    assert_eq!(size_of::<SimActorV6>(), 152);
    assert_eq!(offset_of!(SimActorV7, base), 0);
    assert_eq!(offset_of!(SimActorV7, ik_targets), 152);
    assert_eq!(offset_of!(SimActorV7, occult), 168);
    assert_eq!(size_of::<SimActorV7>(), 176);
    assert_eq!(offset_of!(SimIkTargetV1, translation), 20);
    assert_eq!(size_of::<SimIkTargetV1>(), 48);
    assert_eq!(offset_of!(JointTranslationV1, translation), 4);
    assert_eq!(size_of::<JointTranslationV1>(), 16);
}

/// Private scene fit for one age and species. The field of view is in degrees.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct UiSimCameraV1 {
    pub horizontal_fov: f32,
    pub scale: f32,
    pub half_edge: f32,
    pub lift: f32,
    pub depths: [f32; 2],
}

/// One actor's private scene in the interaction menu. Size is in local
/// window units. The render extent includes its ancestors' transforms.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct UiSimHeadV1 {
    pub window: u32,
    pub size: [f32; 2],
    pub extent: [u32; 2],
    pub age_gender_species: u32,
    pub camera: UiSimCameraV1,
    pub pie: pose::PieMenuV1,
}

/// Both pointers and all nested arrays are borrowed for this call only.
pub type UiSimSinkV1 = extern "system" fn(*mut c_void, *const SimActorV2, *const UiSimHeadV1);
/// Visits visible head scenes in HUD order and actors in attachment order.
/// Returns the actor count or a negative value on failure.
pub type VisitUiSimFrameV1 =
    extern "system" fn(Option<NeedSimModelV1>, Option<UiSimSinkV1>, *mut c_void) -> i32;
pub const UI_SIM_SYMBOL_V1: &[u8] = b"oh_visit_ui_sim_pose_v1\0";

/// Interaction-menu head, with the material mask and procedural gaze.
pub const UI_FRAME_MENU: u32 = 1;
/// Focus on the animated head without cutting the rest of the mesh.
pub const UI_FRAME_HEAD: u32 = 2;
/// Fit the union of the scene model bounds.
pub const UI_FRAME_ALL: u32 = 3;
/// Fit the supplied model-space box.
pub const UI_FRAME_BOUND: u32 = 4;

/// Parameters of one private scene. Mode zero means no framing request.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct UiSimViewV2 {
    pub mode: u32,
    /// Yaw, pitch and roll in radians.
    pub angles: [f32; 3],
    pub zoom: f32,
    pub bounds: [[f32; 3]; 2],
}

impl Default for UiSimViewV2 {
    fn default() -> Self {
        Self {
            mode: 0,
            angles: [0.; 3],
            zoom: 1.,
            bounds: [[0.; 3]; 2],
        }
    }
}

/// Complete camera and actor snapshot, including the V1 viewport prefix.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct UiSimSceneV2 {
    pub head: UiSimHeadV1,
    pub view: UiSimViewV2,
}

/// Pointers are borrowed for the duration of this synchronous callback.
pub type UiSimSinkV2 = extern "system" fn(*mut c_void, *const SimActorV2, *const UiSimSceneV2);
/// Like V1, including unmasked head, full-model and explicit-bounds views.
pub type VisitUiSimFrameV2 =
    extern "system" fn(Option<NeedSimModelV1>, Option<UiSimSinkV2>, *mut c_void) -> i32;
pub const UI_SIM_SYMBOL_V2: &[u8] = b"oh_visit_ui_sim_pose_v2\0";

pub type ReadLightRigV1 = extern "system" fn(u64) -> u32;
pub const LIGHT_RIG_SYMBOL_V1: &[u8] = b"oh_object_light_rig_v1\0";

#[cfg(any(native_stubs, test))]
pub(crate) mod publish;
