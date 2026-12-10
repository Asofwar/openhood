use std::sync::Arc;

use anyhow::{ensure, Context, Result};
use oh_dbpf::Tgi;
use oh_formats::{
    swarm::{ParticleComponent, ParticleDraw, ParticleEffect, ParticleEmitter},
    types,
};

const MAX_PARTICLES_PER_COMPONENT: f64 = 16_384.;

/// Row-major world affine matrix, in the same coordinate frame as saved objects.
pub type ParticlePose = [[f32; 4]; 3];

/// One resolved sprite instance and its original draw descriptor.
pub struct ParticleDrawable<'a> {
    pub position: [f32; 3],
    pub rgba: [f32; 4],
    pub size: [f32; 2],
    pub rotation: f32,
    /// Full-frame UV limits for an emitter without atlas animation.
    pub uv: [[f32; 2]; 2],
    /// Authored orientation control for the render pass.
    pub align_mode: u8,
    pub texture: Tgi,
    pub draw: &'a ParticleDraw,
}

/// The loaded effect and the independently clocked instances of its authored emitters.
#[derive(Debug)]
pub struct ParticleEffectRuntime {
    effect: Arc<ParticleEffect>,
    active: bool,
    components: Vec<Instance>,
}

#[derive(Debug, Default)]
struct Instance {
    elapsed: f64,
    emitted: u64,
    particles: Vec<Particle>,
}

#[derive(Debug)]
struct Particle {
    born: f64,
    lifetime: f32,
    position: [f32; 3],
    size_scale: f32,
}

impl ParticleEffectRuntime {
    /// Creates the supported looping sprite emitters.
    pub fn new(effect: Arc<ParticleEffect>) -> Result<Self> {
        ensure!(effect.seed == 0, "unsupported Swarm authored seed");
        for component in &effect.components {
            let emitter = effect
                .emitters
                .get(component.emitter)
                .context("invalid Swarm emitter index")?;
            validate(emitter, component)?;
        }
        let components = (0..effect.components.len())
            .map(|_| Instance::default())
            .collect();
        Ok(Self {
            effect,
            active: false,
            components,
        })
    }

    /// Starts emission. An already active emitter retains its existing clock.
    pub fn start(&mut self) {
        if !self.active {
            for component in &mut self.components {
                for particle in &mut component.particles {
                    particle.born -= component.elapsed;
                }
                component.elapsed = 0.;
                component.emitted = 0;
            }
            self.active = true;
        }
    }

    /// Stops births; a soft stop lets existing particles finish their lifetimes.
    pub fn stop(&mut self, immediate: bool) {
        self.active = false;
        if immediate {
            for component in &mut self.components {
                component.particles.clear();
            }
        }
    }

    /// Advances the same clock for all components, applying the current object pose to new births.
    pub fn advance(
        &mut self,
        seconds: f32,
        pose: ParticlePose,
        random: &mut ParticleRandom,
    ) -> Result<()> {
        ensure!(
            seconds.is_finite() && seconds >= 0.,
            "invalid Swarm effect time step"
        );
        ensure!(
            pose.iter().flatten().all(|v| v.is_finite()),
            "invalid Swarm world pose"
        );
        let seconds = f64::from(seconds);
        if self.active {
            for (component, instance) in self.effect.components.iter().zip(&self.components) {
                let end = (instance.elapsed + seconds)
                    * emission_rate(&self.effect.emitters[component.emitter], component);
                ensure!(
                    end < (1_u64 << 53) as f64
                        && end - (instance.emitted as f64) <= MAX_PARTICLES_PER_COMPONENT,
                    "Swarm time step exceeds the supported emission window"
                );
            }
        }
        for (component, instance) in self.effect.components.iter().zip(&mut self.components) {
            let emitter = &self.effect.emitters[component.emitter];
            instance.elapsed += seconds;
            instance
                .particles
                .retain(|p| instance.elapsed - p.born < f64::from(p.lifetime));
            if self.active {
                instance.emit(component, emitter, random, pose)?;
            }
        }
        Ok(())
    }

