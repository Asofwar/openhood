use std::sync::Arc;

use anyhow::{ensure, Context, Result};
use oh_assets::swarm::LoadedParticleEffect;
use oh_audio::ObjectSounds;
use oh_formats::swarm::{
    CommandTarget, ComponentPlacement, ParticleComponent, ParticleEffect, VisualCommand,
};
use oh_world::particles::{ParticleDrawable, ParticleEffectRuntime, ParticlePose, ParticleRandom};

use super::{meta, sequence};
use crate::object_audio::{prepare_swarm_sound, PreparedSwarmSound, SwarmSoundInstance};

/// What a visual graph needs from the scene that owns it.
pub(super) trait Host {
    /// The named visual, or `None` when the library has no such name.
    fn effect(&mut self, name: &str) -> Result<Option<Arc<LoadedParticleEffect>>>;
    /// Marks a named visual as checked; `false` if it already was or is being checked.
    fn begin_check(&mut self, name: &str) -> bool;
    /// Forgets a check that failed so the error is reported again.
    fn fail_check(&mut self, name: &str);
    /// Whether a world point lies on a lot, where building levels can exist.
    fn on_lot(&self, position: [f32; 3]) -> Result<bool>;
}

/// Resolves a visual started by name (`0x91AC60`). An empty or unknown name
/// gives no visual, as in TS3W. Each name's graph is built once up front so a
/// visual the runtime cannot reproduce fails when its parent starts.
pub(super) fn resolve(
    host: &mut dyn Host,
    name: &str,
) -> Result<Option<Arc<LoadedParticleEffect>>> {
    if name.is_empty() {
        return Ok(None);
    }
    let Some(source) = host.effect(name)? else {
        return Ok(None);
    };
    if host.begin_check(name) {
        if let Err(error) = Graph::new(source.clone(), host) {
            host.fail_check(name);
            return Err(error.context(format!("Swarm visual {name}")));
        }
    }
    Ok(Some(source))
}

pub(super) const IDENTITY: ParticlePose = [[1., 0., 0., 0.], [0., 1., 0., 0.], [0., 0., 1., 0.]];

#[derive(Clone, Copy)]
pub(super) struct View {
    pub(super) eye: [f32; 3],
    pub(super) forward: [f32; 3],
}

enum Child {
    Particles(ParticleEffectRuntime),
    Sound {
        prepared: PreparedSwarmSound,
        voice: Option<SwarmSoundInstance>,
    },
    Meta(Box<meta::Meta>),
    Sequence(Box<sequence::Sequence>),
}

struct Occurrence {
    parent: ParticlePose,
    force_hard_stop: bool,
    gates: Vec<Gate>,
    selected: bool,
    /// The LOD multipliers of the last selected frame.
    scales: [f32; 3],
    child: Child,
}

#[derive(Clone)]
struct Gate {
    parent: ParticlePose,
    distances: Arc<[f32]>,
    range: [u8; 2],
    scales: Vec<[f32; 3]>,
}

impl Gate {
    fn sample(&self, owner: ParticlePose, eye: [f32; 3]) -> Option<[f32; 3]> {
        let origin = compose(owner, self.parent).map(|row| row[3]);
        let distance = origin
            .into_iter()
            .zip(eye)
            .map(|(a, b)| (a - b) * (a - b))
            .sum::<f32>()
            .sqrt();
        let last = self.distances.len() - 1;
        let mut lod = 1;
        while lod < last && distance >= self.distances[lod] {
            lod += 1
        }
        let [lo, hi] = self.range.map(usize::from);
        if !(lo..hi).contains(&lod) {
            return None;
        }
        let weight = ((distance - self.distances[lod - 1])
            / (self.distances[lod] - self.distances[lod - 1]))
            .clamp(0., 1.);
        match self.scales.as_slice() {
            [] => Some([1.; 3]),
            [one] => Some(*one),
            table => {
                let a = table[lod - lo];
                let b = table[lod - lo + 1];
                Some(std::array::from_fn(|i| a[i] + weight * (b[i] - a[i])))
            }
        }
    }
}

/// The native child array is traversed in authored order. A referenced visual
/// is an occurrence, so two references never share a particle clock or a voice.
pub(super) struct Graph {
    source: Arc<LoadedParticleEffect>,
    occurrences: Vec<Occurrence>,
    started: bool,
    quality: Option<u8>,
    /// Colour and alpha multipliers set by a parent metaparticle (parameters 6 and 5).
    tint: [f32; 4],
}

