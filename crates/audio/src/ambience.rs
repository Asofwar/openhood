//! Ambient sound layers: events that keep starting another event, either
//! without a position or at world emitters near the listener, while game
//! inputs switch them on.

use std::collections::HashMap;

use crate::ResponseCurve;

/// The most voices one layer keeps.
pub const MAX_LAYER_VOICES: u32 = 32;

/// Where a layer places the sounds it starts.
#[derive(Clone, Debug, PartialEq)]
pub enum Placement {
    /// Without a position.
    Global,
    /// At an emitter of type `emitter` closer than `radius` to the listener.
    Distributed { emitter: u32, radius: f32 },
}

/// The layer property a [`Switch`] sets.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    /// The layer runs while the value is not zero.
    Enabled,
    /// Voices kept at most; the magnitude without fraction, capped at
    /// [`MAX_LAYER_VOICES`].
    Polyphony,
}

/// A game input mapped through a curve onto a layer property.
#[derive(Clone, Debug, PartialEq)]
pub struct Switch {
    pub target: Target,
    /// Lower-case input name (see [`Ambience::set_input`]).
    pub input: String,
    /// `None` passes the input through.
    pub curve: Option<ResponseCurve>,
}

/// One layer as authored.
#[derive(Clone, Debug, PartialEq)]
pub struct Layer {
    pub placement: Placement,
    /// Catalog instance of the event the layer starts.
    pub event: u64,
    /// Seconds from one start to the next.
    pub delay: f32,
    pub polyphony: u32,
    /// Stop the layer's voices while it is switched off.
    pub stop_when_disabled: bool,
    pub switches: Vec<Switch>,
}

/// A world point that distributed layers can play at.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Emitter {
    /// Name hash of the emitter type, such as `tree`.
    pub kind: u32,
    pub position: [f32; 3],
    /// Excluded from every layer.
    pub hidden: bool,
}

/// What the layers need from the sound system.
pub trait AmbienceHost {
    /// Start `event` (at `position` when given) and return its handle, or
    /// `None` when no handle was available.
    fn start(&mut self, event: u64, position: Option<[f32; 3]>) -> Option<u32>;
    /// Stop a started sound. Its completion arrives through
    /// [`Ambience::complete`].
    fn stop(&mut self, handle: u32);
}

struct State {
    layer: Layer,
    enabled: bool,
    polyphony: u32,
    timer: f32,
    voices: Vec<u32>,
    candidates: Vec<[f32; 3]>,
}

/// The ambient layers of the current world.
pub struct Ambience {
    layers: Vec<State>,
    inputs: HashMap<String, f32>,
    random: u32,
}

impl Ambience {
    /// Layers start switched on, with no inputs set.
    pub fn new(layers: Vec<Layer>, seed: u32) -> Self {
        let mut ambience = Self {
            layers: Vec::new(),
            inputs: HashMap::new(),
            random: seed | 1,
        };
        ambience.add_layers(layers);
        ambience
    }

    /// Append layers, switched on, after the existing ones.
    pub fn add_layers(&mut self, layers: Vec<Layer>) {
        self.layers.extend(layers.into_iter().map(|layer| State {
            enabled: true,
            polyphony: layer.polyphony.min(MAX_LAYER_VOICES),
            timer: 0.,
            voices: Vec::new(),
            candidates: Vec::new(),
            layer,
        }));
    }

    /// Stop every layer's sounds and remove the layers; inputs stay.
    pub fn remove_layers(&mut self, host: &mut impl AmbienceHost) {
        self.stop_all(host);
        self.layers.clear();
    }

    /// Set a game input, such as `timeofday` in hours.
    pub fn set_input(&mut self, name: &str, value: f32) {
        self.inputs.insert(name.to_ascii_lowercase(), value);
    }

    /// Voices a layer currently keeps.
    pub fn voices(&self, layer: usize) -> &[u32] {
        self.layers.get(layer).map_or(&[], |s| &s.voices)
    }

    /// Whether a layer is switched on.
    pub fn enabled(&self, layer: usize) -> bool {
        self.layers.get(layer).is_some_and(|s| s.enabled)
    }

