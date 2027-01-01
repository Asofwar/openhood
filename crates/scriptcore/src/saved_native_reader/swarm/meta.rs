//! Kind 2 Swarm components: every particle carries a named child visual.
//!
//! `docs/formats/swarm.md` describes the TS3W 1.67.2 metaparticle component.
//! Particles live in the Swarm basis of the owning effect, after the
//! component's own placement has been applied.

use std::sync::Arc;

use anyhow::{ensure, Context, Result};
use oh_assets::swarm::LoadedParticleEffect;
use oh_audio::ObjectSounds;
use oh_formats::swarm::{ComponentPlacement, Metaparticle, ParticleEffect, PathPoint, RandomWalk};
use oh_world::particles::{ParticleDrawable, ParticlePose, ParticleRandom};

use super::emitter::{frame_heading, screw, smoothed_heading, wiggle, NO_HEADING};
use super::graph::{compose, Graph, Host, View};
use super::surface::{
    place_on_ground, report_groundless, supported_contact, supported_ground, Substep, Surfaces,
};

/// Integration steps never exceed one fifteenth of a second.
const STEP: f32 = 1. / 15.;

const BURST: u64 = 1 << 0;
const MAINTAIN: u64 = 1 << 1;
const HOLD_LAST_CYCLE: u64 = 1 << 2;
/// A newborn lies half its size ahead of its place, along its way.
const LEAD: u64 = 1 << 3;
const ELLIPSOID_VOLUME: u64 = 1 << 4;
const EMIT_BY_SCALE: u64 = 1 << 8;
const EMIT_BY_AREA: u64 = 1 << 9;
const EMIT_BY_VOLUME: u64 = 1 << 10;
const SIZE_BY_SCALE: u64 = 1 << 11;
pub(super) const SURFACES: u64 = 1 << 12;
/// Both walks bend the force of the whole component.
const COMMON_WALKS: u64 = 1 << 19;
const PARTICLE_WALKS: u64 = 1 << 20;
const RANDOM_WALK_START: u64 = 1 << 21;
const ATTRACTOR: u64 = 1 << 23;
const ATTRACTOR_ORIGIN: u64 = 1 << 24;
const TRACTOR: u64 = 1 << 25;
const FOLLOW_PATH: u64 = 1 << 26;
const KILL_ON_CYCLE: u64 = 1 << 30;
const CLAMP_TO_CYCLE: u64 = 1 << 31;
const RADIAL_SCREW: u64 = 1 << 32;
const SUPPORTED: u64 = BURST
    | MAINTAIN
    | HOLD_LAST_CYCLE
    | LEAD
    | ELLIPSOID_VOLUME
    | EMIT_BY_SCALE
    | EMIT_BY_AREA
    | EMIT_BY_VOLUME
    | SIZE_BY_SCALE
    | SURFACES
    | COMMON_WALKS
    | PARTICLE_WALKS
    | RANDOM_WALK_START
    | ATTRACTOR
    | ATTRACTOR_ORIGIN
    | TRACTOR
    | FOLLOW_PATH
    | KILL_ON_CYCLE
    | CLAMP_TO_CYCLE
    | RADIAL_SCREW;
/// Flags that select the substepped integrator.
const DETAILED_MOTION: u64 = SURFACES | (1 << 13) | PARTICLE_WALKS | ATTRACTOR | TRACTOR;

/// Rejects authored features that this runtime does not reproduce.
pub(super) fn validate(m: &Metaparticle, placement: &ComponentPlacement) -> Result<()> {
    ensure!(
        m.flags & !SUPPORTED == 0,
        "unsupported metaparticle flags {:#x}",
        m.flags & !SUPPORTED
    );
    ensure!(
        m.align_mode <= 4,
        "unsupported metaparticle alignment {}",
        m.align_mode
    );
    let env = &m.environment;
    ensure!(
        m.wind == 0.
            && m.gravity == 0.
            && m.bank == 0.
            && (m.path.is_empty() || m.flags & (FOLLOW_PATH | TRACTOR) != 0)
            && env.bloom[0] == 0
            && env.bloom[2] == 0
            && env.loop_box_color.is_empty()
            && env.loop_box_alpha.is_empty()
            && env.force_map == u64::MAX
            && env.emit_rate_map == u64::MAX
            && env.emit_color_map == u64::MAX,
        "unsupported metaparticle environment, path or bank"
    );
    for surface in &env.surfaces {
        ensure!(
            (supported_contact(surface) || supported_ground(surface))
                && surface.hit_effect.is_empty(),
            "unsupported metaparticle surface {:#x}",
            surface.id
        );
    }
    ensure!(
        m.flags & COMMON_WALKS == 0 || m.random_walks.iter().all(|walk| walk.time[1] > 0.),
        "metaparticle random walk without a period"
    );
    ensure!(
        m.flags & SURFACES == 0 || !env.surfaces.is_empty(),
        "metaparticle surface flag without surfaces"
    );
    ensure!(
        !m.rate.is_empty() && m.rate_period > 0.,
        "invalid metaparticle rate"
    );
    ensure!(
        placement.flags & !(super::emitter::LINK | super::emitter::LINK_END | 8 | 16 | 32) == 0
            && placement.app_flags_mask == 0
            && placement.emit_scale[0] == placement.emit_scale[1]
            && placement.size_scale[0] == placement.size_scale[1]
            && placement.alpha_scale[0] == placement.alpha_scale[1],
        "unsupported metaparticle placement modifiers"
    );
    Ok(())
}

/// Per-frame inputs of one occurrence.
#[derive(Clone, Copy)]
pub(super) struct Frame {
    /// The moving frame the particles live in, in the convention of [`Graph`].
    /// TS3W has one only aboard a houseboat; everywhere else it is the world.
    pub(super) pose: ParticlePose,
    /// The component transform in the Swarm basis of `pose`.
    pub(super) local: ParticlePose,
    /// Emit, size and alpha multipliers of the current LOD band.
    pub(super) lod: [f32; 3],
}

#[derive(Clone, Copy, Default)]
pub(super) struct Walk {
    pub(super) timer: f32,
    vertical: f32,
    horizontal: f32,
    heading: f32,
    pitch: f32,
    index: usize,
}

impl Walk {
    /// Initializes the walk from the emission direction and schedules its first turn.
    pub(super) fn new(
        desc: &RandomWalk,
        direction: [f32; 3],
        scheduled: bool,
        rng: &mut ParticleRandom,
    ) -> Self {
        let [x, y, z] = direction;
        let (heading, pitch) = if x * x + y * y < 1e-6 {
            (
                0.,
                if z < 0. {
                    -std::f32::consts::FRAC_PI_2
                } else {
                    std::f32::consts::FRAC_PI_2
                },
            )
        } else {
            let length = (x * x + y * y + z * z).sqrt();
            (fast_atan2(y, x), (z / length).asin())
        };
        let mut walk = Self {
            heading,
            pitch,
            ..Self::default()
        };
        if scheduled {
            walk.timer = rng.uniform(desc.time);
            walk.set_strength(desc, rng.uniform(desc.strength));
        } else {
            walk.reroll(desc, rng);
        }
        walk
    }

    fn set_strength(&mut self, desc: &RandomWalk, strength: f32) {
        if desc.mix < 0.5 {
            self.horizontal = strength;
            self.vertical = desc.mix * strength * 2.;
        } else {
            self.horizontal = (1. - desc.mix) * strength * 2.;
            self.vertical = strength;
        }
    }

    /// Chooses the next turn interval, force and angles, then applies the stored turn offset.
    pub(super) fn reroll(&mut self, desc: &RandomWalk, rng: &mut ParticleRandom) {
        const TAU: f32 = std::f32::consts::TAU;
        self.timer += rng.uniform(desc.time);
        let strength = rng.uniform(desc.strength);
        self.set_strength(desc, strength);
        let turn = |angle: &mut f32, rng: &mut ParticleRandom| {
            let range = desc.turn_range + 1e-5;
            let r = rng.uniform([-range, range]);
            *angle += TAU * r;
            *angle += if r < 0. { -TAU } else { TAU } * desc.turn_offset;
        };
        if desc.mix < 1. {
            turn(&mut self.heading, rng);
        }
        if desc.mix > 0. {
            turn(&mut self.pitch, rng);
        }
        let count = desc.turn_offsets.len();
        if count != 0 && self.index < count {
            self.heading += TAU * desc.turn_offsets[self.index];
            if self.heading > TAU {
                self.heading -= TAU;
            }
            if self.heading < -TAU {
                self.heading += TAU;
            }
            self.index += 1;
            if self.index >= count {
                self.index = match desc.loop_type {
                    0 => 0,
                    1 => count - 1,
                    _ => count,
                };
            }
        }
    }

    /// Adds the horizontal and vertical components of the random walk to the force.
    pub(super) fn apply(&self, force: &mut [f32; 3]) {
        let (v, h) = (self.vertical, self.horizontal);
        if v == 0. {
            if h != 0. {
                force[0] += h * self.heading.cos();
                force[1] += h * self.heading.sin();
            }
        } else if h == 0. {
            force[2] += v * self.pitch.sin();
        } else {
            let (sp, cp) = self.pitch.sin_cos();
            force[0] += h * cp * self.heading.cos();
            force[1] += h * cp * self.heading.sin();
            force[2] += v * sp;
        }
    }
}

pub(super) struct Particle {
    /// Queued state changes select the path for the next birth only.
    born_in: usize,
    age: f32,
    lifetime: f32,
    /// Turns about the local up axis; `None` when the frame follows velocity.
    heading: Option<f32>,
    /// Heading that lags behind the velocity, in turns.
    lagging: f32,
    /// Multiplies the pitch, roll and heading curves of the row.
    turn: f32,
    position: [f32; 3],
    velocity: [f32; 3],
    size: f32,
    alpha: f32,
    color: [f32; 3],
    walks: [Walk; 2],
    child: Option<Child>,
    killed_by: Option<usize>,
}

/// When the last particle of the row is dead at the latest, or `None` if only
/// a stop ends it. What its child visuals still show then is not counted.
pub(super) fn lifespan(m: &Metaparticle) -> Option<f32> {
    let endless = m.flags & (MAINTAIN | CLAMP_TO_CYCLE) != 0
        || m.flags & (BURST | HOLD_LAST_CYCLE) == HOLD_LAST_CYCLE;
    if endless {
        return None;
    }
    let cycles = [m.rate_period, m.rate_cycles as f32];
    let burst = m.flags & BURST != 0;
    super::emitter::emission_span(
        cycles,
        burst,
        m.emit.delay,
        m.emit.retrigger,
        m.emit.lifetime,
    )
}

/// A started child visual and the world pose it was last given.
pub(super) struct Child {
    pub(super) graph: Graph,
    /// The moving frame of its holder; `None` for a visual left in the world.
    pub(super) outer: Option<ParticlePose>,
    /// Its place in that frame.
    pub(super) pose: ParticlePose,
}

impl Child {
    /// Starts a visual where a particle died, under the owner's pose; it
    /// lives on until it finishes.
    pub(super) fn at_death(
        source: Arc<LoadedParticleEffect>,
        owner: ParticlePose,
        position: [f32; 3],
        rng: &mut ParticleRandom,
        mixer: &mut ObjectSounds,
        host: &mut dyn Host,
    ) -> Result<Self> {
        let mut graph = Graph::again(source, host)?;
        let pose = child_pose(owner, &placed(position));
        graph.start(mixer, Some(pose), rng)?;
        Ok(Self {
            graph,
            outer: None,
            pose,
        })
    }