impl Graph {
    pub(super) fn new(source: Arc<LoadedParticleEffect>, host: &mut dyn Host) -> Result<Self> {
        let effect = source.effect.clone();
        ensure!(
            effect.flags & (1 << 20) == 0,
            "unsupported Swarm distance mode"
        );
        let mut result = Self {
            source,
            occurrences: Vec::new(),
            started: false,
            quality: crate::object_audio::player_quality(b"visualeffects")
                .and_then(|q| u8::try_from(q).ok()),
            tint: [1.; 4],
        };
        result.append(
            host,
            &effect,
            &effect.commands,
            IDENTITY,
            effect.flags & 0x40 != 0,
            &[],
            &effect.lod_distances,
        )?;
        Ok(result)
    }

    #[allow(clippy::too_many_arguments)]
    fn append(
        &mut self,
        host: &mut dyn Host,
        effect: &Arc<ParticleEffect>,
        commands: &[VisualCommand],
        parent: ParticlePose,
        force_hard_stop: bool,
        parents: &[Gate],
        distances: &[f32],
    ) -> Result<()> {
        ensure!(
            distances.len() >= 2
                && distances.iter().all(|v| v.is_finite())
                && distances.windows(2).all(|pair| pair[0] < pair[1]),
            "unsupported visual LOD thresholds"
        );
        let distances: Arc<[f32]> = distances.into();
        for command in commands {
            let placement = &command.placement;
            let [min, max] = placement.options;
            match self.quality {
                Some(quality) if !(min..=max).contains(&quality) => continue,
                None if min > 1 || max < 3 => anyhow::bail!("unresolved Swarm graphics quality"),
                _ => {}
            }
            let mut gates = parents.to_vec();
            let width = usize::from(placement.lod[1].saturating_sub(placement.lod[0]));
            ensure!(
                placement.lod_scales.len() <= 1 || placement.lod_scales.len() > width,
                "incomplete Swarm LOD scales"
            );
            gates.push(Gate {
                parent,
                distances: distances.clone(),
                range: placement.lod,
                scales: placement.lod_scales.clone(),
            });
            let mut frame = parent;
            let child = match command.target {
                CommandTarget::Particle(emitter) => Child::Particles(
                    ParticleEffectRuntime::new_placement(
                        effect.clone(),
                        ParticleComponent {
                            emitter,
                            placement: placement.clone(),
                        },
                    )
                    .with_context(|| format!("Swarm particle emitter {emitter}"))?,
                ),
                CommandTarget::Visual(index) => {
                    ensure_neutral_modifiers(placement)?;
                    let node = effect
                        .subvisuals
                        .get(index)
                        .context("invalid nested visual reference")?;
                    ensure!(node.seed == 0, "unsupported nested visual random seed");
                    ensure!(
                        node.flags & (1 << 20) == 0,
                        "unsupported nested Swarm distance mode"
                    );
                    self.append(
                        host,
                        effect,
                        &node.commands,
                        compose(parent, local_frame(placement)),
                        force_hard_stop || node.flags & 0x40 != 0,
                        &gates,
                        &node.lod_distances,
                    )?;
                    continue;
                }
                CommandTarget::Sound(index) => {
                    ensure_neutral_modifiers(placement)?;
                    let sound = effect
                        .sounds
                        .get(index)
                        .context("invalid sound reference")?;
                    ensure!(
                        sound.play_time == 0. && sound.volume == 0.,
                        "unsupported Swarm sound timing or volume"
                    );
                    frame = compose(parent, local_frame(placement));
                    let prepared = prepare_swarm_sound(
                        crate::resources::player_vfs()?,
                        sound.sound_id,
                        sound.flags,
                        sound.location_update_delta,
                    )?;
                    Child::Sound {
                        prepared,
                        voice: None,
                    }
                }
                CommandTarget::Metaparticle(index) => {
                    frame = compose(parent, local_frame(placement));
                    Child::Meta(Box::new(
                        meta::Meta::new(effect.clone(), index, placement, host)
                            .with_context(|| format!("Swarm metaparticle {index}"))?,
                    ))
                }
                CommandTarget::Sequence(index) => {
                    ensure!(
                        placement.flags == 0
                            && placement.app_flags_mask == 0
                            && placement.selection_group == 0
                            && placement.time_scale == 1.,
                        "unsupported sequence placement modifiers"
                    );
                    frame = compose(parent, local_frame(placement));
                    Child::Sequence(Box::new(
                        sequence::Sequence::new(effect.clone(), index, host)
                            .with_context(|| format!("Swarm sequence {index}"))?,
                    ))
                }
            };
            self.occurrences.push(Occurrence {
                parent: frame,
                force_hard_stop,
                gates,
                selected: false,
                scales: [1.; 3],
                child,
            });
        }
        Ok(())
    }

