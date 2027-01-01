//! Kind 1 Swarm components: particle emitters that draw sprites or models.
//!
//! `docs/formats/swarm.md` describes the TS3W 1.67.2 particle component.
//! Particles take their start from the owner's pose and the component's
//! placement, and then live in the world, in the Swarm basis.

// Vector updates index several three-component arrays in step.
#![allow(clippy::needless_range_loop)]

use std::sync::Arc;

use anyhow::{ensure, Result};
use oh_assets::swarm::{particle_model, LoadedParticleEffect, MODEL_PARTICLES};
use oh_dbpf::Tgi;
use oh_formats::{
    swarm::{ComponentPlacement, ParticleEffect, ParticleRecord, PathPoint, Wiggle},
    types,
};
use oh_world::particles::{ParticleDrawable, ParticlePose, ParticleRandom};

use oh_audio::ObjectSounds;

use super::graph::{resolve_ownerless, Host, View};
use super::meta::{
    box_sample, ellipsoid, fast_atan2, rotate, sample, sample_color, split, torus, transform_point,
    velocity_frame, Child, Frame, Walk,
};
use super::surface::{
    place_on_ground, report_groundless, supported_contact, supported_ground, world_point, Substep,
    Surfaces,
};

/// Detailed motion integrates in steps of at most a hundredth of a second.
const STEP: f32 = 0.01;
/// The heading of a model particle that has not been drawn yet.
pub(super) const NO_HEADING: f32 = -999.;

const BURST: u32 = 1 << 0;
const MAINTAIN: u32 = 1 << 1;
const HOLD_LAST_CYCLE: u32 = 1 << 2;
const STRETCH: u32 = 1 << 3;
const ELLIPSOID_VOLUME: u32 = 1 << 4;
const EMIT_BY_SCALE: u32 = 1 << 8;
const EMIT_BY_AREA: u32 = 1 << 9;
const EMIT_BY_VOLUME: u32 = 1 << 10;
const SIZE_BY_SCALE: u32 = 1 << 11;
const SURFACES: u32 = 1 << 12;
const EMITTER_WALK: u32 = 1 << 19;
const RANDOM_WALK_START: u32 = 1 << 20;
const ATTRACTOR: u32 = 1 << 23;
const ATTRACTOR_ORIGIN: u32 = 1 << 24;
const LIVE_SIZE: u32 = 1 << 25;
const KILL_ON_CYCLE: u32 = 1 << 27;
const CLAMP_TO_CYCLE: u32 = 1 << 28;
const RADIAL_SCREW: u32 = 1 << 29;
const PATH_BIRTH: u32 = 1 << 31;
const SUPPORTED: u32 = BURST
    | MAINTAIN
    | HOLD_LAST_CYCLE
    | STRETCH
    | ELLIPSOID_VOLUME
    | EMIT_BY_SCALE
    | EMIT_BY_AREA
    | EMIT_BY_VOLUME
    | SIZE_BY_SCALE
    | SURFACES
    | EMITTER_WALK
    | RANDOM_WALK_START
    | MODEL_PARTICLES
    | ATTRACTOR
    | ATTRACTOR_ORIGIN
    | LIVE_SIZE
    | KILL_ON_CYCLE
    | CLAMP_TO_CYCLE
    | RADIAL_SCREW
    | PATH_BIRTH;

/// Placement flags chain emitters. Retired particles pass to the next
/// emitter and the second flag ends the chain.
pub(super) const LINK: u32 = 1 << 1;
pub(super) const LINK_END: u32 = 1 << 2;
/// Placement bits this runtime accepts. Bit 3 is authored on many emitters
/// and has no effect on the emitter itself.
const PLACEMENT_FLAGS: u32 = LINK | LINK_END | (1 << 3) | (1 << 4) | (1 << 5);

/// Rejects authored features that this runtime does not reproduce.
pub(super) fn validate(e: &ParticleRecord, placement: &ComponentPlacement) -> Result<()> {
    ensure!(
        e.flags & !SUPPORTED == 0,
        "unsupported particle emitter flags {:#x}",
        e.flags & !SUPPORTED
    );
    ensure!(
        e.physics_type <= 2,
        "unsupported particle physics {}",
        e.physics_type
    );
    ensure!(
        e.physics_type == 2 || e.flags & PATH_BIRTH == 0,
        "particle path births without path motion"
    );
    ensure!(
        e.physics_type != 2 || e.flags & PATH_BIRTH != 0 || !e.path.is_empty(),
        "particle path motion without a path"
    );
    ensure!(
        e.gravity == 0. && e.wind == 0.,
        "unsupported particle world gravity or wind"
    );
    ensure!(
        !e.rate.is_empty() && e.rate_period > 0. && e.rate_period.is_finite(),
        "invalid particle rate"
    );
    // A drawn life below zero ends on the first step.
    let [short, long] = e.lifetime;
    ensure!(
        short.is_finite() && long.is_finite() && long >= short.max(0.),
        "invalid particle lifetime"
    );
    ensure!(
        e.texture_tiles
            .iter()
            .all(|&v| v == 0 || v.is_power_of_two()),
        "unsupported particle texture tiling"
    );
    ensure!(
        e.flags & EMITTER_WALK == 0 || e.random_walk.time[1] > 0.,
        "particle random walk without a period"
    );
    let env = &e.environment;
    ensure!(
        env.loop_box_color.is_empty()
            && env.loop_box_alpha.is_empty()
            && env.force_map == u64::MAX
            && env.emit_rate_map == u64::MAX
            && env.emit_color_map == u64::MAX,
        "unsupported particle loop box or terrain maps"
    );
    if e.flags & SURFACES != 0 {
        for surface in &env.surfaces {
            ensure!(
                (supported_contact(surface) || supported_ground(surface))
                    && surface.hit_effect.is_empty(),
                "unsupported particle surface {:#x}",
                surface.id
            );
        }
    }
    ensure!(
        placement.flags & !PLACEMENT_FLAGS == 0
            && placement.app_flags_mask == 0
            && placement.emit_scale[0] == placement.emit_scale[1]
            && placement.size_scale[0] == placement.size_scale[1]
            && placement.alpha_scale[0] == placement.alpha_scale[1],
        "unsupported particle placement modifiers"
    );
    Ok(())
}

/// One live particle in the effect's Swarm basis.
pub(super) struct Particle {
    age: f32,
    lifetime: f32,
    frame: u8,
    position: [f32; 3],
    velocity: [f32; 3],
    size: f32,
    aspect: f32,
    rotation: f32,
    alpha: f32,
    color: [f32; 3],
    /// Added to the authored model rotation axis.
    axis: [f32; 3],
    /// Smoothed heading of a model particle, in turns.
    heading: f32,
}

pub(super) struct Emitter {
    effect: Arc<ParticleEffect>,
    index: usize,
    controls: super::parameters::Controls,
    pending_state: Option<usize>,
    /// One-shot per-particle writes are consumed when the frame and RNG are available.
    edits: Vec<(i32, Box<[f32]>)>,
    path: Option<Vec<PathPoint>>,
    /// The placement's emit, size and alpha multipliers.
    scales: [f32; 3],
    active: bool,
    stopping: bool,
    phase: f64,
    cycle: u32,
    credit: f32,
    delay: f32,
    /// Emission time, which also drives wiggles.
    clock: f64,
    /// The component origin at the previous update.
    previous: Option<[f32; 3]>,
    particles: Vec<Particle>,
    batch_id: i32,
    walk: Walk,
    /// The frame of the last update, used to draw.
    frame: Option<Frame>,
    /// Registration is stable for the lifetime of this emitter.
    surfaces: Option<Surfaces>,
    /// The death visual of each authored surface, resolved up front.
    surface_deaths: Vec<Option<Arc<LoadedParticleEffect>>>,
    /// Contact position and authored surface for particles killed this update.
    struck: Vec<([f32; 3], usize)>,
    /// Death visuals started at struck particles, which TS3W leaves to run
    /// on their own.
    lingering: Vec<Child>,
    // Per-update state.
    emit: f32,
    birth_size: f32,
    draw_size: f32,
    alpha: f32,
    force: [f32; 3],
    attractor: [f32; 3],
    attractor_weight: f32,
    /// Particles handed to the linked emitter since the graph last looked.
    pub(super) handoff: Vec<Particle>,
    /// A hard start waits for its first update.
    preroll: bool,
    /// Set when the linked emitter must wind down too.
    pub(super) release_link: bool,
    linked: bool,
    /// Whether it only continues the particles of another emitter.
    pub(super) receiver: bool,
}

/// When the last particle of the row is dead at the latest, or `None` if only
/// a stop ends it.
pub(super) fn lifespan(e: &ParticleRecord) -> Option<f32> {
    let endless = e.flags & (MAINTAIN | CLAMP_TO_CYCLE) != 0
        || e.flags & (BURST | HOLD_LAST_CYCLE) == HOLD_LAST_CYCLE;
    if endless {
        return None;
    }
    let cycles = [e.rate_period, f32::from(e.rate_cycles)];
    let burst = e.flags & BURST != 0;
    emission_span(cycles, burst, e.emit_delay, e.emit_retrigger, e.lifetime)
}

/// The latest death of a component with `cycles` (their period and number). A
/// burst fires as its cycle begins and stops with the last one.
pub(super) fn emission_span(
    [period, cycles]: [f32; 2],
    burst: bool,
    delay: [f32; 2],
    retrigger: [f32; 2],
    lifetime: [f32; 2],
) -> Option<f32> {
    let pause = if retrigger[0] >= 0. { retrigger[1] } else { 0. };
    let first = if delay[0] >= 0. { delay[1] } else { pause };
    let periods = if burst { cycles - 1. } else { cycles };
    (cycles > 0.).then(|| first + periods * period + (cycles - 1.) * pause + lifetime[1])
}

impl Emitter {
    pub(super) fn new(
        effect: Arc<ParticleEffect>,
        index: usize,
        placement: &ComponentPlacement,
        host: &mut dyn Host,
    ) -> Result<Self> {
        let e = effect
            .emitters
            .get(index)
            .ok_or_else(|| anyhow::anyhow!("invalid particle emitter reference"))?;
        validate(e, placement)?;
        let surface_deaths = e
            .environment
            .surfaces
            .iter()
            .map(|surface| resolve_ownerless(host, &surface.death_effect))
            .collect::<Result<_>>()?;
        Ok(Self {
            scales: [
                placement.emit_scale[0],
                placement.size_scale[0],
                placement.alpha_scale[0],
            ],
            effect,
            index,
            controls: Default::default(),
            pending_state: None,
            edits: Vec::new(),
            path: None,
            active: false,
            stopping: false,
            phase: 0.,
            cycle: 0,
            credit: 0.,
            delay: 0.,
            clock: 0.,
            previous: None,
            particles: Vec::new(),
            batch_id: -1,
            walk: Walk::default(),
            frame: None,
            surfaces: None,
            surface_deaths,
            struck: Vec::new(),
            lingering: Vec::new(),
            emit: 1.,
            birth_size: 1.,
            draw_size: 1.,
            alpha: 1.,
            force: [0.; 3],
            attractor: [0.; 3],
            attractor_weight: 0.,
            handoff: Vec::new(),
            preroll: false,
            release_link: false,
            linked: false,
            receiver: false,
        })
    }

    /// Hands this emitter's finished particles to the next one in its chain.
    pub(super) fn set_linked(&mut self, linked: bool) {
        self.linked = linked;
    }

    fn desc(&self) -> &ParticleRecord {
        &self.effect.emitters[self.index]
    }

    pub(super) fn floats(&mut self, id: i32, values: &[f32]) {
        let set = self.desc().override_set;
        if matches!(id, 7 | 14) && values.len() >= 3 {
            self.edits.retain(|(kind, _)| *kind != id);
            self.edits.push((id, values.into()));
        } else {
            self.controls.floats(id, values, set);
        }
    }

    pub(super) fn integers(&mut self, id: i32, values: &[i32]) {
        if let (6, [batch, ..]) = (id, values) {
            self.batch_id = *batch;
            return;
        }
        let set = self.desc().override_set;
        self.controls.integers(id, values, set);
    }

    pub(super) fn set_state(&mut self, index: usize) {
        self.pending_state = Some(index);
    }