    /// Its pose in the world.
    pub(super) fn world(&self) -> ParticlePose {
        self.outer
            .map_or(self.pose, |outer| compose(outer, self.pose))
    }

    pub(super) fn advance(
        &mut self,
        seconds: f32,
        view: View,
        rng: &mut ParticleRandom,
        mixer: &mut ObjectSounds,
        host: &mut dyn Host,
    ) -> Result<()> {
        let place = [self.outer.unwrap_or(super::graph::IDENTITY), self.pose];
        self.graph
            .advance_in(seconds, place, view, rng, mixer, host)
    }
}

pub(super) struct Meta {
    effect: Arc<ParticleEffect>,
    index: usize,
    controls: super::parameters::Controls,
    states: std::collections::VecDeque<usize>,
    state_now: Option<usize>,
    path_edit: Option<Box<[f32]>>,
    path: Vec<PathPoint>,
    path_local: ParticlePose,
    /// The placement's emit, size and alpha multipliers.
    scales: [f32; 3],
    component: Option<Arc<LoadedParticleEffect>>,
    death: Option<Arc<LoadedParticleEffect>>,
    surface_deaths: Vec<Option<Arc<LoadedParticleEffect>>>,
    active: bool,
    /// Particles for the linked metaparticle since the graph last looked.
    pub(super) handoff: Vec<Particle>,
    /// The last start was hard. Visuals that its particles change to when
    /// they go on in the next metaparticle start hard too.
    pub(super) hard_start: bool,
    /// A hard start waits for its first update.
    preroll: bool,
    /// Set when the linked metaparticle must wind down too.
    pub(super) release_link: bool,
    pub(super) linked: bool,
    /// Whether it only continues the particles of another metaparticle.
    pub(super) receiver: bool,
    stopping: bool,
    hard_stop: bool,
    /// Emission time, which also drives wiggles.
    clock: f64,
    phase: f64,
    cycle: u32,
    credit: f32,
    delay: f32,
    /// Oldest first; the authored list keeps the newest at its head.
    particles: Vec<Particle>,
    lingering: Vec<Child>,
    /// Resolved once, on the first update with surfaces.
    surfaces: Option<Surfaces>,
    walks: [Walk; 2],
    // Per-update state.
    emit: f32,
    size: f32,
    alpha: f32,
    force: [f32; 3],
    attractor: [f32; 3],
}

