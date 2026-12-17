//! Tap the existing saved-world mixer in place of silent advancement. A tap
//! never advances the same voice twice, and never opens an input device.
use oh_audio::{ObjectSounds, SAMPLE_RATE};
use std::{
    collections::VecDeque,
    sync::{
        atomic::{AtomicBool, Ordering},
        Mutex,
    },
};

const BACKLOG: usize = SAMPLE_RATE as usize * 5;
static ACTIVE: AtomicBool = AtomicBool::new(false);
static AUDIO: Mutex<Option<Buffer>> = Mutex::new(None);

#[derive(Default)]
struct Buffer {
    frames: VecDeque<[f32; 2]>,
    phase: u32,
}

impl Buffer {
    fn render(&mut self, mixer: &mut ObjectSounds, mut count: u64) {
        if count > BACKLOG as u64 {
            mixer.advance_frames(count - BACKLOG as u64);
            count = BACKLOG as u64;
        }
        let remaining = BACKLOG - count as usize;
        self.frames
            .drain(..self.frames.len().saturating_sub(remaining));
        let mut block = [[0.; 2]; 1024];
        while count > 0 {
            let n = (count as usize).min(block.len());
            block[..n].fill([0.; 2]);
            mixer.render(&mut block[..n]);
            self.frames.extend(&block[..n]);
            count -= n as u64;
        }
    }

    fn pcm(&mut self, rate: u32, count: usize) -> Vec<u8> {
        let mut packet = Vec::with_capacity(count * 4);
        for _ in 0..count {
            let left = self.frames.front().copied().unwrap_or_default();
            let right = self.frames.get(1).copied().unwrap_or(left);
            let weight = self.phase as f32 / rate as f32;
            for (a, b) in left.into_iter().zip(right) {
                let value = (a + (b - a) * weight).clamp(-1., 1.);
                let sample = (value * f32::from(i16::MAX)).round() as i16;
                packet.extend(sample.to_le_bytes());
            }
            self.phase += SAMPLE_RATE;
            while self.phase >= rate {
                self.frames.pop_front();
                self.phase -= rate;
            }
        }
        packet
    }
}

pub(super) fn enable(enabled: bool) {
    let mut tap = AUDIO.lock().unwrap_or_else(|e| e.into_inner());
    *tap = enabled.then(Buffer::default);
    ACTIVE.store(enabled, Ordering::Release);
}

pub(crate) fn advance(mixer: &mut ObjectSounds, count: u64) {
    if count != 0 && ACTIVE.load(Ordering::Acquire) {
        let mut tap = AUDIO.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(buffer) = tap.as_mut() {
            buffer.render(mixer, count);
            return;
        }
    }
    mixer.advance_frames(count);
}

pub(super) fn packet(rate: u32, count: usize) -> Vec<u8> {
    AUDIO
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_mut()
        .map_or_else(Vec::new, |buffer| buffer.pcm(rate, count))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resampling_keeps_phase_across_tags_and_clips_to_signed_stereo() {
        let mut buffer = Buffer::default();
        buffer.frames.extend([[2., -2.]; 4800]);
        let first = buffer.pcm(44100, 1199);
        let next = buffer.pcm(44100, 3211);
        assert_eq!(first.len() + next.len(), 4410 * 4);
        assert_eq!(first[..2], i16::MAX.to_le_bytes());
        assert_eq!(first[2..4], (-i16::MAX).to_le_bytes());
        assert!(buffer.frames.is_empty());
        assert_eq!(buffer.phase, 0);
    }
}
