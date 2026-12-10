use std::sync::Arc;

use anyhow::{ensure, Context, Result};
use oh_audio::ObjectSounds;
use oh_formats::swarm::{
    CommandTarget, ComponentPlacement, ParticleComponent, ParticleEffect, VisualCommand,
};
use oh_world::particles::{ParticleDrawable, ParticleEffectRuntime, ParticlePose, ParticleRandom};

use crate::object_audio::{prepare_swarm_sound, PreparedSwarmSound, SwarmSoundInstance};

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
}

struct Occurrence {
    parent: ParticlePose,
    force_hard_stop: bool,
    gates: Vec<Gate>,
    selected: bool,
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
    occurrences: Vec<Occurrence>,
    started: bool,
    quality: Option<u8>,
}

impl Graph {
    pub(super) fn new(effect: &Arc<ParticleEffect>) -> Result<Self> {
        ensure!(
            effect.flags & (1 << 20) == 0,
            "unsupported Swarm distance mode"
        );
        let mut result = Self {
            occurrences: Vec::new(),
            started: false,
            quality: crate::object_audio::player_quality(b"visualeffects")
                .and_then(|q| u8::try_from(q).ok()),
        };
        result.append(
            effect,
            &effect.commands,
            IDENTITY,
            effect.flags & 0x40 != 0,
            &[],
            &effect.lod_distances,
        )?;
        Ok(result)
    }

    fn append(
        &mut self,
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
            };
            self.occurrences.push(Occurrence {
                parent: frame,
                force_hard_stop,
                gates,
                selected: false,
                child,
            });
        }
        Ok(())
    }

    pub(super) fn start(
        &mut self,
        mixer: &mut ObjectSounds,
        pose: Option<ParticlePose>,
    ) -> Result<()> {
        if let Err(error) = self
            .occurrences
            .iter_mut()
            .filter(|o| o.selected)
            .try_for_each(|o| o.start(mixer, pose))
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

    pub(super) fn advance(
        &mut self,
        seconds: f32,
        pose: ParticlePose,
        view: View,
        random: &mut ParticleRandom,
        mixer: &mut ObjectSounds,
    ) -> Result<()> {
        for occurrence in &mut self.occurrences {
            let scales = occurrence.gates.iter().try_fold([1.; 3], |factor, gate| {
                let child = gate.sample(pose, view.eye)?;
                Some(std::array::from_fn(|i| factor[i] * child[i]))
            });
            if self.started {
                match (scales, occurrence.selected) {
                    (Some(_), false) => occurrence.start(mixer, Some(pose))?,
                    (None, true) => occurrence.stop(false, mixer),
                    _ => {}
                }
                occurrence.selected = scales.is_some();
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
            }
        }
        Ok(())
    }

    pub(super) fn drawables(&self) -> impl Iterator<Item = ParticleDrawable<'_>> {
        self.occurrences
            .iter()
            .filter_map(|occurrence| match &occurrence.child {
                Child::Particles(runtime) => Some(runtime),
                Child::Sound { .. } => None,
            })
            .flat_map(ParticleEffectRuntime::drawables)
    }
}

impl Occurrence {
    fn start(&mut self, mixer: &mut ObjectSounds, pose: Option<ParticlePose>) -> Result<()> {
        match &mut self.child {
            Child::Particles(runtime) => runtime.start(),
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
    let axis = [0, 2, 1];
    let sign = [-1., 1., 1.];
    std::array::from_fn(|row| {
        std::array::from_fn(|column| {
            if column == 3 {
                sign[row] * p.position[axis[row]]
            } else {
                sign[row] * sign[column] * p.orientation[axis[column]][axis[row]] * p.scale
            }
        })
    })
}

fn compose(a: ParticlePose, b: ParticlePose) -> ParticlePose {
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
mod tests {
    use super::*;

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
        let mut graph = Graph::new(&source.effect)?;
        assert_eq!(graph.occurrences.len(), 11);
        assert!(matches!(graph.occurrences[0].child, Child::Sound { .. }));
        let nested = graph.occurrences[3].parent;
        assert!((nested[1][3] + 0.0939).abs() < 0.0001);
        assert!((nested[2][3] - 0.7712).abs() < 0.0001);
        let mut mixer = ObjectSounds::default();
        graph.start(&mut mixer, Some(IDENTITY))?;
        let mut audio = [[0.; 2]; 1024];
        mixer.render(&mut audio);
        assert!(audio.iter().flatten().all(|&v| v == 0.));
        let mut random = ParticleRandom::new(1);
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
            )?;
        }
        mixer.render(&mut audio);
        assert!(audio.iter().flatten().any(|&v| v != 0.));
        {
            let mut particles = graph.drawables().peekable();
            assert!(particles.peek().is_some());
            assert!(particles.all(|p| p.texture.instance == 0x258d44d0573757ff));
        }
        graph.stop(true, &mut mixer);
        audio.fill([0.; 2]);
        mixer.render(&mut audio);
        assert!(audio.iter().flatten().all(|&v| v == 0.));
        assert_eq!(graph.drawables().count(), 0);
        for (distance, expected_sound, expected_nested) in
            [(41., false, true), (151., false, false)]
        {
            // Use a fresh instance so a sound released at a previous LOD
            // cannot contribute to this frame.
            let mut instance = Graph::new(&source.effect)?;
            instance.start(&mut mixer, Some(IDENTITY))?;
            instance.advance(
                1. / 60.,
                IDENTITY,
                View {
                    eye: [distance, 0., 0.],
                    forward: [-1., 0., 0.],
                },
                &mut random,
                &mut mixer,
            )?;
            assert_eq!(instance.occurrences[0].selected, expected_sound);
            assert_eq!(instance.occurrences[3].selected, expected_nested);
            instance.stop(true, &mut mixer);
        }
        Ok(())
    }
}