impl Meta {
    pub(super) fn new(
        effect: Arc<ParticleEffect>,
        index: usize,
        placement: &ComponentPlacement,
        host: &mut dyn Host,
    ) -> Result<Self> {
        let m = effect
            .metaparticles
            .get(index)
            .context("invalid metaparticle reference")?;
        let component = super::graph::resolve(host, &m.component)?;
        let death = super::graph::resolve_ownerless(host, &m.death_component)?;
        validate(m, placement)?;
        let surface_deaths = m
            .environment
            .surfaces
            .iter()
            .map(|s| super::graph::resolve_ownerless(host, &s.death_effect))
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
            states: Default::default(),
            state_now: None,
            path_edit: None,
            path: Vec::new(),
            path_local: super::graph::IDENTITY,
            component,
            death,
            surface_deaths,
            active: false,
            handoff: Vec::new(),
            hard_start: false,
            preroll: false,
            release_link: false,
            linked: false,
            receiver: false,
            stopping: false,
            hard_stop: false,
            clock: 0.,
            phase: 0.,
            cycle: 0,
            credit: 0.,
            delay: 0.,
            particles: Vec::new(),
            lingering: Vec::new(),
            surfaces: None,
            walks: [Walk::default(); 2],
            emit: 1.,
            size: 1.,
            alpha: 1.,
            force: [0.; 3],
            attractor: [0.; 3],
        })
    }

    fn desc(&self) -> &Metaparticle {
        &self.effect.metaparticles[self.index]
    }

    pub(super) fn floats(&mut self, id: i32, values: &[f32]) {
        if matches!(id, 0 | 2..=6 | 8 | 10..=12) {
            self.controls.floats(id, values, 0);
        } else if id == 14 {
            self.path_edit = Some(values.into());
        } else {
            for child in self.particles.iter_mut().filter_map(|p| p.child.as_mut()) {
                child.graph.float_parameter(id, values);
            }
        }
    }

    pub(super) fn integers(&mut self, id: i32, values: &[i32]) {
        // The metaparticle carries the model ID, independent of the child's selector.
        if id == 0 {
            self.controls
                .integers(id, &values[..values.len().min(1)], 0);
        } else {
            self.controls.integers(id, values, 0);
            if id == 2 {
                return;
            }
        }
        for child in self.particles.iter_mut().filter_map(|p| p.child.as_mut()) {
            child.graph.integer_parameter(id, values);
        }
    }

    pub(super) fn set_state(&mut self, index: usize, hard: bool) {
        if hard {
            self.state_now = Some(index);
        } else {
            self.states.push_back(index);
        }
    }

    /// Lets the component begin with another row than its first state.
    pub(super) fn begin_with(&mut self, index: usize) {
        self.states.clear();
        self.state_now = Some(index);
    }

    fn select_state(&mut self, host: &mut dyn Host, index: usize) -> Result<()> {
        if index == self.index {
            return Ok(());
        }
        let row = self
            .effect
            .metaparticles
            .get(index)
            .context("invalid metaparticle state")?;
        let component = super::graph::resolve(host, &row.component)?;
        let death = super::graph::resolve_ownerless(host, &row.death_component)?;
        let surface_deaths = row
            .environment
            .surfaces
            .iter()
            .map(|s| super::graph::resolve_ownerless(host, &s.death_effect))
            .collect::<Result<_>>()?;
        self.index = index;
        self.component = component;
        self.death = death;
        self.surface_deaths = surface_deaths;
        self.surfaces = None;
        Ok(())
    }

    /// Starts a fresh emission cycle with the zero argument used by scripts.
    pub(super) fn start(&mut self, rng: &mut ParticleRandom) {
        if self.component.is_none() {
            return;
        }
        let m = &self.effect.metaparticles[self.state_now.unwrap_or(self.index)];
        self.clock = 0.;
        self.phase = 0.;
        self.stopping = false;
        self.active = true;
        self.cycle = 0;
        self.credit = 0.;
        self.force = m.directional_force;
        if m.flags & COMMON_WALKS != 0 {
            let direction = box_sample(m.emit.direction[0], m.emit.direction[1], rng);
            let scheduled = m.flags & RANDOM_WALK_START != 0;
            for (walk, desc) in self.walks.iter_mut().zip(&m.random_walks) {
                *walk = Walk::new(desc, direction, scheduled, rng);
            }
        }
        self.delay = if m.emit.delay[0] >= 0. {
            rng.uniform(m.emit.delay)
        } else if m.emit.retrigger[0] >= 0. {
            rng.uniform(m.emit.retrigger)
        } else {
            0.
        };
        self.hard_stop = false;
        self.hard_start = false;
        self.preroll = false;
    }

    /// A hard start adds the authored preroll to the first update. Without a
    /// flag that keeps the last cycle, limited cycles are over and it does
    /// not start.
    pub(super) fn start_hard(&mut self, rng: &mut ParticleRandom) {
        let m = &self.effect.metaparticles[self.state_now.unwrap_or(self.index)];
        if m.rate_cycles > 0 && m.flags & (HOLD_LAST_CYCLE | CLAMP_TO_CYCLE) == 0 {
            return;
        }
        self.start(rng);
        self.hard_start = true;
        self.preroll = true;
    }

    /// Stops emission. A hard stop also ends active children and lingering visuals.
    pub(super) fn stop(&mut self, hard: bool, mixer: &mut ObjectSounds) {
        self.hard_stop = hard;
        self.stopping = !hard;
        if hard {
            self.active = false;
            for particle in std::mem::take(&mut self.particles) {
                if let Some(mut child) = particle.child {
                    child.graph.stop(true, mixer);
                }
            }
            for mut child in self.lingering.drain(..) {
                child.graph.stop(true, mixer);
            }
        }
    }

    #[cfg(test)]
    pub(super) fn rocks(&self) -> usize {
        self.particles.len()
    }

    pub(super) fn is_active(&self) -> bool {
        self.active
    }

    /// Continues particles of the metaparticle before it, at zero age and with
    /// a new lifetime. They keep their visuals unless this row names another
    /// one: then the old visual goes at once and the new one starts there.
    pub(super) fn receive(
        &mut self,
        particles: Vec<Particle>,
        hard: bool,
        rng: &mut ParticleRandom,
        mixer: &mut ObjectSounds,
        host: &mut dyn Host,
    ) -> Result<()> {
        let effect = self.effect.clone();
        let visual = effect.metaparticles[self.index].component.as_str();
        for mut particle in particles {
            let before = &effect.metaparticles[particle.born_in].component;
            if !visual.is_empty() && !visual.eq_ignore_ascii_case(before) {
                if let Some(mut old) = particle.child.take() {
                    old.graph.stop(true, mixer);
                    if let Some(source) = &self.component {
                        let mut graph = Graph::again(source.clone(), host)?;
                        if let Some(model) = self.controls.model {
                            graph.integer_parameter(0, &[model as i32]);
                        }
                        graph.start_with(hard, mixer, Some(old.world()), rng)?;
                        particle.child = Some(Child { graph, ..old });
                    }
                }
            }
            particle.age = 0.;
            particle.lifetime = rng.uniform(self.desc().emit.lifetime) * self.controls.life;
            particle.born_in = self.index;
            if !self.active {
                self.start(rng);
            }
            self.particles.push(particle);
        }
        Ok(())
    }

    /// Advances existing particles before emitting new ones and updating their children.
    pub(super) fn advance(
        &mut self,
        mut dt: f32,
        frame: &Frame,
        view: View,
        rng: &mut ParticleRandom,
        mixer: &mut ObjectSounds,
        host: &mut dyn Host,
    ) -> Result<()> {
        if let Some(index) = self.state_now.take() {
            self.select_state(host, index)?;
        }
        if !self.active {
            return Ok(());
        }
        let effect = self.effect.clone();
        let m = &effect.metaparticles[self.index];
        let frame =
            &self
                .controls
                .motion_frame(*frame, m.directional_force, m.emit.lifetime, m.emit.speed);
        self.path_local = frame.local;
        if let Some(values) = self.path_edit.take() {
            self.path = super::parameters::path(&values, frame, m.emit.speed[0]);
        }
        if std::mem::take(&mut self.preroll) {
            // Unlike an emitter, it does so with `CLAMP_TO_CYCLE` too.
            dt += m.emit.preroll;
        }
        if m.flags & CLAMP_TO_CYCLE != 0 && !self.stopping {
            let left = ((1. - self.phase) * f64::from(m.rate_period)) as f32 - 0.01;
            if left <= 0. {
                dt = 0.;
            } else if dt > left {
                dt = left;
            }
        }
        let [lod_emit, lod_size, lod_alpha] = frame.lod;
        self.emit = self.scales[0] * lod_emit * self.controls.emit;
        self.size = self.scales[1] * lod_size * self.controls.size;
        self.alpha = self.scales[2] * lod_alpha * self.controls.alpha;
        if m.flags & ATTRACTOR_ORIGIN != 0 {
            self.attractor = transform_point(&frame.local, m.attractor_origin);
        } else if let Some(point) = self.controls.attractor_in(frame) {
            self.attractor = point;
        }
        self.clock += f64::from(dt);
        // Gravity and wind are zero in every accepted row.
        self.force = m.directional_force;
        if m.flags & COMMON_WALKS != 0 {
            for walk in &self.walks {
                walk.apply(&mut self.force);
            }
        }
        if let Some(surfaces) = &mut self.surfaces {
            surfaces.follow(frame);
        } else if m.flags & SURFACES != 0 {
            self.surfaces = Some(Surfaces::resolve(frame, &m.environment.surfaces, host)?);
        }
        let mut index = self.particles.len();
        while index > 0 {
            index -= 1;
            if !self.step(index, dt, rng, host)? {
                let particle = self.particles.remove(index);
                self.die(particle, frame, rng, mixer, host)?;
            }
        }
        if !self.stopping && !self.receiver {
            let mut time = dt;
            let mut emit = true;
            if self.delay > 0. {
                self.delay -= dt;
                if self.delay > 0. {
                    emit = false;
                } else {
                    time = -self.delay;
                }
            }
            if emit {
                if m.emit.preroll > 0.01 && time > m.emit.preroll - 0.01 {
                    time = m.emit.preroll - 0.01;
                }
                if m.flags & MAINTAIN != 0 {
                    self.maintain(time, frame, rng, mixer, host)?;
                } else if m.flags & BURST != 0 {
                    self.burst(time, frame, rng, mixer, host)?;
                } else {
                    self.continuous(time, frame, rng, mixer, host)?;
                }
            }
        }
        self.update_children(dt, frame, view, rng, mixer, host)?;
        for child in &mut self.lingering {
            child.outer = child.outer.map(|_| frame.pose);
            child.advance(dt, view, rng, mixer, host)?;
        }
        self.lingering.retain(|child| child.graph.is_live());
        if m.flags & COMMON_WALKS != 0 {
            for (walk, desc) in self.walks.iter_mut().zip(&m.random_walks) {
                walk.timer -= dt;
                while walk.timer < 0. {
                    walk.reroll(desc, rng);
                }
            }
        }
        if self.stopping && self.particles.is_empty() && self.lingering.is_empty() {
            self.active = false;
            self.release_link = self.linked;
        }
        Ok(())
    }

    /// Advances one particle and returns `false` when it dies.
    #[allow(clippy::needless_range_loop)]
    fn step(
        &mut self,
        index: usize,
        dt: f32,
        rng: &mut ParticleRandom,
        host: &dyn Host,
    ) -> Result<bool> {
        let effect = self.effect.clone();
        let m = &effect.metaparticles[self.index];
        let force = self.force;
        let attractor = self.attractor;
        let particle = &mut self.particles[index];
        let path = if self.path.is_empty() {
            &effect.metaparticles[particle.born_in].path
        } else {
            &self.path
        };
        if m.flags & FOLLOW_PATH != 0 {
            particle.age += dt;
            return Ok(super::emitter::sample_path(
                path,
                (particle.age, particle.lifetime),
                (&mut particle.position, &mut particle.velocity),
                &self.path_local,
                m.emit.volume,
                m.emit.direction,
                m.emit.speed[0],
            ));
        }
        if m.flags & DETAILED_MOTION == 0 && m.drag * dt <= 0.05 {
            // Use one trapezoidal step for simple motion.
            particle.age += dt;
            if particle.age >= particle.lifetime {
                return Ok(false);
            }
            let damping = 1. - m.drag * dt;
            for axis in 0..3 {
                let before = particle.velocity[axis];
                let after = (before + force[axis] * dt) * damping;
                particle.velocity[axis] = after;
                particle.position[axis] += (after + before) * 0.5 * dt;
            }
            return Ok(true);
        }
        // Limit each motion substep to a fifteenth of a second.
        particle.age += dt;
        if particle.age >= particle.lifetime {
            return Ok(false);
        }
        let mut remaining = dt;
        loop {
            let h = remaining.min(STEP);
            let before = particle.position;
            if m.flags & TRACTOR == 0
                || !steer_to_path(particle, path, &self.path_local, h, m.tractor_reset_speed)
            {
                for axis in 0..3 {
                    particle.position[axis] += particle.velocity[axis] * h;
                }
            }
            let mut f = force;
            if m.flags & PARTICLE_WALKS != 0 {
                for walk in &mut particle.walks {
                    walk.timer -= h;
                }
                for (walk, desc) in particle.walks.iter_mut().zip(&m.random_walks) {
                    if walk.timer < 0. {
                        walk.reroll(desc, rng);
                    }
                    walk.apply(&mut f);
                }
            }
            for axis in 0..3 {
                f[axis] += m.global_force[axis];
            }
            if m.flags & ATTRACTOR != 0 {
                // The attractor origin flag gives the radial force unit weight.
                let delta: [f32; 3] = std::array::from_fn(|i| attractor[i] - particle.position[i]);
                let squared = delta.iter().map(|v| v * v).sum::<f32>();
                if squared > 0. {
                    let distance = squared.sqrt();
                    if m.attractor.kill_range > distance {
                        return Ok(false);
                    }
                    let t = (distance / m.attractor.range).min(1.);
                    let weight = if m.flags & ATTRACTOR_ORIGIN != 0 {
                        1.
                    } else {
                        self.controls.weight.unwrap_or_default()
                    };
                    let strength = sample(&m.attractor.strength, t, 0.) * weight;
                    for axis in 0..3 {
                        f[axis] += delta[axis] / distance * strength;
                    }
                }
            }
            let damping = 1. - m.drag * h;
            for axis in 0..3 {
                particle.velocity[axis] = (particle.velocity[axis] + f[axis] * h) * damping;
            }
            if let Some(surfaces) = &self.surfaces {
                if let Some(surface) = surfaces.collide(
                    &m.environment.surfaces,
                    Substep {
                        from: before,
                        position: &mut particle.position,
                        velocity: &mut particle.velocity,
                        size: particle.size * sample(&m.size, particle.age / particle.lifetime, 1.),
                    },
                    rng,
                    host,
                )? {
                    particle.killed_by = Some(surface);
                    return Ok(false);
                }
            }
            remaining -= h;
            if remaining <= 0. {
                return Ok(true);
            }
        }
    }

    /// Initializes a particle and returns `None` if it has no ground to lie on.
    fn spawn(
        &mut self,
        frame: &Frame,
        rng: &mut ParticleRandom,
        mixer: &mut ObjectSounds,
        host: &mut dyn Host,
    ) -> Result<Option<Particle>> {
        if let Some(index) = self.states.pop_front() {
            self.select_state(host, index)?;
        }
        let effect = self.effect.clone();
        let m = &effect.metaparticles[self.index];
        let mut lifetime = rng.uniform(m.emit.lifetime) * self.controls.life;
        let path = if self.path.is_empty() {
            &m.path
        } else {
            &self.path
        };
        let first = path
            .first()
            .filter(|point| m.flags & FOLLOW_PATH != 0 && point.time == 0.);
        let mut lead = 0.;
        let (mut position, mut velocity, direction) = if let Some(point) = first {
            if let Some(last) = path.last().filter(|p| p.time > 0.) {
                lifetime = last.time;
            }
            (point.position, point.velocity, point.velocity)
        } else {
            let [lo, hi] = m.emit.volume;
            let position = match m.emit.torus_width {
                Some(width) if width >= 0. => torus(lo, hi, width, rng),
                _ if m.flags & ELLIPSOID_VOLUME != 0 => ellipsoid(lo, hi, rng),
                _ => box_sample(lo, hi, rng),
            };
            let direction = box_sample(m.emit.direction[0], m.emit.direction[1], rng);
            let speed = rng.uniform(m.emit.speed) * self.controls.speed;
            if m.flags & LEAD != 0 && speed != 0. {
                lead = sample(&m.size, 0., 1.) * 0.5 / speed;
            }
            let squared = direction.iter().map(|v| v * v).sum::<f32>();
            let mut velocity = if squared > 0. {
                direction.map(|v| v * (speed / squared.sqrt()))
            } else {
                direction
            };
            if m.radial_force != 0. {
                let offset: [f32; 3] =
                    std::array::from_fn(|i| position[i] - m.radial_force_location[i]);
                let squared = offset.iter().map(|v| v * v).sum::<f32>();
                if squared > 1e-6 {
                    let scale = m.radial_force / squared.sqrt();
                    for axis in 0..3 {
                        velocity[axis] += offset[axis] * scale;
                    }
                }
            }
            (position, velocity, direction)
        };
        let vary = |v: f32, rng: &mut ParticleRandom| rng.uniform([1. - v, 1. + v]);
        let mut size = vary(m.size_variation, rng);
        let alpha = vary(m.alpha_variation, rng);
        let color = [
            vary(m.color_variation[0], rng),
            vary(m.color_variation[1], rng),
            vary(m.color_variation[2], rng),
        ];
        // The three variations share one factor: each one draws, the last wins.
        let mut turn = 1.;
        for v in m.orientation_variation {
            turn = if v > 0. { rng.uniform([-v, v]) } else { 1. };
        }
        let (rotation, scale) = split(&frame.local);
        if m.flags & SIZE_BY_SCALE != 0 {
            size *= scale;
        }
        position = transform_point(&frame.local, position);
        if m.flags & SURFACES != 0 {
            let surfaces = &m.environment.surfaces;
            let water = self.surfaces.as_ref().and_then(Surfaces::water);
            if let Err(error) = place_on_ground(surfaces, water, frame, &mut position, host) {
                report_groundless(&error);
                return Ok(None);
            }
        }
        velocity = rotate(&rotation, velocity);
        for axis in 0..3 {
            position[axis] += velocity[axis] * lead;
        }
        let heading = (m.align_mode <= 1)
            .then(|| fast_atan2(rotation[1][0], rotation[0][0]) / std::f32::consts::TAU);
        if m.align_mode == 1 {
            turn += heading.unwrap_or_default();
        }
        let child = match &self.component {
            Some(source) => {
                let mut graph = Graph::again(source.clone(), host)?;
                if let Some(model) = self.controls.model {
                    graph.integer_parameter(0, &[model as i32]);
                }
                if let Some(first) = self.controls.first_frame {
                    graph.integer_parameter(2, &[i32::from(first)]);
                }
                let mut child = Child {
                    graph,
                    outer: Some(frame.pose),
                    pose: super::graph::from_swarm(placed(position)),
                };
                let pose = child.world();
                child.graph.start(mixer, Some(pose), rng)?;
                Some(child)
            }
            None => None,
        };
        let walks = if m.flags & PARTICLE_WALKS != 0 {
            let scheduled = m.flags & RANDOM_WALK_START != 0;
            [
                Walk::new(&m.random_walks[0], direction, scheduled, rng),
                Walk::new(&m.random_walks[1], direction, scheduled, rng),
            ]
        } else {
            [Walk::default(); 2]
        };
        Ok(Some(Particle {
            born_in: self.index,
            age: 0.,
            lifetime,
            heading,
            lagging: NO_HEADING,
            turn,
            position,
            velocity,
            size,
            alpha,
            color,
            walks,
            child,
            killed_by: None,
        }))
    }

    /// Creates, advances and keeps one particle, or retires it at once.
    fn birth(
        &mut self,
        age: f32,
        frame: &Frame,
        rng: &mut ParticleRandom,
        mixer: &mut ObjectSounds,
        host: &mut dyn Host,
    ) -> Result<()> {
        let Some(particle) = self.spawn(frame, rng, mixer, host)? else {
            return Ok(());
        };
        self.particles.push(particle);
        let index = self.particles.len() - 1;
        if !self.step(index, age, rng, host)? {
            let particle = self.particles.remove(index);
            self.die(particle, frame, rng, mixer, host)?;
        }
        Ok(())
    }

    /// Stops the child visual and starts any death effect unless this is a hard stop.
    fn die(
        &mut self,
        particle: Particle,
        frame: &Frame,
        rng: &mut ParticleRandom,
        mixer: &mut ObjectSounds,
        host: &mut dyn Host,
    ) -> Result<()> {
        if self.linked
            && (particle.age >= particle.lifetime || self.desc().flags & KILL_ON_CYCLE != 0)
        {
            self.handoff.push(particle);
            return Ok(());
        }
        // The surface can start a visual in addition to the generic death
        // component. Expiry, a hard stop and an attractor do not trigger it.
        if let Some(source) = particle
            .killed_by
            .and_then(|i| self.surface_deaths[i].as_ref())
            .filter(|_| !self.hard_stop)
        {
            self.lingering.push(Child::at_death(
                source.clone(),
                frame.pose,
                particle.position,
                rng,
                mixer,
                host,
            )?);
        }
        if let Some(mut child) = particle.child {
            child.graph.stop(self.hard_stop, mixer);
            if !self.hard_stop && child.graph.is_live() {
                self.lingering.push(child);
            }
        }
        if let (Some(source), false) = (&self.death, self.hard_stop) {
            self.lingering.push(Child::at_death(
                source.clone(),
                frame.pose,
                particle.position,
                rng,
                mixer,
                host,
            )?);
        }
        Ok(())
    }

    fn emission_scale(&self, frame: &Frame) -> f32 {
        let m = self.desc();
        let (_, scale) = split(&frame.local);
        if m.flags & EMIT_BY_SCALE != 0 {
            self.emit * scale
        } else if m.flags & EMIT_BY_AREA != 0 {
            self.emit * scale * scale
        } else if m.flags & EMIT_BY_VOLUME != 0 {
            self.emit * scale * scale * scale
        } else {
            self.emit
        }
    }

    fn kill_all(
        &mut self,
        frame: &Frame,
        rng: &mut ParticleRandom,
        mixer: &mut ObjectSounds,
        host: &mut dyn Host,
    ) -> Result<()> {
        for particle in std::mem::take(&mut self.particles) {
            self.die(particle, frame, rng, mixer, host)?;
        }
        Ok(())
    }

    /// Distributes births over the emission cycle according to the rate curve.
    fn continuous(
        &mut self,
        mut remaining: f32,
        frame: &Frame,
        rng: &mut ParticleRandom,
        mixer: &mut ObjectSounds,
        host: &mut dyn Host,
    ) -> Result<()> {
        let effect = self.effect.clone();
        let m = &effect.metaparticles[self.index];
        let scale = self.emission_scale(frame);
        let period = f64::from(m.rate_period);
        let cycles = m.rate_cycles;
        while remaining > 0. {
            let mut step = remaining.min(STEP);
            self.phase += f64::from(step) / period;
            let mut retrigger = false;
            if self.phase > f64::from(self.cycle) + 1. {
                self.cycle += 1;
                if m.flags & KILL_ON_CYCLE != 0 {
                    self.kill_all(frame, rng, mixer, host)?;
                }
                if cycles > 0 && self.cycle == cycles {
                    if m.flags & HOLD_LAST_CYCLE != 0 {
                        self.cycle = cycles - 1;
                        self.phase = f64::from(cycles as f32 - 1e-6);
                    } else {
                        if m.flags & CLAMP_TO_CYCLE == 0 {
                            self.stop(false, mixer);
                        }
                        return Ok(());
                    }
                } else if m.emit.retrigger[0] >= 0. {
                    retrigger = true;
                    let overshoot = ((self.phase - f64::from(self.cycle)) * period) as f32;
                    step -= overshoot;
                    self.phase = f64::from(self.cycle);
                }
            }
            let t = (self.phase - f64::from(self.cycle)) as f32;
            self.credit += sample(&m.rate, t, 0.) * step * scale;
            let count = self.credit.floor();
            self.credit -= count;
            let count = count as u32;
            if count > 0 {
                let spacing = step / count as f32;
                let mut age = remaining;
                for _ in 0..count {
                    self.birth(age, frame, rng, mixer, host)?;
                    age -= spacing;
                }
            }
            remaining -= step;
            if retrigger {
                remaining -= rng.uniform(m.emit.retrigger);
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
        rng: &mut ParticleRandom,
        mixer: &mut ObjectSounds,
        host: &mut dyn Host,
    ) -> Result<()> {
        let effect = self.effect.clone();
        let m = &effect.metaparticles[self.index];
        let period = f64::from(m.rate_period);
        let cycles = m.rate_cycles;
        self.phase += f64::from(dt) / period;
        if f64::from(self.cycle) > self.phase {
            return Ok(());
        }
        let count = (m.rate[0] * self.emission_scale(frame)).ceil().max(0.) as u32;
        while self.phase >= f64::from(self.cycle) {
            if m.flags & KILL_ON_CYCLE != 0 {
                self.kill_all(frame, rng, mixer, host)?;
            }
            let age = ((self.phase - f64::from(self.cycle)) * period) as f32;
            if m.emit.lifetime[1] * self.controls.life > age {
                for _ in 0..count {
                    self.birth(age, frame, rng, mixer, host)?;
                }
            }
            self.cycle += 1;
            if cycles > 0 && self.cycle >= cycles {
                if m.flags & CLAMP_TO_CYCLE == 0 {
                    self.stop(false, mixer);
                }
                return Ok(());
            }
            if m.emit.retrigger[0] >= 0. {
                self.phase -= f64::from(rng.uniform(m.emit.retrigger)) / period;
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
        rng: &mut ParticleRandom,
        mixer: &mut ObjectSounds,
        host: &mut dyn Host,
    ) -> Result<()> {
        let effect = self.effect.clone();
        let m = &effect.metaparticles[self.index];
        self.phase += f64::from(dt) / f64::from(m.rate_period);
        if f64::from(self.cycle) > self.phase {
            return Ok(());
        }
        let wanted = m.rate[0].ceil() as i64 - self.particles.len() as i64;
        for _ in 0..wanted.max(0) {
            self.birth(dt, frame, rng, mixer, host)?;
        }
        Ok(())
    }

    /// Places, tints and advances each particle's child visual.
    fn update_children(
        &mut self,
        dt: f32,
        frame: &Frame,
        view: View,
        rng: &mut ParticleRandom,
        mixer: &mut ObjectSounds,
        host: &mut dyn Host,
    ) -> Result<()> {
        let effect = self.effect.clone();
        let m = &effect.metaparticles[self.index];
        for index in (0..self.particles.len()).rev() {
            let particle = &mut self.particles[index];
            let Some(child) = particle.child.as_mut() else {
                continue;
            };
            // A newborn visual has no live part before its first update.
            if child.graph.is_running() || child.graph.is_live() {
                let phase = particle.age / particle.lifetime;
                let mut size = sample(&m.size, phase, 1.) * particle.size * self.size;
                if size == 0. {
                    size = 0.001;
                }
                let rows = match particle.heading {
                    Some(turns) => heading_frame(turns),
                    None => {
                        let rows = velocity_frame(m.align_mode, particle.velocity);
                        if m.align_damping > 0. {
                            let h = frame_heading(&rows);
                            particle.lagging =
                                smoothed_heading(h, particle.lagging, m.align_damping);
                            turn_frame(rows, [0., 0., particle.lagging - h])
                        } else {
                            rows
                        }
                    }
                };
                let turned =
                    |curve: &[f32], offset: f32| sample(curve, phase, 0.) * particle.turn + offset;
                let [pitch, roll, heading] = m.orientation_offset;
                let rows = turn_frame(
                    rows,
                    [
                        turned(&m.pitch, pitch),
                        turned(&m.roll, roll),
                        turned(&m.heading, heading),
                    ],
                );
                let mut position = particle.position;
                let origin = frame.local.map(|row| row[3]);
                let radial = m.flags & RADIAL_SCREW != 0;
                screw(m.screw_rate, radial, &mut position, origin);
                let time = (f64::from(m.rate_period) * self.clock) as f32;
                wiggle(&m.environment.wiggles, time, &mut position, origin);
                let transform = std::array::from_fn(|i| {
                    std::array::from_fn(|j| {
                        if j == 3 {
                            position[i]
                        } else {
                            rows[j][i] * size
                        }
                    })
                });
                child.outer = Some(frame.pose);
                child.pose = super::graph::from_swarm(transform);
                let alpha = sample(&m.alpha, phase, 1.) * self.alpha * particle.alpha;
                let color = sample_color(&m.color, phase);
                let rgb: [f32; 3] = std::array::from_fn(|i| {
                    (color[i] * particle.color[i] * self.controls.color[i]).clamp(0., 1.)
                });
                child.graph.set_tint([rgb[0], rgb[1], rgb[2], alpha]);
            }
            child.advance(dt, view, rng, mixer, host)?;
        }
        Ok(())
    }

    /// Visits the drawables of every child, attached or lingering.
    pub(super) fn visit<'a>(
        &'a self,
        tint: [f32; 4],
        visit: &mut dyn FnMut(&'a Arc<LoadedParticleEffect>, ParticleDrawable<'a>),
    ) {
        let attached = self.particles.iter().filter_map(|p| p.child.as_ref());
        for child in attached.chain(&self.lingering) {
            child.graph.visit(tint, visit);
        }
    }
}

/// Evaluates a curve at `t` without clamping the key index.
pub(super) fn sample(curve: &[f32], t: f32, fallback: f32) -> f32 {
    match curve {
        [] => fallback,
        [one] => *one,
        keys => {
            let x = (keys.len() - 1) as f32 * t;
            let i = (x.floor().max(0.) as usize).min(keys.len() - 1);
            let f = x - i as f32;
            if f > 0. && i + 1 < keys.len() {
                keys[i] + (keys[i + 1] - keys[i]) * f
            } else {
                keys[i]
            }
        }
    }
}

pub(super) fn sample_color(curve: &[[f32; 3]], t: f32) -> [f32; 3] {
    std::array::from_fn(|axis| {
        let channel: Vec<f32> = curve.iter().map(|key| key[axis]).collect();
        sample(&channel, t, 1.)
    })
}

/// Polynomial arctangent used to compute headings.
pub(super) fn fast_atan2(y: f32, x: f32) -> f32 {
    use std::f32::consts::FRAC_PI_4;
    let ay = y.abs() + 1e-10;
    let r = (ay - x.abs()) / (ay + x.abs());
    let t = (0.9817 - 0.1963 * r * r) * r;
    let angle = if x >= 0. {
        FRAC_PI_4 + t
    } else {
        3. * FRAC_PI_4 - t
    };
    if y < 0. {
        -angle
    } else {
        angle
    }
}

/// Samples a point in the box with one random draw per axis.
pub(super) fn box_sample(lo: [f32; 3], hi: [f32; 3], rng: &mut ParticleRandom) -> [f32; 3] {
    let x = rng.uniform([lo[0], hi[0]]);
    let y = rng.uniform([lo[1], hi[1]]);
    let z = rng.uniform([lo[2], hi[2]]);
    [x, y, z]
}

/// Draws points from the box until one falls inside the inscribed ellipsoid.
pub(super) fn ellipsoid(lo: [f32; 3], hi: [f32; 3], rng: &mut ParticleRandom) -> [f32; 3] {
    let centre: [f32; 3] = std::array::from_fn(|i| (lo[i] + hi[i]) * 0.5);
    let inverse: [f32; 3] = std::array::from_fn(|i| {
        let half = (hi[i] - centre[i]) * (hi[i] - centre[i]);
        if half > 0. {
            1. / half
        } else {
            0.
        }
    });
    loop {
        let p = box_sample(lo, hi, rng);
        let r = (0..3)
            .map(|i| (p[i] - centre[i]) * (p[i] - centre[i]) * inverse[i])
            .sum::<f32>();
        if r <= 1. {
            return p;
        }
    }
}

/// Samples a torus of the given tube width by rejection.
pub(super) fn torus(lo: [f32; 3], hi: [f32; 3], width: f32, rng: &mut ParticleRandom) -> [f32; 3] {
    loop {
        let x = (rng.unit() * 2. - 1.) as f32;
        let y = (rng.unit() * 2. - 1.) as f32;
        let z = (rng.unit() * 2. - 1.) as f32;
        let radius = (x * x + y * y).sqrt();
        if (radius - 0.5) * (radius - 0.5) + z * z > 0.25 || radius == 0. {
            continue;
        }
        let stretch = width + (1. - width) / radius;
        let unit = [x * stretch, y * stretch, z * width];
        return std::array::from_fn(|i| ((hi[i] - lo[i]) * unit[i] + (lo[i] + hi[i])) * 0.5);
    }
}

/// Splits a uniformly scaled affine transform into rotation and scale.
pub(super) fn split(m: &ParticlePose) -> ([[f32; 3]; 3], f32) {
    let scale = (0..3).map(|r| m[r][0] * m[r][0]).sum::<f32>().sqrt();
    let inverse = if scale > 0. { 1. / scale } else { 0. };
    (
        std::array::from_fn(|r| std::array::from_fn(|c| m[r][c] * inverse)),
        scale,
    )
}

pub(super) fn transform_point(m: &ParticlePose, p: [f32; 3]) -> [f32; 3] {
    std::array::from_fn(|r| m[r][0] * p[0] + m[r][1] * p[1] + m[r][2] * p[2] + m[r][3])
}

pub(super) fn rotate(r: &[[f32; 3]; 3], v: [f32; 3]) -> [f32; 3] {
    std::array::from_fn(|i| r[i][0] * v[0] + r[i][1] * v[1] + r[i][2] * v[2])
}

/// A tractor starts each step at the particle's current position and velocity.
/// Forces and collisions therefore change the arc to the next path point.
/// After the last timed point the ordinary integrator takes over.
fn steer_to_path(
    particle: &mut Particle,
    path: &[PathPoint],
    local: &ParticlePose,
    step: f32,
    reset_speed: f32,
) -> bool {
    let Some(last) = path.len().checked_sub(1) else {
        return false;
    };
    let index = path
        .iter()
        .position(|p| particle.age < p.time)
        .unwrap_or(last);
    let point = &path[index];
    let end = if point.time == 0. {
        particle.lifetime
    } else if point.time < particle.age {
        return false;
    } else {
        point.time
    };
    let target = transform_point(local, point.position);
    let tangent = std::array::from_fn(|r| (0..3).map(|c| local[r][c] * point.velocity[c]).sum());
    let mut span = end - particle.age + step;
    if reset_speed != 0. {
        let distance = (0..3)
            .map(|i| (target[i] - particle.position[i]).powi(2))
            .sum::<f32>()
            .sqrt();
        if distance > reset_speed * span {
            let previous = index.checked_sub(1).map_or(0., |i| path[i].time);
            span += particle.age - previous;
            particle.age = previous;
        }
    }
    if span <= 0. {
        return false;
    }
    (particle.position, particle.velocity) = super::emitter::path_segment(
        (particle.position, particle.velocity),
        (target, tangent),
        step,
        span,
    );
    true
}

/// A child placed at a particle position with no rotation and unit scale.
fn placed(position: [f32; 3]) -> ParticlePose {
    std::array::from_fn(|i| {
        std::array::from_fn(|j| match j {
            3 => position[i],
            _ if i == j => 1.,
            _ => 0.,
        })
    })
}

/// The world pose of a child given its transform in the owner's Swarm basis.
pub(super) fn child_pose(owner: ParticlePose, local: &ParticlePose) -> ParticlePose {
    compose(owner, super::graph::from_swarm(*local))
}

/// Rows are the images of the local axes: a rotation about local up.
fn heading_frame(turns: f32) -> [[f32; 3]; 3] {
    let (s, c) = (turns * std::f32::consts::TAU).sin_cos();
    [[c, s, 0.], [-s, c, 0.], [0., 0., 1.]]
}

/// Turns a frame about its own axes: roll about Y, then pitch about X, then
/// heading about Z, in turns.
fn turn_frame([x, y, z]: [[f32; 3]; 3], turns: [f32; 3]) -> [[f32; 3]; 3] {
    // The first axis goes toward the second one.
    let turn = |a: [f32; 3], b: [f32; 3], turns: f32| {
        let (s, c) = (turns * std::f32::consts::TAU).sin_cos();
        (
            std::array::from_fn(|i| a[i] * c + b[i] * s),
            std::array::from_fn(|i| b[i] * c - a[i] * s),
        )
    };
    let [pitch, roll, heading] = turns;
    let (z, x) = turn(z, x, roll);
    let (y, z) = turn(y, z, pitch);
    let (x, y) = turn(x, y, heading);
    [x, y, z]
}

/// Alignment modes 2 to 4 orient one axis along the velocity.
pub(super) fn velocity_frame(mode: u8, velocity: [f32; 3]) -> [[f32; 3]; 3] {
    let length = velocity.iter().map(|v| v * v).sum::<f32>().sqrt();
    let mut d = velocity;
    if length > 1e-4 {
        d = d.map(|v| v / length);
    } else {
        d = d.map(|v| v * 1e4);
        d[usize::from(mode) - 2] += 1. - length * 1e4;
    }
    let cross = |a: [f32; 3], b: [f32; 3]| {
        [
            a[1] * b[2] - a[2] * b[1],
            a[2] * b[0] - a[0] * b[2],
            a[0] * b[1] - a[1] * b[0],
        ]
    };
    match mode {
        2 => {
            // X follows the velocity.
            let flat = (d[0] * d[0] + d[1] * d[1]).sqrt();
            if flat > 0. {
                let y = [-d[1] / flat, d[0] / flat, 0.];
                [d, y, cross(d, y)]
            } else {
                [d, [1., 0., 0.], [0., 1., 0.]]
            }
        }
        3 => {
            // Y follows the velocity.
            let flat = (d[1] * d[1] + d[0] * d[0]).sqrt();
            if flat > 0. {
                let x = [d[1] / flat, -d[0] / flat, 0.];
                [x, d, cross(x, d)]
            } else {
                [[0., 1., 0.], d, [1., 0., 0.]]
            }
        }
        _ => {
            // Z follows the velocity.
            if d[0].abs() > d[1].abs() {
                let n = (d[0] * d[0] + d[2] * d[2]).sqrt();
                let x = [d[2] / n, 0., -d[0] / n];
                [x, cross(d, x), d]
            } else {
                let n = (d[1] * d[1] + d[2] * d[2]).sqrt();
                let y = [0., d[2] / n, -d[1] / n];
                [cross(y, d), y, d]
            }
        }
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::super::graph::tests::TestHost;
    use super::super::graph::IDENTITY;
    use super::super::surface::{LEVEL_FLOOR_SURFACE, SURFACE_COLLIDES};
    use super::*;
    use oh_formats::swarm::{Attractor, EmitParams, Environment};

    /// A visual with no commands, for children whose own output is irrelevant.
    pub(in super::super) fn empty_visual() -> Arc<LoadedParticleEffect> {
        Arc::new(LoadedParticleEffect {
            effect: Arc::new(effect_with(Vec::new(), Vec::new())),
            textures: Default::default(),
        })
    }

    pub(in super::super) fn effect_with(
        metaparticles: Vec<Metaparticle>,
        sequences: Vec<oh_formats::swarm::Sequence>,
    ) -> ParticleEffect {
        ParticleEffect {
            flags: 0,
            seed: 0,
            lod_distances: vec![0., 1000.],
            extended_lod_weights: [0.; 3],
            screen_size_range: [0.; 2],
            components: Vec::new(),
            commands: Vec::new(),
            emitters: Vec::new(),
            sounds: Vec::new(),
            subvisuals: Vec::new(),
            metaparticles,
            sequences,
            models: Vec::new(),
            ribbons: Vec::new(),
            beams: Vec::new(),
            decals: Vec::new(),
        }
    }

    pub(in super::super) fn placement() -> ComponentPlacement {
        ComponentPlacement {
            flags: 0,
            transform_flags: 0,
            scale: 1.,
            orientation: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]],
            position: [0.; 3],
            lod: [0, 0],
            lod_scales: Vec::new(),
            emit_scale: [1.; 2],
            size_scale: [1.; 2],
            alpha_scale: [1.; 2],
            app_flags: 0,
            app_flags_mask: 0,
            selection_group: 0,
            selection_chance: 0,
            time_scale: 1.,
            options: [0; 2],
        }
    }

    fn walk() -> RandomWalk {
        RandomWalk {
            time: [0.; 2],
            strength: [0.; 2],
            turn_range: 0.,
            turn_offset: 0.,
            mix: 0.,
            turn_offsets: Vec::new(),
            loop_type: 0,
        }
    }

    /// A still particle row: no forces, motion or variation.
    pub(in super::super) fn row(flags: u64, component: &str) -> Metaparticle {
        Metaparticle {
            flags,
            emit: EmitParams {
                lifetime: [0.5; 2],
                preroll: 0.,
                delay: [-1.; 2],
                retrigger: [-1.; 2],
                direction: [[0.; 3]; 2],
                speed: [0.; 2],
                volume: [[0.; 3]; 2],
                torus_width: Some(-1.),
            },
            rate: vec![3.],
            rate_period: 1.,
            rate_cycles: 2,
            size: vec![1.],
            size_variation: 0.,
            pitch: vec![0.],
            roll: vec![0.],
            heading: vec![0.],
            orientation_variation: [0.; 3],
            orientation_offset: [0.; 3],
            color: vec![[1.; 3]],
            color_variation: [0.; 3],
            alpha: vec![1.],
            alpha_variation: 0.,
            component: component.into(),
            death_component: String::new(),
            align_mode: 0,
            directional_force: [0.; 3],
            global_force: [0.; 3],
            wind: 0.,
            gravity: 0.,
            radial_force: 0.,
            radial_force_location: [0.; 3],
            drag: 0.,
            screw_rate: 0.,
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
            random_walks: [walk(), walk()],
            preferred_direction: [0.; 3],
            align_damping: 0.,
            bank: 0.,
            bank_restore: 0.,
            attractor_origin: [0.; 3],
            attractor: Attractor {
                strength: Vec::new(),
                range: 1.,
                kill_range: 0.,
            },
            path: Vec::new(),
            tractor_reset_speed: 0.,
        }
    }

    fn meta(row: Metaparticle, host: &mut TestHost) -> Result<Meta> {
        Meta::new(
            Arc::new(effect_with(vec![row], Vec::new())),
            0,
            &placement(),
            host,
        )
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

    fn host() -> TestHost {
        let mut host = TestHost::default();
        host.effects.insert("child".into(), empty_visual());
        host.effects.insert("puff".into(), empty_visual());
        host
    }

    #[test]
    fn a_snow_surface_puts_a_newborn_metaparticle_on_the_ground() -> Result<()> {
        let mut host = host();
        host.ground = Some([10., 0., 0.]);
        let mut sprites = super::super::emitter::tests::row(0);
        sprites.emitter.rate = vec![20.];
        host.effects.insert(
            "child".into(),
            super::super::emitter::tests::visual(sprites),
        );
        let mut m = row(BURST | SURFACES, "child");
        (m.rate, m.rate_cycles) = (vec![1.], 1);
        m.environment
            .surfaces
            .push(super::super::emitter::tests::snow(2, Some(0.5)));
        let mut meta = meta(m, &mut host)?;
        let (mut rng, mut mixer) = (ParticleRandom::new(1), ObjectSounds::default());
        meta.start(&mut rng);
        meta.advance(0.1, &FRAME, VIEW, &mut rng, &mut mixer, &mut host)?;
        let mut heights = Vec::new();
        meta.visit([1.; 4], &mut |_, p| heights.push(p.position[1]));
        assert!(!heights.is_empty() && heights.iter().all(|&y| y == 10.5));
        Ok(())
    }

    #[test]
    fn a_hard_start_prerolls_and_leaves_out_limited_cycles() -> Result<()> {
        let mut host = host();
        for (cycles, flags, hard, rocks) in [
            (0, 0, false, 0),
            (0, 0, true, 2),
            (2, 0, true, 0),
            (2, HOLD_LAST_CYCLE, true, 2),
        ] {
            let mut m = row(flags, "child");
            (m.rate_cycles, m.emit.preroll, m.emit.lifetime) = (cycles, 1., [10.; 2]);
            let mut meta = meta(m, &mut host)?;
            let (mut rng, mut mixer) = (ParticleRandom::new(1), ObjectSounds::default());
            if hard {
                meta.start_hard(&mut rng);
            } else {
                meta.start(&mut rng);
            }
            meta.advance(0.05, &FRAME, VIEW, &mut rng, &mut mixer, &mut host)?;
            assert_eq!(meta.rocks(), rocks, "cycles {cycles}, hard {hard}");
            assert_eq!(meta.is_active(), !(hard && cycles > 0 && flags == 0));
        }
        Ok(())
    }

    /// Where the particles of a burst are and where their visuals are drawn.
    fn born(m: Metaparticle, seconds: f32) -> Result<([f32; 3], [f32; 3])> {
        let mut host = host();
        let mut meta = meta(m, &mut host)?;
        let (mut rng, mut mixer) = (ParticleRandom::new(1), ObjectSounds::default());
        meta.start(&mut rng);
        meta.advance(seconds, &FRAME, VIEW, &mut rng, &mut mixer, &mut host)?;
        let particle = meta.particles.first().context("no particle")?;
        let child = particle.child.as_ref().context("no visual")?;
        let drawn = super::super::graph::from_swarm(child.pose).map(|row| row[3]);
        Ok((particle.position, drawn))
    }

    #[test]
    fn a_leading_metaparticle_is_born_half_its_size_ahead() -> Result<()> {
        let place = |flags, speed: f32| {
            let mut m = row(BURST | flags, "child");
            (m.rate, m.rate_cycles) = (vec![1.], 1);
            m.emit.lifetime = [100.; 2];
            m.emit.direction = [[0., 3., 0.]; 2];
            m.emit.speed = [speed; 2];
            m.size = vec![4., 1.];
            born(m, 0.).map(|(position, _)| position)
        };
        assert_eq!(place(LEAD, 0.5)?, [0., 2., 0.]);
        assert_eq!(place(LEAD, 8.)?, [0., 2., 0.]);
        assert_eq!(place(0, 8.)?, [0.; 3]);
        // The original divides by the speed; a still one has no way to lead.
        assert_eq!(place(LEAD, 0.)?, [0.; 3]);
        Ok(())
    }

    /// An eye that blinks passes from one visual to the next in its place.
    #[test]
    fn a_link_that_names_another_visual_replaces_the_one_it_receives() -> Result<()> {
        let kept = |next: &str| -> Result<bool> {
            let mut host = host();
            let mut first = row(BURST, "child");
            (first.rate, first.rate_cycles) = (vec![1.], 1);
            first.emit.volume = [[0., 0., 7.]; 2];
            let effect = Arc::new(effect_with(vec![first, row(0, next)], Vec::new()));
            let mut source = Meta::new(effect.clone(), 0, &placement(), &mut host)?;
            let mut heir = Meta::new(effect, 1, &placement(), &mut host)?;
            let (mut rng, mut mixer) = (ParticleRandom::new(1), ObjectSounds::default());
            source.start(&mut rng);
            source.advance(0.01, &FRAME, VIEW, &mut rng, &mut mixer, &mut host)?;
            let child = source.particles[0].child.as_mut().context("no visual")?;
            // A mark to know the old visual by.
            child.graph.set_tint([0.25; 4]);
            let pose = child.pose;
            let particles = std::mem::take(&mut source.particles);
            heir.receive(particles, false, &mut rng, &mut mixer, &mut host)?;
            let child = heir.particles[0].child.as_ref().context("no visual")?;
            assert_eq!(child.pose, pose);
            Ok(child.graph.tint() == [0.25; 4])
        };
        assert!(kept("child")? && kept("CHILD")?);
        assert!(!kept("puff")?);
        Ok(())
    }

    #[test]
    fn a_wiggle_moves_what_a_metaparticle_draws_and_not_the_particle() -> Result<()> {
        let mut m = row(BURST, "child");
        (m.rate, m.rate_cycles, m.rate_period) = (vec![1.], 1, 2.);
        m.emit.lifetime = [100.; 2];
        m.environment.wiggles.push(oh_formats::swarm::Wiggle {
            rate: 0.5,
            rate_direction: [0.; 3],
            direction: [0., 0., 3.],
        });
        let (position, drawn) = born(m, 0.25)?;
        assert_eq!(position, [0.; 3]);
        // The clock of a wiggle runs with the period of the emission.
        let height = 3. * (0.5_f32 * 2. * 0.25).sin();
        assert!((drawn[2] - height).abs() < 1e-5, "{drawn:?}");
        Ok(())
    }

    /// The ocean fish: they sink and turn back from the ground of the sea.
    #[test]
    fn a_fish_bounces_off_the_ground_it_meets() -> Result<()> {
        let mut host = host();
        host.ground = Some([10., 0., 0.]);
        let mut m = row(BURST | SURFACES, "child");
        (m.rate, m.rate_cycles) = (vec![1.], 1);
        m.emit.lifetime = [100.; 2];
        m.emit.direction = [[0., 0., -1.]; 2];
        m.emit.speed = [1.; 2];
        m.emit.volume = [[0., 0., 10.5]; 2];
        let mut ground = super::super::emitter::tests::snow(1, None);
        ground.id = super::super::surface::TERRAIN_SURFACE;
        (ground.bounce, ground.death_probability) = (0.5, 0.);
        m.environment.surfaces.push(ground);
        let mut meta = meta(m, &mut host)?;
        let (mut rng, mut mixer) = (ParticleRandom::new(1), ObjectSounds::default());
        meta.start(&mut rng);
        let mut heights = Vec::new();
        for _ in 0..12 {
            meta.advance(0.1, &FRAME, VIEW, &mut rng, &mut mixer, &mut host)?;
            heights.push(meta.particles[0].position[2]);
        }
        assert!(heights.iter().all(|&z| z > 9.99), "{heights:?}");
        assert_eq!(meta.particles[0].velocity, [0., 0., 0.5]);
        assert!(heights[11] > heights[6], "{heights:?}");
        Ok(())
    }

    #[test]
    fn a_flying_child_leaves_its_sprites_behind() -> Result<()> {
        let mut host = host();
        let mut sprites = super::super::emitter::tests::row(0);
        sprites.emitter.rate = vec![20.];
        host.effects.insert(
            "child".into(),
            super::super::emitter::tests::visual(sprites),
        );
        let mut m = row(BURST, "child");
        m.rate = vec![1.];
        m.rate_cycles = 1;
        m.emit.direction = [[1., 0., 0.]; 2];
        m.emit.speed = [5.; 2];
        m.emit.lifetime = [10.; 2];
        let mut meta = meta(m, &mut host)?;
        let (mut rng, mut mixer) = (ParticleRandom::new(1), ObjectSounds::default());
        meta.start(&mut rng);
        let mut frames = Vec::new();
        for _ in 0..10 {
            meta.advance(0.1, &FRAME, VIEW, &mut rng, &mut mixer, &mut host)?;
            let mut out: Vec<[f32; 3]> = Vec::new();
            meta.visit([1.; 4], &mut |_, p| out.push(p.position));
            frames.push(out);
        }
        for pair in frames.windows(2) {
            assert_eq!(pair[0], pair[1][..pair[0].len()]);
        }
        let last = &frames[9];
        let way = (last[0][0] - last[last.len() - 1][0]).abs();
        assert!(way > 3., "{last:?}");
        Ok(())
    }

    /// The axes of the only child of a row, halfway through its life.
    fn turned(mut m: Metaparticle, frame: &Frame) -> Result<[[f32; 3]; 3]> {
        let mut host = drawn_child();
        (m.flags, m.rate, m.rate_cycles) = (BURST, vec![1.], 1);
        m.emit.lifetime = [2.; 2];
        let mut meta = meta(m, &mut host)?;
        let (mut rng, mut mixer) = (ParticleRandom::new(1), ObjectSounds::default());
        meta.start(&mut rng);
        meta.advance(0.01, frame, VIEW, &mut rng, &mut mixer, &mut host)?;
        meta.particles[0].age = 1.;
        meta.update_children(0., frame, VIEW, &mut rng, &mut mixer, &mut host)?;
        axes(&meta)
    }

    /// Images of the axes of the first child in the Swarm basis.
    fn axes(meta: &Meta) -> Result<[[f32; 3]; 3]> {
        let child = meta.particles[0].child.as_ref().context("a child")?;
        // The change of basis is its own inverse.
        let pose = super::super::graph::from_swarm(child.pose);
        Ok(std::array::from_fn(|axis| pose.map(|row| row[axis])))
    }

    /// A child visual with sprites, so that it stays alive and is placed.
    fn drawn_child() -> TestHost {
        let mut host = host();
        let mut sprites = super::super::emitter::tests::row(0);
        sprites.emitter.rate = vec![20.];
        host.effects.insert(
            "child".into(),
            super::super::emitter::tests::visual(sprites),
        );
        host
    }

    fn assert_axes(axes: [[f32; 3]; 3], expected: [[f32; 3]; 3]) {
        for (a, b) in axes.iter().flatten().zip(expected.iter().flatten()) {
            assert!((a - b).abs() < 2e-3, "{axes:?} is not {expected:?}");
        }
    }

    #[test]
    fn a_child_turns_by_the_curves_of_its_row() -> Result<()> {
        // A quarter turn in the middle of the life, on top of the offset.
        let quarter = || vec![0., 0.25, 0.5];
        let (x, y, z) = ([1., 0., 0.], [0., 1., 0.], [0., 0., 1.]);
        let minus = |v: [f32; 3]| v.map(|c: f32| -c);
        let axes = |edit: &dyn Fn(&mut Metaparticle)| {
            let mut m = row(0, "child");
            edit(&mut m);
            turned(m, &FRAME)
        };
        assert_axes(axes(&|m| m.heading = quarter())?, [y, minus(x), z]);
        let offset = |m: &mut Metaparticle| {
            (m.heading, m.orientation_offset[2]) = (quarter(), 0.25);
        };
        assert_axes(axes(&offset)?, [minus(x), minus(y), z]);
        assert_axes(axes(&|m| m.pitch = quarter())?, [x, z, minus(y)]);
        // The roll comes first: the pitch then turns about the rolled X.
        let both = |m: &mut Metaparticle| (m.pitch, m.roll) = (quarter(), quarter());
        assert_axes(axes(&both)?, [minus(z), x, minus(y)]);
        Ok(())
    }

    #[test]
    fn alignment_one_multiplies_the_curves_by_the_heading_of_the_component() -> Result<()> {
        let mut frame = FRAME;
        // The component has turned a quarter about local up.
        frame.local = [[0., -1., 0., 0.], [1., 0., 0., 0.], [0., 0., 1., 0.]];
        let mut m = row(0, "child");
        (m.align_mode, m.heading) = (1, vec![0.2]);
        let turns = 0.25 + 0.2 * (1. + 0.25);
        let (s, c) = (turns * std::f32::consts::TAU).sin_cos();
        assert_axes(turned(m, &frame)?, [[c, s, 0.], [-s, c, 0.], [0., 0., 1.]]);
        Ok(())
    }

    #[test]
    fn a_child_with_lag_follows_a_turn_of_its_flight_a_step_at_a_time() -> Result<()> {
        let mut host = drawn_child();
        let mut m = row(BURST, "child");
        (m.rate, m.rate_cycles, m.align_mode) = (vec![1.], 1, 2);
        (m.align_damping, m.emit.lifetime) = (0.2, [10.; 2]);
        (m.emit.direction, m.emit.speed) = ([[1., 0., 0.]; 2], [1.; 2]);
        let mut meta = meta(m, &mut host)?;
        let (mut rng, mut mixer) = (ParticleRandom::new(1), ObjectSounds::default());
        meta.start(&mut rng);
        meta.advance(0.01, &FRAME, VIEW, &mut rng, &mut mixer, &mut host)?;
        assert_axes(axes(&meta)?, [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]]);
        // A flight across the old one: a third of the quarter turn is taken.
        meta.particles[0].velocity = [0., 1., 0.];
        meta.advance(0.01, &FRAME, VIEW, &mut rng, &mut mixer, &mut host)?;
        let (s, c) = (std::f32::consts::FRAC_PI_2 / 3.).sin_cos();
        assert_axes(axes(&meta)?, [[c, s, 0.], [-s, c, 0.], [0., 0., 1.]]);
        Ok(())
    }

    #[test]
    fn a_screw_turns_a_child_about_the_axis_of_its_component() -> Result<()> {
        let place = |flags: u64, volume: [f32; 3]| -> Result<[f32; 3]> {
            let mut host = drawn_child();
            let mut m = row(BURST | flags, "child");
            (m.rate, m.rate_cycles) = (vec![1.], 1);
            (m.emit.volume, m.emit.torus_width) = ([volume; 2], None);
            m.screw_rate = std::f32::consts::FRAC_PI_4;
            let mut meta = meta(m, &mut host)?;
            let (mut rng, mut mixer) = (ParticleRandom::new(1), ObjectSounds::default());
            meta.start(&mut rng);
            meta.advance(0.01, &FRAME, VIEW, &mut rng, &mut mixer, &mut host)?;
            let child = meta.particles[0].child.as_ref().context("a child")?;
            Ok(super::super::graph::from_swarm(child.pose).map(|row| row[3]))
        };
        let near = |a: [f32; 3], b: [f32; 3]| {
            let far = a.iter().zip(b).any(|(a, b)| (a - b).abs() > 1e-4);
            assert!(!far, "{a:?} is not {b:?}");
        };
        // Two units up are a quarter turn; so are two units from the axis.
        near(place(0, [1., 0., 2.])?, [0., 1., 2.]);
        near(place(RADIAL_SCREW, [2., 0., 5.])?, [0., 2., 5.]);
        Ok(())
    }

    /// One walk goes for the whole component: what is born later moves alike.
    #[test]
    fn a_common_walk_bends_the_force_of_all_particles() -> Result<()> {
        let speeds = |flags: u64| -> Result<Vec<[f32; 3]>> {
            let mut host = drawn_child();
            let mut m = row(BURST | flags, "child");
            (m.rate, m.rate_cycles) = (vec![3.], 1);
            (m.emit.speed, m.random_walks[1].strength) = ([0.; 2], [0.; 2]);
            for walk in &mut m.random_walks {
                walk.time = [100.; 2];
            }
            m.random_walks[0].strength = [2.; 2];
            let mut meta = meta(m, &mut host)?;
            let (mut rng, mut mixer) = (ParticleRandom::new(1), ObjectSounds::default());
            meta.start(&mut rng);
            for _ in 0..3 {
                meta.advance(0.05, &FRAME, VIEW, &mut rng, &mut mixer, &mut host)?;
            }
            Ok(meta.particles.iter().map(|p| p.velocity).collect())
        };
        assert!(speeds(0)?.iter().all(|v| *v == [0.; 3]));
        let bent = speeds(COMMON_WALKS)?;
        assert!(bent.len() == 3 && bent[0] != [0.; 3], "{bent:?}");
        assert!(bent.iter().all(|v| *v == bent[0]), "{bent:?}");
        Ok(())
    }

    #[test]
    fn the_last_orientation_variation_is_the_factor_of_all_three_curves() -> Result<()> {
        let factor = |variation: [f32; 3]| -> Result<f32> {
            let mut m = row(0, "child");
            m.heading = vec![0.25];
            m.orientation_variation = variation;
            let axes = turned(m, &FRAME)?;
            Ok(axes[0][1].atan2(axes[0][0]) / std::f32::consts::TAU / 0.25)
        };
        assert!((factor([0.5, 0.5, 0.])? - 1.).abs() < 1e-3);
        let varied = factor([0., 0., 0.5])?;
        assert!((-0.5..0.5).contains(&varied), "{varied}");
        Ok(())
    }

    #[test]
    fn queued_states_are_consumed_by_births_and_keep_their_own_paths() -> Result<()> {
        let mut host = host();
        let path = |y| {
            let mut m = row(FOLLOW_PATH | BURST, "child");
            m.path = [0., 1.]
                .map(|time| PathPoint {
                    position: [time, y, 0.],
                    velocity: [1., 0., 0.],
                    time,
                })
                .to_vec();
            m
        };
        let effect = Arc::new(effect_with(vec![path(0.), path(2.)], Vec::new()));
        let mut meta = Meta::new(effect, 0, &placement(), &mut host)?;
        let (mut rng, mut mixer) = (ParticleRandom::new(1), ObjectSounds::default());
        meta.set_state(1, false);
        meta.set_state(0, false);
        meta.start(&mut rng);
        meta.advance(0., &FRAME, VIEW, &mut rng, &mut mixer, &mut host)?;
        assert_eq!(
            meta.particles.iter().map(|p| p.born_in).collect::<Vec<_>>(),
            [1, 0, 0]
        );
        meta.advance(0.25, &FRAME, VIEW, &mut rng, &mut mixer, &mut host)?;
        assert_eq!(meta.particles[0].position, [0.25, 2., 0.]);
        assert_eq!(meta.particles[1].position, [0.25, 0., 0.]);
        Ok(())
    }

    #[test]
    fn tractor_steers_from_live_velocity_and_rewinds_when_too_far() -> Result<()> {
        let mut host = host();
        let mut meta = meta(row(BURST | TRACTOR, "child"), &mut host)?;
        let mut rng = ParticleRandom::new(9);
        let mut mixer = ObjectSounds::default();
        let mut p = meta
            .spawn(&FRAME, &mut rng, &mut mixer, &mut host)?
            .unwrap();
        p.age = 0.75;
        p.lifetime = 2.;
        p.velocity = [0., 4., 0.];
        let path = [0.5, 1.].map(|time| PathPoint {
            position: [2., 0., 0.],
            velocity: [0.; 3],
            time,
        });
        assert!(steer_to_path(&mut p, &path, &IDENTITY, 0.25, 0.));
        assert_eq!(p.position, [1., 0.25, 0.]);
        assert_eq!(p.velocity, [6., -1., 0.]);
        assert!(steer_to_path(&mut p, &path, &IDENTITY, 0.25, 0.25));
        assert_eq!(p.age, 0.5);
        p.age = 1.25;
        assert!(!steer_to_path(&mut p, &path, &IDENTITY, 0.25, 0.25));
        Ok(())
    }

    #[test]
    fn runtime_path_drives_metaparticle_positions_and_lifetimes() -> Result<()> {
        let mut host = host();
        let mut m = row(BURST | FOLLOW_PATH, "child");
        m.emit.speed = [2.; 2];
        let mut meta = meta(m, &mut host)?;
        let (mut rng, mut mixer) = (ParticleRandom::new(1), ObjectSounds::default());
        meta.floats(14, &[0., 0., 0., 0., 4., 0.]);
        meta.start(&mut rng);
        meta.advance(0.25, &FRAME, VIEW, &mut rng, &mut mixer, &mut host)?;
        meta.advance(0.25, &FRAME, VIEW, &mut rng, &mut mixer, &mut host)?;
        assert_eq!(meta.particles[0].lifetime, 2.);
        assert_eq!(meta.particles[0].position, [0., 1., 0.]);
        Ok(())
    }

    #[test]
    fn bursts_once_per_cycle_and_winds_down_after_the_last_cycle() -> Result<()> {
        let mut host = host();
        let mut meta = meta(row(BURST, "child"), &mut host)?;
        let (mut rng, mut mixer) = (ParticleRandom::new(1), ObjectSounds::default());
        meta.start(&mut rng);
        let mut counts = Vec::new();
        for dt in [0.1, 0.5, 0.5, 0.5] {
            meta.advance(dt, &FRAME, VIEW, &mut rng, &mut mixer, &mut host)?;
            counts.push((meta.particles.len(), meta.is_active()));
        }
        assert_eq!(
            counts,
            [(3, true), (0, true), (3, true), (0, false)],
            "the second cycle is the last; its particles still finish"
        );
        Ok(())
    }

    #[test]
    fn a_missing_child_visual_never_starts_and_death_visuals_linger() -> Result<()> {
        let mut host = host();
        let mut silent = meta(row(BURST, "absent"), &mut host)?;
        let (mut rng, mut mixer) = (ParticleRandom::new(1), ObjectSounds::default());
        silent.start(&mut rng);
        assert!(!silent.is_active());

        let mut dying = row(BURST, "child");
        dying.death_component = "puff".into();
        let mut meta = meta(dying, &mut host)?;
        meta.start(&mut rng);
        meta.advance(0.1, &FRAME, VIEW, &mut rng, &mut mixer, &mut host)?;
        meta.advance(0.5, &FRAME, VIEW, &mut rng, &mut mixer, &mut host)?;
        // Each death started a visual; an empty one ends on its first update.
        assert!(meta.particles.is_empty() && meta.lingering.is_empty());
        meta.stop(true, &mut mixer);
        assert!(!meta.is_active());
        Ok(())
    }

    /// Nobody can stop the visual of a dead particle.
    #[test]
    fn death_visuals_that_lost_a_part_do_not_pile_up() -> Result<()> {
        let mut host = host();
        host.effects.extend(
            super::super::graph::tests::endless_visuals()
                .map(|(name, visual)| (name.to_owned(), visual)),
        );
        let dying = |death: &str| {
            let mut dying = row(0, "child");
            (dying.rate, dying.rate_cycles) = (vec![10.], 5);
            dying.death_component = death.into();
            dying
        };
        let error = meta(dying("stuck"), &mut host).err().unwrap();
        assert!(
            format!("{error:#}").contains("nobody could stop it"),
            "{error:#}"
        );
        let mut meta = meta(dying("limited"), &mut host)?;
        let (mut rng, mut mixer) = (ParticleRandom::new(1), ObjectSounds::default());
        meta.start(&mut rng);
        let mut most = 0;
        for _ in 0..100 {
            meta.advance(0.1, &FRAME, VIEW, &mut rng, &mut mixer, &mut host)?;
            most = most.max(meta.lingering.len());
        }
        // Ten deaths a second, each visual lasts two and a half.
        assert!((20..=35).contains(&most), "{most}");
        assert!(meta.lingering.is_empty() && !meta.is_active());
        Ok(())
    }

    fn quad(probability: f32) -> oh_formats::swarm::Surface {
        oh_formats::swarm::Surface {
            flags: 1,
            id: 0x8e88_fab0,
            bounce: 0.5,
            slide: 0.25,
            collision_radius: 0.125,
            death_probability: probability,
            pin_offset: 0.,
            hit_effect: String::new(),
            death_effect: "puff".into(),
            points: vec![[-1., -1., 0.], [2., 0., 0.], [0., 2., 0.]],
        }
    }

    #[test]
    fn passive_storey_preserves_motion_and_the_next_surface_index() -> Result<()> {
        let mut floor = quad(1.);
        floor.id = LEVEL_FLOOR_SURFACE;
        floor.flags = 0;
        floor.points = vec![[0.; 3]];
        floor.collision_radius = 0.;
        let mut host = host();
        host.lot = Some(Arc::new(super::super::surface::tests::building()?));
        let mut frame = FRAME;
        frame.pose[1][3] = 5.;
        for active in [false, true] {
            let mut source = row(BURST | SURFACES, "child");
            source.rate = vec![1.];
            source.environment.surfaces.push(floor.clone());
            if active {
                let mut second = floor.clone();
                second.flags = SURFACE_COLLIDES;
                source.environment.surfaces.push(second);
            }
            let mut meta = meta(source, &mut host)?;
            let (mut rng, mut mixer) = (ParticleRandom::new(1), ObjectSounds::default());
            meta.start(&mut rng);
            meta.advance(0.01, &frame, VIEW, &mut rng, &mut mixer, &mut host)?;
            let p = &mut meta.particles[0];
            p.position = [-0.25, 0.1, 0.02];
            p.velocity = [0., 0., -1.];
            assert_eq!(meta.step(0, 0.05, &mut rng, &host)?, !active);
            let p = &meta.particles[0];
            assert_eq!(p.killed_by, active.then_some(1));
            if !active {
                assert!((p.position[2] + 0.03).abs() < 1e-6);
                assert_eq!(p.velocity, [0., 0., -1.]);
            }
        }
        Ok(())
    }

    #[test]
    fn metaparticle_plane_starts_impact_only_on_contact_under_the_owner() -> Result<()> {
        let mut host = host();
        let mut m = row(BURST | SURFACES, "child");
        m.environment.surfaces.push(quad(1.));
        m.rate = vec![1.];
        let mut meta = meta(m, &mut host)?;
        let (mut rng, mut mixer) = (ParticleRandom::new(1), ObjectSounds::default());
        let mut frame = FRAME;
        frame.pose[1][3] = 8.;
        frame.local[2][3] = 3.;
        meta.start(&mut rng);
        meta.advance(0.01, &frame, VIEW, &mut rng, &mut mixer, &mut host)?;
        assert_eq!(meta.particles.len(), 1);
        let p = &mut meta.particles[0];
        p.position = [2., 0., 3.25];
        p.velocity = [0., 0., -4.];
        assert!(meta.step(0, 0.05, &mut rng, &host)?, "outside the quad");
        meta.particles[0].position = [0., 0., 3.25];
        assert!(!meta.step(0, 0.05, &mut rng, &host)?);
        let p = meta.particles.remove(0);
        assert_eq!(p.position, [0., 0., 3.125]);
        meta.die(p, &frame, &mut rng, &mut mixer, &mut host)?;
        assert_eq!(meta.lingering.len(), 1);
        assert_eq!(meta.lingering[0].pose[1][3], 11.125);
        meta.advance(0.01, &frame, VIEW, &mut rng, &mut mixer, &mut host)?;
        assert!(meta.lingering.is_empty());
        Ok(())
    }

    #[test]
    fn metaparticle_plane_bounces_and_never_plays_impact_on_expiry() -> Result<()> {
        let mut host = host();
        let mut m = row(BURST | SURFACES, "child");
        m.environment.surfaces.push(quad(0.));
        m.rate = vec![1.];
        let mut meta = meta(m, &mut host)?;
        let (mut rng, mut mixer) = (ParticleRandom::new(1), ObjectSounds::default());
        meta.start(&mut rng);
        meta.advance(0.01, &FRAME, VIEW, &mut rng, &mut mixer, &mut host)?;
        let p = &mut meta.particles[0];
        p.position = [0., 0., 0.25];
        p.velocity = [2., 0., -4.];
        assert!(meta.step(0, 0.05, &mut rng, &host)?);
        assert_eq!(meta.particles[0].velocity, [0.5, 0., 2.]);
        assert!(!meta.step(0, 1., &mut rng, &host)?);
        let p = meta.particles.remove(0);
        meta.die(p, &FRAME, &mut rng, &mut mixer, &mut host)?;
        assert!(meta.lingering.is_empty());
        Ok(())
    }

    #[test]
    fn continuous_emission_spreads_births_over_the_cycle() -> Result<()> {
        let mut host = host();
        let mut continuous = row(0, "child");
        continuous.rate = vec![10.];
        continuous.rate_cycles = 0;
        continuous.emit.lifetime = [100.; 2];
        let mut meta = meta(continuous, &mut host)?;
        let (mut rng, mut mixer) = (ParticleRandom::new(1), ObjectSounds::default());
        meta.start(&mut rng);
        for _ in 0..10 {
            meta.advance(0.1, &FRAME, VIEW, &mut rng, &mut mixer, &mut host)?;
        }
        assert_eq!(meta.particles.len(), 10);
        let mut ages: Vec<f32> = meta.particles.iter().map(|p| p.age).collect();
        ages.sort_by(f32::total_cmp);
        assert!(ages[0] < 0.1 && ages[9] > 0.9, "{ages:?}");
        Ok(())
    }

    #[test]
    fn authored_path_requires_a_motion_mode_and_follow_path_samples_it() -> Result<()> {
        let mut host = host();
        let mut m = row(0, "child");
        m.path = [0., 2.]
            .map(|time| PathPoint {
                position: [time, 3., 0.],
                velocity: [1., 0., 0.],
                time,
            })
            .to_vec();
        assert!(validate(&m, &placement()).is_err());
        m.flags = FOLLOW_PATH;
        let mut meta = meta(m, &mut host)?;
        let (mut rng, mut mixer) = (ParticleRandom::new(1), ObjectSounds::default());
        meta.start(&mut rng);
        let particle = meta
            .spawn(&FRAME, &mut rng, &mut mixer, &mut host)?
            .unwrap();
        assert_eq!(particle.position, [0., 3., 0.]);
        assert_eq!(particle.lifetime, 2.);
        meta.particles.push(particle);
        assert!(meta.step(0, 1., &mut rng, &host)?);
        assert_eq!(meta.particles[0].position, [1., 3., 0.]);
        assert!(!meta.step(0, 1., &mut rng, &host)?);
        Ok(())
    }

    #[test]
    fn unreproduced_features_are_rejected() {
        let mut host = host();
        let edits: [fn(&mut Metaparticle); 4] = [
            |m| m.flags |= 1 << 13,
            |m| m.align_mode = 5,
            |m| m.environment.bloom[0] = 1,
            |m| m.wind = 1.,
        ];
        for edit in edits {
            let mut m = row(0, "child");
            edit(&mut m);
            assert!(meta(m, &mut host).is_err());
        }
    }

    #[test]
    fn fast_arctangent_matches_the_quadrants_within_its_error() {
        for (y, x) in [
            (0., 1.),
            (1., 0.),
            (0., -1.),
            (-1., 0.),
            (0.3, 0.7),
            (-0.4, -0.2),
        ] {
            let exact = f32::atan2(y, x);
            assert!((fast_atan2(y, x) - exact).abs() < 2e-3, "{y} {x}");
        }
    }

    #[test]
    fn velocity_frames_are_orthonormal_and_follow_the_motion() {
        for mode in 2..=4 {
            for velocity in [[1., 2., 0.5], [0., 0., 3.], [0., 0., 0.], [-2., 0.1, -1.]] {
                let rows = velocity_frame(mode, velocity);
                for a in 0..3 {
                    for b in 0..3 {
                        let dot = (0..3).map(|i| rows[a][i] * rows[b][i]).sum::<f32>();
                        let expected = if a == b { 1. } else { 0. };
                        assert!((dot - expected).abs() < 1e-4, "{mode} {velocity:?}");
                    }
                }
                let length = velocity.iter().map(|v| v * v).sum::<f32>().sqrt();
                if length > 0. {
                    let axis = rows[usize::from(mode) - 2];
                    let along = (0..3).map(|i| axis[i] * velocity[i]).sum::<f32>() / length;
                    assert!((along - 1.).abs() < 1e-4);
                }
            }
        }
        // Mode 3 is right-handed: X × Y = Z.
        let [x, y, z] = velocity_frame(3, [0.3, 0.8, 0.1]);
        let c = [
            x[1] * y[2] - x[2] * y[1],
            x[2] * y[0] - x[0] * y[2],
            x[0] * y[1] - x[1] * y[0],
        ];
        assert!((0..3).all(|i| (c[i] - z[i]).abs() < 1e-5));
    }

    #[test]
    fn curve_sampling_interpolates_between_keys() {
        assert_eq!(sample(&[], 0.5, 7.), 7.);
        assert_eq!(sample(&[2.], 0.9, 7.), 2.);
        assert_eq!(sample(&[0., 1., 3.], 0.75, 0.), 2.);
        assert_eq!(sample(&[0., 1., 3.], 1., 0.), 3.);
    }

    #[test]
    fn random_walk_strength_splits_by_mix() {
        let desc = RandomWalk {
            time: [1., 1.],
            strength: [4., 4.],
            turn_range: 0.,
            turn_offset: 0.,
            mix: 0.25,
            turn_offsets: vec![0.5, 0.25],
            loop_type: 1,
        };
        let mut rng = ParticleRandom::new(3);
        let mut walk = Walk::new(&desc, [1., 0., 0.], true, &mut rng);
        assert_eq!((walk.horizontal, walk.vertical, walk.timer), (4., 2., 1.));
        walk.reroll(&desc, &mut rng);
        walk.reroll(&desc, &mut rng);
        // Loop type 1 keeps the last offset once the list is used up.
        assert_eq!(walk.index, 1);
        assert_eq!(walk.timer, 3.);
    }
}