    /// Emits render inputs from the current particle ages without modifying the simulation.
    pub fn drawables(&self) -> impl Iterator<Item = ParticleDrawable<'_>> {
        self.effect
            .components
            .iter()
            .zip(&self.components)
            .flat_map(|(component, instance)| {
                let emitter = &self.effect.emitters[component.emitter];
                instance.particles.iter().map(move |particle| {
                    let phase = ((instance.elapsed - particle.born) as f32 / particle.lifetime)
                        .clamp(0., 1.);
                    let [_, lod_size, lod_alpha] =
                        component.lod_scales.first().copied().unwrap_or([1.; 3]);
                    let size = (curve_sample(&emitter.size, phase, 1., lerp) * particle.size_scale)
                        .max(0.)
                        * component.scale
                        * component.size_scale[0]
                        * lod_size;
                    let aspect = curve_sample(&emitter.aspect, phase, 1., lerp);
                    let [r, g, b] = sample(&emitter.color, phase, [1.; 3]);
                    let alpha = curve_sample(&emitter.alpha, phase, 1., lerp)
                        * component.alpha_scale[0]
                        * lod_alpha;
                    ParticleDrawable {
                        position: particle.position,
                        rgba: [r, g, b, alpha.clamp(0., 1.)],
                        size: [size, size * aspect],
                        rotation: (emitter.rotation_offset
                            + curve_sample(&emitter.rotation, phase, 0., lerp))
                            * std::f32::consts::TAU,
                        uv: [[0., 0.], [1., 1.]],
                        align_mode: emitter.align_mode,
                        texture: Tgi {
                            type_id: types::DDS,
                            group: 0,
                            instance: emitter.draw.primary,
                        },
                        draw: &emitter.draw,
                    }
                })
            })
    }
}

impl Instance {
    fn emit(
        &mut self,
        component: &ParticleComponent,
        emitter: &ParticleEmitter,
        random: &mut ParticleRandom,
        pose: ParticlePose,
    ) -> Result<()> {
        let rate = emission_rate(emitter, component);
        if rate == 0. {
            return Ok(());
        }
        let end = (self.elapsed * rate) as u64;
        let first = self.emitted + 1;
        for ordinal in first..=end {
            let born = ordinal as f64 / rate;
            let lifetime = random.range(emitter.lifetime);
            let point = sample_source(emitter.emit_volume, emitter.emit_torus_width, random)
                .context("Swarm torus sampling did not converge")?;
            // Constant ranges also advance the shared birth stream.
            for axis in 0..3 {
                random.range([
                    emitter.emit_direction[0][axis],
                    emitter.emit_direction[1][axis],
                ]);
            }
            random.range(emitter.emit_speed);
            let size_scale =
                random.range([1. - emitter.size_variation, 1. + emitter.size_variation]);
            // Aspect, alpha and both RGB variation triplets are constant in this supported mode.
            for _ in 0..8 {
                random.next();
            }
            self.emitted = ordinal;
            if self.elapsed - born >= f64::from(lifetime) {
                continue;
            }
            let position = transform_position(component, pose, point);
            self.particles.push(Particle {
                born,
                lifetime,
                position,
                size_scale,
            });
        }
        Ok(())
    }
}

fn emission_rate(emitter: &ParticleEmitter, component: &ParticleComponent) -> f64 {
    let [lod_emit, _, _] = component.lod_scales.first().copied().unwrap_or([1.; 3]);
    f64::from(emitter.rate[0]) * f64::from(component.emit_scale[0]) * f64::from(lod_emit)
}

fn validate(emitter: &ParticleEmitter, component: &ParticleComponent) -> Result<()> {
    ensure!(
        emitter.flags == 0
            && emitter.rate_cycles == 0
            && emitter.rate.len() == 1
            && emitter.preroll == 0.
            && emitter.emit_delay.iter().all(|&v| v < 0.)
            && emitter.emit_retrigger.iter().all(|&v| v < 0.)
            && emitter.rate_speed_scale == 0.
            && (0. ..=1.).contains(&emitter.emit_torus_width),
        "unsupported Swarm emission mode"
    );
    ensure!(
        emitter.emit_speed == [0.; 2]
            && emitter.directional_force == [0.; 3]
            && emitter.wind == 0.
            && emitter.gravity == 0.
            && emitter.radial_force == 0.
            && emitter.drag == 0.
            && emitter.velocity_stretch == 0.
            && emitter.screw_rate == 0.,
        "unsupported Swarm particle motion"
    );
    ensure!(
        emitter.draw.format == 0
            && emitter.draw.primary != u64::MAX
            && emitter.draw.secondary == u64::MAX
            && emitter.texture_tiles.iter().all(|&v| v <= 1)
            && emitter.frame_count <= 1
            && emitter.frame_random == 0,
        "unsupported Swarm sprite draw format"
    );
    ensure!(
        emitter.aspect_variation == 0.
            && emitter.rotation_variation == 0.
            && emitter.alpha_variation == 0.
            && emitter.color_variation == [0.; 3],
        "unsupported Swarm sprite variation"
    );
    ensure!(
        component.time_scale == 1.
            && component.emit_scale[0] == component.emit_scale[1]
            && component.size_scale[0] == component.size_scale[1]
            && component.alpha_scale[0] == component.alpha_scale[1]
            && component.app_flags_mask == 0
            && component.selection_group == 0,
        "unsupported Swarm component selection or scaling"
    );
    ensure!(
        emitter.lifetime[0] > 0.
            && emitter.lifetime[1].is_finite()
            && emitter.lifetime[1] >= emitter.lifetime[0],
        "invalid Swarm particle lifetime"
    );
    let rate = emission_rate(emitter, component);
    ensure!(
        rate >= 0. && rate * f64::from(emitter.lifetime[1]) <= MAX_PARTICLES_PER_COMPONENT,
        "invalid Swarm particle emission rate"
    );
    Ok(())
}