    fn apply_edits(&mut self, frame: &Frame, view: View, rng: &mut ParticleRandom) -> Result<()> {
        for (id, values) in std::mem::take(&mut self.edits) {
            if id == 14 && self.desc().flags & PATH_BIRTH != 0 {
                self.path = Some(super::parameters::path(
                    &values,
                    frame,
                    self.desc().emit_speed[0],
                ));
                continue;
            }
            let count = values.len() / 3;
            // New particles join the tail. Shrinking a parameter block removes
            // the oldest entries through the ordinary linked-emitter path.
            if let Some(excess) = self.particles.len().checked_sub(count).filter(|n| *n != 0) {
                let kept = self.particles.split_off(excess);
                for particle in std::mem::replace(&mut self.particles, kept) {
                    self.retire(particle);
                }
            }
            while self.particles.len() < count {
                self.particles.push(self.spawn(frame, view, rng)?);
            }
            for (p, xyz) in self.particles.iter_mut().zip(values.chunks_exact(3)) {
                if id == 7 {
                    p.color.copy_from_slice(xyz);
                } else {
                    p.position.copy_from_slice(xyz);
                }
            }
        }
        Ok(())
    }

    /// Script starts pass a zero argument, resetting the cycle and choosing the initial delay.
    pub(super) fn start(&mut self, rng: &mut ParticleRandom) {
        let effect = self.effect.clone();
        let e = &effect.emitters[self.index];
        self.stopping = false;
        self.active = true;
        self.preroll = false;
        self.phase = 0.;
        self.cycle = 0;
        self.clock = 0.;
        self.credit = 0.;
        self.previous = None;
        self.force = e.directional_force;
        if e.flags & EMITTER_WALK != 0 {
            let direction = box_sample(e.emit_direction[0], e.emit_direction[1], rng);
            let scheduled = e.flags & RANDOM_WALK_START != 0;
            self.walk = Walk::new(&e.random_walk, direction, scheduled, rng);
        }
        self.delay = if e.emit_delay[0] >= 0. {
            rng.uniform(e.emit_delay)
        } else if e.emit_retrigger[0] >= 0. {
            rng.uniform(e.emit_retrigger)
        } else {
            0.
        };
    }

    /// A hard start adds the authored preroll to the first update. An emitter
    /// that would be over after its last cycle does not start.
    pub(super) fn start_hard(&mut self, rng: &mut ParticleRandom) {
        let e = self.desc();
        if e.rate_cycles > 0 && e.flags & (HOLD_LAST_CYCLE | CLAMP_TO_CYCLE) == 0 {
            return;
        }
        self.start(rng);
        self.preroll = true;
    }

    /// A soft stop lets existing particles finish. A hard stop retires them immediately.
    pub(super) fn stop(&mut self, hard: bool) {
        if self.active {
            if self.particles.is_empty() {
                self.release_link = self.linked;
            }
            self.stopping = !hard;
        }
        if hard {
            self.active = false;
            self.kill_all();
        }
    }

    /// A hard stop also ends the death visuals this emitter started.
    pub(super) fn stop_lingering(&mut self, mixer: &mut ObjectSounds) {
        for mut child in self.lingering.drain(..) {
            child.graph.stop(true, mixer);
        }
    }

    /// Whether particles or death visuals it started are still live.
    pub(super) fn is_active(&self) -> bool {
        self.active || !self.lingering.is_empty()
    }

    #[cfg(test)]
    pub(super) fn len(&self) -> usize {
        self.particles.len()
    }

    /// Particles received from a linked emitter restart at zero age with a new lifetime.
    pub(super) fn receive(&mut self, particles: Vec<Particle>, rng: &mut ParticleRandom) {
        for mut particle in particles {
            particle.age = 0.;
            particle.lifetime = rng.uniform(self.desc().lifetime) * self.controls.life;
            if !self.active {
                self.start(rng);
            }
            self.particles.push(particle);
        }
    }

    /// Advances the emitter and its surface-hit visuals, including those still winding down.
    pub(super) fn advance(
        &mut self,
        dt: f32,
        frame: &Frame,
        view: View,
        rng: &mut ParticleRandom,
        mixer: &mut ObjectSounds,
        host: &mut dyn Host,
    ) -> Result<()> {
        if let Some(index) = self.pending_state.take().filter(|&i| i != self.index) {
            let row = self
                .effect
                .emitters
                .get(index)
                .ok_or_else(|| anyhow::anyhow!("invalid Swarm particle state"))?;
            self.surface_deaths = row
                .environment
                .surfaces
                .iter()
                .map(|s| resolve_ownerless(host, &s.death_effect))
                .collect::<Result<_>>()?;
            self.surfaces = None;
            self.index = index;
            self.path = None;
        }
        let row = &self.effect.emitters[self.index];
        let frame = &self.controls.motion_frame(
            *frame,
            row.directional_force,
            row.lifetime,
            row.emit_speed,
        );
        self.frame = Some(*frame);
        if self.active {
            self.update(dt, frame, view, rng, host)?;
        }
        for (position, surface) in std::mem::take(&mut self.struck) {
            if let Some(source) = &self.surface_deaths[surface] {
                self.lingering.push(Child::at_death(
                    source.clone(),
                    frame.pose,
                    position,
                    rng,
                    mixer,
                    host,
                )?);
            }
        }
        for child in &mut self.lingering {
            child.advance(dt, view, rng, mixer, host)?;
        }
        self.lingering.retain(|child| child.graph.is_live());
        Ok(())
    }

    fn update(
        &mut self,
        mut dt: f32,
        frame: &Frame,
        view: View,
        rng: &mut ParticleRandom,
        host: &mut dyn Host,
    ) -> Result<()> {
        let effect = self.effect.clone();
        let e = &effect.emitters[self.index];
        if std::mem::take(&mut self.preroll) {
            if e.flags & CLAMP_TO_CYCLE != 0 {
                self.phase = 1.;
            } else {
                dt += e.preroll;
            }
        }
        if e.flags & CLAMP_TO_CYCLE != 0 && !self.stopping {
            let left = ((1. - self.phase) * f64::from(e.rate_period)) as f32 - 0.01;
            dt = if left <= 0. { 0. } else { dt.min(left) };
        }
        let origin = frame.local.map(|row| row[3]);
        let previous = match self.previous {
            Some(p) if distance_squared(p, origin) <= 1. => p,
            _ => origin,
        };
        let (_, scale) = split(&frame.local);
        let [lod_emit, lod_size, lod_alpha] = frame.lod;
        self.emit = self.scales[0] * lod_emit * self.controls.emit;
        let size = self.scales[1] * lod_size * self.controls.size;
        self.alpha = self.scales[2] * lod_alpha * self.controls.alpha;
        (self.birth_size, self.draw_size) = if e.flags & LIVE_SIZE != 0 {
            (1., size)
        } else {
            (size, 1.)
        };
        if e.flags & SIZE_BY_SCALE != 0 {
            self.birth_size *= scale;
        }
        if e.flags & ATTRACTOR_ORIGIN != 0 {
            self.attractor = transform_point(&frame.local, e.attractor_origin);
            self.attractor_weight = 1.;
        } else {
            if let Some(location) = self.controls.attractor {
                self.attractor = location;
            }
            if let Some(weight) = self.controls.weight {
                self.attractor_weight = weight;
            }
        }
        self.clock += f64::from(dt);
        // World gravity and wind are zero in every accepted row.
        self.force = e.directional_force;
        if e.flags & EMITTER_WALK != 0 {
            self.walk.apply(&mut self.force);
        }
        if let Some(surfaces) = &mut self.surfaces {
            surfaces.follow(frame);
        } else if e.flags & SURFACES != 0 {
            self.surfaces = Some(Surfaces::resolve(frame, &e.environment.surfaces, host)?);
        }
        self.apply_edits(frame, view, rng)?;
        let mut index = self.particles.len();
        while index > 0 {
            index -= 1;
            if !self.step(index, dt, frame, rng, host)? {
                let particle = self.particles.remove(index);
                self.retire(particle);
            }
        }
        if !self.stopping && !self.receiver {
            self.emit_for(dt, [previous, origin], frame, view, rng, host)?;
        }
        if self.particles.is_empty() && self.stopping {
            self.active = false;
            self.release_link = self.linked;
        }
        if e.flags & EMITTER_WALK != 0 {
            self.walk.timer -= dt;
            while self.walk.timer < 0. {
                self.walk.reroll(&e.random_walk, rng);
            }
        }
        if e.flags & MODEL_PARTICLES != 0 && e.extra_float > 0. && (2..=4).contains(&e.align_mode) {
            for particle in &mut self.particles {
                let h = frame_heading(&velocity_frame(e.align_mode, particle.velocity));
                particle.heading = smoothed_heading(h, particle.heading, e.extra_float);
            }
        }
        self.previous = Some(origin);
        Ok(())
    }

    /// Applies the initial delay, then emits in continuous, burst or maintain mode.
    fn emit_for(
        &mut self,
        dt: f32,
        way: [[f32; 3]; 2],
        frame: &Frame,
        view: View,
        rng: &mut ParticleRandom,
        host: &dyn Host,
    ) -> Result<()> {
        let flags = self.desc().flags;
        let preroll = self.desc().preroll;
        let mut time = dt;
        if self.delay > 0. {
            self.delay -= dt;
            if self.delay > 0. {
                return Ok(());
            }
            time = -self.delay;
        }
        if preroll > 0.01 && time > preroll - 0.01 {
            time = preroll - 0.01;
        }
        if flags & MAINTAIN != 0 {
            self.maintain(time, frame, view, rng, host)
        } else if flags & BURST != 0 {
            self.burst(time, frame, view, rng, host)
        } else {
            self.continuous(time, way, frame, view, rng, host)
        }
    }

    /// One particle step by its physics; `false` once it has died.
    fn step(
        &mut self,
        index: usize,
        dt: f32,
        frame: &Frame,
        rng: &mut ParticleRandom,
        host: &dyn Host,
    ) -> Result<bool> {
        let effect = self.effect.clone();
        let e = &effect.emitters[self.index];
        let force = self.force;
        let (attractor, weight) = (self.attractor, self.attractor_weight);
        let particle = &mut self.particles[index];
        let motion = Motion {
            force,
            attractor,
            weight,
            surfaces: self.surfaces.as_ref(),
            rng,
            size: self.draw_size,
            struck: &mut self.struck,
            host,
        };
        match e.physics_type {
            2 => Ok(path_step(
                e,
                self.path.as_deref().unwrap_or(&e.path),
                particle,
                dt,
                &frame.local,
            )),
            1 => detailed(e, particle, dt, motion, frame),
            _ if e.drag * dt > 0.05 => detailed(e, particle, dt, motion, frame),
            _ => {
                // One trapezoidal step uses the average of the old and new velocity.
                particle.age += dt;
                if particle.age >= particle.lifetime {
                    return Ok(false);
                }
                let damping = 1. - e.drag * dt;
                for axis in 0..3 {
                    let before = particle.velocity[axis];
                    let after = (before + force[axis] * dt) * damping;
                    particle.velocity[axis] = after;
                    particle.position[axis] += (after + before) * 0.5 * dt;
                }
                Ok(true)
            }
        }
    }

    /// A linked emitter receives this particle on expiry or when the current
    /// emitter retires all particles at each cycle boundary.
    fn retire(&mut self, particle: Particle) {
        if self.linked
            && (particle.age >= particle.lifetime || self.desc().flags & KILL_ON_CYCLE != 0)
        {
            self.handoff.push(particle);
            if self.particles.is_empty() && self.stopping {
                self.release_link = true;
            }
        }
    }

    /// Retires every live particle through the usual linked-emitter handoff.
    fn kill_all(&mut self) {
        for particle in std::mem::take(&mut self.particles) {
            self.retire(particle);
        }
    }

    fn emission_scale(&self, frame: &Frame) -> f32 {
        let flags = self.desc().flags;
        let (_, scale) = split(&frame.local);
        let mut s = self.emit;
        if flags & EMIT_BY_SCALE != 0 {
            s *= scale;
        }
        if flags & EMIT_BY_AREA != 0 {
            s *= scale * scale;
        }
        if flags & EMIT_BY_VOLUME != 0 {
            s *= scale * scale * scale;
        }
        s
    }

    /// Creates a particle, advances it by its age and keeps it if it lives.
    fn birth(
        &mut self,
        age: f32,
        shift: [f32; 3],
        frame: &Frame,
        view: View,
        rng: &mut ParticleRandom,
        host: &dyn Host,
    ) -> Result<()> {
        let mut particle = self.spawn(frame, view, rng)?;
        for (p, s) in particle.position.iter_mut().zip(shift) {
            *p -= s;
        }
        let e = self.desc();
        if e.flags & SURFACES != 0 {
            let surfaces = &e.environment.surfaces;
            let water = self.surfaces.as_ref().and_then(Surfaces::water);
            let position = &mut particle.position;
            if let Err(error) = place_on_ground(surfaces, water, frame, position, host) {
                report_groundless(&error);
                return Ok(());
            }
        }
        self.particles.push(particle);
        let index = self.particles.len() - 1;
        if !self.step(index, age, frame, rng, host)? {
            let particle = self.particles.remove(index);
            self.retire(particle);
        }
        Ok(())
    }

