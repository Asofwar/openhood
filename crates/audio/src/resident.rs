use std::sync::Arc;

use crate::stretch::{Frame, Stretch};
use crate::{Clip, SAMPLE_RATE};

/// A sound the mixer decodes in blocks while it plays.
pub trait PcmStream: Send + Sync {
    /// Decode the interleaved frames from `first` on into `out`, the same
    /// samples whatever the range. The mixer asks only for frames inside the
    /// sound, and only for those it mixes: a voice that merely advances
    /// decodes nothing.
    fn read(&self, first: usize, out: &mut [f32]);
}

#[derive(Clone)]
enum Samples {
    Decoded(Arc<[f32]>),
    Stream(Arc<dyn PcmStream>),
}

/// Shared f32 PCM at the source's authored rate: one to six interleaved
/// channels in the mixer's order.
#[derive(Clone)]
pub struct ResidentPcm {
    samples: Samples,
    frames: usize,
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
        if !(1..=6).contains(&channels)
            || samples.len() % channels != 0
            || !samples.iter().all(|s| s.is_finite())
        {
            return None;
        }
        let frames = samples.len() / channels;
        Self::checked(
            Samples::Decoded(samples),
            frames,
            channels,
            rate,
            loop_start,
        )
    }

    /// `frames` interleaved frames of `channels` samples that `stream`
    /// decodes on demand; `loop_start` counts frames.
    pub fn stream(
        stream: Arc<dyn PcmStream>,
        frames: usize,
        channels: usize,
        rate: u32,
        loop_start: Option<usize>,
    ) -> Option<Self> {
        Self::checked(Samples::Stream(stream), frames, channels, rate, loop_start)
    }

    fn checked(
        samples: Samples,
        frames: usize,
        channels: usize,
        rate: u32,
        loop_start: Option<usize>,
    ) -> Option<Self> {
        let valid = frames > 0
            && (1..=6).contains(&channels)
            && rate > 0
            && loop_start.map_or(true, |start| start < frames);
        valid.then_some(Self {
            samples,
            frames,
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

/// Most source frames the resampler reads per output frame.
const MAX_RATIO: f64 = 4.;

/// Frames a stream decodes at a time, 0.2 seconds at 48 kHz.
const BLOCK: usize = 9_216;

/// The blocks of a stream around the cursor. Interpolation at a loop reads
/// the last frame and the loop start in turn, hence two.
#[derive(Default)]
struct Window {
    blocks: [(usize, Vec<f32>); 2],
    recent: usize,
}

impl Window {
    fn sample(&mut self, clip: &ResidentPcm, stream: &dyn PcmStream, at: usize, ch: usize) -> f32 {
        let first = at - at % BLOCK;
        let held = |block: &(usize, Vec<f32>)| block.0 == first && !block.1.is_empty();
        if !held(&self.blocks[self.recent]) {
            self.recent = 1 - self.recent;
            let block = &mut self.blocks[self.recent];
            if !held(block) {
                block.0 = first;
                block.1.clear();
                let frames = BLOCK.min(clip.frames - first);
                block.1.resize(frames * clip.channels, 0.);
                stream.read(first, &mut block.1);
                for sample in block.1.iter_mut().filter(|s| !s.is_finite()) {
                    *sample = 0.;
                }
            }
        }
        self.blocks[self.recent].1[(at - first) * clip.channels + ch]
    }
}

enum Source {
    Resident(ResidentPcm, Window),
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

struct Stretched {
    stretch: Stretch,
    /// The output frame it has ready, `None` past the end.
    frame: Option<Frame>,
    started: bool,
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
    /// The time stretch that keeps the length of a shifted voice.
    stretch: Option<Box<Stretched>>,
    /// The mixer took the current frame.
    heard: bool,
    /// Pitch shift the stretch compensates; it multiplies the source rate.
    shift: f32,
}

impl Voice {
    pub(crate) fn resident(clip: ResidentPcm, gain: f32) -> Self {
        Self {
            rate: clip.rate,
            length: clip.frames,
            loop_start: clip.loop_start,
            gain,
            ramp: None,
            pitch: 1.,
            phase: 0,
            step: u128::from(clip.rate),
            stretch: None,
            heard: false,
            shift: 1.,
            source: Source::Resident(clip, Window::default()),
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
            heard: false,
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
        self.stretch = Some(Box::new(Stretched {
            stretch,
            frame: None,
            started: false,
        }));
        self.set_pitch(self.pitch);
    }

    /// The source frame at the cursor, reconstructed linearly between
    /// adjacent source frames, without gain.
    fn source_frame(&mut self) -> Frame {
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

    /// Bring the stretch's next output frame up. For a voice nobody hears
    /// the source is not read but counted as silence; when the mixer picks
    /// it up later, the 16 ms already in the stretch stay silent.
    fn refill(&mut self, heard: bool) {
        let Some(mut state) = self.stretch.take() else {
            return;
        };
        let mut ended = self.phase >= self.length as u128 * u128::from(SAMPLE_RATE);
        let mut pull = || {
            if ended {
                return None;
            }
            let frame = if heard { self.source_frame() } else { [0.; 6] };
            ended = !self.step_source();
            Some(frame)
        };
        state.frame = state.stretch.peek(&mut pull);
        state.started = true;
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
            Some(state) => {
                (source as f64 * state.stretch.factor()) as u64 + state.stretch.buffered() as u64
            }
            None => source,
        }
    }

    /// Channels per frame.
    pub(crate) fn channels(&self) -> usize {
        match &self.source {
            Source::Resident(clip, _) => clip.channels,
            Source::Pcm16(_) => 1,
        }
    }

    fn sample(&mut self, index: usize, channel: usize) -> f32 {
        match &mut self.source {
            Source::Resident(clip, window) => match &clip.samples {
                Samples::Decoded(samples) => samples[index * clip.channels + channel],
                Samples::Stream(stream) => window.sample(clip, &**stream, index, channel),
            },
            Source::Pcm16(clip) => clip.sample(index).expect("valid playback cursor"),
        }
    }

    /// Linear reconstruction of one channel for dry output between
    /// adjacent source frames.
    pub(crate) fn current(&mut self, channel: usize) -> f32 {
        let gain = self.gain * self.ramp.as_ref().map_or(1., Ramp::gain);
        if self.stretch.as_ref().is_some_and(|state| !state.started) {
            self.refill(true);
        }
        self.heard = true;
        if let Some(state) = &self.stretch {
            return state.frame.map_or(0., |frame| frame[channel]) * gain;
        }
        self.interpolated(channel) * gain
    }

    fn interpolated(&mut self, channel: usize) -> f32 {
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
        let heard = std::mem::take(&mut self.heard);
        if let Some(started) = self.stretch.as_ref().map(|state| state.started) {
            if !started {
                self.refill(heard);
            }
            for played in 1..=frames {
                if let Some(state) = &mut self.stretch {
                    state.stretch.pop();
                }
                self.refill(heard);
                if !(self.stretch.as_ref()).is_some_and(|state| state.frame.is_some()) {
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
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// Stereo samples that count the blocks read.
    struct Counted(Vec<f32>, AtomicUsize);

    impl PcmStream for Counted {
        fn read(&self, first: usize, out: &mut [f32]) {
            self.1.fetch_add(1, Ordering::Relaxed);
            out.copy_from_slice(&self.0[2 * first..2 * first + out.len()]);
        }
    }

    fn streamed(frames: usize, loop_start: Option<usize>) -> (Arc<Counted>, [ResidentPcm; 2]) {
        let samples: Vec<f32> = (0..2 * frames).map(|i| (i % 977) as f32 / 977.).collect();
        let stream = Arc::new(Counted(samples.clone(), AtomicUsize::new(0)));
        let whole = ResidentPcm::interleaved(samples.into(), 2, 44_100, loop_start).unwrap();
        let read = Arc::clone(&stream) as Arc<dyn PcmStream>;
        let clip = ResidentPcm::stream(read, frames, 2, 44_100, loop_start).unwrap();
        (stream, [clip, whole])
    }

    #[test]
    fn a_stream_plays_as_its_decoded_samples() {
        for (frames, loop_start) in [(40_000, None), (20_000, Some(9_000)), (300, Some(0))] {
            for (pitch, shift) in [(1., None), (0.3, None), (2.5, None), (1., Some(1.5))] {
                let (_, clips) = streamed(frames, loop_start);
                let [mut stream, mut whole] = clips.map(|clip| {
                    let mut voice = Voice::resident(clip, 0.7);
                    if let Some(shift) = shift {
                        voice.set_shift(shift);
                    }
                    voice.set_pitch(pitch);
                    voice.attack(100);
                    voice
                });
                for step in 0..60_000u64 {
                    for channel in 0..2 {
                        assert_eq!(stream.current(channel), whole.current(channel));
                    }
                    assert_eq!(stream.remaining_frames(), whole.remaining_frames());
                    // Now and then the voice skips ahead unheard.
                    let frames = if step % 10_000 == 9_999 { 3_333 } else { 1 };
                    let ended = stream.advance(frames);
                    assert_eq!(ended, whole.advance(frames));
                    if ended.is_some() {
                        break;
                    }
                }
            }
        }
    }

    #[test]
    fn a_stream_decodes_only_what_is_mixed() {
        let (stream, [clip, _]) = streamed(10 * BLOCK, Some(5));
        let reads = || stream.1.load(Ordering::Relaxed);
        let mut voice = Voice::resident(clip, 1.);
        // Hours of silent play and its loops read nothing.
        assert_eq!(voice.advance(1 << 32), None);
        voice.set_pitch(2.);
        voice.release(1_000);
        assert_eq!(voice.advance(2_000), Some(1_000));
        assert_eq!(reads(), 0);
        // The last frame of the loop is blended with its first.
        voice.phase = u128::from(SAMPLE_RATE) * (10 * BLOCK as u128 - 1) + 1;
        voice.step = 1;
        for _ in 0..1_000 {
            voice.current(0);
            voice.current(1);
            voice.advance(1);
        }
        assert_eq!(reads(), 2);
    }

    #[test]
    fn a_shifted_voice_nobody_hears_reads_nothing_and_ends_on_time() {
        // The last stretched samples are silent, which must not shorten it.
        let mut samples = vec![0.5; 2 * 30_000];
        samples[2 * 28_000..].fill(0.);
        let ends = [true, false].map(|heard| {
            let stream = Arc::new(Counted(samples.clone(), AtomicUsize::new(0)));
            let read = Arc::clone(&stream) as Arc<dyn PcmStream>;
            let clip = ResidentPcm::stream(read, 30_000, 2, 44_100, None).unwrap();
            let mut voice = Voice::resident(clip, 1.);
            voice.set_shift(1.3);
            assert_eq!(stream.1.load(Ordering::Relaxed), 0);
            let mut played = 0;
            let end = loop {
                if heard {
                    voice.current(0);
                }
                let step = if heard { 1 } else { 800 };
                if let Some(end) = voice.advance(step) {
                    break played + end;
                }
                played += step;
            };
            assert_eq!(stream.1.load(Ordering::Relaxed) > 0, heard);
            end
        });
        assert_eq!(ends[0], ends[1]);
    }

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