fn transform_position(
    component: &ParticleComponent,
    pose: ParticlePose,
    point: [f32; 3],
) -> [f32; 3] {
    let local: [f32; 3] = std::array::from_fn(|axis| {
        component.position[axis]
            + component
                .orientation
                .iter()
                .zip(point)
                .map(|(basis, value)| basis[axis] * value * component.scale)
                .sum::<f32>()
    });
    apply_world_pose(pose, local)
}

fn apply_world_pose(pose: ParticlePose, swarm_local: [f32; 3]) -> [f32; 3] {
    let [x, y, z] = swarm_local;
    let local = [-x, z, y];
    pose.map(|row| {
        row[3]
            + row[..3]
                .iter()
                .zip(local)
                .map(|(basis, value)| *basis * value)
                .sum::<f32>()
    })
}

/// Scene-wide Swarm random stream. Zero requests the platform seed at first use.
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

    fn range(&mut self, [min, max]: [f32; 2]) -> f32 {
        (f64::from(min) + (f64::from(max) - f64::from(min)) * self.next()) as f32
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

fn sample_source(
    bounds: [[f32; 3]; 2],
    width: f32,
    random: &mut ParticleRandom,
) -> Option<[f32; 3]> {
    if width == 0. {
        return Some(std::array::from_fn(|axis| {
            random.range([bounds[0][axis], bounds[1][axis]])
        }));
    }
    for _ in 0..256 {
        let [x, y, z] = std::array::from_fn(|_| random.range([-1., 1.]));
        let radius = (f64::from(x).powi(2) + f64::from(y).powi(2)).sqrt();
        if radius > 0. && (radius - 0.5).powi(2) + f64::from(z).powi(2) <= 0.25 {
            let stretch = (f64::from(width) + (1. - f64::from(width)) / radius) as f32;
            let torus = [x * stretch, y * stretch, z * width];
            return Some(std::array::from_fn(|axis| {
                lerp(bounds[0][axis], bounds[1][axis], (torus[axis] + 1.) * 0.5)
            }));
        }
    }
    None
}

fn sample<const N: usize>(curve: &[[f32; N]], progress: f32, fallback: [f32; N]) -> [f32; N] {
    curve_sample(curve, progress, fallback, |from, to, t| {
        std::array::from_fn(|axis| lerp(from[axis], to[axis], t))
    })
}

fn curve_sample<T: Copy>(
    curve: &[T],
    progress: f32,
    fallback: T,
    interpolate: impl FnOnce(T, T, f32) -> T,
) -> T {
    let Some(last) = curve.len().checked_sub(1) else {
        return fallback;
    };
    let index = progress.clamp(0., 1.) * last as f32;
    let left = index as usize;
    let right = (left + 1).min(last);
    interpolate(curve[left], curve[right], index.fract())
}

fn lerp(from: f32, to: f32, t: f32) -> f32 {
    from + (to - from) * t
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interpolates_authored_samples_at_uniform_normalized_intervals() {
        assert_eq!(sample(&[[0.], [6.], [2.]], 0.25, [1.]), [3.]);
        assert_eq!(sample(&[[0.], [6.], [2.]], 0.75, [1.]), [4.]);
        assert_eq!(sample(&[[0.], [6.], [2.]], 1., [1.]), [2.]);
    }

    #[test]
    fn maps_swarm_axes_into_the_parent_world_basis() {
        let parent = [[0., 0., 1., 7.], [0., 1., 0., -3.], [-1., 0., 0., 5.]];
        assert_eq!(apply_world_pose(parent, [1., 2., 3.]), [9., 0., 6.]);
    }

    #[test]
    fn uses_the_shared_swarm_word_and_uniform_conversion() {
        let mut random = ParticleRandom::new(23);
        assert_eq!(random.next(), 0.053_695_427_952_334_285);
        assert_eq!(random.next(), 0.079_990_353_202_447_3);
        assert_eq!(random.next(), 0.578_892_008_168_622_9);
    }

    #[test]
    fn toroidal_emission_excludes_the_center_and_cannot_stall_the_frame() {
        let bounds = [[-1.; 3], [1.; 3]];
        let mut random = ParticleRandom::new(23);
        for _ in 0..64 {
            let [x, y, z] = sample_source(bounds, 0.5, &mut random).unwrap();
            assert!((x * x + y * y).sqrt() >= 0.5);
            assert!(z.abs() <= 0.25);
        }
        let mut fixed = ParticleRandom::new(0x8000_0000);
        assert!(sample_source(bounds, 0.5, &mut fixed).is_none());
    }

    #[test]
    #[ignore = "requires the installed Steam game under OPENHOOD_GAME_DIR"]
    fn loads_the_installed_particle_profile() -> anyhow::Result<()> {
        use anyhow::Context;
        use oh_formats::swarm::{particle_effect, RESOURCE_KEY};

        let game = std::env::var_os("OPENHOOD_GAME_DIR").context("set OPENHOOD_GAME_DIR")?;
        let package = oh_dbpf::Package::open(
            std::path::Path::new(&game).join("GameData/Shared/Packages/DeltaBuild0.package"),
        )?;
        let entry = package
            .entries()
            .iter()
            .find(|entry| entry.tgi == RESOURCE_KEY)
            .context("installed Swarm binary is missing")?;
        let data = package.read(entry)?;
        let effect = particle_effect(&data, "ep2JunkPileTwinkleSmall")?
            .context("selected effect is missing")?;
        assert_eq!(effect.components.len(), 5);
        let inspected = &effect.emitters[0];
        assert_eq!(inspected.align_mode, 0);
        assert_eq!(inspected.texture_tiles, [1; 2]);
        assert_eq!(inspected.rotation.len(), 1);
        assert_eq!((inspected.draw.layer, inspected.draw.buffer), (0, 0));
        let texture = Tgi {
            type_id: types::DDS,
            group: 0,
            instance: effect.emitters[0].draw.primary,
        };
        let textures = oh_dbpf::Package::open(
            std::path::Path::new(&game).join("GameData/Shared/Packages/FullBuild2.package"),
        )?;
        assert!(textures.entries().iter().any(|entry| entry.tgi == texture));

        let mut runtime = ParticleEffectRuntime::new(Arc::new(effect))?;
        let identity = [[1., 0., 0., 0.], [0., 1., 0., 0.], [0., 0., 1., 0.]];
        let offset = [[1., 0., 0., 7.], [0., 1., 0., -3.], [0., 0., 1., 5.]];
        let mut stationary = ParticleEffectRuntime::new(Arc::clone(&runtime.effect))?;
        let mut random = ParticleRandom::new(23);
        let mut stationary_random = ParticleRandom::new(23);
        runtime.start();
        stationary.start();
        for _ in 0..240 {
            runtime.advance(1. / 30., offset, &mut random)?;
            stationary.advance(1. / 30., identity, &mut stationary_random)?;
        }
        let particles: Vec<_> = runtime.drawables().collect();
        assert!(!particles.is_empty());
        assert!(runtime
            .components
            .iter()
            .all(|component| component.emitted > 0));
        assert!(particles.iter().any(|p| p.size[0] > 0. && p.rgba[3] > 0.));
        for (transformed, local) in particles.iter().zip(stationary.drawables()) {
            assert_eq!(transformed.texture, texture);
            assert_eq!(transformed.draw, local.draw);
            for (axis, shift) in [7., -3., 5.].into_iter().enumerate() {
                assert!((transformed.position[axis] - local.position[axis] - shift).abs() < 1e-5);
            }
        }
        eprintln!(
            "Swarm drawable instances {}, texture {texture}",
            particles.len()
        );
        let living = particles.len();
        runtime.stop(false);
        assert_eq!(runtime.drawables().count(), living);
        runtime.start();
        assert_eq!(runtime.drawables().count(), living);
        runtime.stop(false);
        runtime.advance(runtime.effect.emitters[0].lifetime[1], offset, &mut random)?;
        assert_eq!(runtime.drawables().count(), 0);
        Ok(())
    }
}
