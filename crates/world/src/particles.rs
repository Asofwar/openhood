//! Shared inputs of the Swarm particle runtime and its render frame.

use oh_dbpf::Tgi;
use oh_formats::swarm::ParticleDraw;

/// Row-major world affine matrix, in the same coordinate frame as saved objects.
pub type ParticlePose = [[f32; 4]; 3];

/// A strip segment in world space, with each pair spanning the ribbon.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct RibbonQuad {
    pub corners: [[f32; 3]; 4],
    pub colors: [[f32; 4]; 4],
}

/// One resolved particle instance and its original draw descriptor.
pub struct ParticleDrawable<'a> {
    /// Native sprite batch discriminator (integer parameter 6). The default is -1.
    pub batch_id: i32,
    /// Parameter set on the emitter. Trails carry no override selector.
    pub override_set: Option<u8>,
    /// The emitter's world-space bounds centre, shared by every sprite in its draw.
    pub sort_center: [f32; 3],
    pub position: [f32; 3],
    pub rgba: [f32; 4],
    pub size: [f32; 2],
    pub rotation: f32,
    /// Authored atlas-frame UV limits in native vertex order.
    pub uv: [[f32; 2]; 2],
    pub velocity: [f32; 3],
    pub velocity_stretch: f32,
    pub emitter_axes: [[f32; 3]; 2],
    /// Authored orientation control for the render pass.
    pub align_mode: u8,
    /// The sprite image, or the model key of a model particle.
    pub texture: Tgi,
    /// The world transform of a model particle, size included; `None` for sprites.
    pub model: Option<ParticlePose>,
    /// A picture on the ground: the size is its full width and the position its
    /// centre, and the frame gives it its geometry.
    pub decal: bool,
    /// Explicit geometry when the command draws a trail.
    pub ribbon: Option<RibbonQuad>,
    pub draw: &'a ParticleDraw,
}

/// Scene-wide Swarm random stream. Zero requests the platform seed at first use.
#[derive(Clone)]
pub struct ParticleRandom(u32);

impl ParticleRandom {
    pub const fn new(seed: u32) -> Self {
        Self(seed)
    }

    fn next(&mut self) -> f64 {
        if self.0 == 0 {
            self.0 = process_seed();
        }
        self.0 = self.0.wrapping_mul(0x278d_de6d);
        f64::from(self.0 as i32) / 4_294_967_296. + 0.5
    }

    /// One draw in `[0, 1)` from the shared stream.
    pub fn unit(&mut self) -> f64 {
        self.next()
    }

    /// Beam vertex noise reads a signed sample before advancing its private stream.
    pub fn signed(&mut self) -> f32 {
        let value = (self.0 as i32) as f32 / 2_147_483_648.;
        self.next();
        value
    }

    /// TS3W 1.67.2 draws a value between the bounds in double precision
    /// and clamps it to the authored interval.
    pub fn uniform(&mut self, [min, max]: [f32; 2]) -> f32 {
        let (min, max) = (f64::from(min), f64::from(max));
        let value = min + (max - min) * self.next();
        value.clamp(min.min(max), min.max(max)) as f32
    }
}

#[cfg(target_arch = "x86_64")]
#[allow(unsafe_code)]
fn process_seed() -> u32 {
    // SAFETY: RDTSC is supported by x86-64; it only reads the processor counter.
    unsafe { core::arch::x86_64::_rdtsc() as u32 }
}

#[cfg(not(target_arch = "x86_64"))]
fn process_seed() -> u32 {
    std::time::SystemTime::UNIX_EPOCH
        .elapsed()
        .map_or(1, |time| time.as_nanos() as u32)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uses_the_shared_swarm_word_and_uniform_conversion() {
        let mut random = ParticleRandom::new(23);
        assert_eq!(random.next(), 0.053_695_427_952_334_285);
        assert_eq!(random.next(), 0.079_990_353_202_447_3);
        assert_eq!(random.next(), 0.578_892_008_168_622_9);
    }
}
