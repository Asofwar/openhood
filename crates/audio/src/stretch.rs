//! Time stretch of a voice (the template's `TimeStretch` stage): the
//! source runs faster or slower and the stretch restores its duration, so
//! the voice is shifted in pitch at its original length.
//!
//! Waveform-similarity overlap-add over 9 ms Hann windows at half overlap:
//! each window is taken from near its nominal place in the input, at the
//! offset (on a 16-frame grid) whose samples best match the natural
//! continuation of the window before.
//!
//! See `docs/scriptcore/Audio.md`, «Сдвиг высоты голоса сима».

use std::collections::VecDeque;

use crate::SAMPLE_RATE;

/// Frames of one channel set.
pub(crate) type Frame = [f32; 6];

/// Window length: 9 ms.
const WINDOW: usize = (SAMPLE_RATE as usize * 9) / 1000;
/// Output hop: half a window.
const HOP: usize = WINDOW / 2;
/// Grid of the offsets tried around the nominal window start.
const SEARCH_STEP: usize = 16;
/// Largest offset tried either way.
const SEARCH: usize = HOP / 2;

/// The stretch of one voice.
#[derive(Clone, Debug)]
pub(crate) struct Stretch {
    /// Output frames per input frame.
    factor: f64,
    channels: usize,
    window: Vec<f32>,
    /// Input frames from `base` on.
    input: VecDeque<Frame>,
    base: usize,
    /// Every input frame has been read.
    drained: bool,
    /// Nominal start of the next window, in input frames.
    nominal: f64,
    /// Start of the last window taken, `None` before the first.
    previous: Option<usize>,
    /// Overlap-add accumulator of one window.
    sum: Vec<Frame>,
    ready: VecDeque<Frame>,
}

impl Stretch {
    /// `factor` output frames per input frame, `0.5..=2`.
    pub(crate) fn new(factor: f32, channels: usize) -> Option<Self> {
        if !(0.5..=2.).contains(&factor) {
            return None;
        }
        let window = (0..WINDOW)
            .map(|i| {
                let phase = i as f32 / WINDOW as f32;
                0.5 - 0.5 * (phase * std::f32::consts::TAU).cos()
            })
            .collect();
        Some(Self {
            factor: f64::from(factor),
            channels: channels.clamp(1, 6),
            window,
            input: VecDeque::new(),
            base: 0,
            drained: false,
            nominal: 0.,
            previous: None,
            sum: vec![[0.; 6]; WINDOW],
            ready: VecDeque::new(),
        })
    }

    /// Output frames per input frame.
    pub(crate) fn factor(&self) -> f64 {
        self.factor
    }

    /// Frames already produced and not yet played.
    pub(crate) fn buffered(&self) -> usize {
        self.ready.len()
    }

    /// The next output frame, without consuming it. `pull` reads the next
    /// input frame and answers `None` at the end of the input.
    pub(crate) fn peek(&mut self, pull: &mut impl FnMut() -> Option<Frame>) -> Option<Frame> {
        while self.ready.is_empty() {
            if !self.produce(pull) {
                return None;
            }
        }
        self.ready.front().copied()
    }

    /// Consume the frame [`Self::peek`] returned.
    pub(crate) fn pop(&mut self) {
        self.ready.pop_front();
    }

    fn fill(&mut self, until: usize, pull: &mut impl FnMut() -> Option<Frame>) {
        while !self.drained && self.base + self.input.len() < until {
            match pull() {
                Some(frame) => self.input.push_back(frame),
                None => self.drained = true,
            }
        }
    }

    fn at(&self, index: usize) -> Frame {
        index
            .checked_sub(self.base)
            .and_then(|i| self.input.get(i))
            .copied()
            .unwrap_or([0.; 6])
    }

