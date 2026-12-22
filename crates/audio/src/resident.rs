use std::sync::Arc;

use crate::stretch::{Frame, Stretch};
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

    /// Memory of the shared samples.
    pub fn bytes(&self) -> usize {
        std::mem::size_of_val(&*self.samples)
    }

    /// Channels per frame.
    pub fn channels(&self) -> usize {
        self.channels
    }
}

/// Most source frames the resampler reads per output frame.
const MAX_RATIO: f64 = 4.;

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
    /// Playback pitch ratio, before the shift.
    pitch: f32,
    // Numerator of the source position, with the mixer's sample rate as denominator.
    phase: u128,
    /// Source position gained per output frame, in the same units: the
    /// source rate times the playback pitch.
    step: u128,
    /// The time stretch that keeps the length of a shifted voice, and the
    /// output frame it has ready.
    stretch: Option<Box<(Stretch, Option<Frame>)>>,
    /// Pitch shift the stretch compensates; it multiplies the source rate.
    shift: f32,
}

impl Voice {
    pub(crate) fn resident(clip: ResidentPcm, gain: f32) -> Self {
        Self {
            rate: clip.rate,
            length: clip.samples.len() / clip.channels,
            loop_start: clip.loop_start,
            gain,
            ramp: None,
            pitch: 1.,
            phase: 0,
            step: u128::from(clip.rate),
            stretch: None,
            shift: 1.,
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
            pitch: 1.,
            phase: 0,
            step: u128::from(SAMPLE_RATE),
            stretch: None,
            shift: 1.,
            source: Source::Pcm16(clip),
        }
    }

    /// Play at `pitch` times the source rate (a frequency ratio). The rate
    /// changes at once; values outside `0..=10` are ignored, and the source
    /// never runs faster than [`MAX_RATIO`] frames per output frame.
    pub(crate) fn set_pitch(&mut self, pitch: f32) {
        if !(0. ..=10.).contains(&pitch) {
            return;
        }
        self.pitch = pitch;
        // The resampler moves at most four source frames per output frame.
        let ratio = (f64::from(self.rate) * f64::from(pitch) * f64::from(self.shift)
            / f64::from(SAMPLE_RATE))
        .min(MAX_RATIO);
        self.step = (ratio * f64::from(SAMPLE_RATE)).round() as u128;
    }

    /// Shift the voice's pitch by `shift` (`0.5..=2`) at its own length:
    /// the source runs `shift` times faster and a time stretch restores the
    /// duration. Set before the voice plays; other values are ignored.
    pub(crate) fn set_shift(&mut self, shift: f32) {
        let Some(stretch) = Stretch::new(shift, self.channels()) else {
            return;
        };
        self.shift = shift;
        self.stretch = Some(Box::new((stretch, None)));
        self.set_pitch(self.pitch);
        self.refill();
    }

    /// The source frame at the cursor, reconstructed linearly between
    /// adjacent source frames, without gain.
    fn source_frame(&self) -> Frame {
        let mut frame = [0.; 6];
        for (channel, value) in frame.iter_mut().enumerate().take(self.channels()) {
            *value = self.interpolated(channel);
        }
        frame
    }

    /// Move the source cursor by one step; false at the end of a one-shot.
    fn step_source(&mut self) -> bool {
        let denominator = u128::from(SAMPLE_RATE);
        let end = self.length as u128 * denominator;
        let target = self.phase + self.step;
        if target < end || self.step == 0 {
            self.phase = target;
            true
        } else if let Some(start) = self.loop_start {
            let begin = start as u128 * denominator;
            self.phase = begin + (target - end) % (end - begin);
            true
        } else {
            self.phase = end;
            false
        }
    }

    /// Bring the stretch's next output frame up.
    fn refill(&mut self) {
        let Some(mut state) = self.stretch.take() else {
            return;
        };
        let mut ended = self.phase >= self.length as u128 * u128::from(SAMPLE_RATE);
        let mut pull = || {
            if ended {
                return None;
            }
            let frame = self.source_frame();
            ended = !self.step_source();
            Some(frame)
        };
        state.1 = state.0.peek(&mut pull);
        self.stretch = Some(state);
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
        let source =
            u64::try_from(end.saturating_sub(self.phase).div_ceil(self.step)).unwrap_or(u64::MAX);
        match &self.stretch {
            Some(state) => (source as f64 * state.0.factor()) as u64 + state.0.buffered() as u64,
            None => source,
        }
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
        let gain = self.gain * self.ramp.as_ref().map_or(1., Ramp::gain);
        if let Some(state) = &self.stretch {
            return state.1.map_or(0., |frame| frame[channel]) * gain;
        }
        self.interpolated(channel) * gain
    }

    fn interpolated(&self, channel: usize) -> f32 {
        let denominator = u128::from(SAMPLE_RATE);
        let index = (self.phase / denominator) as usize;
        let a = self.sample(index, channel);
        let remainder = self.phase % denominator;
        if remainder == 0 {
            return a;
        }
        let next = if index + 1 < self.length {
            index + 1
        } else {
            self.loop_start.unwrap_or(index)
        };
        a + (self.sample(next, channel) - a) * (remainder as f32 / SAMPLE_RATE as f32)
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
        if self.stretch.is_some() {
            for played in 1..=frames {
                if let Some(state) = &mut self.stretch {
                    state.0.pop();
                }
                self.refill();
                if !self.stretch.as_ref().is_some_and(|state| state.1.is_some()) {
                    return Some(release_end.map_or(played, |t| t.min(played)));
                }
            }
            return release_end;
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_resampler_reads_at_most_four_source_frames_per_output_frame() {
        let clip = ResidentPcm::new(Arc::from([0.5f32; 4_800]), SAMPLE_RATE, None).unwrap();
        let mut voice = Voice::resident(clip.clone(), 1.);
        voice.set_pitch(3.);
        assert_eq!(voice.remaining_frames(), 1_600);
        voice.set_pitch(8.);
        assert_eq!(voice.remaining_frames(), 1_200);
        let mut slow = Voice::resident(
            ResidentPcm::new(Arc::from([0.5f32; 2_400]), SAMPLE_RATE / 2, None).unwrap(),
            1.,
        );
        slow.set_pitch(8.);
        assert_eq!(slow.remaining_frames(), 600);
    }
}
