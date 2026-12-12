use std::sync::Arc;

use crate::{Clip, SAMPLE_RATE};

/// Shared f32 PCM at the source's authored rate: one to six interleaved
/// channels in the mixer's order.
#[derive(Clone)]
pub struct ResidentPcm {
    samples: Arc<[f32]>,
    channels: usize,
    rate: u32,
    loop_start: Option<usize>,
}

impl ResidentPcm {
    /// Validate once when loading a resource; each voice has an independent cursor.
    pub fn new(samples: Arc<[f32]>, rate: u32, loop_start: Option<usize>) -> Option<Self> {
        Self::interleaved(samples, 1, rate, loop_start)
    }

    /// Interleaved frames of `channels` samples; `loop_start` counts frames.
    pub fn interleaved(
        samples: Arc<[f32]>,
        channels: usize,
        rate: u32,
        loop_start: Option<usize>,
    ) -> Option<Self> {
        if samples.is_empty()
            || !(1..=6).contains(&channels)
            || samples.len() % channels != 0
            || rate == 0
            || loop_start.is_some_and(|i| i >= samples.len() / channels)
            || !samples.iter().all(|s| s.is_finite())
        {
            return None;
        }
        Some(Self {
            samples,
            channels,
            rate,
            loop_start,
        })
    }

    /// Channels per frame.
    pub fn channels(&self) -> usize {
        self.channels
    }
}

enum Source {
    Resident(ResidentPcm),
    Pcm16(Clip),
}

/// Linear gain change in output frames. Release completes its voice at the endpoint.
struct Ramp {
    from: f32,
    to: f32,
    frames: u64,
    elapsed: u64,
    release: bool,
}

impl Ramp {
    fn gain(&self) -> f32 {
        self.from + (self.to - self.from) * (self.elapsed as f32 / self.frames as f32)
    }
}

pub(crate) struct Voice {
    source: Source,
    rate: u32,
    length: usize,
    loop_start: Option<usize>,
    gain: f32,
    ramp: Option<Ramp>,
    // Numerator of the source position, with the mixer's sample rate as denominator.
    phase: u128,
    /// Source position gained per output frame, in the same units: the
    /// source rate times the playback pitch.
    step: u128,
}

impl Voice {
    pub(crate) fn resident(clip: ResidentPcm, gain: f32) -> Self {
        Self {
            rate: clip.rate,
            length: clip.samples.len() / clip.channels,
            loop_start: clip.loop_start,
            gain,
            ramp: None,
            phase: 0,
            step: u128::from(clip.rate),
            source: Source::Resident(clip),
        }
    }

    pub(crate) fn pcm16(clip: Clip, looping: bool) -> Self {
        Self {
            rate: SAMPLE_RATE,
            length: clip.frames(),
            loop_start: looping.then_some(0),
            gain: 1.,
            ramp: None,
            phase: 0,
            step: u128::from(SAMPLE_RATE),
            source: Source::Pcm16(clip),
        }
    }

    /// Play at `pitch` times the source rate (a frequency ratio). The rate
    /// changes at once; values outside `0..=10` are ignored.
    pub(crate) fn set_pitch(&mut self, pitch: f32) {
        if !(0. ..=10.).contains(&pitch) {
            return;
        }
        self.step = (f64::from(self.rate) * f64::from(pitch)).round() as u128;
    }

    pub(crate) fn attack(&mut self, frames: u64) {
        if frames > 0 {
            self.ramp = Some(Ramp {
                from: 0.,
                to: 1.,
                frames,
                elapsed: 0,
                release: false,
            });
        }
    }

    pub(crate) fn release(&mut self, frames: u64) {
        let from = self.ramp.as_ref().map_or(1., Ramp::gain);
        self.ramp = Some(Ramp {
            from,
            to: 0.,
            frames,
            elapsed: 0,
            release: true,
        });
    }

    /// Drop any ramp: the voice plays at its full gain again.
    pub(crate) fn clear_ramp(&mut self) {
        self.ramp = None;
    }

    /// A release ramp is under way.
    pub(crate) fn releasing(&self) -> bool {
        self.ramp.as_ref().is_some_and(|ramp| ramp.release)
    }

    /// Output frames from the current position to the end of the sample,
    /// rounded up; a looping sample counts to the end of its current pass.
    pub(crate) fn remaining_frames(&self) -> u64 {
        let end = self.length as u128 * u128::from(SAMPLE_RATE);
        if self.step == 0 {
            return u64::MAX;
        }
        u64::try_from(end.saturating_sub(self.phase).div_ceil(self.step)).unwrap_or(u64::MAX)
    }

    /// Channels per frame.
    pub(crate) fn channels(&self) -> usize {
        match &self.source {
            Source::Resident(clip) => clip.channels,
            Source::Pcm16(_) => 1,
        }
    }

    fn sample(&self, index: usize, channel: usize) -> f32 {
        match &self.source {
            Source::Resident(clip) => clip.samples[index * clip.channels + channel],
            Source::Pcm16(clip) => clip.sample(index).expect("valid playback cursor"),
        }
    }

    /// Linear reconstruction of one channel for dry output between
    /// adjacent source frames.
    pub(crate) fn current(&self, channel: usize) -> f32 {
        let denominator = u128::from(SAMPLE_RATE);
        let index = (self.phase / denominator) as usize;
        let a = self.sample(index, channel);
        let remainder = self.phase % denominator;
        let gain = self.gain * self.ramp.as_ref().map_or(1., Ramp::gain);
        if remainder == 0 {
            return a * gain;
        }
        let next = if index + 1 < self.length {
            index + 1
        } else {
            self.loop_start.unwrap_or(index)
        };
        (a + (self.sample(next, channel) - a) * (remainder as f32 / SAMPLE_RATE as f32)) * gain
    }

    /// Move in output-frame units. A one-shot returns its exact completion
    /// offset within the step so headless playback preserves callback order.
    pub(crate) fn advance(&mut self, frames: u64) -> Option<u64> {
        let denominator = u128::from(SAMPLE_RATE);
        let end = self.length as u128 * denominator;
        let rate = self.step;
        let mut release_end = None;
        if let Some(ramp) = &mut self.ramp {
            let remaining = ramp.frames - ramp.elapsed;
            ramp.elapsed += remaining.min(frames);
            if frames >= remaining {
                if ramp.release {
                    release_end = Some(remaining);
                } else {
                    self.ramp = None;
                }
            }
        }
        let target = self.phase + u128::from(frames) * rate;
        if target < end || rate == 0 {
            self.phase = target;
        } else if let Some(start) = self.loop_start {
            let begin = start as u128 * denominator;
            self.phase = begin + (target - end) % (end - begin);
        } else {
            let natural_end = (end - self.phase).div_ceil(rate) as u64;
            return Some(release_end.map_or(natural_end, |t| t.min(natural_end)));
        }
        release_end
    }
}