    /// Overlap-add one more window; false once the input is used up.
    fn produce(&mut self, pull: &mut impl FnMut() -> Option<Frame>) -> bool {
        let nominal = self.nominal.round() as usize;
        self.fill(nominal + SEARCH + WINDOW + HOP, pull);
        let end = self.base + self.input.len();
        if self.drained && nominal >= end {
            // Flush the half of the last window left in the accumulator, a
            // silent one too: the length never depends on the samples.
            if self.previous.take().is_some() {
                self.ready.extend(self.sum.drain(..HOP));
                self.sum.resize(WINDOW, [0.; 6]);
                return true;
            }
            return false;
        }
        let start = match self.previous {
            None => nominal,
            Some(previous) => self.best_start(nominal, previous + HOP),
        };
        for (i, weight) in self.window.iter().enumerate() {
            let frame = self.at(start + i);
            for (sum, sample) in self.sum[i].iter_mut().zip(frame).take(self.channels) {
                *sum += sample * weight;
            }
        }
        self.ready.extend(self.sum.drain(..HOP));
        self.sum.resize(WINDOW, [0.; 6]);
        self.previous = Some(start);
        self.nominal += HOP as f64 / self.factor;
        // Keep only what the next search can reach.
        let keep_from = (self.nominal.round() as usize)
            .saturating_sub(SEARCH)
            .min(start + HOP);
        while self.base < keep_from && !self.input.is_empty() {
            self.input.pop_front();
            self.base += 1;
        }
        true
    }

    /// The window start near `nominal` whose samples best match the input
    /// that would naturally follow the last window, from `natural` on.
    fn best_start(&self, nominal: usize, natural: usize) -> usize {
        let reach = (SEARCH / SEARCH_STEP) as isize;
        let mut best = (f32::NEG_INFINITY, nominal);
        for step in -reach..=reach {
            let Some(start) = nominal.checked_add_signed(step * SEARCH_STEP as isize) else {
                continue;
            };
            if start < self.base {
                continue;
            }
            let mut score = 0.;
            for i in (0..WINDOW).step_by(4) {
                let (a, b) = (self.at(start + i), self.at(natural + i));
                score += a
                    .iter()
                    .zip(b)
                    .take(self.channels)
                    .map(|(a, b)| a * b)
                    .sum::<f32>();
            }
            if score > best.0 {
                best = (score, start);
            }
        }
        best.1
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(factor: f32, input: &[f32]) -> Vec<f32> {
        let mut stretch = Stretch::new(factor, 1).unwrap();
        let mut source = input.iter().copied();
        let mut pull = || source.next().map(|s| [s, 0., 0., 0., 0., 0.]);
        let mut out = Vec::new();
        while let Some(frame) = stretch.peek(&mut pull) {
            out.push(frame[0]);
            stretch.pop();
        }
        out
    }

    #[test]
    fn the_output_lasts_factor_times_the_input() {
        let input: Vec<f32> = (0..48_000)
            .map(|i| (i as f32 * 220. * std::f32::consts::TAU / 48_000.).sin())
            .collect();
        for factor in [0.8, 1., 1.25] {
            let out = run(factor, &input);
            let expected = input.len() as f32 * factor;
            assert!(
                (out.len() as f32 - expected).abs() < WINDOW as f32 * 2.,
                "{factor}: {} vs {expected}",
                out.len()
            );
        }
    }

    #[test]
    fn a_unit_stretch_rebuilds_the_steady_part_of_the_input() {
        let input: Vec<f32> = (0..4_800)
            .map(|i| (i as f32 * 300. * std::f32::consts::TAU / 48_000.).sin())
            .collect();
        let out = run(1., &input);
        for i in WINDOW..input.len() - WINDOW {
            assert!((out[i] - input[i]).abs() < 1e-3, "{i}");
        }
    }

    #[test]
    fn factors_outside_the_range_are_refused() {
        assert!(Stretch::new(0.4, 1).is_none());
        assert!(Stretch::new(2.5, 1).is_none());
    }
}