    fn next_random(&mut self) -> u32 {
        self.random ^= self.random << 13;
        self.random ^= self.random >> 17;
        self.random ^= self.random << 5;
        self.random
    }

    fn unit(&mut self) -> f32 {
        (self.next_random() >> 8) as f32 / (1u32 << 24) as f32
    }

    /// Advance every layer by `dt` seconds. Each layer first takes its
    /// switches, then a distributed layer that is on collects the emitters of
    /// its type within its radius, then the layer may start one sound.
    pub fn update(
        &mut self,
        dt: f32,
        listener: [f32; 3],
        emitters: &[Emitter],
        host: &mut impl AmbienceHost,
    ) {
        for index in 0..self.layers.len() {
            self.apply_switches(index);
            let state = &mut self.layers[index];
            if !state.enabled {
                if state.layer.stop_when_disabled {
                    for &handle in &state.voices {
                        host.stop(handle);
                    }
                }
                continue;
            }
            if let Placement::Distributed { emitter, radius } = state.layer.placement {
                state.candidates.clear();
                state.candidates.extend(
                    emitters
                        .iter()
                        .filter(|e| {
                            !e.hidden && e.kind == emitter && {
                                let d2: f32 =
                                    (0..3).map(|i| (e.position[i] - listener[i]).powi(2)).sum();
                                d2 < radius * radius
                            }
                        })
                        .map(|e| e.position),
                );
            }
            self.tick(index, dt, host);
        }
    }

    fn apply_switches(&mut self, index: usize) {
        let state = &mut self.layers[index];
        let mut enabled = None;
        let mut polyphony = None;
        for switch in &state.layer.switches {
            let input = self.inputs.get(&switch.input).copied().unwrap_or(0.);
            let value = switch.curve.as_ref().map_or(input, |c| c.evaluate(input));
            let slot = match switch.target {
                Target::Enabled => &mut enabled,
                Target::Polyphony => &mut polyphony,
            };
            *slot = Some(slot.unwrap_or(1.) * value);
        }
        if let Some(value) = enabled {
            state.enabled = value != 0.;
        }
        if let Some(value) = polyphony {
            state.polyphony =
                (value.abs().trunc().min(u32::MAX as f32) as u32).min(MAX_LAYER_VOICES);
        }
    }

    fn tick(&mut self, index: usize, dt: f32, host: &mut impl AmbienceHost) {
        let state = &mut self.layers[index];
        let distributed = matches!(state.layer.placement, Placement::Distributed { .. });
        if distributed && state.candidates.is_empty() {
            return;
        }
        state.timer += dt;
        if state.timer < state.layer.delay {
            return;
        }
        let active = state.voices.len() as u32;
        let position = if distributed {
            let available = state.candidates.len();
            let limit = (available + available / 2).min(state.polyphony as usize) as u32;
            if active >= limit {
                return;
            }
            let fill = active as f32 / limit as f32;
            if self.unit() <= fill {
                return;
            }
            let pick = self.next_random() as usize % available;
            Some(self.layers[index].candidates[pick])
        } else {
            if active >= state.polyphony {
                return;
            }
            None
        };
        let state = &mut self.layers[index];
        if let Some(handle) = host.start(state.layer.event, position) {
            state.voices.push(handle);
        }
        state.timer = 0.;
    }

    /// A started sound completed or was stopped; its layer may start another.
    pub fn complete(&mut self, handle: u32) -> bool {
        for state in &mut self.layers {
            if let Some(at) = state.voices.iter().position(|&h| h == handle) {
                state.voices.remove(at);
                return true;
            }
        }
        false
    }

    /// Hand back the slots of sounds that are no longer `active`.
    pub fn release_finished(&mut self, active: impl Fn(u32) -> bool) {
        for state in &mut self.layers {
            state.voices.retain(|&handle| active(handle));
        }
    }

    /// Stop every layer's sounds and forget them (the world is leaving).
    pub fn stop_all(&mut self, host: &mut impl AmbienceHost) {
        for state in &mut self.layers {
            for handle in state.voices.drain(..) {
                host.stop(handle);
            }
        }
    }
}