    /// Distributes births over the emission cycle according to the rate curve.
    fn continuous(
        &mut self,
        mut remaining: f32,
        [previous, origin]: [[f32; 3]; 2],
        frame: &Frame,
        view: View,
        rng: &mut ParticleRandom,
        host: &dyn Host,
    ) -> Result<()> {
        let effect = self.effect.clone();
        let e = &effect.emitters[self.index];
        let dt = remaining;
        let moved: [f32; 3] = std::array::from_fn(|i| origin[i] - previous[i]);
        let mut scale = self.emission_scale(frame);
        if e.rate_speed_scale > 0. && dt > 0. {
            scale *= 1. + distance_squared(origin, previous).sqrt() / dt * e.rate_speed_scale;
        }
        let period = f64::from(e.rate_period);
        let cycles = u32::from(e.rate_cycles);
        while remaining > 0. {
            let mut step = remaining.min(STEP);
            self.phase += f64::from(step) / period;
            let mut retrigger = false;
            if self.phase > f64::from(self.cycle) + 1. {
                self.cycle += 1;
                if e.flags & KILL_ON_CYCLE != 0 {
                    self.kill_all();
                }
                if cycles > 0 && self.cycle == cycles {
                    if e.flags & HOLD_LAST_CYCLE != 0 {
                        self.cycle = cycles - 1;
                        self.phase = f64::from(cycles as f32 - 1e-6);
                    } else {
                        if e.flags & CLAMP_TO_CYCLE == 0 {
                            self.stop(false);
                        }
                        return Ok(());
                    }
                } else if e.emit_retrigger[0] >= 0. {
                    retrigger = true;
                    step -= ((self.phase - f64::from(self.cycle)) * period) as f32;
                    self.phase = f64::from(self.cycle);
                }
            }
            let t = (self.phase - f64::from(self.cycle)) as f32;
            self.credit += sample(&e.rate, t, 0.) * step * scale;
            let count = self.credit.floor();
            self.credit -= count;
            let count = count as u32;
            if count > 0 {
                let spacing = step / count as f32;
                let mut age = remaining;
                for _ in 0..count {
                    // Births made during a move start where the component was.
                    let shift = if dt > 0. {
                        moved.map(|v| v * age / dt)
                    } else {
                        [0.; 3]
                    };
                    self.birth(age, shift, frame, view, rng, host)?;
                    age -= spacing;
                }
            }
            remaining -= step;
            if retrigger {
                remaining -= rng.uniform(e.emit_retrigger);
                if remaining < 0. {
                    self.delay = -remaining;
                    return Ok(());
                }
            }
        }
        Ok(())
    }

    /// Emits one burst per cycle boundary.
    fn burst(
        &mut self,
        dt: f32,
        frame: &Frame,
        view: View,
        rng: &mut ParticleRandom,
        host: &dyn Host,
    ) -> Result<()> {
        let effect = self.effect.clone();
        let e = &effect.emitters[self.index];
        let period = f64::from(e.rate_period);
        let cycles = u32::from(e.rate_cycles);
        self.phase += f64::from(dt) / period;
        if f64::from(self.cycle) > self.phase {
            return Ok(());
        }
        let count = (e.rate[0] * self.emit).ceil().max(0.) as u32;
        while self.phase >= f64::from(self.cycle) {
            if e.flags & KILL_ON_CYCLE != 0 {
                self.kill_all();
            }
            let age = ((self.phase - f64::from(self.cycle)) * period) as f32;
            if e.lifetime[1] * self.controls.life > age {
                for _ in 0..count {
                    self.birth(age, [0.; 3], frame, view, rng, host)?;
                }
            }
            self.cycle += 1;
            if cycles > 0 && self.cycle >= cycles {
                if e.flags & CLAMP_TO_CYCLE == 0 {
                    self.stop(false);
                }
                return Ok(());
            }
            if e.emit_retrigger[0] >= 0. {
                self.phase -= f64::from(rng.uniform(e.emit_retrigger)) / period;
                if self.phase < f64::from(self.cycle) {
                    self.delay = ((f64::from(self.cycle) - self.phase) * period) as f32;
                    self.phase = f64::from(self.cycle);
                    return Ok(());
                }
            }
        }
        Ok(())
    }

    /// Brings the live particle count up to the authored target.
    fn maintain(
        &mut self,
        dt: f32,
        frame: &Frame,
        view: View,
        rng: &mut ParticleRandom,
        host: &dyn Host,
    ) -> Result<()> {
        let (period, rate) = (self.desc().rate_period, self.desc().rate[0]);
        self.phase += f64::from(dt) / f64::from(period);
        if f64::from(self.cycle) > self.phase {
            return Ok(());
        }
        let wanted = (rate * self.emit).ceil() as i64 - self.particles.len() as i64;
        for _ in 0..wanted.max(0) {
            self.birth(dt, [0.; 3], frame, view, rng, host)?;
        }
        Ok(())
    }

    /// Samples the initial state of a newly emitted particle.
    fn spawn(&self, frame: &Frame, view: View, rng: &mut ParticleRandom) -> Result<Particle> {
        let e = self.desc();
        let lifetime = rng.uniform(e.lifetime) * self.controls.life;
        let mut frame_index = self.controls.first_frame.unwrap_or(e.first_frame);
        if e.frame_random > 0 {
            let pick = (rng.unit() * f64::from(e.frame_random)) as u32;
            let step = if e.frame_count > 0 {
                u32::from(e.frame_count)
            } else {
                1
            };
            frame_index = frame_index.wrapping_add((pick * step) as u8);
        }
        let mut particle = Particle {
            age: 0.,
            lifetime,
            frame: frame_index,
            position: [0.; 3],
            velocity: [0.; 3],
            size: 1.,
            aspect: 1.,
            rotation: 1.,
            alpha: 1.,
            color: [1.; 3],
            axis: [0.; 3],
            heading: NO_HEADING,
        };
        let on_path = e.flags & PATH_BIRTH != 0
            && path_birth(self.path.as_deref().unwrap_or(&e.path), &mut particle);
        let mut speed = 0.;
        if !on_path {
            let [lo, hi] = e.emit_volume;
            particle.position = if e.emit_torus_width >= 0. {
                torus(lo, hi, e.emit_torus_width, rng)
            } else if e.flags & ELLIPSOID_VOLUME != 0 {
                ellipsoid(lo, hi, rng)
            } else {
                box_sample(lo, hi, rng)
            };
            let direction = box_sample(e.emit_direction[0], e.emit_direction[1], rng);
            speed = rng.uniform(e.emit_speed) * self.controls.speed;
            let squared = direction.iter().map(|v| v * v).sum::<f32>();
            particle.velocity = if squared > 0. {
                direction.map(|v| v * (speed / squared.sqrt()))
            } else {
                direction
            };
            if e.radial_force != 0. {
                let offset: [f32; 3] =
                    std::array::from_fn(|i| particle.position[i] - e.radial_force_location[i]);
                let squared = offset.iter().map(|v| v * v).sum::<f32>();
                if squared > 0. {
                    let scale = e.radial_force / squared.sqrt();
                    for axis in 0..3 {
                        particle.velocity[axis] += offset[axis] * scale;
                    }
                }
            }
        }
        let vary = |v: f32, rng: &mut ParticleRandom| rng.uniform([1. - v, 1. + v]);
        particle.size = vary(e.size_variation, rng) * self.birth_size;
        particle.aspect = vary(e.aspect_variation, rng);
        particle.alpha = vary(e.alpha_variation, rng);
        particle.color = [
            vary(e.color_variation[0], rng),
            vary(e.color_variation[1], rng),
            vary(e.color_variation[2], rng),
        ];
        if e.rotation_variation > 0. {
            particle.rotation = rng.uniform([-e.rotation_variation, e.rotation_variation]);
        }
        particle.axis = e.extra_vector.map(|x| rng.uniform([-x, x]));
        let (rotation, _) = split(&frame.local);
        particle.position = transform_point(&frame.local, particle.position);
        particle.velocity = rotate(&rotation, particle.velocity);
        if e.flags & STRETCH != 0 && !on_path && e.velocity_stretch != 0. && speed != 0. {
            // A stretched sprite starts half its projected length
            // ahead, measured against the camera direction.
            let v = world_vector(frame, particle.velocity);
            let depth = v.iter().zip(view.forward).map(|(a, b)| a * b).sum::<f32>();
            let projected = (v.iter().map(|x| x * x).sum::<f32>() - depth * depth)
                .max(0.)
                .sqrt();
            let first = e.size.first().copied().unwrap_or(1.);
            let offset = 0.5 * projected / e.velocity_stretch * first / speed;
            for axis in 0..3 {
                particle.position[axis] += particle.velocity[axis] * offset;
            }
        }
        Ok(particle)
    }

    /// Visits every live particle as a sprite or a model instance.
    pub(super) fn visit<'a>(
        &'a self,
        source: &'a Arc<LoadedParticleEffect>,
        tint: [f32; 4],
        visit: &mut dyn FnMut(&'a Arc<LoadedParticleEffect>, ParticleDrawable<'a>),
    ) {
        for child in &self.lingering {
            child.graph.visit(tint, visit);
        }
        let Some(frame) = self.frame else {
            return;
        };
        let e = &self.effect.emitters[self.index];
        let model = e.flags & MODEL_PARTICLES != 0;
        let texture = if model {
            particle_model(self.controls.model.unwrap_or(e.draw.primary))
        } else {
            source
                .textures
                .get(&e.draw.primary)
                .map_or(dds(e.draw.primary), |t| t.key)
        };
        let axes = emitter_axes(e, &frame);
        let origin = frame.local.map(|row| row[3]);
        let Some(center) = super::graph::bounds_center(self.particles.iter().map(|p| p.position))
        else {
            return;
        };
        let sort_center = world_point(&frame.pose, center);
        let (_, zoom) = split(&frame.pose);
        for particle in &self.particles {
            let t = particle.age / particle.lifetime;
            let size = sample(&e.size, t, 1.) * particle.size * self.draw_size;
            let color = sample_color(&e.color, t);
            let alpha = sample(&e.alpha, t, 1.) * particle.alpha * self.alpha;
            let rgba = [
                color[0] * particle.color[0] * tint[0] * self.controls.color[0],
                color[1] * particle.color[1] * tint[1] * self.controls.color[1],
                color[2] * particle.color[2] * tint[2] * self.controls.color[2],
                (alpha * tint[3]).clamp(0., 1.),
            ];
            let turns = e.rotation_offset + particle.rotation * sample(&e.rotation, t, 0.);
            let velocity = world_vector(&frame, particle.velocity);
            let (position, world) = if model {
                let world = model_pose(e, particle, turns, size, &frame);
                (world.map(|row| row[3]), Some(world))
            } else {
                let local = displaced(e, particle.position, origin, self.clock);
                (world_point(&frame.pose, local), None)
            };
            let aspect = sample(&e.aspect, t, 1.) * particle.aspect;
            visit(
                source,
                ParticleDrawable {
                    decal: false,
                    batch_id: self.batch_id,
                    override_set: Some(e.override_set),
                    sort_center,
                    position,
                    rgba,
                    size: [size.max(0.) * zoom, size.max(0.) * zoom * aspect],
                    rotation: turns * std::f32::consts::TAU,
                    uv: frame_uv(e, particle),
                    velocity,
                    velocity_stretch: e.velocity_stretch,
                    emitter_axes: axes,
                    align_mode: e.align_mode,
                    texture,
                    model: world,
                    ribbon: None,
                    draw: &e.draw,
                },
            );
        }
    }
}

pub(super) fn dds(instance: u64) -> Tgi {
    Tgi {
        type_id: types::DDS,
        group: 0,
        instance,
    }
}

fn distance_squared(a: [f32; 3], b: [f32; 3]) -> f32 {
    (0..3).map(|i| (a[i] - b[i]) * (a[i] - b[i])).sum()
}

/// The forces and surfaces of one detailed update.
struct Motion<'a> {
    force: [f32; 3],
    attractor: [f32; 3],
    weight: f32,
    surfaces: Option<&'a Surfaces>,
    rng: &'a mut ParticleRandom,
    /// The emitter's draw size multiplier, which scales collision radii.
    size: f32,
    struck: &'a mut Vec<([f32; 3], usize)>,
    host: &'a dyn Host,
}

/// A placed quad shared by particle and metaparticle emitters.
pub(super) struct Plane {
    normal: [f32; 3],
    offset: f32,
    corners: [[f32; 3]; 4],
    axis: usize,
    /// The authored radius times the scale of the frame (`+0x110`).
    radius: f32,
}

