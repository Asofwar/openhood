use std::sync::Arc;

use crate::{Clip, SAMPLE_RATE};

/// Shared mono f32 PCM at the source's authored rate.
#[derive(Clone)]
pub struct ResidentMono {
    samples: Arc<[f32]>,
    rate: u32,
    loop_start: Option<usize>,
}

impl ResidentMono {
    /// Validate once when loading a resource; each voice has an independent cursor.
    pub fn new(samples: Arc<[f32]>, rate: u32, loop_start: Option<usize>) -> Option<Self> {
        if samples.is_empty()
            || rate == 0
            || loop_start.is_some_and(|i| i >= samples.len())
            || !samples.iter().all(|s| s.is_finite())
        {
            return None;
        }
        Some(Self {
            samples,
            rate,
            loop_start,
        })
    }
}

enum Source {
    Resident(ResidentMono),
    Pcm16(Clip),
}

pub(crate) struct Voice {
    source: Source,
    rate: u32,
    length: usize,
    loop_start: Option<usize>,
    gain: f32,
    // Numerator of the source position, with the mixer's sample rate as denominator.
    phase: u128,
}

impl Voice {
    pub(crate) fn resident(clip: ResidentMono, gain: f32) -> Self {
        Self {
            rate: clip.rate,
            length: clip.samples.len(),
            loop_start: clip.loop_start,
            gain,
            phase: 0,
            source: Source::Resident(clip),
        }
    }

    pub(crate) fn pcm16(clip: Clip, looping: bool) -> Self {
        Self {
            rate: SAMPLE_RATE,
            length: clip.frames(),
            loop_start: looping.then_some(0),
            gain: 1.,
            phase: 0,
            source: Source::Pcm16(clip),
        }
    }

    fn sample(&self, index: usize) -> f32 {
        match &self.source {
            Source::Resident(clip) => clip.samples[index],
            Source::Pcm16(clip) => clip.sample(index).expect("valid playback cursor"),
        }
    }

    /// Linear reconstruction for dry output between adjacent source samples.
    pub(crate) fn current(&self) -> f32 {
        let denominator = u128::from(SAMPLE_RATE);
        let index = (self.phase / denominator) as usize;
        let a = self.sample(index);
        let remainder = self.phase % denominator;
        if remainder == 0 {
            return a * self.gain;
        }
        let next = if index + 1 < self.length {
            index + 1
        } else {
            self.loop_start.unwrap_or(index)
        };
        (a + (self.sample(next) - a) * (remainder as f32 / SAMPLE_RATE as f32)) * self.gain
    }

    /// Move in output-frame units. A one-shot returns its exact completion
    /// offset within the step so headless playback preserves callback order.
    pub(crate) fn advance(&mut self, frames: u64) -> Option<u64> {
        let denominator = u128::from(SAMPLE_RATE);
        let end = self.length as u128 * denominator;
        let rate = u128::from(self.rate);
        let target = self.phase + u128::from(frames) * rate;
        if target < end {
            self.phase = target;
        } else if let Some(start) = self.loop_start {
            let begin = start as u128 * denominator;
            self.phase = begin + (target - end) % (end - begin);
        } else {
            return Some((end - self.phase).div_ceil(rate) as u64);
        }
        None
    }
}
