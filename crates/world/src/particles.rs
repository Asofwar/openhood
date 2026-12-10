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
    /// Authored atlas-frame UV limits in native vertex order.
    pub uv: [[f32; 2]; 2],
    pub velocity: [f32; 3],
    pub velocity_stretch: f32,
    pub emitter_axes: [[f32; 3]; 2],
    /// Authored orientation control for the render pass.
    pub align_mode: u8,
    pub texture: Tgi,
    pub draw: &'a ParticleDraw,
}

/// The loaded effect and the independently clocked instances of its authored emitters.
#[derive(Debug)]
pub struct ParticleEffectRuntime {
    effect: Arc<ParticleEffect>,
    placements: Vec<ParticleComponent>,
    active: bool,
    components: Vec<Instance>,
}

#[derive(Debug, Default)]
struct Instance {
    emitter_axes: [[f32; 3]; 2],
    elapsed: f64,
    birth_credit: f64,
    completed_cycles: u64,
    retrigger_delay: f64,
    particles: Vec<Particle>,
}

#[derive(Debug)]
struct Particle {
    born: f64,
    lifetime: f32,
    position: [f32; 3],
    velocity: [f32; 3],
    size_scale: f32,
    aspect_scale: f32,
    rotation_scale: f32,

    alpha_scale: f32,
    color_scale: [f32; 3],
}

impl Particle {
    fn advance_motion(&mut self, mut seconds: f32, emitter: &ParticleEmitter) {
        let [x, y, z] = emitter.directional_force;
        let force = [-x, z, y];
        if self.velocity == [0.; 3] && force == [0.; 3] {
            return;
        }
        // TS3W 1.67.2 0x8FC212..0x8FC45A: position uses the incoming
        // velocity, then drag attenuates velocity in steps of at most 10 ms.
        while seconds > 0. {
            let dt = seconds.min(0.01);
            for ((position, velocity), acceleration) in
                self.position.iter_mut().zip(&mut self.velocity).zip(force)
            {
                *position += *velocity * dt;
                *velocity = (*velocity + acceleration * dt) * (1. - emitter.drag * dt);
            }
            seconds -= dt;
        }
    }
}

impl ParticleEffectRuntime {
    /// Creates the supported looping sprite emitters.
    pub fn new(effect: Arc<ParticleEffect>) -> Result<Self> {
        let placements = effect.components.clone();
        Self::with_placements(effect, placements)
    }

    /// Instantiates one occurrence in a visual graph using the graph's shared emitter library.
    pub fn new_placement(
        effect: Arc<ParticleEffect>,
        placement: ParticleComponent,
    ) -> Result<Self> {
        Self::with_placements(effect, vec![placement])
    }

    fn with_placements(
        effect: Arc<ParticleEffect>,
        placements: Vec<ParticleComponent>,
    ) -> Result<Self> {
        ensure!(effect.seed == 0, "unsupported Swarm authored seed");
        for component in &placements {
            let emitter = effect
                .emitters
                .get(component.emitter)
                .context("invalid Swarm emitter index")?;
            validate(emitter, component)?;
        }
        let components = (0..placements.len()).map(|_| Instance::default()).collect();
        Ok(Self {
            effect,
            placements,
            active: false,
            components,
        })
    }

    /// Changes the interpolated emit, size and alpha factors for a visual-graph occurrence.
    pub fn set_placement_lod(&mut self, scales: [f32; 3]) {
        if let [placement] = self.placements.as_mut_slice() {
            if let Some(first) = placement.placement.lod_scales.first_mut() {
                *first = scales;
            } else {
                placement.placement.lod_scales.push(scales);
            }
        }
    }

    /// Starts emission. An already active emitter retains its existing clock.
    pub fn start(&mut self) {
        if !self.active {
            for component in &mut self.components {
                for particle in &mut component.particles {
                    particle.born -= component.elapsed;
                }
                component.elapsed = 0.;
                component.birth_credit = 0.;
                component.completed_cycles = 0;
                component.retrigger_delay = 0.;
            }
            self.active = true;
        }
    }

    /// Whether the runtime emits or still has live particles.
    pub fn is_live(&self) -> bool {
        self.active || self.components.iter().any(|c| !c.particles.is_empty())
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
        self.advance_with_view(seconds, pose, random, None)
    }