impl Plane {
    /// The quad spans a corner and two edges; the normal is the edges' cross
    /// product. Both go through the component placement, as particles are
    /// born.
    pub(super) fn new(surface: &oh_formats::swarm::Surface, frame: &Frame) -> Self {
        let local = &frame.local;
        let [p, u, v] = [surface.points[0], surface.points[1], surface.points[2]];
        let corner = |a: f32, b: f32| -> [f32; 3] {
            transform_point(local, std::array::from_fn(|i| p[i] + u[i] * a + v[i] * b))
        };
        let cross = [
            u[1] * v[2] - u[2] * v[1],
            u[2] * v[0] - u[0] * v[2],
            u[0] * v[1] - u[1] * v[0],
        ];
        let length = (cross.iter().map(|x| x * x).sum::<f32>() + 1e-8).sqrt();
        let (rotation, _) = split(local);
        let normal = rotate(&rotation, cross.map(|x| x / length));
        let corners = [
            corner(0., 0.),
            corner(1., 0.),
            corner(1., 1.),
            corner(0., 1.),
        ];
        let offset = -dot(normal, corners[0]);
        let [x, y, z] = normal.map(f32::abs);
        let axis = if x > y {
            if x > z {
                0
            } else {
                2
            }
        } else if y > z {
            1
        } else {
            2
        };
        Self {
            normal,
            offset,
            corners,
            axis,
            radius: surface.collision_radius * split(&frame.pose).1,
        }
    }

    /// Finds where a sphere of `radius` moving from `from` to `to` touches the
    /// quad against its normal. A sphere that already overlaps the plane from
    /// the front is pushed back to touching it.
    fn hit(&self, from: [f32; 3], to: [f32; 3], radius: f32) -> Option<[f32; 3]> {
        let delta: [f32; 3] = std::array::from_fn(|i| to[i] - from[i]);
        let approach = dot(self.normal, delta);
        if approach >= -1e-5 {
            return None;
        }
        let gap = -(dot(self.normal, from) + self.offset);
        let inverse = 1. / approach;
        let t = (gap + radius) * inverse;
        if t > 1. || (t < 0. && inverse * gap < 0.) {
            return None;
        }
        let point: [f32; 3] = std::array::from_fn(|i| from[i] + delta[i] * t);
        // Drop the dominant normal axis and count crossings along the first
        // remaining axis from the projected contact point.
        let touch: [f32; 3] = std::array::from_fn(|i| point[i] - self.normal[i] * radius);
        let flat = self.corners.map(|c| {
            let mut kept = (0..3).filter(|&i| i != self.axis).map(|i| c[i] - touch[i]);
            [kept.next().unwrap_or(0.), kept.next().unwrap_or(0.)]
        });
        let mut crossings = 0;
        for k in 0..4 {
            let ([u0, v0], [u1, v1]) = (flat[k], flat[(k + 1) % 4]);
            if v0 * v1 >= 0. {
                continue;
            }
            let right = (u0 >= 0. && u1 >= 0.)
                || ((v1 - v0).abs() > 1e-6 && u0 - (u1 - u0) / (v1 - v0) * v0 >= 0.);
            crossings += usize::from(right);
        }
        (crossings % 2 == 1).then_some(point)
    }

    /// Move to first contact and return the normal in particle coordinates.
    pub(super) fn contact(
        &self,
        from: [f32; 3],
        position: &mut [f32; 3],
        size: f32,
    ) -> Option<[f32; 3]> {
        *position = self.hit(from, *position, self.radius * size)?;
        Some(self.normal)
    }
}

fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

/// Advances motion in substeps with attractor forces and surface collisions.
fn detailed(
    e: &ParticleRecord,
    particle: &mut Particle,
    dt: f32,
    motion: Motion,
    frame: &Frame,
) -> Result<bool> {
    let Motion {
        force,
        attractor,
        weight,
        surfaces,
        rng,
        size,
        struck,
        host,
    } = motion;
    particle.age += dt;
    if particle.age >= particle.lifetime {
        return Ok(false);
    }
    // Without its own origin the attractor is compared with the particle
    // offset by the world position of the frame.
    let owner = if e.flags & ATTRACTOR_ORIGIN == 0 {
        let t = frame.pose.map(|row| row[3]);
        [-t[0], t[2], t[1]]
    } else {
        [0.; 3]
    };
    let mut remaining = dt;
    loop {
        let h = if remaining > STEP { STEP } else { remaining };
        let from = particle.position;
        for axis in 0..3 {
            particle.position[axis] += particle.velocity[axis] * h;
        }
        let mut f = force;
        if e.flags & ATTRACTOR != 0 {
            // Check the kill range before sampling radial force by normalized distance.
            let delta: [f32; 3] =
                std::array::from_fn(|i| attractor[i] - (particle.position[i] + owner[i]));
            let squared = delta.iter().map(|v| v * v).sum::<f32>();
            if squared > 0. {
                let distance = squared.sqrt();
                if e.attractor.kill_range > distance {
                    return Ok(false);
                }
                let t = (distance / e.attractor.range).min(1.);
                let strength = sample(&e.attractor.strength, t, 0.) * weight;
                for axis in 0..3 {
                    f[axis] += delta[axis] / distance * strength;
                }
            }
        }
        let damping = 1. - e.drag * h;
        for axis in 0..3 {
            particle.velocity[axis] = (particle.velocity[axis] + f[axis] * h) * damping;
        }
        if let Some(surfaces) = surfaces {
            let t = particle.age / particle.lifetime;
            let size = sample(&e.size, t, 1.) * particle.size * size;
            if let Some(index) = surfaces.collide(
                &e.environment.surfaces,
                Substep {
                    from,
                    position: &mut particle.position,
                    velocity: &mut particle.velocity,
                    size,
                },
                rng,
                host,
            )? {
                struck.push((particle.position, index));
                return Ok(false);
            }
        }
        remaining -= h;
        if remaining <= 0. {
            return Ok(true);
        }
    }
}

/// A path starting at time zero places the newborn particle at its first
/// point. A timed last point sets its lifetime.
fn path_birth(path: &[PathPoint], particle: &mut Particle) -> bool {
    let (Some(first), Some(last)) = (path.first(), path.last()) else {
        return false;
    };
    if first.time != 0. {
        return false;
    }
    particle.position = first.position;
    particle.velocity = first.velocity;
    if last.time > 0. {
        particle.lifetime = last.time;
    }
    true
}

/// Interpolates the path points around the particle's age with a Hermite
/// curve and maps the result through the component placement.
fn path_step(
    e: &ParticleRecord,
    path: &[PathPoint],
    particle: &mut Particle,
    dt: f32,
    local: &ParticlePose,
) -> bool {
    particle.age += dt;
    sample_path(
        path,
        (particle.age, particle.lifetime),
        (&mut particle.position, &mut particle.velocity),
        local,
        e.emit_volume,
        e.emit_direction,
        e.emit_speed[0],
    )
}

/// Both particle kinds interpolate the same path records.
pub(super) fn sample_path(
    path: &[PathPoint],
    (age, lifetime): (f32, f32),
    (point, motion): (&mut [f32; 3], &mut [f32; 3]),
    local: &ParticlePose,
    volume: [[f32; 3]; 2],
    direction: [[f32; 3]; 2],
    speed: f32,
) -> bool {
    if age >= lifetime {
        return false;
    }
    if path.is_empty() {
        return false;
    }
    let k = path
        .iter()
        .position(|p| age < p.time)
        .unwrap_or(path.len() - 1);
    let next = &path[k];
    let end = if next.time != 0. {
        if age > next.time {
            return false;
        }
        next.time
    } else {
        lifetime
    };
    let (p0, v0, t0) = if k > 0 {
        let p = &path[k - 1];
        (p.position, p.velocity, p.time)
    } else {
        // The start is the volume centre moving along the mean
        // direction at the slowest speed.
        let centre = std::array::from_fn(|i| (volume[0][i] + volume[1][i]) * 0.5);
        let velocity = std::array::from_fn(|i| (direction[0][i] + direction[1][i]) * 0.5 * speed);
        (centre, velocity, 0.)
    };
    let span = end - t0;
    if span <= 1e-6 {
        return true;
    }
    let (position, velocity) =
        path_segment((p0, v0), (next.position, next.velocity), age - t0, span);
    *point = transform_point(local, position);
    *motion = std::array::from_fn(|r| (0..3).map(|c| local[r][c] * velocity[c]).sum());
    true
}

/// Hermite position and derivative, with endpoint velocities in units per second.
pub(super) fn path_segment(
    (p0, v0): ([f32; 3], [f32; 3]),
    (p1, v1): ([f32; 3], [f32; 3]),
    elapsed: f32,
    span: f32,
) -> ([f32; 3], [f32; 3]) {
    let s = elapsed / span;
    let (s2, s3) = (s * s, s * s * s);
    let h01 = 3. * s2 - 2. * s3;
    let h00 = 1. - h01;
    let h10 = (s3 - 2. * s2 + s) * span;
    let h11 = (s3 - s2) * span;
    let d01 = (6. * s - 6. * s2) / span;
    let d10 = 3. * s2 - 4. * s + 1.;
    let d11 = 3. * s2 - 2. * s;
    let position: [f32; 3] =
        std::array::from_fn(|i| h00 * p0[i] + h01 * p1[i] + h10 * v0[i] + h11 * v1[i]);
    let velocity: [f32; 3] =
        std::array::from_fn(|i| -d01 * p0[i] + d01 * p1[i] + d10 * v0[i] + d11 * v1[i]);
    (position, velocity)
}

/// The world image of an effect-space direction.
fn world_vector(frame: &Frame, v: [f32; 3]) -> [f32; 3] {
    let [x, y, z] = v;
    frame.pose.map(|row| -x * row[0] + z * row[1] + y * row[2])
}

/// Turns a rendered position about the vertical axis of its component by its
/// height, or by its distance from the axis when `radial`.
pub(super) fn screw(rate: f32, radial: bool, p: &mut [f32; 3], origin: [f32; 3]) {
    if rate == 0. {
        return;
    }
    let [dx, dy, dz] = std::array::from_fn(|i| p[i] - origin[i]);
    let reach = if radial { dx.hypot(dy) } else { dz };
    let (s, c) = (rate * reach).sin_cos();
    p[0] = dx * c - dy * s + origin[0];
    p[1] = dx * s + dy * c + origin[1];
}

/// Offsets the rendered position with screw and wiggle motion.
fn displaced(e: &ParticleRecord, mut p: [f32; 3], origin: [f32; 3], clock: f64) -> [f32; 3] {
    screw(e.screw_rate, e.flags & RADIAL_SCREW != 0, &mut p, origin);
    let time = (f64::from(e.rate_period) * clock) as f32;
    wiggle(&e.environment.wiggles, time, &mut p, origin);
    p
}

/// Swings a drawn position. The phase depends on the place it has in the
/// component. Both kinds of particles share this step.
pub(super) fn wiggle(wiggles: &[Wiggle], time: f32, p: &mut [f32; 3], origin: [f32; 3]) {
    let d: [f32; 3] = std::array::from_fn(|i| p[i] - origin[i]);
    for wiggle in wiggles {
        let phase =
            wiggle.rate * time + (0..3).map(|i| wiggle.rate_direction[i] * d[i]).sum::<f32>();
        let s = phase.sin();
        for axis in 0..3 {
            p[axis] += wiggle.direction[axis] * s;
        }
    }
}

/// Selects a tiled sprite's atlas cell by particle age.
fn frame_uv(e: &ParticleRecord, particle: &Particle) -> [[f32; 2]; 2] {
    let [u, v] = e.texture_tiles.map(|n| u32::from(n.max(1)));
    if u <= 1 && v <= 1 {
        return [[0., 0.], [1., 1.]];
    }
    let mut n = (e.frame_speed * particle.age).floor().max(0.) as u32;
    if e.frame_count != 0 {
        n %= u32::from(e.frame_count);
    }
    let frame = n.wrapping_add(u32::from(particle.frame));
    let col = (frame & (u - 1)) as f32;
    let row = ((frame >> u.trailing_zeros()) & (v - 1)) as f32;
    let (u, v) = (u as f32, v as f32);
    [[col / u, row / v], [(col + 1.) / u, (row + 1.) / v]]
}

