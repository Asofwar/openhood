//! Kind 4 Swarm components: named visuals started one after another.
//!
//! `docs/formats/swarm.md` describes the TS3W 1.67.2 sequence component.

use std::sync::Arc;

use anyhow::{Context, Result};
use oh_assets::swarm::LoadedParticleEffect;
use oh_audio::ObjectSounds;
use oh_formats::swarm::ParticleEffect;
use oh_world::particles::{ParticleDrawable, ParticlePose, ParticleRandom};

use super::{
    graph::{Graph, Host, View},
    meta::Child,
};

const LOOP: u32 = 1;
const HARD_STOP_CHILDREN: u32 = 4;
const KEEP_RUNNING_CHILDREN: u32 = 8;

pub(super) struct Sequence {
    effect: Arc<ParticleEffect>,
    index: usize,
    /// Each element's visual, `None` for an empty or unknown name.
    visuals: Vec<Option<Arc<LoadedParticleEffect>>>,
    running: bool,
    time: f32,
    element: usize,
    switch: f32,
    waiting: bool,
    current: Option<Child>,
    lingering: Vec<Child>,
}

/// The longest the row switches between its visuals, or `None` if it loops or
/// waits for one of them.
pub(super) fn lifespan(row: &oh_formats::swarm::Sequence) -> Option<f32> {
    let timed = row.flags & LOOP == 0 && row.elements.iter().all(|e| e.time_range[0] >= 0.);
    timed.then(|| row.elements.iter().map(|e| e.time_range[1]).sum())
}

impl Sequence {
    pub(super) fn new(
        effect: Arc<ParticleEffect>,
        index: usize,
        host: &mut dyn Host,
    ) -> Result<Self> {
        let sequence = effect
            .sequences
            .get(index)
            .context("invalid sequence reference")?;
        let visuals = sequence
            .elements
            .iter()
            .map(|element| {
                // The sequence stops the others when it moves on.
                let unstopped =
                    element.time_range[0] < 0. || sequence.flags & KEEP_RUNNING_CHILDREN != 0;
                if unstopped {
                    super::graph::resolve_ownerless(host, &element.effect)
                } else {
                    super::graph::resolve(host, &element.effect)
                }
            })
            .collect::<Result<_>>()?;
        Ok(Self {
            effect,
            index,
            visuals,
            running: false,
            time: 0.,
            element: 0,
            switch: 0.,
            waiting: false,
            current: None,
            lingering: Vec::new(),
        })
    }

    fn flags(&self) -> u32 {
        self.effect.sequences[self.index].flags
    }

    /// A soft start begins at the first element. A hard start goes on from
    /// where the last run stopped.
    pub(super) fn start(&mut self, hard: bool) {
        if self.visuals.is_empty() {
            self.running = false;
            return;
        }
        self.running = true;
        if hard {
            return;
        }
        self.time = 0.;
        self.element = 0;
        self.switch = 0.;
        self.waiting = false;
    }

    /// Stops the current element. A hard stop also ends all lingering visuals.
    pub(super) fn stop(&mut self, hard: bool, mixer: &mut ObjectSounds) {
        if let Some(mut child) = self.current.take() {
            child.graph.stop(hard, mixer);
            if child.graph.is_live() && self.flags() & HARD_STOP_CHILDREN == 0 {
                self.lingering.push(child);
            }
        }
        self.lingering.retain(|child| child.graph.is_live());
        if hard {
            for mut child in self.lingering.drain(..) {
                child.graph.stop(true, mixer);
            }
        }
        self.running = false;
    }

    /// A sequence stays active while it runs or a child visual is still winding down.
    pub(super) fn is_active(&self) -> bool {
        self.running || !self.lingering.is_empty()
    }

    /// Hands the current element over when the sequence moves on.
    fn retire(&mut self, mixer: &mut ObjectSounds) {
        let Some(mut child) = self.current.take() else {
            return;
        };
        let flags = self.flags();
        if flags & KEEP_RUNNING_CHILDREN != 0 {
            self.lingering.push(child);
            return;
        }
        let hard = flags & HARD_STOP_CHILDREN != 0;
        child.graph.stop(hard, mixer);
        if !hard {
            self.lingering.push(child);
        }
        self.lingering.retain(|child| child.graph.is_live());
    }