    pub(super) fn start(
        &mut self,
        mixer: &mut ObjectSounds,
        pose: Option<ParticlePose>,
        rng: &mut ParticleRandom,
    ) -> Result<()> {
        if let Err(error) = self
            .occurrences
            .iter_mut()
            .filter(|o| o.selected)
            .try_for_each(|o| o.start(mixer, pose, rng))
        {
            self.stop(true, mixer);
            return Err(error);
        }
        self.started = true;
        Ok(())
    }

    pub(super) fn stop(&mut self, hard: bool, mixer: &mut ObjectSounds) {
        self.started = false;
        for occurrence in &mut self.occurrences {
            occurrence.stop(hard, mixer);
        }
    }

    /// Whether any occurrence still emits, plays or shows something.
    pub(super) fn is_live(&self) -> bool {
        self.occurrences.iter().any(|o| match &o.child {
            Child::Particles(runtime) => runtime.is_live(),
            Child::Sound { voice, .. } => voice.is_some(),
            Child::Meta(meta) => meta.is_active(),
            Child::Sequence(sequence) => sequence.is_active(),
        })
    }

    pub(super) fn set_tint(&mut self, tint: [f32; 4]) {
        self.tint = tint;
    }

    pub(super) fn advance(
        &mut self,
        seconds: f32,
        pose: ParticlePose,
        view: View,
        random: &mut ParticleRandom,
        mixer: &mut ObjectSounds,
        host: &mut dyn Host,
    ) -> Result<()> {
        for occurrence in &mut self.occurrences {
            let scales = occurrence.gates.iter().try_fold([1.; 3], |factor, gate| {
                let child = gate.sample(pose, view.eye)?;
                Some(std::array::from_fn(|i| factor[i] * child[i]))
            });
            if self.started {
                match (scales, occurrence.selected) {
                    (Some(_), false) => occurrence.start(mixer, Some(pose), random)?,
                    (None, true) => occurrence.stop(false, mixer),
                    _ => {}
                }
                occurrence.selected = scales.is_some();
            }
            if let Some(scales) = scales {
                occurrence.scales = scales;
            }
            let world = compose(pose, occurrence.parent);
            match &mut occurrence.child {
                Child::Particles(runtime) => {
                    if let Some(scales) = scales {
                        runtime.set_placement_lod(scales);
                    }
                    runtime.advance_with_view(seconds, world, random, Some(view.forward))?;
                }
                Child::Sound {
                    voice: Some(instance),
                    ..
                } => instance.update(mixer, seconds, world.map(|row| row[3])),
                Child::Sound { voice: None, .. } => {}
                Child::Meta(meta) => {
                    let frame = meta::Frame {
                        pose,
                        local: from_swarm(occurrence.parent),
                        lod: occurrence.scales,
                    };
                    meta.advance(seconds, &frame, view, random, mixer, host)?;
                }
                Child::Sequence(sequence) => {
                    sequence.advance(seconds, world, view, random, mixer, host)?;
                }
            }
        }
        Ok(())
    }

    /// Visits every sprite of this graph and the visuals it started, each
    /// with the source that holds its texture.
    pub(super) fn visit<'a>(
        &'a self,
        tint: [f32; 4],
        visit: &mut dyn FnMut(&'a Arc<LoadedParticleEffect>, ParticleDrawable<'a>),
    ) {
        let tint: [f32; 4] = std::array::from_fn(|i| tint[i] * self.tint[i]);
        for occurrence in &self.occurrences {
            match &occurrence.child {
                Child::Particles(runtime) => {
                    for mut drawable in runtime.drawables() {
                        for (value, factor) in drawable.rgba.iter_mut().zip(tint) {
                            *value *= factor;
                        }
                        visit(&self.source, drawable);
                    }
                }
                Child::Sound { .. } => {}
                Child::Meta(meta) => meta.visit(tint, visit),
                Child::Sequence(sequence) => sequence.visit(tint, visit),
            }
        }
    }
}

impl Occurrence {
    fn start(
        &mut self,
        mixer: &mut ObjectSounds,
        pose: Option<ParticlePose>,
        rng: &mut ParticleRandom,
    ) -> Result<()> {
        match &mut self.child {
            Child::Particles(runtime) => runtime.start(),
            Child::Meta(meta) => meta.start(rng),
            Child::Sequence(sequence) => sequence.start(),
            Child::Sound { prepared, voice } if voice.is_none() => {
                let world = compose(pose.context("unresolved Swarm sound pose")?, self.parent);
                *voice = Some(
                    prepared
                        .start(mixer, world.map(|row| row[3]))
                        .context("cannot start Swarm sound voice")?,
                );
            }
            Child::Sound { .. } => {}
        }
        Ok(())
    }

