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
/// resolved instances if another active instance lacks its world transform.
pub type VisitParticleFrameV1 = extern "C" fn(Option<ParticleVisitorV1>, *mut c_void) -> isize;

pub const SYMBOL_V1: &[u8] = b"openhood_visit_particle_frame_v1\0";