/// Sprite orientation axes from the mean emit direction.
fn emitter_axes(e: &ParticleRecord, frame: &Frame) -> [[f32; 3]; 2] {
    let direction: [f32; 3] =
        std::array::from_fn(|i| (e.emit_direction[0][i] + e.emit_direction[1][i]) * 0.5);
    let placed = |v: [f32; 3]| -> [f32; 3] {
        std::array::from_fn(|r| (0..3).map(|c| frame.local[r][c] * v[c]).sum())
    };
    if e.align_mode == 6 {
        // Cylindrical sprites keep the emitter's local up axis. The view
        // supplies their horizontal axis when the render packet is consumed.
        // The size of the sprite already has the scale of the frame.
        let (_, zoom) = split(&frame.pose);
        return [[1., 0., 0.], [0., 0., 1.]].map(|axis| {
            world_vector(frame, placed(axis)).map(|v| v / zoom.max(f32::MIN_POSITIVE))
        });
    }
    let [x, y, z] = world_vector(frame, placed(direction));
    let dir = if e.align_mode == 1 {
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
        if e.align_mode == 1 {
            [-v[0], v[2], v[1]]
        } else {
            let world = world_vector(frame, placed(v));
            let n = world.iter().map(|x| x * x).sum::<f32>().sqrt();
            if n > 0. {
                world.map(|x| x / n)
            } else {
                [0.; 3]
            }
        }
    })
}

/// The heading of a velocity frame, in turns.
pub(super) fn frame_heading(rows: &[[f32; 3]; 3]) -> f32 {
    fast_atan2(rows[0][1], rows[0][0]) / std::f32::consts::TAU
}

/// A velocity-aligned particle eases its heading a fifteenth of the way
/// towards the target `h` per update, divided by the authored lag.
pub(super) fn smoothed_heading(h: f32, mut previous: f32, lag: f32) -> f32 {
    if previous == NO_HEADING {
        return h;
    }
    if previous - 0.5 > h {
        previous -= 1.;
    } else if h > previous + 0.5 {
        previous += 1.;
    }
    previous + (h - previous) / lag / 15.
}

/// Builds the world transform for one model particle.
fn model_pose(
    e: &ParticleRecord,
    particle: &Particle,
    turns: f32,
    size: f32,
    frame: &Frame,
) -> ParticlePose {
    let mut rows = [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]];
    if (2..=4).contains(&e.align_mode) {
        rows = velocity_frame(e.align_mode, particle.velocity);
        if e.extra_float > 0. && particle.heading != NO_HEADING {
            let h = frame_heading(&rows);
            let (s, c) = ((particle.heading - h) * std::f32::consts::TAU).sin_cos();
            let [x, y, z] = rows;
            rows = [
                std::array::from_fn(|i| c * x[i] + s * y[i]),
                std::array::from_fn(|i| -s * x[i] + c * y[i]),
                z,
            ];
        }
    }
    // Models are authored Y-up; a quarter turn about X stands them in the
    // Z-up Swarm basis.
    let [x, y, z] = rows;
    let rows = [x, z, y.map(|v| -v)];
    let mut axis = sample_vector(&e.extra_points, particle.age / particle.lifetime);
    for (a, v) in axis.iter_mut().zip(particle.axis) {
        *a += v;
    }
    let length = (axis.iter().map(|v| v * v).sum::<f32>() + 1e-8).sqrt();
    axis = axis.map(|v| v / length);
    if axis == [0.; 3] {
        axis = [0., 1., 0.];
    }
    let spin = axis_angle(axis, turns * std::f32::consts::TAU);
    let m: [[f32; 3]; 3] = std::array::from_fn(|i| {
        std::array::from_fn(|j| (0..3).map(|k| spin[i][k] * rows[k][j]).sum())
    });
    let local: ParticlePose = std::array::from_fn(|i| {
        std::array::from_fn(|j| {
            if j == 3 {
                particle.position[i]
            } else {
                m[j][i] * size
            }
        })
    });
    // Model vertices are in the model's own space: only the result moves
    // from the Swarm basis (-x, z, y) into the owner's world.
    let axis = [0, 2, 1];
    let sign = [-1., 1., 1.];
    let world: ParticlePose =
        std::array::from_fn(|r| std::array::from_fn(|c| sign[r] * local[axis[r]][c]));
    super::graph::compose(frame.pose, world)
}

/// Samples a vector curve independently on each axis.
fn sample_vector(curve: &[[f32; 3]], t: f32) -> [f32; 3] {
    std::array::from_fn(|axis| {
        let channel: Vec<f32> = curve.iter().map(|key| key[axis]).collect();
        sample(&channel, t, 0.)
    })
}

/// Rows are the images of the axes under a right-handed turn about `a`.
fn axis_angle(a: [f32; 3], angle: f32) -> [[f32; 3]; 3] {
    let (s, c) = angle.sin_cos();
    let k = 1. - c;
    [
        [
            c + k * a[0] * a[0],
            k * a[0] * a[1] + s * a[2],
            k * a[0] * a[2] - s * a[1],
        ],
        [
            k * a[1] * a[0] - s * a[2],
            c + k * a[1] * a[1],
            k * a[1] * a[2] + s * a[0],
        ],
        [
            k * a[2] * a[0] + s * a[1],
            k * a[2] * a[1] - s * a[0],
            c + k * a[2] * a[2],
        ],
    ]
}

#[cfg(test)]
pub(super) mod tests {
    use super::super::graph::tests::TestHost;
    use super::super::graph::{Graph, IDENTITY};
    use super::super::meta::tests::{effect_with, placement};
    use super::super::surface::{
        LEVEL_FLOOR_SURFACE, PLANE_SURFACE, SURFACE_COLLIDES, WALL_SURFACE,
    };
    use super::*;
    use oh_formats::swarm::{
        Attractor, CommandTarget, Environment, ParticleDraw, ParticleEmitter, PathPoint,
        RandomWalk, Surface, VisualCommand,
    };

    /// A still sprite row: no forces, motion or variation.
    pub(in super::super) fn row(flags: u32) -> ParticleRecord {
        ParticleRecord {
            emitter: ParticleEmitter {
                flags,
                lifetime: [10.; 2],
                preroll: 0.,
                emit_delay: [-1.; 2],
                emit_retrigger: [-1.; 2],
                emit_direction: [[0.; 3]; 2],
                emit_speed: [0.; 2],
                emit_volume: [[0.; 3]; 2],
                emit_torus_width: -1.,
                rate: vec![10.],
                rate_period: 1.,
                rate_cycles: 0,
                rate_speed_scale: 0.,
                size: vec![1.],
                size_variation: 0.,
                aspect: vec![1.],
                aspect_variation: 0.,
                rotation_variation: 0.,
                rotation_offset: 0.,
                rotation: vec![0.],
                alpha: vec![1.],
                alpha_variation: 0.,
                color: vec![[1.; 3]],
                color_variation: [0.; 3],
                draw: ParticleDraw {
                    primary: 7,
                    secondary: u64::MAX,
                    format: 0,
                    mode: 0xc0,
                    mode_word: None,
                    mode_byte: None,
                    flags: 0,
                    buffer: 0,
                    layer: 0,
                    sort_offset: 0.,
                },
                physics_type: 0,
                override_set: 0,
                texture_tiles: [1; 2],
                align_mode: 0,
                frame_speed: 0.,
                first_frame: 0,
                frame_count: 0,
                frame_random: 0,
                directional_force: [0.; 3],
                wind: 0.,
                gravity: 0.,
                radial_force: 0.,
                radial_force_location: [0.; 3],
                drag: 0.,
                velocity_stretch: 0.,
                screw_rate: 0.,
            },
            environment: Environment {
                wiggles: Vec::new(),
                bloom: [0; 4],
                loop_box_color: Vec::new(),
                loop_box_alpha: Vec::new(),
                surfaces: Vec::new(),
                map_bounce: 1.,
                map_repulse_height: 0.,
                map_repulse_strength: 0.,
                map_repulse_scout_distance: 0.,
                map_repulse_vertical: 0.,
                map_repulse_kill_height: 0.,
                death_probability: 0.,
                altitude_range: [-10000., 10000.],
                force_map: u64::MAX,
                emit_rate_map: u64::MAX,
                emit_color_map: u64::MAX,
            },
            random_walk: RandomWalk {
                time: [1.; 2],
                strength: [0.; 2],
                turn_range: 0.,
                turn_offset: 0.,
                mix: 0.,
                turn_offsets: Vec::new(),
                loop_type: 0,
            },
            attractor_origin: [0.; 3],
            attractor: Attractor {
                strength: Vec::new(),
                range: 1.,
                kill_range: 0.,
            },
            path: Vec::new(),
            extra_vector: [0.; 3],
            extra_points: vec![[0., 0., 1.]],
            extra_byte: 0,
            extra_float: 0.,
            uniform_scale: 1.,
        }
    }

    fn effect(rows: Vec<ParticleRecord>) -> Arc<ParticleEffect> {
        let mut effect = effect_with(Vec::new(), Vec::new());
        effect.emitters = rows;
        Arc::new(effect)
    }

    fn emitter(row: ParticleRecord) -> Result<Emitter> {
        Emitter::new(effect(vec![row]), 0, &placement(), &mut TestHost::default())
    }

    const FRAME: Frame = Frame {
        pose: IDENTITY,
        local: IDENTITY,
        lod: [1.; 3],
    };
    const VIEW: View = View {
        eye: [0.; 3],
        forward: [0., 0., 1.],
    };

    #[test]
    fn cylindrical_sprites_keep_the_transformed_emitter_up_axis() {
        let mut e = row(0);
        e.emitter.align_mode = 6;
        assert_eq!(emitter_axes(&e, &FRAME)[1], [0., 1., 0.]);
        let frame = Frame {
            local: [[0., 0., 1., 5.], [0., 1., 0., 3.], [-1., 0., 0., 7.]],
            pose: [[0., 0., 1., 4.], [0., 1., 0., 2.], [-1., 0., 0., 6.]],
            ..FRAME
        };
        assert_eq!(emitter_axes(&e, &frame)[1], [0., 0., 1.]);
        let frame = Frame {
            pose: frame.pose.map(|row| row.map(|v| 2. * v)),
            ..frame
        };
        assert_eq!(emitter_axes(&e, &frame)[1], [0., 0., 1.]);
    }

    fn run(e: &mut Emitter, steps: &[f32]) -> Result<Vec<(usize, bool)>> {
        let (mut rng, mut host) = (ParticleRandom::new(1), TestHost::default());
        let mut mixer = ObjectSounds::default();
        let mut out = Vec::new();
        for &dt in steps {
            e.advance(dt, &FRAME, VIEW, &mut rng, &mut mixer, &mut host)?;
            out.push((e.particles.len(), e.is_active()));
        }
        Ok(out)
    }

    #[test]
    fn a_hard_start_prerolls_and_leaves_out_limited_cycles() -> Result<()> {
        let mut rng = ParticleRandom::new(1);
        let mut born = |flags, cycles, hard| -> Result<(usize, bool)> {
            let mut r = row(flags);
            (r.emitter.preroll, r.emitter.rate_cycles) = (1., cycles);
            let mut e = emitter(r)?;
            if hard {
                e.start_hard(&mut rng);
            } else {
                e.start(&mut rng);
            }
            Ok(run(&mut e, &[0.05])?[0])
        };
        // Ten particles a second that live ten seconds.
        assert_eq!(born(0, 0, false)?, (0, true));
        let (count, active) = born(0, 0, true)?;
        assert!(active && count >= 9, "{count}");
        assert_eq!(born(0, 2, false)?, (0, true));
        assert_eq!(born(0, 2, true)?, (0, false));
        assert!(born(HOLD_LAST_CYCLE, 2, true)?.0 >= 9);
        // The clock begins at the end of the cycle and stays there.
        assert_eq!(born(CLAMP_TO_CYCLE, 2, true)?, (0, true));
        Ok(())
    }

    #[test]
    fn visual_parameters_are_per_emitter_and_reach_model_draws() -> Result<()> {
        let mut r = row(MAINTAIN | MODEL_PARTICLES);
        r.emitter.rate = vec![0.];
        r.emitter.override_set = 4;
        let shared = effect(vec![r]);
        let mut e = Emitter::new(shared.clone(), 0, &placement(), &mut TestHost::default())?;
        let source = Arc::new(LoadedParticleEffect {
            effect: shared.clone(),
            textures: Default::default(),
        });
        e.floats(3, &[0.5]);
        e.floats(2, &[9., 2., 2., 4.]);
        e.floats(5, &[0.75]);
        e.floats(6, &[0.5, 1., 0.25]);
        e.floats(7, &[0.5, 0.25, 1.]);
        e.integers(0, &[-2, 4]);
        e.integers(0, &[99, 2]);
        e.start(&mut ParticleRandom::new(1));
        run(&mut e, &[0.1])?;
        assert_eq!(e.particles.len(), 1);
        assert_eq!(e.particles[0].lifetime, 5.);
        let mut draws = Vec::new();
        e.visit(&source, [1.; 4], &mut |_, p| {
            draws.push((p.texture, p.size, p.rgba))
        });
        assert_eq!(
            draws,
            [(
                particle_model(u64::MAX - 1),
                [2.; 2],
                [0.25, 0.25, 0.25, 0.75]
            )]
        );
        assert_eq!(shared.emitters[0].draw.primary, 7);
        e.floats(3, &[2.]);
        e.floats(7, &[1., 0., 0., 0., 1., 0.]);
        run(&mut e, &[0.1])?;
        assert_eq!(e.particles.len(), 2);
        assert_eq!(e.particles[0].lifetime, 5.);
        assert_eq!(e.particles[1].lifetime, 20.);
        assert_eq!(e.particles[0].color, [1., 0., 0.]);
        assert_eq!(e.particles[1].color, [0., 1., 0.]);
        e.floats(14, &[3., 4., 5.]);
        run(&mut e, &[0.])?;
        assert_eq!(e.particles.len(), 1);
        assert_eq!(e.particles[0].lifetime, 20.);
        assert_eq!(e.particles[0].color, [0., 1., 0.]);
        assert_eq!(e.particles[0].position, [3., 4., 5.]);
        Ok(())
    }