    fn stop(&mut self, hard: bool, mixer: &mut ObjectSounds) {
        let mode = hard || self.force_hard_stop;
        match &mut self.child {
            Child::Particles(runtime) => runtime.stop(mode),
            Child::Sound { voice, .. } => {
                if let Some(live) = voice.take() {
                    live.stop(mixer, mode);
                }
            }
            Child::Meta(meta) => meta.stop(mode, mixer),
            Child::Sequence(sequence) => sequence.stop(mode, mixer),
        }
    }
}

fn ensure_neutral_modifiers(p: &ComponentPlacement) -> Result<()> {
    ensure!(
        p.flags == 0
            && p.app_flags_mask == 0
            && p.selection_group == 0
            && p.time_scale == 1.
            && p.emit_scale == [1.; 2]
            && p.alpha_scale == [1.; 2]
            && p.size_scale == [1.; 2]
            && p.lod_scales.iter().all(|v| *v == [1.; 3]),
        "unsupported nested visual or sound modifiers"
    );
    Ok(())
}

// Change Swarm basis (-x,z,y) on both sides of a nested transform. Leaf particle
// evaluation performs the final change of basis for points once.
fn local_frame(p: &ComponentPlacement) -> ParticlePose {
    from_swarm(std::array::from_fn(|row| {
        std::array::from_fn(|column| {
            if column == 3 {
                p.position[row]
            } else {
                p.orientation[column][row] * p.scale
            }
        })
    }))
}

/// Conjugates an affine transform by the Swarm basis change (-x,z,y). The
/// change is its own inverse, so the same map converts in both directions.
pub(super) fn from_swarm(m: ParticlePose) -> ParticlePose {
    let axis = [0, 2, 1];
    let sign = [-1., 1., 1.];
    std::array::from_fn(|row| {
        std::array::from_fn(|column| {
            if column == 3 {
                sign[row] * m[axis[row]][3]
            } else {
                sign[row] * sign[column] * m[axis[row]][axis[column]]
            }
        })
    })
}