    /// Advances the sequence, then updates the current visual and all lingering ones.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn advance(
        &mut self,
        dt: f32,
        [outer, pose]: [ParticlePose; 2],
        view: View,
        rng: &mut ParticleRandom,
        mixer: &mut ObjectSounds,
        host: &mut dyn Host,
    ) -> Result<()> {
        if self.running {
            self.step(dt, [outer, pose], rng, mixer, host)?;
        }
        if let Some(child) = self.current.as_mut() {
            (child.outer, child.pose) = (Some(outer), pose);
            child.advance(dt, view, rng, mixer, host)?;
        }
        for child in &mut self.lingering {
            child.outer = Some(outer);
            child.advance(dt, view, rng, mixer, host)?;
        }
        self.lingering.retain(|child| child.graph.is_live());
        Ok(())
    }

    fn step(
        &mut self,
        dt: f32,
        [outer, pose]: [ParticlePose; 2],
        rng: &mut ParticleRandom,
        mixer: &mut ObjectSounds,
        host: &mut dyn Host,
    ) -> Result<()> {
        self.time += dt;
        if self.waiting {
            if self.current.as_ref().is_some_and(|c| c.graph.is_live()) {
                return Ok(());
            }
            self.switch = self.time;
        } else if self.time < self.switch {
            return Ok(());
        }
        if self.switch > 0. {
            self.element += 1;
        }
        let flags = self.flags();
        if self.element >= self.visuals.len() {
            if flags & LOOP == 0 {
                self.retire(mixer);
                self.stop(flags & HARD_STOP_CHILDREN != 0, mixer);
                return Ok(());
            }
            self.element = 0;
        }
        self.retire(mixer);
        let effect = self.effect.clone();
        let element = &effect.sequences[self.index].elements[self.element];
        if element.time_range[0] >= 0. {
            self.switch += rng.uniform(element.time_range);
            self.waiting = false;
        } else {
            self.waiting = true;
        }
        if let Some(source) = &self.visuals[self.element] {
            // The original starts the visual hard with flag bit 1 (value 2).
            // This start is always soft.
            let mut child = Child {
                graph: Graph::again(source.clone(), host)?,
                outer: Some(outer),
                pose,
            };
            let world = child.world();
            child.graph.start(mixer, Some(world), rng)?;
            self.current = Some(child);
        }
        Ok(())
    }

    pub(super) fn visit<'a>(
        &'a self,
        tint: [f32; 4],
        visit: &mut dyn FnMut(&'a Arc<LoadedParticleEffect>, ParticleDrawable<'a>),
    ) {
        for child in self.current.iter().chain(&self.lingering) {
            child.graph.visit(tint, visit);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::graph::{
        tests::{endless_visuals, TestHost},
        IDENTITY,
    };
    use super::super::meta::tests::{effect_with, empty_visual};
    use super::*;
    use oh_formats::swarm::{Sequence as Row, SequenceElement};

    const VIEW: View = View {
        eye: [0.; 3],
        forward: [0., 0., 1.],
    };

    fn run(flags: u32, steps: &[f32]) -> Result<Vec<(usize, bool, bool)>> {
        let mut host = TestHost::default();
        host.effects.insert("a".into(), empty_visual());
        host.effects.insert("b".into(), empty_visual());
        let elements = vec![
            SequenceElement {
                time_range: [1., 1.],
                effect: "a".into(),
            },
            SequenceElement {
                time_range: [-1., -1.],
                effect: "b".into(),
            },
        ];
        let effect = Arc::new(effect_with(Vec::new(), vec![Row { elements, flags }]));
        let mut sequence = Sequence::new(effect, 0, &mut host)?;
        let (mut rng, mut mixer) = (ParticleRandom::new(1), ObjectSounds::default());
        sequence.start(false);
        let mut seen = Vec::new();
        for &dt in steps {
            sequence.advance(dt, [IDENTITY; 2], VIEW, &mut rng, &mut mixer, &mut host)?;
            seen.push((sequence.element, sequence.waiting, sequence.is_active()));
        }
        Ok(seen)
    }

    #[test]
    fn timed_elements_wait_their_window_and_open_ones_wait_for_the_visual() -> Result<()> {
        // Element 0 holds one second; element 1 waits for its visual, which
        // has nothing to show, so the next update moves on and loops.
        assert_eq!(
            run(LOOP, &[0.01, 0.5, 0.5, 0.01])?,
            [
                (0, false, true),
                (0, false, true),
                (1, true, true),
                (0, false, true)
            ]
        );
        Ok(())
    }

    /// A sequence stops a visual it has given a time, unless it keeps all.
    #[test]
    fn a_visual_without_an_end_needs_a_timed_element() {
        for (time, flags, plays) in [
            (1., LOOP, true),
            (-1., LOOP, false),
            (1., LOOP | KEEP_RUNNING_CHILDREN, false),
        ] {
            let mut host = TestHost::default();
            host.effects.insert("child".into(), empty_visual());
            host.effects
                .extend(endless_visuals().map(|(name, visual)| (name.to_owned(), visual)));
            for (effect, plays) in [("limited", true), ("stuck", plays)] {
                let elements = vec![SequenceElement {
                    time_range: [time; 2],
                    effect: effect.into(),
                }];
                let effect = Arc::new(effect_with(Vec::new(), vec![Row { elements, flags }]));
                let built = Sequence::new(effect, 0, &mut host);
                assert_eq!(built.is_ok(), plays, "{time} {flags}");
            }
        }
    }

    #[test]
    fn a_sequence_without_the_loop_flag_stops_after_its_last_element() -> Result<()> {
        assert_eq!(
            run(0, &[0.01, 1., 0.01])?,
            [(0, false, true), (1, true, true), (2, true, false)]
        );
        Ok(())
    }
}