    /// A visual with one emitter that never stops.
    pub(in super::super) fn visual(row: ParticleRecord) -> Arc<LoadedParticleEffect> {
        let mut effect = effect_with(Vec::new(), Vec::new());
        effect.emitters = vec![row];
        effect.commands = vec![VisualCommand {
            placement: ComponentPlacement {
                lod: [1, 2],
                options: [1, 3],
                ..placement()
            },
            target: CommandTarget::Particle(0),
        }];
        Arc::new(LoadedParticleEffect {
            effect: Arc::new(effect),
            textures: Default::default(),
        })
    }

    /// Where the sprites are after each frame of an owner that takes `poses`.
    fn follow(row: ParticleRecord, dt: f32, poses: &[ParticlePose]) -> Result<Vec<Vec<[f32; 3]>>> {
        let (mut rng, mut mixer) = (ParticleRandom::new(1), ObjectSounds::default());
        let mut host = TestHost::default();
        let mut graph = Graph::new(visual(row), &mut host)?;
        graph.start(&mut mixer, Some(poses[0]), &mut rng)?;
        poses
            .iter()
            .map(|&pose| {
                graph.advance(dt, pose, VIEW, &mut rng, &mut mixer, &mut host)?;
                let mut out = Vec::new();
                graph.visit([1.; 4], &mut |_, p| out.push(p.position));
                Ok(out)
            })
            .collect()
    }

    fn at(x: f32) -> ParticlePose {
        let mut pose = IDENTITY;
        pose[0][3] = x;
        pose
    }

    #[test]
    fn born_particles_stay_in_the_world_while_their_owner_moves() -> Result<()> {
        let mut r = row(0);
        r.emitter.rate = vec![20.];
        let walk: Vec<_> = (0..=10).map(|i| at(i as f32 * 0.5)).collect();
        let frames = follow(r, 0.1, &walk)?;
        for pair in frames.windows(2) {
            assert_eq!(pair[0], pair[1][..pair[0].len()]);
        }
        let last = &frames[10];
        assert!(last.len() >= 20, "{}", last.len());
        // Births share out the way of the owner within the frame.
        for pair in last[3..].windows(2) {
            assert!((pair[1][0] - pair[0][0] - 0.25).abs() < 0.01, "{last:?}");
        }
        Ok(())
    }

    /// The place and size of the only sprite of a visual with `flags` that has
    /// it at `position`, after its owner went from one pose to another.
    fn sprite_of(
        flags: u32,
        position: [f32; 3],
        poses: [ParticlePose; 2],
        view: View,
    ) -> Result<([f32; 3], [f32; 2])> {
        let mut r = row(MAINTAIN);
        r.emitter.rate = vec![1.];
        let mut source = visual(r);
        let loaded = Arc::get_mut(&mut source).unwrap();
        let effect = Arc::get_mut(&mut loaded.effect).unwrap();
        effect.flags = flags;
        effect.commands[0].placement.position = position;
        let (mut rng, mut mixer) = (ParticleRandom::new(1), ObjectSounds::default());
        let mut host = TestHost::default();
        let mut graph = Graph::new(source, &mut host)?;
        graph.start(&mut mixer, Some(poses[0]), &mut rng)?;
        for pose in poses {
            graph.advance(0.1, pose, view, &mut rng, &mut mixer, &mut host)?;
        }
        let mut out = Vec::new();
        graph.visit([1.; 4], &mut |_, p| out.push((p.position, p.size)));
        assert_eq!(out.len(), 1, "{out:?}");
        Ok(out[0])
    }

    #[test]
    fn a_rigid_visual_takes_along_what_it_has_emitted() -> Result<()> {
        // Twice the size, turned a quarter about the vertical, 10 m along X.
        let owner = [[0., 0., 2., 10.], [0., 2., 0., 0.], [-2., 0., 0., 0.]];
        let poses = [IDENTITY, owner];
        let place = [-1., 0., 0.5];
        assert_eq!(sprite_of(0, place, poses, VIEW)?, ([1., 0.5, 0.], [1.; 2]));
        assert_eq!(
            sprite_of(1 << 7, place, poses, VIEW)?,
            ([10., 1., -2.], [2.; 2])
        );
        // Without the turn of its owner.
        assert_eq!(
            sprite_of(1 << 7 | 1 << 11, place, poses, VIEW)?,
            ([12., 1., 0.], [2.; 2])
        );
        Ok(())
    }

    #[test]
    fn a_visual_that_faces_the_camera_keeps_its_parts_in_place_on_the_picture() -> Result<()> {
        // The owner looks away. X leads to the camera, Y right and Z up.
        let owner = [[0., 0., 2., 3.], [0., 2., 0., 1.], [-2., 0., 0., 0.]];
        let front = View {
            eye: [3., 1., 10.],
            forward: [0., 0., -1.],
        };
        let side = View {
            eye: [13., 1., 0.],
            forward: [-1., 0., 0.],
        };
        for (view, expected) in [(front, [3.4, 1.6, 0.2]), (side, [3.2, 1.6, -0.4])] {
            let (position, size) = sprite_of(0x883, [0.1, 0.2, 0.3], [owner; 2], view)?;
            for (a, b) in position.iter().zip(expected) {
                assert!((a - b).abs() < 1e-5, "{position:?} is not {expected:?}");
            }
            assert_eq!(size, [2.; 2]);
        }
        Ok(())
    }

    #[test]
    fn no_particles_are_born_on_the_way_of_a_teleported_owner() -> Result<()> {
        let mut r = row(0);
        r.emitter.rate = vec![20.];
        let frames = follow(r, 0.1, &[at(0.), at(0.), at(50.), at(50.)])?;
        let last = &frames[3];
        assert!(last.iter().any(|p| p[0] == 0.) && last.iter().any(|p| p[0] == 50.));
        assert!(last.iter().all(|p| p[0] == 0. || p[0] == 50.), "{last:?}");
        Ok(())
    }

    #[test]
    fn a_force_acts_in_the_world_and_a_direction_turns_with_the_owner() -> Result<()> {
        // Half a turn about the X axis: the owner is upside down.
        let mut pose = IDENTITY;
        (pose[1][1], pose[2][2]) = (-1., -1.);
        let mut r = row(0);
        r.emitter.directional_force = [0., 0., 1.];
        let last = follow(r, 0.1, &[pose; 10])?.pop().unwrap_or_default();
        assert!(last[0][1] > 0.1, "{last:?}");
        let mut r = row(0);
        r.emitter.emit_direction = [[0., 0., 1.]; 2];
        r.emitter.emit_speed = [1.; 2];
        let last = follow(r, 0.1, &[pose; 10])?.pop().unwrap_or_default();
        assert!(last[0][1] < -0.1, "{last:?}");
        Ok(())
    }

    #[test]
    fn a_state_group_changes_one_emitter_in_place() -> Result<()> {
        let mut effect = effect_with(Vec::new(), Vec::new());
        let mut alternate = row(MAINTAIN);
        alternate.emitter.rate = vec![2.];
        effect.emitters = vec![row(MAINTAIN), alternate];
        effect.commands = [8, 8 | 16]
            .into_iter()
            .enumerate()
            .map(|(index, flags)| VisualCommand {
                placement: ComponentPlacement {
                    flags,
                    lod: [1, 2],
                    options: [1, 3],
                    ..placement()
                },
                target: CommandTarget::Particle(index),
            })
            .collect();
        let mut host = TestHost::default();
        let mut graph = Graph::new(
            Arc::new(LoadedParticleEffect {
                effect: Arc::new(effect),
                textures: Default::default(),
            }),
            &mut host,
        )?;
        let (mut rng, mut mixer) = (ParticleRandom::new(1), ObjectSounds::default());
        graph.integer_parameter(3, &[1, 1]);
        graph.start(&mut mixer, Some(IDENTITY), &mut rng)?;
        graph.advance(0.1, IDENTITY, VIEW, &mut rng, &mut mixer, &mut host)?;
        assert_eq!(graph.particle_counts(), [2]);
        graph.integer_parameter(3, &[0, 1]);
        graph.advance(0.1, IDENTITY, VIEW, &mut rng, &mut mixer, &mut host)?;
        assert_eq!(graph.particle_counts(), [10]);
        Ok(())
    }

    #[test]
    fn continuous_emission_follows_the_rate_in_hundredth_steps() -> Result<()> {
        let mut e = emitter(row(0))?;
        e.start(&mut ParticleRandom::new(1));
        run(&mut e, &[0.5, 0.5])?;
        assert_eq!(e.particles.len(), 10);
        // Births within one update are spread backwards over its steps.
        let mut ages: Vec<f32> = e.particles.iter().map(|p| p.age).collect();
        ages.sort_by(f32::total_cmp);
        assert!(ages[0] < 0.11 && ages[9] > 0.89, "{ages:?}");
        Ok(())
    }

    #[test]
    fn bursts_once_per_cycle_and_winds_down_after_the_last_cycle() -> Result<()> {
        let mut r = row(BURST);
        (r.emitter.lifetime, r.emitter.rate, r.emitter.rate_cycles) = ([0.5; 2], vec![3.], 2);
        let mut e = emitter(r)?;
        e.start(&mut ParticleRandom::new(1));
        assert_eq!(
            run(&mut e, &[0.1, 0.5, 0.5, 0.5])?,
            [(3, true), (0, true), (3, true), (0, false)]
        );
        Ok(())
    }

    #[test]
    fn a_life_drawn_below_zero_ends_at_birth() -> Result<()> {
        let mut r = row(BURST);
        (r.emitter.lifetime, r.emitter.rate) = ([-1., 1.], vec![100.]);
        r.emitter.rate_cycles = 1;
        let mut e = emitter(r)?;
        e.start(&mut ParticleRandom::new(1));
        run(&mut e, &[0.001])?;
        assert!(
            (30..70).contains(&e.particles.len()),
            "{}",
            e.particles.len()
        );
        assert!(e.particles.iter().all(|p| p.lifetime > 0.));

        let mut r = row(BURST);
        r.emitter.lifetime = [-2., -1.];
        assert!(emitter(r).is_err());
        Ok(())
    }

    #[test]
    fn maintain_tops_the_population_up_to_the_rate() -> Result<()> {
        let mut r = row(MAINTAIN);
        (r.emitter.lifetime, r.emitter.rate) = ([0.3; 2], vec![4.]);
        let mut e = emitter(r)?;
        e.start(&mut ParticleRandom::new(1));
        assert_eq!(
            run(&mut e, &[0.1, 0.25, 0.1])?,
            [(4, true), (4, true), (4, true)]
        );
        Ok(())
    }

    #[test]
    fn path_particles_pass_through_each_point_at_its_time() -> Result<()> {
        let mut r = row(PATH_BIRTH | BURST);
        r.emitter.physics_type = 2;
        (r.emitter.rate, r.emitter.rate_cycles) = (vec![1.], 1);
        let point = |time: f32, x: f32| PathPoint {
            position: [x, 0., 0.],
            velocity: [1., 0., 0.],
            time,
        };
        r.path = vec![point(0., 0.), point(1., 1.), point(2., 4.)];
        let mut e = emitter(r)?;
        e.start(&mut ParticleRandom::new(1));
        run(&mut e, &[0.])?;
        assert_eq!(e.particles[0].lifetime, 2.);
        run(&mut e, &[1.])?;
        assert!((e.particles[0].position[0] - 1.).abs() < 1e-5);
        run(&mut e, &[0.5])?;
        let x = e.particles[0].position[0];
        assert!(x > 1. && x < 4., "{x}");
        run(&mut e, &[0.6])?;
        assert!(e.particles.is_empty());
        Ok(())
    }

