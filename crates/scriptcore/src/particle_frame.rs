//! Versioned synchronous interface between the live script DLL and the renderer.

use std::ffi::c_void;

/// All pointers are borrowed until the visitor returns. The renderer may copy
/// the pixels or upload them before returning. A given image TGI is shared by particles.
#[repr(C)]
pub struct ParticlePacketV1 {
    pub owner: u64,
    pub lot_id: u64,
    pub primary: u64,
    pub secondary: u64,
    pub texture_type: u32,
    pub texture_group: u32,
    pub position: [f32; 3],
    pub color: [f32; 4],
    pub size: [f32; 2],
    pub rotation: f32,
    pub uv: [f32; 4],
    pub sort_offset: f32,
    pub mode_word: u32,
    pub flags: u16,
    pub layer: i16,
    pub format: u8,
    pub mode: u8,
    pub mode_byte: u8,
    pub buffer: u8,
    pub width: u32,
    pub height: u32,
    pub pixels: *const u8,
    pub pixel_bytes: usize,
}

pub type ParticleVisitorV1 = extern "C" fn(*mut c_void, *const ParticlePacketV1);
/// Returns the count visited, -1 when unavailable, or -2 after visiting all
/// resolved instances if another active effect lacks its runtime or world transform.
pub type VisitParticleFrameV1 = extern "C" fn(Option<ParticleVisitorV1>, *mut c_void) -> isize;

pub const SYMBOL_V1: &[u8] = b"openhood_visit_particle_frame_v1\0";

/// V1 draw inputs followed by world-space velocity and authored orientation controls.
#[repr(C)]
pub struct ParticlePacketV2 {
    pub base: ParticlePacketV1,
    pub velocity: [f32; 3],
    pub velocity_stretch: f32,
    pub align_mode: u8,
    pub emitter_axes: [[f32; 3]; 2],
}

pub type ParticleVisitorV2 = extern "C" fn(*mut c_void, *const ParticlePacketV2);
pub type VisitParticleFrameV2 = extern "C" fn(Option<ParticleVisitorV2>, *mut c_void) -> isize;
pub const SYMBOL_V2: &[u8] = b"openhood_visit_particle_frame_v2\0";

/// V2 with the scene object that supplies the light rig. Zero for sprites
/// without a slot attachment. The effect's own ID remains in the V1 prefix.
#[repr(C)]
pub struct ParticlePacketV3 {
    pub base: ParticlePacketV2,
    pub attached_to: u64,
}

pub type ParticleVisitorV3 = extern "C" fn(*mut c_void, *const ParticlePacketV3);
pub type VisitParticleFrameV3 = extern "C" fn(Option<ParticleVisitorV3>, *mut c_void) -> isize;
pub const SYMBOL_V3: &[u8] = b"openhood_visit_particle_frame_v3\0";

/// V3 followed by explicit world-space geometry for a ribbon segment.
/// Sprites have `ribbon == 0` and ignore the quad.
#[repr(C)]
pub struct ParticlePacketV4 {
    pub base: ParticlePacketV3,
    pub ribbon: u8,
    pub quad: oh_world::particles::RibbonQuad,
}

pub type ParticleVisitorV4 = extern "C" fn(*mut c_void, *const ParticlePacketV4);
pub type VisitParticleFrameV4 = extern "C" fn(Option<ParticleVisitorV4>, *mut c_void) -> isize;
pub const SYMBOL_V4: &[u8] = b"openhood_visit_particle_frame_v4\0";

/// Publishes world-space eye XYZ and forward XYZ for the next live Swarm step.
/// Returns one if the active reader accepted a finite, nonzero direction.
pub type SetParticleViewV1 = extern "C" fn(f32, f32, f32, f32, f32, f32) -> i32;
pub const SET_VIEW_SYMBOL_V1: &[u8] = b"openhood_set_swarm_view_v1\0";

/// One model particle: the model key it names, its world transform with the
/// particle size applied, and its draw inputs. A model missing from the
/// resource index draws nothing, as in TS3W.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct ParticleModelPacketV1 {
    pub owner: u64,
    pub lot_id: u64,
    pub model_type: u32,
    pub model_group: u32,
    pub model_instance: u64,
    /// Row-major world affine transform.
    pub transform: [[f32; 4]; 3],
    pub color: [f32; 4],
    pub sort_offset: f32,
    pub mode_word: u32,
    pub flags: u16,
    pub layer: i16,
    pub format: u8,
    pub mode: u8,
    pub mode_byte: u8,
    pub buffer: u8,
}