    /// Supplies the world-space camera direction for view-dependent particle births.
    pub fn advance_with_view(
        &mut self,
        seconds: f32,
        pose: ParticlePose,
        random: &mut ParticleRandom,
        camera_forward: Option<[f32; 3]>,
    ) -> Result<()> {
        let camera_forward = camera_forward.map(|axis| {
            let length = axis[0].hypot(axis[1]).hypot(axis[2]);
            axis.map(|v| v / length)
        });
        ensure!(
            camera_forward.iter().flatten().all(|v| v.is_finite()),
            "invalid Swarm view direction"
        );
        ensure!(
            seconds.is_finite() && seconds >= 0.,
            "invalid Swarm effect time step"
        );
        ensure!(
            pose.iter().flatten().all(|v| v.is_finite()),
            "invalid Swarm world pose"
        );
        for component in &self.placements {
            let e = &self.effect.emitters[component.emitter];
            ensure!(
                (e.emit_speed == [0.; 2] && e.directional_force == [0.; 3])
                    || seconds.min(e.lifetime[1]) <= 0.01 * MAX_PARTICLES_PER_COMPONENT as f32,
                "Swarm time step exceeds the supported motion window"
            );
        }
        let seconds = f64::from(seconds);
        if self.active {
            for (component, instance) in self.placements.iter().zip(&self.components) {
                let emitter = &self.effect.emitters[component.emitter];
                let rate = emission_rate(emitter, component);
                ensure!(
                    emitter.flags & 8 == 0
                        || camera_forward.is_some()
                        || rate * seconds + instance.birth_credit < 1.,
                    "Swarm stretched particle birth requires a camera direction"
                );
                let end = (instance.elapsed + seconds) * rate;
                ensure!(
                    end < (1_u64 << 53) as f64
                        && rate * seconds <= MAX_PARTICLES_PER_COMPONENT
                        && (emitter.emit_retrigger[0] < 0.
                            || seconds / f64::from(emitter.rate_period)
                                <= MAX_PARTICLES_PER_COMPONENT),
                    "Swarm time step exceeds the supported emission window"
                );
            }
        }
        for (component, instance) in self.placements.iter().zip(&mut self.components) {
            let emitter = &self.effect.emitters[component.emitter];
            instance.emitter_axes = emitter_axes(component, emitter, pose);
            let previous = instance.elapsed;
            instance.elapsed += seconds;
            instance
                .particles
                .retain(|p| instance.elapsed - p.born < f64::from(p.lifetime));
            for particle in &mut instance.particles {
                particle.advance_motion(seconds as f32, emitter);
            }
            if self.active {
                instance.emit(previous, component, emitter, random, pose, camera_forward)?;
            }
        }
        Ok(())
    }

