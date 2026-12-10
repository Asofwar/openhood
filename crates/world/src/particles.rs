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
    source_seed: u32,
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
    size_variation: f32,
}

impl ParticleEffectRuntime {
    /// Creates the supported looping sprite emitters with the caller's effect seed.
    pub fn new(effect: Arc<ParticleEffect>, instance_seed: u32) -> Result<Self> {
        for component in &effect.components {
            let emitter = effect
                .emitters
                .get(component.emitter)
                .context("invalid Swarm emitter index")?;
            validate(emitter, component)?;
        }
        let source_seed = if effect.seed == 0 {
            instance_seed
        } else {
            effect.seed
        };
        let components = (0..effect.components.len())
            .map(|_| Instance::default())
            .collect();
        Ok(Self {
            effect,
            source_seed,
            active: false,
            components,
        })
    }

    /// Starts emission. An already active emitter retains its existing clock.
    pub fn start(&mut self) {
        if !self.active {
            for component in &mut self.components {
                *component = Instance::default();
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
    pub fn advance(&mut self, seconds: f32, pose: ParticlePose) -> Result<()> {
        ensure!(
            seconds.is_finite() && seconds >= 0.,
            "invalid Swarm effect time step"
        );
        ensure!(
            pose.iter().flatten().all(|v| v.is_finite()),
            "invalid Swarm world pose"
        );
        for (index, (component, instance)) in self
            .effect
            .components
            .iter()
            .zip(&mut self.components)
            .enumerate()
        {
            let emitter = &self.effect.emitters[component.emitter];
            instance.elapsed += f64::from(seconds);
            instance
                .particles
                .retain(|p| instance.elapsed - p.born < f64::from(p.lifetime));
            if self.active {
                let seed = self.source_seed.wrapping_add(index as u32);
                instance.emit(component, emitter, seed, pose);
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
                    let size = (curve_sample(&emitter.size, phase, 1., lerp)
                        + particle.size_variation)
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
        seed: u32,
        pose: ParticlePose,
    ) {
        let rate = emission_rate(emitter, component);
        if rate == 0. {
            return;
        }
        let end = (self.elapsed * rate) as u64;
        let expired = ((self.elapsed - f64::from(emitter.lifetime[1])).max(0.) * rate) as u64;
        let first = self.emitted.max(expired).saturating_add(1);
        for ordinal in first..=end {
            let born = ordinal as f64 / rate;
            let mut random = Samples::new(seed, ordinal);
            let lifetime = lerp(emitter.lifetime[0], emitter.lifetime[1], random.next());
            if self.elapsed - born >= f64::from(lifetime) {
                continue;
            }
            let point = std::array::from_fn(|axis| {
                lerp(
                    emitter.emit_volume[0][axis],
                    emitter.emit_volume[1][axis],
                    random.next(),
                )
            });
            let position = transform_position(component, pose, point);
            let size_variation = lerp(
                -emitter.size_variation,
                emitter.size_variation,
                random.next(),
            );
            self.particles.push(Particle {
                born,
                lifetime,
                position,
                size_variation,
            });
        }
        self.emitted = end;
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
            && emitter.rate_speed_scale == 0.,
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
            && emitter.frame_count <= 1,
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

struct Samples(u64);

impl Samples {
    fn new(seed: u32, ordinal: u64) -> Self {
        Self(ordinal.rotate_left(32) ^ u64::from(seed))
    }

    fn next(&mut self) -> f32 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut sample = self.0;
        sample = (sample ^ (sample >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        sample = (sample ^ (sample >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        ((sample ^ (sample >> 31)) >> 40) as f32 / 16_777_216.
    }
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
        eprintln!(
            "align={} tiles={:?} rotation-count={} rotation-variance-zero={} layer={} buffer={} drawflags={:04X} drawmode={:02X} modes={:?}/{:?}",
            inspected.align_mode, inspected.texture_tiles, inspected.rotation.len(),
            inspected.rotation_variation == 0., inspected.draw.layer, inspected.draw.buffer,
            inspected.draw.flags, inspected.draw.mode, inspected.draw.mode_word, inspected.draw.mode_byte,
        );
        let texture = Tgi {
            type_id: types::DDS,
            group: 0,
            instance: effect.emitters[0].draw.primary,
        };
        let textures = oh_dbpf::Package::open(
            std::path::Path::new(&game).join("GameData/Shared/Packages/FullBuild2.package"),
        )?;
        assert!(textures.entries().iter().any(|entry| entry.tgi == texture));

        let mut runtime = ParticleEffectRuntime::new(Arc::new(effect), 23)?;
        let identity = [[1., 0., 0., 0.], [0., 1., 0., 0.], [0., 0., 1., 0.]];
        let offset = [[1., 0., 0., 7.], [0., 1., 0., -3.], [0., 0., 1., 5.]];
        let mut stationary = ParticleEffectRuntime::new(Arc::clone(&runtime.effect), 23)?;
        runtime.start();
        stationary.start();
        for _ in 0..240 {
            runtime.advance(1. / 30., offset)?;
            stationary.advance(1. / 30., identity)?;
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
        runtime.stop(false);
        assert!(!runtime.drawables().collect::<Vec<_>>().is_empty());
        runtime.advance(runtime.effect.emitters[0].lifetime[1], offset)?;
        assert_eq!(runtime.drawables().count(), 0);
        Ok(())
    }
}