pub type ParticleModelVisitorV1 = extern "C" fn(*mut c_void, *const ParticleModelPacketV1);
/// Same return values as [`VisitParticleFrameV1`], counting model particles.
pub type VisitParticleModelsV1 =
    extern "C" fn(Option<ParticleModelVisitorV1>, *mut c_void) -> isize;
pub const MODELS_SYMBOL_V1: &[u8] = b"openhood_visit_particle_models_v1\0";

/// V5 visits both kinds of geometry from one snapshot. Animated models share
/// the frame's simulation-scaled shader clock, in seconds. The return count
/// sums both callbacks. Error values and pointer lifetimes are unchanged.
pub type TimedModelVisitorV1 = extern "C" fn(*mut c_void, *const ParticleModelPacketV1, f32);
pub type VisitParticleFrameV5 =
    extern "C" fn(Option<ParticleVisitorV4>, Option<TimedModelVisitorV1>, *mut c_void) -> isize;
pub const SYMBOL_V5: &[u8] = b"openhood_visit_particle_frame_v5\0";

/// Borrowed replacement for one sprite. No pointer survives the visitor call.
/// State 0 names an installed texture, 2 carries encoded image bytes, and 3
/// requests rendering the named subject in the receiving scene.
#[repr(C)]
pub struct ParticleImageV1 {
    pub image: crate::ui_image_frame::UiImageV1,
    pub bytes: *const u8,
    pub len: usize,
}

/// V6 leaves the source material intact. A null image uses its original pixels.
pub type ParticleVisitorV5 =
    extern "C" fn(*mut c_void, *const ParticlePacketV4, *const ParticleImageV1);
pub type VisitParticleFrameV6 =
    extern "C" fn(Option<ParticleVisitorV5>, Option<TimedModelVisitorV1>, *mut c_void) -> isize;
pub const SYMBOL_V6: &[u8] = b"openhood_visit_particle_frame_v6\0";

/// V7 also supplies the signed batch discriminator of the sprite emitter.
/// A different value prevents adjacent draws from sharing a GPU draw call.
/// Image and model packet layouts, lifetimes and return codes are unchanged.
pub type ParticleVisitorV6 =
    extern "C" fn(*mut c_void, *const ParticlePacketV4, *const ParticleImageV1, i32);
/// Target of a privacy material. Zero means that no actor is bound yet.
pub type MosaicVisitorV1 = extern "C" fn(*mut c_void, u64);
/// Includes each active mosaic in the visit count, even with no sprite images.
pub type VisitParticleFrameV7 = extern "C" fn(
    Option<ParticleVisitorV6>,
    Option<TimedModelVisitorV1>,
    Option<MosaicVisitorV1>,
    *mut c_void,
) -> isize;
pub const SYMBOL_V7: &[u8] = b"openhood_visit_particle_frame_v7\0";

/// The material of a sprite that bends the scene behind it. The packet of the
/// sprite carries its diffuse map. The pixels are RGBA, borrowed for one call.
#[repr(C)]
pub struct ParticleFluidV1 {
    pub normal_instance: u64,
    pub normal_width: u32,
    pub normal_height: u32,
    pub normal_pixels: *const u8,
    pub normal_pixel_bytes: usize,
    pub alpha_cutoff: f32,
    pub clip_alpha_opacity: f32,
    pub specular_scale: f32,
    pub refraction_distortion_scale: f32,
    pub edge_darkening: f32,
    pub multiply_value: f32,
    pub additive_value: f32,
}

/// V8 adds the refractive material of a sprite, null for any other one.
pub type ParticleVisitorV7 = extern "C" fn(
    *mut c_void,
    *const ParticlePacketV4,
    *const ParticleImageV1,
    i32,
    *const ParticleFluidV1,
);
pub type VisitParticleFrameV8 = extern "C" fn(
    Option<ParticleVisitorV7>,
    Option<TimedModelVisitorV1>,
    Option<MosaicVisitorV1>,
    *mut c_void,
) -> isize;
pub const SYMBOL_V8: &[u8] = b"openhood_visit_particle_frame_v8\0";