    #[test]
    fn tiled_sprites_step_through_their_atlas_cells() -> Result<()> {
        let mut r = row(0);
        (r.emitter.texture_tiles, r.emitter.frame_speed) = ([4, 2], 2.);
        let mut p = emitter(row(0))?.spawn(&FRAME, VIEW, &mut ParticleRandom::new(1))?;
        p.age = 1.6;
        assert_eq!(frame_uv(&r, &p), [[0.75, 0.], [1., 0.5]]);
        p.frame = 2;
        assert_eq!(frame_uv(&r, &p), [[0.25, 0.5], [0.5, 1.]]);
        Ok(())
    }

    #[test]
    fn hidden_standalone_effect_advances_without_publishing_model_particles() -> Result<()> {
        use super::super::{
            create, has_started, particle_frame, transition, EffectCommand, READERS,
        };
        use crate::saved_native_reader::{NativeObjects, SavedNativeReader, TEST_WORLD};

        let _fixture = TEST_WORLD
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let _reader = SavedNativeReader::mount(
            NativeObjects::from_saved([])?,
            [],
            vec![],
            7,
            vec![],
            Default::default(),
            None,
        )?;
        let mut effect = effect_with(Vec::new(), Vec::new());
        effect.emitters = vec![row(MODEL_PARTICLES | BURST)];
        effect.commands = vec![VisualCommand {
            placement: ComponentPlacement {
                lod: [1, 2],
                options: [1, 3],
                ..placement()
            },
            target: CommandTarget::Particle(0),
        }];
        let guid = create(Some("fixture".into()));
        {
            let mut readers = READERS.lock().unwrap();
            let reader = readers.active.as_mut().unwrap();
            reader.particle_scene.sources.insert(
                "fixture".into(),
                Ok(Some(Arc::new(LoadedParticleEffect {
                    effect: Arc::new(effect),
                    textures: Default::default(),
                }))),
            );
            assert!(reader.particle_scene.set_view(VIEW.eye, VIEW.forward));
            assert!(reader.world.set_object_visible(guid, false));
            reader.world.advance_material_blends(0.);
        }
        assert_eq!(
            transition(
                guid,
                EffectCommand::Start {
                    transition: 0,
                    notify: false
                }
            ),
            1
        );
        {
            let mut readers = READERS.lock().unwrap();
            let reader = readers.active.as_mut().unwrap();
            reader
                .particle_scene
                .advance(0.1, &reader.world, &mut reader.sounds, &|_| Some(0));
        }
        let (_, hidden, incomplete) = particle_frame().unwrap();
        assert!(!incomplete);
        assert!(hidden.is_empty());
        assert_eq!(has_started(guid), 1);
        {
            let mut readers = READERS.lock().unwrap();
            let reader = readers.active.as_mut().unwrap();
            assert!(reader.world.set_object_visible(guid, true));
            reader.world.advance_material_blends(0.);
        }
        assert_eq!(particle_frame().unwrap().1.len(), 10);
        super::super::set_auto_destroy(guid, true);
        super::super::set_auto_destroy(guid, false);
        {
            let mut readers = READERS.lock().unwrap();
            let reader = readers.active.as_mut().unwrap();
            assert!(!reader.world.effect(guid).unwrap().auto_destroy);
            assert!(reader.world.set_object_visible(guid, false));
            reader.world.advance_material_blends(0.);
            reader
                .particle_scene
                .advance(0.1, &reader.world, &mut reader.sounds, &|_| Some(0));
            assert!(reader.world.set_object_visible(guid, true));
            reader.world.advance_material_blends(0.);
        }
        assert_eq!(has_started(guid), 1);
        assert!(particle_frame().unwrap().1.is_empty());
        Ok(())
    }

    #[test]
    fn model_particles_stand_up_in_the_world() -> Result<()> {
        let mut r = row(MODEL_PARTICLES | BURST);
        r.emitter.rate = vec![1.];
        let mut e = emitter(r)?;
        e.start(&mut ParticleRandom::new(1));
        run(&mut e, &[0.1])?;
        let source = Arc::new(LoadedParticleEffect {
            effect: e.effect.clone(),
            textures: Default::default(),
        });
        let mut seen = Vec::new();
        e.visit(&source, [1.; 4], &mut |_, d| {
            seen.push((d.texture, d.model));
        });
        let [(texture, Some(world))] = seen.as_slice() else {
            panic!("one model particle");
        };
        assert_eq!(*texture, particle_model(7));
        // The model's own up axis (Y) is the world up axis.
        let up: [f32; 3] = std::array::from_fn(|r| world[r][1]);
        assert!((up[1] - 1.).abs() < 1e-6 && up[0].abs() < 1e-6 && up[2].abs() < 1e-6);
        Ok(())
    }

    #[test]
    fn linked_emitters_pass_on_particles_that_lived_out_their_lives() -> Result<()> {
        let mut first = row(BURST);
        (
            first.emitter.lifetime,
            first.emitter.rate,
            first.emitter.rate_cycles,
        ) = ([0.2; 2], vec![2.], 1);
        let mut second = row(MAINTAIN);
        second.emitter.rate = vec![0.];
        let mut effect = effect_with(Vec::new(), Vec::new());
        effect.emitters = vec![first, second];
        let command = |target, flags| VisualCommand {
            placement: ComponentPlacement {
                flags,
                lod: [1, 2],
                options: [1, 3],
                ..placement()
            },
            target: CommandTarget::Particle(target),
        };
        effect.commands = vec![command(0, LINK), command(1, LINK | LINK_END)];
        let source = Arc::new(LoadedParticleEffect {
            effect: Arc::new(effect),
            textures: Default::default(),
        });
        let mut host = TestHost::default();
        let mut graph = Graph::new(source, &mut host)?;
        let (mut rng, mut mixer) = (ParticleRandom::new(1), ObjectSounds::default());
        graph.start(&mut mixer, Some(IDENTITY), &mut rng)?;
        let mut counts = Vec::new();
        for _ in 0..3 {
            graph.advance(0.1, IDENTITY, VIEW, &mut rng, &mut mixer, &mut host)?;
            counts.push(graph.particle_counts());
        }
        // Born 0.1 s old with 0.2 s to live, both arrive in the receiver, whose
        // own rate is zero, and the finished first emitter winds it down.
        assert_eq!(counts, [vec![2, 0], vec![0, 2], vec![0, 2]]);
        assert!(graph.is_live());
        Ok(())
    }

    /// The rate of a receiver counts for nothing: it only continues what the
    /// emitter before it passes on.
    #[test]
    fn a_linked_emitter_bears_no_particles_of_its_own() -> Result<()> {
        let command = |flags| VisualCommand {
            placement: ComponentPlacement {
                flags,
                lod: [1, 2],
                options: [1, 3],
                ..placement()
            },
            target: CommandTarget::Particle(0),
        };
        let mut effect = effect_with(Vec::new(), Vec::new());
        let mut lone = row(MAINTAIN);
        lone.emitter.rate = vec![3.];
        effect.emitters = vec![lone];
        effect.commands = vec![command(LINK), command(LINK | LINK_END), command(0)];
        let source = Arc::new(LoadedParticleEffect {
            effect: Arc::new(effect),
            textures: Default::default(),
        });
        let mut host = TestHost::default();
        let mut graph = Graph::new(source, &mut host)?;
        let (mut rng, mut mixer) = (ParticleRandom::new(1), ObjectSounds::default());
        graph.start(&mut mixer, Some(IDENTITY), &mut rng)?;
        graph.advance(0.1, IDENTITY, VIEW, &mut rng, &mut mixer, &mut host)?;
        assert_eq!(graph.particle_counts(), [3, 0, 3]);
        Ok(())
    }

    /// Its neighbours in the chain are no longer linked across the gap.
    #[test]
    fn a_broken_link_is_left_out_of_its_chain() -> Result<()> {
        let (mut graph, mut host) = broken_chain(1)?;
        assert!(!graph.gaps.stuck);
        let (mut rng, mut mixer) = (ParticleRandom::new(1), ObjectSounds::default());
        graph.start(&mut mixer, Some(IDENTITY), &mut rng)?;
        // The first two would release the last one after 0.2 and 10 seconds, and
        // what it received then would live for 10 more.
        let mut live = Vec::new();
        for _ in 0..210 {
            graph.advance(0.1, IDENTITY, VIEW, &mut rng, &mut mixer, &mut host)?;
            live.push(graph.is_live());
        }
        assert!(live[199] && !live[204], "{live:?}");

        let (mut graph, mut host) = broken_chain(0)?;
        let reason = graph.gaps.missing_end().unwrap();
        assert!(reason.contains("Swarm particle emitter 1"), "{reason}");
        graph.start(&mut mixer, Some(IDENTITY), &mut rng)?;
        for _ in 0..200 {
            graph.advance(0.1, IDENTITY, VIEW, &mut rng, &mut mixer, &mut host)?;
        }
        assert!(graph.is_live(), "only a stop releases it");
        graph.stop(false, &mut mixer);
        for _ in 0..3 {
            graph.advance(0.1, IDENTITY, VIEW, &mut rng, &mut mixer, &mut host)?;
        }
        assert!(!graph.is_live());
        Ok(())
    }

    /// Three linked emitters. The middle one cannot be reproduced, the last
    /// one only continues what it is given.
    fn broken_chain(cycles: u16) -> Result<(Graph, TestHost)> {
        let mut first = row(BURST);
        (
            first.emitter.lifetime,
            first.emitter.rate,
            first.emitter.rate_cycles,
        ) = ([0.2; 2], vec![2.], cycles);
        let mut heavy = row(MAINTAIN);
        heavy.emitter.gravity = 1.;
        let mut last = row(MAINTAIN);
        last.emitter.rate = vec![0.];
        let mut effect = effect_with(Vec::new(), Vec::new());
        effect.emitters = vec![first, heavy, last];
        let command = |target, flags| VisualCommand {
            placement: ComponentPlacement {
                flags,
                lod: [1, 2],
                options: [1, 3],
                ..placement()
            },
            target: CommandTarget::Particle(target),
        };
        effect.commands = vec![
            command(0, LINK),
            command(1, LINK),
            command(2, LINK | LINK_END),
        ];
        let source = Arc::new(LoadedParticleEffect {
            effect: Arc::new(effect),
            textures: Default::default(),
        });
        let mut host = TestHost::default();
        let mut graph = Graph::new(source, &mut host)?;
        let (mut rng, mut mixer) = (ParticleRandom::new(1), ObjectSounds::default());
        graph.start(&mut mixer, Some(IDENTITY), &mut rng)?;
        let mut counts = Vec::new();
        for _ in 0..3 {
            graph.advance(0.1, IDENTITY, VIEW, &mut rng, &mut mixer, &mut host)?;
            counts.push(graph.particle_counts());
        }
        assert_eq!(counts, [vec![2, 0], vec![0, 0], vec![0, 0]]);
        assert_eq!(graph.gaps.end.is_none(), cycles > 0);
        graph.stop(true, &mut mixer);
        Ok((graph, host))
    }

    #[test]
    fn unreproduced_features_are_rejected() {
        let mut surfaced = row(SURFACES);
        surfaced.environment.surfaces.push(Surface {
            flags: 0,
            id: 0xce9f_4d94,
            bounce: 0.,
            slide: 0.,
            collision_radius: 0.,
            death_probability: 0.,
            pin_offset: 0.,
            hit_effect: String::new(),
            death_effect: String::new(),
            points: vec![[0.; 3]; 3],
        });
        assert!(emitter(surfaced).is_err());
        let mut heavy = row(0);
        heavy.emitter.gravity = 1.;
        assert!(emitter(heavy).is_err());
        assert!(emitter(row(1 << 26)).is_err());
    }

    /// Ripples stay level on the water that was below the emitter at first.
    #[test]
    fn a_water_surface_keeps_every_birth_at_the_first_level_of_the_emitter() -> Result<()> {
        let mut row = row(SURFACES);
        row.emitter.rate = vec![4.];
        row.emitter.lifetime = [10.; 2];
        row.environment.surfaces = vec![Surface {
            id: super::super::surface::WATER_SURFACE,
            ..snow(2, Some(0.125))
        }];
        let mut host = TestHost::default();
        host.ground = Some([10., 0.5, 0.25]);
        let mut graph = Graph::new(visual(row), &mut host)?;
        let (mut rng, mut mixer) = (ParticleRandom::new(1), ObjectSounds::default());
        let owner = |x| [[1., 0., 0., x], [0., 1., 0., 1.], [0., 0., 1., 4.]];
        graph.start(&mut mixer, Some(owner(2.)), &mut rng)?;
        for x in [2., 6.] {
            graph.advance(0.5, owner(x), VIEW, &mut rng, &mut mixer, &mut host)?;
        }
        let mut heights = Vec::new();
        graph.visit([1.; 4], &mut |_, d| heights.push(d.position[1]));
        assert!(heights.len() >= 3, "{heights:?}");
        // 10 + 0.5 * 2 + 0.25 * 4 below the first place, and the lift.
        assert!(
            heights.iter().all(|h| (h - 12.125).abs() < 1e-4),
            "{heights:?}"
        );
        Ok(())
    }

