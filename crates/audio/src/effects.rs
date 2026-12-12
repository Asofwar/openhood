//! Per-voice effects after the distance filters: the ring modulator and
//! the feedback delay of the voice template, and the two sends (main and
//! the reverb submix) that the voice level goes through.
//!
//! See `docs/scriptcore/Audio.md`, «Высота тона и эффекты голоса».

use crate::SAMPLE_RATE;

/// Effect settings of one voice, fixed when the voice is created.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct VoiceEffects {
    /// Ring modulator carrier in hertz; zero bypasses it.
    pub ring_frequency: f32,
    /// Feedback delay in seconds; zero bypasses it.
    pub delay: f32,
    /// Feedback of the delay, clamped to ±0.99.
    pub feedback: f32,
    /// Level of the reverb submix send relative to the main send.
    pub wet: f32,
    /// Level of the main send.
    pub send: f32,
    /// Initial low-pass cutoff in hertz (the mummy voice), kept while no
    /// distance curve drives the low-pass stage.
    pub lowpass: Option<f32>,
}

impl Default for VoiceEffects {
    fn default() -> Self {
        Self {
            ring_frequency: 0.,
            delay: 0.,
            feedback: 0.,
            wet: 0.,
            send: 1.,
            lowpass: None,
        }
    }
}

impl VoiceEffects {
    /// The factor of both sends together. The reverb submix holds no
    /// reverberator, so its send adds a second dry copy of the voice.
    pub(crate) fn send_level(&self) -> f32 {
        self.send * (1. + self.wet)
    }
}

/// Entries of the carrier table: one sine period.
const SINE_ENTRIES: usize = 4096;
/// The carrier phase wraps at 2^28; its top 12 bits index the table.
const PHASE_BITS: u32 = 28;

fn sine(index: usize) -> f32 {
    (index as f64 * std::f64::consts::TAU / SINE_ENTRIES as f64).sin() as f32
}

/// The running state of a voice's effects; channels share the carrier.
#[derive(Clone, Debug, Default)]
pub(crate) struct Effects {
    settings: Option<VoiceEffects>,
    phase: u32,
    step: u32,
    delays: Vec<Delay>,
}

impl Effects {
    pub(crate) fn new(settings: VoiceEffects, channels: usize) -> Self {
        let frequency = if settings.ring_frequency.is_finite() {
            settings.ring_frequency.max(0.)
        } else {
            0.
        };
        let step = (f64::from(frequency) / f64::from(SAMPLE_RATE) * f64::from(1u32 << PHASE_BITS))
            .round()
            .min(f64::from(u32::MAX)) as u32;
        let length = if settings.delay.is_finite() && settings.delay > 0. {
            (f64::from(settings.delay) * f64::from(SAMPLE_RATE)).round() as usize
        } else {
            0
        };
        let feedback = if settings.feedback.is_finite() {
            settings.feedback.clamp(-0.99, 0.99)
        } else {
            0.
        };
        Self {
            settings: Some(settings),
            phase: 0,
            step,
            delays: if length > 0 {
                (0..channels)
                    .map(|_| Delay::new(length, feedback))
                    .collect()
            } else {
                Vec::new()
            },
        }
    }

    /// Ring modulation, then the delay, of one channel's sample.
    pub(crate) fn process(&mut self, channel: usize, sample: f32) -> f32 {
        let mut sample = sample;
        if self.step != 0 {
            sample *= sine((self.phase >> (PHASE_BITS - 12)) as usize);
        }
        if let Some(delay) = self.delays.get_mut(channel) {
            sample = delay.process(sample);
        }
        sample
    }

    /// Move the carrier on by one frame.
    pub(crate) fn advance(&mut self) {
        self.phase = self.phase.wrapping_add(self.step) & ((1 << PHASE_BITS) - 1);
    }

    pub(crate) fn send_level(&self) -> f32 {
        self.settings.map_or(1., |s| s.send_level())
    }
}

/// A feedback comb with only its wet output: `y[n] = x[n-D] + g y[n-D]`.
#[derive(Clone, Debug)]
struct Delay {
    line: Vec<f32>,
    cursor: usize,
    feedback: f32,
}

impl Delay {
    fn new(length: usize, feedback: f32) -> Self {
        Self {
            line: vec![0.; length],
            cursor: 0,
            feedback,
        }
    }

    fn process(&mut self, x: f32) -> f32 {
        let old = self.line[self.cursor];
        self.line[self.cursor] = x + self.feedback * old;
        self.cursor = (self.cursor + 1) % self.line.len();
        old
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_ring_modulator_multiplies_by_a_table_sine() {
        let mut effects = Effects::new(
            VoiceEffects {
                ring_frequency: 75.,
                ..VoiceEffects::default()
            },
            1,
        );
        let mut out = Vec::new();
        for _ in 0..SAMPLE_RATE / 75 {
            out.push(effects.process(0, 1.));
            effects.advance();
        }
        assert_eq!(out[0], 0.);
        let quarter = out.len() / 4;
        assert!((out[quarter] - 1.).abs() < 1e-3);
        assert!((out[3 * quarter] + 1.).abs() < 1e-3);
    }

    #[test]
    fn the_delay_repeats_the_input_with_feedback_and_no_dry_path() {
        let mut effects = Effects::new(
            VoiceEffects {
                delay: 2. / SAMPLE_RATE as f32,
                feedback: 0.5,
                ..VoiceEffects::default()
            },
            2,
        );
        let out: Vec<f32> = [1., 0., 0., 0., 0., 0.]
            .into_iter()
            .map(|x| effects.process(1, x))
            .collect();
        assert_eq!(out, vec![0., 0., 1., 0., 0.5, 0.]);
        // The other channel has its own line.
        assert_eq!(effects.process(0, 1.), 0.);
    }

    #[test]
    fn sends_add_a_dry_copy_for_the_reverb_bus() {
        let ghost = VoiceEffects {
            delay: 0.2,
            feedback: 0.2,
            wet: 0.8,
            send: 0.42,
            ..VoiceEffects::default()
        };
        assert!((Effects::new(ghost, 1).send_level() - 0.42 * 1.8).abs() < 1e-6);
        assert_eq!(Effects::default().send_level(), 1.);
    }
}