pub(super) fn compose(a: ParticlePose, b: ParticlePose) -> ParticlePose {
    std::array::from_fn(|row| {
        std::array::from_fn(|column| {
            let value = (0..3).map(|k| a[row][k] * b[k][column]).sum::<f32>();
            if column == 3 {
                value + a[row][3]
            } else {
                value
            }
        })
    })
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use std::collections::{HashMap, HashSet};

    /// Named visuals for synthetic graphs; every point is off lot.
    #[derive(Default)]
    pub(in super::super) struct TestHost {
        pub(in super::super) effects: HashMap<String, Arc<LoadedParticleEffect>>,
        checked: HashSet<String>,
        /// Loads names missing from `effects` from the installed library.
        installed: bool,
    }

    impl Host for TestHost {
        fn effect(&mut self, name: &str) -> Result<Option<Arc<LoadedParticleEffect>>> {
            if let Some(effect) = self.effects.get(name) {
                return Ok(Some(effect.clone()));
            }
            if !self.installed {
                return Ok(None);
            }
            let loaded =
                oh_assets::swarm::load_particle_effect(crate::resources::player_vfs()?, name)?
                    .map(Arc::new);
            if let Some(effect) = &loaded {
                self.effects.insert(name.to_owned(), effect.clone());
            }
            Ok(loaded)
        }
        fn begin_check(&mut self, name: &str) -> bool {
            self.checked.insert(name.to_owned())
        }
        fn fail_check(&mut self, name: &str) {
            self.checked.remove(name);
        }
        fn on_lot(&self, _: [f32; 3]) -> Result<bool> {
            Ok(false)
        }
    }

    /// The texture instance of every sprite the graph would draw.
    pub(in super::super) fn drawables(graph: &Graph) -> Vec<u64> {
        let mut out = Vec::new();
        graph.visit([1.; 4], &mut |_, d| out.push(d.texture.instance));
        out
    }

    #[test]
    fn lod_end_is_exclusive_and_scales_interpolate_inside_each_distance_band() {
        let gate = Gate {
            parent: IDENTITY,
            distances: Arc::from([10., 40., 120., 200.]),
            range: [1, 3],
            scales: vec![[1.; 3], [0.5, 1., 1.5], [0., 1., 2.]],
        };
        assert_eq!(gate.sample(IDENTITY, [25., 0., 0.]), Some([0.75, 1., 1.25]));
        assert_eq!(gate.sample(IDENTITY, [40., 0., 0.]), Some([0.5, 1., 1.5]));
        assert_eq!(gate.sample(IDENTITY, [120., 0., 0.]), None);
    }

    #[test]
    #[ignore = "requires the installed Seasons and Island Paradise Swarm library and sound"]
    fn installed_waterfall_starts_children_on_scene_update_and_stops_its_own_voice() -> Result<()> {
        let source = oh_assets::swarm::load_particle_effect(
            crate::resources::player_vfs()?,
            "ep10PoolWaterfallModern",
        )?
        .context("waterfall effect")?;
        let mut host = TestHost::default();
        let mut graph = Graph::new(Arc::new(source), &mut host)?;
        assert_eq!(graph.occurrences.len(), 11);
        assert!(matches!(graph.occurrences[0].child, Child::Sound { .. }));
        let nested = graph.occurrences[3].parent;
        assert!((nested[1][3] + 0.0939).abs() < 0.0001);
        assert!((nested[2][3] - 0.7712).abs() < 0.0001);
        let mut mixer = ObjectSounds::default();
        let mut random = ParticleRandom::new(1);
        graph.start(&mut mixer, Some(IDENTITY), &mut random)?;
        let mut audio = [[0.; 2]; 1024];
        mixer.render(&mut audio);
        assert!(audio.iter().flatten().all(|&v| v == 0.));
        for _ in 0..60 {
            graph.advance(
                1. / 60.,
                IDENTITY,
                View {
                    eye: [0.; 3],
                    forward: [0., 0., 1.],
                },
                &mut random,
                &mut mixer,
                &mut host,
            )?;
        }
        mixer.render(&mut audio);
        assert!(audio.iter().flatten().any(|&v| v != 0.));
        {
            let particles = drawables(&graph);
            assert!(!particles.is_empty());
            assert!(particles.iter().all(|&t| t == 0x258d44d0573757ff));
        }
        graph.stop(true, &mut mixer);
        audio.fill([0.; 2]);
        mixer.render(&mut audio);
        assert!(audio.iter().flatten().all(|&v| v == 0.));
        assert!(drawables(&graph).is_empty());
        for (distance, expected_sound, expected_nested) in
            [(41., false, true), (151., false, false)]
        {
            // Use a fresh instance so a sound released at a previous LOD
            // cannot contribute to this frame.
            let mut instance = Graph::new(graph.source.clone(), &mut host)?;
            instance.start(&mut mixer, Some(IDENTITY), &mut random)?;
            instance.advance(
                1. / 60.,
                IDENTITY,
                View {
                    eye: [distance, 0., 0.],
                    forward: [-1., 0., 0.],
                },
                &mut random,
                &mut mixer,
                &mut host,
            )?;
            assert_eq!(instance.occurrences[0].selected, expected_sound);
            assert_eq!(instance.occurrences[3].selected, expected_nested);
            instance.stop(true, &mut mixer);
        }
        Ok(())
    }

    #[test]
    #[ignore = "requires the installed base game Swarm library"]
    fn installed_butterflies_fly_as_child_visuals_of_one_metaparticle() -> Result<()> {
        let mut host = TestHost {
            installed: true,
            ..TestHost::default()
        };
        let source = host
            .effect("butterflyMonarchFree")?
            .context("butterfly effect")?;
        let mut graph = Graph::new(source, &mut host)?;
        let mut mixer = ObjectSounds::default();
        let mut random = ParticleRandom::new(1);
        graph.start(&mut mixer, Some(IDENTITY), &mut random)?;
        let view = View {
            eye: [0., 1., -5.],
            forward: [0., 0., 1.],
        };
        let mut seen = 0;
        for _ in 0..1200 {
            graph.advance(1. / 30., IDENTITY, view, &mut random, &mut mixer, &mut host)?;
            seen = seen.max(drawables(&graph).len());
        }
        // A quarter of a birth per second over forty seconds, each a
        // butterfly of four sprites that lives fifteen seconds.
        assert!(seen >= 4, "{seen}");
        graph.stop(false, &mut mixer);
        for _ in 0..600 {
            graph.advance(1. / 30., IDENTITY, view, &mut random, &mut mixer, &mut host)?;
        }
        assert!(!graph.is_live());
        assert!(drawables(&graph).is_empty());
        Ok(())
    }
}