    pub(in super::super) fn snow(flags: u32, lift: Option<f32>) -> Surface {
        Surface {
            flags,
            id: super::super::surface::SNOW_SURFACE,
            bounce: 1.,
            slide: 1.,
            collision_radius: 0.,
            death_probability: 1.,
            pin_offset: 0.,
            hit_effect: String::new(),
            death_effect: String::new(),
            points: lift.map(|lift| [lift, 0., 0.]).into_iter().collect(),
        }
    }

    /// Only the birth is on the ground: later the particle moves as usual.
    #[test]
    fn a_snow_surface_puts_a_newborn_particle_on_the_ground_below_it() -> Result<()> {
        // Two metres along world X, a metre up, three along world Z.
        let owner = [[1., 0., 0., 2.], [0., 1., 0., 1.], [0., 0., 1., 3.]];
        let heights = |surface: Surface, ground| -> Result<Vec<f32>> {
            let mut row = row(SURFACES | BURST);
            (row.emitter.rate, row.emitter.rate_cycles) = (vec![1.], 1);
            row.emitter.emit_direction = [[0., 0., 1.]; 2];
            row.emitter.emit_speed = [1.; 2];
            row.emitter.lifetime = [10.; 2];
            row.environment.surfaces = vec![surface];
            let mut host = TestHost::default();
            host.ground = ground;
            let mut graph = Graph::new(visual(row), &mut host)?;
            let (mut rng, mut mixer) = (ParticleRandom::new(1), ObjectSounds::default());
            graph.start(&mut mixer, Some(owner), &mut rng)?;
            let mut heights = Vec::new();
            for _ in 0..2 {
                graph.advance(0.25, owner, VIEW, &mut rng, &mut mixer, &mut host)?;
                graph.visit([1.; 4], &mut |_, d| heights.push(d.position[1]));
            }
            Ok(heights)
        };
        // 10 + 0.5 * 2 + 0.25 * 3 on the ground.
        let slope = Some([10., 0.5, 0.25]);
        let near = |found: Vec<f32>, wanted: [f32; 2]| {
            let close = found.iter().zip(wanted).all(|(a, b)| (a - b).abs() < 1e-4);
            assert!(found.len() == 2 && close, "{found:?} {wanted:?}");
        };
        near(heights(snow(2, Some(0.125)), slope)?, [12.125, 12.375]);
        near(heights(snow(2, None), slope)?, [12., 12.25]);
        // Without a placing flag nobody asks for the ground.
        near(
            heights(snow(SURFACE_COLLIDES, Some(5.)), None)?,
            [1.25, 1.5],
        );
        // Without a known ground the particle is not born.
        assert!(heights(snow(2, None), None)?.is_empty());
        assert!(emitter({
            let mut row = row(SURFACES);
            row.environment.surfaces = vec![snow(16, None)];
            row
        })
        .is_err());
        Ok(())
    }

    #[test]
    fn a_level_floor_surface_takes_at_most_its_height_point() {
        let floor = |points| {
            let mut row = row(SURFACES);
            row.environment.surfaces.push(Surface {
                flags: SURFACE_COLLIDES,
                id: LEVEL_FLOOR_SURFACE,
                bounce: 0.,
                slide: 1.,
                collision_radius: 0.,
                death_probability: 0.,
                pin_offset: 0.,
                hit_effect: String::new(),
                death_effect: String::new(),
                points,
            });
            emitter(row)
        };
        // As `fishLobsterInactive` lists it.
        assert!(floor(vec![[0.; 3]]).is_ok());
        assert!(floor(Vec::new()).is_ok());
        assert!(floor(vec![[0.; 3]; 2]).is_err());
    }

    /// A unit quad at height 0.5 whose normal faces down, as
    /// `ep6bubblecolumn_main` caps its column.
    fn lid(death_probability: f32) -> Surface {
        Surface {
            flags: SURFACE_COLLIDES,
            id: PLANE_SURFACE,
            bounce: 0.5,
            slide: 1.,
            collision_radius: 0.,
            death_probability,
            pin_offset: 0.,
            hit_effect: String::new(),
            death_effect: String::new(),
            points: vec![[0.5, -0.5, 0.5], [-1., 0., 0.], [0., 1., 0.]],
        }
    }

    #[test]
    fn a_plane_is_hit_only_inside_its_quad_and_against_its_normal() {
        let plane = Plane::new(&lid(1.), &FRAME);
        assert_eq!(plane.normal, [0., 0., -1.]);
        assert_eq!(plane.axis, 2);
        assert_eq!(
            plane.hit([0.1, 0.2, 0.4], [0.1, 0.2, 0.6], 0.),
            Some([0.1, 0.2, 0.5])
        );
        // Outside the quad, short of it, and leaving it the other way.
        assert_eq!(plane.hit([0.6, 0., 0.4], [0.6, 0., 0.6], 0.), None);
        assert_eq!(plane.hit([0., 0., 0.3], [0., 0., 0.4], 0.), None);
        assert_eq!(plane.hit([0., 0., 0.6], [0., 0., 0.4], 0.), None);
        // A sphere touches the plane a radius early, and one that already
        // overlaps it from the front is pushed back; one behind it is not.
        let near = plane.hit([0., 0., 0.3], [0., 0., 0.4], 0.125).map(|p| p[2]);
        assert!((near.unwrap_or(0.) - 0.375).abs() < 1e-6, "{near:?}");
        let inside = plane
            .hit([0., 0., 0.45], [0., 0., 0.55], 0.125)
            .map(|p| p[2]);
        assert!((inside.unwrap_or(0.) - 0.375).abs() < 1e-6, "{inside:?}");
        assert_eq!(plane.hit([0., 0., 0.55], [0., 0., 0.65], 0.125), None);
        // The touching point, not the centre, must lie inside the quad.
        assert!(plane.hit([0.45, 0., 0.3], [0.45, 0., 0.4], 0.125).is_some());
    }

    #[test]
    fn a_plane_kills_or_bounces_a_hit_particle() -> Result<()> {
        let mut host = TestHost::default();
        let mut random = ParticleRandom::new(12);
        for (chance, killed) in [(1., Some(1)), (0., None)] {
            let wall = Surface {
                id: WALL_SURFACE,
                points: Vec::new(),
                ..lid(1.)
            };
            let authored = [wall, lid(chance)];
            let surfaces = Surfaces::resolve(&FRAME, &authored, &mut host)?;
            let mut position = [0., 0., 0.6];
            let mut velocity = [0.3, 0., 1.];
            assert_eq!(
                surfaces.collide(
                    &authored,
                    Substep {
                        from: [0., 0., 0.4],
                        position: &mut position,
                        velocity: &mut velocity,
                        size: 1.,
                    },
                    &mut random,
                    &host,
                )?,
                killed
            );
            assert_eq!(position, [0., 0., 0.5]);
            assert_eq!(
                velocity,
                if killed.is_some() {
                    [0.3, 0., 1.]
                } else {
                    [0.3, 0., -0.5]
                }
            );
        }
        Ok(())
    }

    #[test]
    fn detailed_emitter_bounces_at_the_registered_storey() -> Result<()> {
        let mut host = TestHost::default();
        host.lot = Some(Arc::new(super::super::surface::tests::building()?));
        let mut r = row(SURFACES | BURST);
        r.emitter.physics_type = 1;
        r.emitter.rate = vec![1.];
        let surface = |id| Surface {
            id,
            flags: 1,
            points: Vec::new(),
            bounce: 0.5,
            slide: 0.25,
            ..lid(0.)
        };
        r.environment.surfaces = vec![
            surface(WALL_SURFACE),
            surface(LEVEL_FLOOR_SURFACE),
            surface(WALL_SURFACE),
            surface(LEVEL_FLOOR_SURFACE),
        ];
        let mut e = emitter(r)?;
        let mut frame = FRAME;
        frame.pose[0][3] = 0.1;
        frame.pose[1][3] = 5.;
        frame.pose[2][3] = 0.1;
        let mut rng = ParticleRandom::new(1);
        let mut mixer = ObjectSounds::default();
        e.start(&mut rng);
        e.advance(0.01, &frame, VIEW, &mut rng, &mut mixer, &mut host)?;
        assert_eq!(e.particles.len(), 1);
        let p = &mut e.particles[0];
        p.position = [0., 0., 0.02];
        p.velocity = [1., 2., -4.];
        host.lot = None;
        e.advance(0.009, &frame, VIEW, &mut rng, &mut mixer, &mut host)?;
        assert_eq!(e.particles[0].position, [0., 0., 0.02]);
        assert_eq!(e.particles[0].velocity, [0.25, 0.5, 2.]);
        assert!(e.struck.is_empty());
        Ok(())
    }

    #[test]
    fn a_plane_caps_rising_particles() -> Result<()> {
        let rising = |surfaces: Vec<Surface>| -> Result<(Option<(usize, bool)>, f32)> {
            let mut row = row(SURFACES);
            row.emitter.physics_type = 1;
            row.emitter.emit_direction = [[0., 0., 1.]; 2];
            row.emitter.emit_speed = [1.; 2];
            row.environment.surfaces = surfaces;
            let mut e = emitter(row)?;
            e.start(&mut ParticleRandom::new(1));
            let counts = run(&mut e, &[0.1; 10])?;
            let top = e.particles.iter().map(|p| p.position[2]).fold(0., f32::max);
            Ok((counts.last().copied(), top))
        };
        let (open, open_top) = rising(Vec::new())?;
        let (capped, capped_top) = rising(vec![lid(1.)])?;
        assert_eq!(open, Some((10, true)));
        assert!(open_top > 0.9);
        // Particles live half a second before they reach the lid.
        assert_eq!(capped, Some((5, true)));
        assert!(capped_top <= 0.5);
        Ok(())
    }

    #[test]
    fn a_death_visual_starts_where_any_surface_killed_the_particle_and_lingers() -> Result<()> {
        let storey = Surface {
            id: LEVEL_FLOOR_SURFACE,
            points: vec![[0.5; 3]],
            ..lid(1.)
        };
        let mut indoors = FRAME;
        for (row, at) in indoors.pose.iter_mut().zip([0.25, 5., 0.1]) {
            row[3] = at;
        }
        // The storey test puts the particle back to where the substep began.
        for (surface, frame, heights) in [
            (lid(1.), FRAME, 0.499..0.501),
            (storey, indoors, 0.4..0.501),
        ] {
            death_visual(surface, &frame, heights)?;
        }
        Ok(())
    }

    fn death_visual(
        mut surface: Surface,
        frame: &Frame,
        heights: std::ops::Range<f32>,
    ) -> Result<()> {
        // The splash visual holds one emitter whose particles live 10 s.
        let mut splash = effect_with(Vec::new(), Vec::new());
        splash.emitters = vec![row(0)];
        splash.commands = vec![VisualCommand {
            placement: ComponentPlacement {
                lod: [1, 2],
                options: [1, 3],
                ..placement()
            },
            target: CommandTarget::Particle(0),
        }];
        let mut host = TestHost::default();
        host.lot = Some(Arc::new(super::super::surface::tests::building()?));
        host.effects.insert(
            "splash".into(),
            Arc::new(LoadedParticleEffect {
                effect: Arc::new(splash),
                textures: Default::default(),
            }),
        );
        let mut r = row(SURFACES | BURST);
        (r.emitter.rate, r.emitter.rate_cycles) = (vec![1.], 1);
        r.emitter.physics_type = 1;
        r.emitter.emit_direction = [[0., 0., 1.]; 2];
        r.emitter.emit_speed = [1.; 2];
        surface.death_effect = "splash".into();
        r.environment.surfaces = vec![surface];
        let mut e = Emitter::new(effect(vec![r]), 0, &placement(), &mut host)?;
        let (mut rng, mut mixer) = (ParticleRandom::new(1), ObjectSounds::default());
        e.start(&mut rng);
        for _ in 0..8 {
            e.advance(0.1, frame, VIEW, &mut rng, &mut mixer, &mut host)?;
        }
        assert!(e.particles.is_empty());
        assert_eq!(e.lingering.len(), 1);
        let at = e.lingering[0].pose.map(|row| row[3]);
        // The Swarm up axis is the world Y axis.
        let origin = frame.pose.map(|row| row[3]);
        assert!(heights.contains(&(at[1] - origin[1])), "{at:?}");
        assert!((at[0] - origin[0]).abs() < 1e-6, "{at:?}");
        assert!(e.is_active());
        e.stop(true);
        e.stop_lingering(&mut mixer);
        assert!(e.lingering.is_empty() && !e.is_active());
        Ok(())
    }
}