    /// Emits render inputs from the current particle ages without modifying the simulation.
    pub fn drawables(&self) -> impl Iterator<Item = ParticleDrawable<'_>> {
        self.placements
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
                    let aspect =
                        particle.aspect_scale * curve_sample(&emitter.aspect, phase, 1., lerp);
                    let color = sample(&emitter.color, phase, [1.; 3]);
                    let [r, g, b] = std::array::from_fn(|i| color[i] * particle.color_scale[i]);
                    let alpha = curve_sample(&emitter.alpha, phase, 1., lerp)
                        * particle.alpha_scale
                        * component.alpha_scale[0]
                        * lod_alpha;
                    ParticleDrawable {
                        position: particle.position,
                        velocity: particle.velocity,
                        velocity_stretch: emitter.velocity_stretch,
                        emitter_axes: instance.emitter_axes,
                        rgba: [r, g, b, alpha.clamp(0., 1.)],
                        size: [size, size * aspect],
                        rotation: (emitter.rotation_offset
                            + particle.rotation_scale
                                * curve_sample(&emitter.rotation, phase, 0., lerp))
                            * std::f32::consts::TAU,
                        uv: fixed_frame_uv(emitter.texture_tiles, emitter.first_frame),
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
        previous: f64,
        component: &ParticleComponent,
        emitter: &ParticleEmitter,
        random: &mut ParticleRandom,
        pose: ParticlePose,
        camera_forward: Option<[f32; 3]>,
    ) -> Result<()> {
        let rate = emission_rate(emitter, component);
        let period = f64::from(emitter.rate_period);
        let mut cursor = previous;
        while cursor < self.elapsed {
            let boundary = if emitter.emit_retrigger[0] >= 0. {
                let start = self.completed_cycles as f64 * period + self.retrigger_delay;
                cursor = cursor.max(start);
                if cursor >= self.elapsed {
                    break;
                }
                start + period
            } else {
                f64::INFINITY
            };
            let end = self.elapsed.min(boundary);
            let available = (end - cursor) * rate;
            if self.birth_credit + available < 1. || rate == 0. {
                self.birth_credit += available;
                cursor = end;
                if cursor == boundary {
                    // 0x8FE574 / 0x8FE9E9: sample the pause only when resuming past this boundary.
                    if cursor >= self.elapsed {
                        break;
                    }
                    self.completed_cycles += 1;
                    self.retrigger_delay += f64::from(random.range(emitter.emit_retrigger));
                }
                continue;
            }
            let born = (cursor + (1. - self.birth_credit) / rate).min(end);
            self.birth_credit = 0.;
            cursor = born;
            let lifetime = random.range(emitter.lifetime);
            let point = sample_source(emitter.emit_volume, emitter.emit_torus_width, random)
                .context("Swarm torus sampling did not converge")?;
            // Constant ranges also advance the shared birth stream.
            let direction: [f32; 3] = std::array::from_fn(|axis| {
                random.range([
                    emitter.emit_direction[0][axis],
                    emitter.emit_direction[1][axis],
                ])
            });
            let speed = random.range(emitter.emit_speed);
            let length = direction.iter().map(|v| v * v).sum::<f32>().sqrt();
            let local_velocity = if length > 0. {
                direction.map(|v| v * (speed / length))
            } else {
                [0.; 3]
            };
            let size_scale =
                random.range([1. - emitter.size_variation, 1. + emitter.size_variation]);
            // Aspect, alpha, then colour (0x8FC894..0x8FCA03).
            let aspect_scale =
                random.range([1. - emitter.aspect_variation, 1. + emitter.aspect_variation]);
            let alpha_scale =
                random.range([1. - emitter.alpha_variation, 1. + emitter.alpha_variation]);
            let color_scale = emitter
                .color_variation
                .map(|v| random.range([1. - v, 1. + v]));
            let rotation_scale = if emitter.rotation_variation > 0. {
                random.range([-emitter.rotation_variation, emitter.rotation_variation])
            } else {
                1.
            };
            for _ in 0..3 {
                random.next();
            }
            if self.elapsed - born >= f64::from(lifetime) {
                continue;
            }
            let position = transform_position(component, pose, point);
            let mut particle = Particle {
                born,
                lifetime,
                position,
                velocity: transform_vector(component, pose, local_velocity),
                size_scale,
                alpha_scale,
                aspect_scale,
                rotation_scale,
                color_scale,
            };
            if emitter.flags & 8 != 0 && speed != 0. && emitter.velocity_stretch != 0. {
                // TS3W 1.67.2, 0x8FCF59..0x8FD0C9: offset a stretched sprite at
                // birth by its projected speed, first authored size, and sampled speed.
                let forward = camera_forward.context("missing Swarm camera direction")?;
                let v = particle.velocity;
                let depth = v.iter().zip(forward).map(|(a, b)| a * b).sum::<f32>();
                let projected = (v.iter().map(|x| x * x).sum::<f32>() - depth * depth)
                    .max(0.)
                    .sqrt();
                let offset = 0.5 * projected / emitter.velocity_stretch * emitter.size[0] / speed;
                for (position, velocity) in particle.position.iter_mut().zip(v) {
                    *position += velocity * offset;
                }
            }
            particle.advance_motion((self.elapsed - born) as f32, emitter);
            self.particles.push(particle);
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
        emitter.flags & !8 == 0
            && (emitter.flags & 8 == 0 || !emitter.size.is_empty())
            && emitter.rate_cycles == 0
            && emitter.rate.len() == 1
            && emitter.preroll == 0.
            && emitter.emit_delay.iter().all(|&v| v < 0.)
            && (emitter.emit_retrigger.iter().all(|&v| v < 0.)
                || (emitter.rate_period.is_finite()
                    && emitter.rate_period > 0.
                    && emitter.emit_retrigger[0] >= 0.
                    && emitter.emit_retrigger[1].is_finite()
                    && emitter.emit_retrigger[0] <= emitter.emit_retrigger[1]))
            && emitter.rate_speed_scale == 0.
            && (-1. ..=1.).contains(&emitter.emit_torus_width),
        "unsupported Swarm emission mode"
    );
    ensure!(
        emitter.physics_type == 0
            && emitter.emit_speed.iter().all(|v| v.is_finite())
            && emitter
                .emit_direction
                .iter()
                .flatten()
                .all(|v| v.is_finite())
            && emitter.directional_force.iter().all(|v| v.is_finite())
            && emitter.wind == 0.
            && emitter.gravity == 0.
            && emitter.radial_force == 0.
            && emitter.drag.is_finite()
            && emitter.drag >= 0.
            && emitter.velocity_stretch.is_finite()
            && emitter.velocity_stretch >= 0.
            && matches!(emitter.align_mode, 0 | 1 | 5)
            && emitter.screw_rate == 0.,
        "unsupported Swarm particle motion"
    );
    ensure!(
        emitter.draw.format == 0
            && emitter.draw.primary != u64::MAX
            && emitter.draw.secondary == u64::MAX
            && emitter
                .texture_tiles
                .iter()
                .all(|&v| v == 0 || v.is_power_of_two())
            && emitter.frame_speed == 0.
            && emitter.frame_count <= 1
            && emitter.frame_random == 0,
        "unsupported Swarm sprite draw format"
    );
    ensure!(
        (0. ..=1.).contains(&emitter.aspect_variation)
            && (0. ..=1.).contains(&emitter.rotation_variation)
            && (0. ..=1.).contains(&emitter.alpha_variation)
            && emitter
                .color_variation
                .iter()
                .all(|v| (0. ..=1.).contains(v)),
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

fn transform_vector(
    component: &ParticleComponent,
    pose: ParticlePose,
    vector: [f32; 3],
) -> [f32; 3] {
    let [x, y, z] = std::array::from_fn(|axis| {
        component
            .orientation
            .iter()
            .zip(vector)
            .map(|(basis, value)| basis[axis] * value * component.scale)
            .sum::<f32>()
    });
    pose.map(|row| -x * row[0] + z * row[1] + y * row[2])
}

fn emitter_axes(
    component: &ParticleComponent,
    emitter: &ParticleEmitter,
    pose: ParticlePose,
) -> [[f32; 3]; 2] {
    // TS3W 1.67.2 0x8F865B..0x8F8D0F. Mode 1 projects the rotated
    // direction; mode 5 rotates the two axes after constructing them locally.
    let direction = std::array::from_fn(|i| {
        (emitter.emit_direction[0][i] + emitter.emit_direction[1][i]) * 0.5
    });
    let [x, y, z] = transform_vector(component, pose, direction);
    let dir = if emitter.align_mode == 1 {
        [-x, z, y]
    } else {
        direction
    };
    let length = dir[0].hypot(dir[1]);
    let [a, b] = if length > 1e-4 {
        [dir[1] / length, -dir[0] / length]
    } else {
        [1., 0.]
    };
    [[a, b, 0.], [-b, a, 0.]].map(|v| {
        if emitter.align_mode == 1 {
            [-v[0], v[2], v[1]]
        } else {
            let world = transform_vector(component, pose, v);
            let n = world.iter().map(|x| x * x).sum::<f32>().sqrt();
            if n > 0. {
                world.map(|x| x / n)
            } else {
                [0.; 3]
            }
        }
    })
}

fn fixed_frame_uv(tiles: [u8; 2], frame: u8) -> [[f32; 2]; 2] {
    // TS3W 0x8FA32E: low bits index the U tiles; the remaining bits index V.
    let [u, v] = tiles.map(|n| u16::from(n.max(1)));
    let col = f32::from(u16::from(frame) & (u - 1));
    let row = f32::from((u16::from(frame) / u) & (v - 1));
    [
        [col / f32::from(u), row / f32::from(v)],
        [(col + 1.) / f32::from(u), (row + 1.) / f32::from(v)],
    ]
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

    /// One draw in `[0, 1)` from the shared stream.
    pub fn unit(&mut self) -> f64 {
        self.next()
    }

    /// TS3W 1.67.2 `0x8D9750`: a draw between the bounds, computed in double
    /// precision and limited to the authored interval.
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

fn sample_source(
    bounds: [[f32; 3]; 2],
    width: f32,
    random: &mut ParticleRandom,
) -> Option<[f32; 3]> {
    if width <= 0. {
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
    #[ignore = "requires the installed Steam particle library"]
    fn installed_waterfall_sheet_advances_and_selects_its_authored_sprite() -> Result<()> {
        use oh_formats::swarm::{particle_effect, RESOURCE_KEY};
        let game = std::env::var_os("OPENHOOD_GAME_DIR").context("set OPENHOOD_GAME_DIR")?;
        let package = oh_dbpf::Package::open(
            std::path::Path::new(&game).join("GameData/Shared/Packages/DeltaBuild0.package"),
        )?;
        let entry = package
            .entries()
            .iter()
            .find(|e| e.tgi == RESOURCE_KEY)
            .context("Swarm library")?;
        let effect = Arc::new(
            particle_effect(&package.read(entry)?, "ep10PoolWaterfallModern")?
                .context("waterfall")?,
        );
        let placement = effect.components[0].clone();
        assert_eq!(effect.emitters.len(), 7);
        for emitter in 0..effect.emitters.len() {
            let mut occurrence = placement.clone();
            occurrence.emitter = emitter;
            let mut check = ParticleEffectRuntime::new_placement(Arc::clone(&effect), occurrence)
                .with_context(|| format!("installed waterfall emitter {emitter}"))?;
            check.start();
            check.advance_with_view(
                0.5,
                [[1., 0., 0., 0.], [0., 1., 0., 0.], [0., 0., 1., 0.]],
                &mut ParticleRandom::new(7),
                Some([0., 0., 1.]),
            )?;
            let first = check
                .drawables()
                .next()
                .with_context(|| format!("no births for emitter {emitter}"))?;
            if emitter == 2 {
                assert!(first.velocity[1] < 0.);
            }
            if emitter == 1 {
                let mut other = ParticleEffectRuntime::new_placement(
                    Arc::clone(&effect),
                    check.placements[0].clone(),
                )?;
                other.start();
                let pose = [[1., 0., 0., 0.], [0., 1., 0., 0.], [0., 0., 1., 0.]];
                assert!(other
                    .advance(0.5, pose, &mut ParticleRandom::new(7))
                    .is_err());
                other.advance_with_view(
                    0.5,
                    pose,
                    &mut ParticleRandom::new(7),
                    Some([0., 1., 0.]),
                )?;
                let other_first = other.drawables().next().unwrap();
                assert_eq!(first.velocity, other_first.velocity);
                assert_ne!(first.position, other_first.position);
            }
        }
        let mut changing_lod =
            ParticleEffectRuntime::new_placement(Arc::clone(&effect), placement.clone())?;
        let mut runtime = ParticleEffectRuntime::new_placement(effect, placement)?;
        let mut rng = ParticleRandom::new(1);
        let pose = [[1., 0., 0., 0.], [0., 1., 0., 0.], [0., 0., 1., 0.]];
        changing_lod.start();
        changing_lod.advance(0.125, pose, &mut rng)?;
        changing_lod.set_placement_lod([0.5, 1., 1.]);
        changing_lod.advance(0.25, pose, &mut rng)?;
        assert_eq!(changing_lod.drawables().count(), 1);
        runtime.start();
        runtime.advance(0.25, pose, &mut rng)?;
        let first = runtime
            .drawables()
            .next()
            .context("first waterfall particle")?;
        assert_eq!(
            (
                first.texture.instance,
                first.align_mode,
                first.velocity_stretch
            ),
            (0x258d_44d0_5737_57ff, 5, 3.)
        );
        assert_eq!(first.uv, [[0.75, 0.], [1., 0.5]]);
        assert_eq!(first.velocity[..2], [0., 0.]);
        assert_eq!(first.emitter_axes, [[-1., 0., 0.], [0., 0., 1.]]);
        let (z, speed) = (first.position[2], first.velocity[2]);
        assert!((0.65..=0.85).contains(&speed));
        runtime.advance(0.02, pose, &mut rng)?;
        let next = runtime.drawables().next().unwrap();
        let drag = 1. - 0.7 * 0.01;
        assert!((next.velocity[2] - speed * drag * drag).abs() < 1e-6);
        assert!((next.position[2] - (z + speed * 0.01 + speed * drag * 0.01)).abs() < 1e-6);
        runtime.advance(1., pose, &mut rng)?;
        assert!(runtime.drawables().count() > 1);
        Ok(())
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
            .all(|component| !component.particles.is_empty()));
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
