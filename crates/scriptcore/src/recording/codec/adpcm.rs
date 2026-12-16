//! Stereo IMA ADPCM. AVI uses the WAVE DVI block layout. In FLV the same
//! quantizer feeds a Flash MSB-first bitstream with a short initial index.
use std::collections::VecDeque;

pub(super) const DVI_BYTES: u32 = 1024;
pub(super) const DVI_SAMPLES: u32 = DVI_BYTES - 8 + 1;
const FLASH_SAMPLES: usize = 2048;

// IMA ADPCM quantization steps and 4-bit index changes.
const STEPS: [i32; 89] = [
    7, 8, 9, 10, 11, 12, 13, 14, 16, 17, 19, 21, 23, 25, 28, 31, 34, 37, 41, 45, 50, 55, 60, 66,
    73, 80, 88, 97, 107, 118, 130, 143, 157, 173, 190, 209, 230, 253, 279, 307, 337, 371, 408, 449,
    494, 544, 598, 658, 724, 796, 876, 963, 1060, 1166, 1282, 1411, 1552, 1707, 1878, 2066, 2272,
    2499, 2749, 3024, 3327, 3660, 4026, 4428, 4871, 5358, 5894, 6484, 7132, 7845, 8630, 9493,
    10442, 11487, 12635, 13899, 15289, 16818, 18500, 20350, 22385, 24623, 27086, 29794, 32767,
];
const CHANGE: [i32; 8] = [-1, -1, -1, -1, 2, 4, 6, 8];

#[derive(Clone, Copy)]
struct State {
    sample: i32,
    index: usize,
}

impl State {
    fn initial(first: i16, second: i16, flash: bool) -> Self {
        let sample = i32::from(first);
        let delta = (sample - i32::from(second)).abs();
        let limit = if flash { 63 } else { 88 };
        let index = STEPS.partition_point(|&s| s < delta).min(limit);
        Self { sample, index }
    }

    fn encode(&mut self, value: i16) -> u8 {
        let delta = i32::from(value) - self.sample;
        let mut step = STEPS[self.index];
        let mut magnitude = delta.abs();
        let mut predicted = step >> 3;
        let mut code = 0usize;
        for bit in [4, 2, 1] {
            if magnitude >= step {
                code |= bit;
                magnitude -= step;
                predicted += step;
            }
            step >>= 1;
        }
        self.index = (self.index as i32 + CHANGE[code]).clamp(0, 88) as usize;
        if delta < 0 {
            predicted = -predicted;
            code |= 8;
        }
        self.sample = (self.sample + predicted).clamp(i16::MIN as i32, i16::MAX as i32);
        code as u8
    }
}

fn states(samples: &[[i16; 2]], flash: bool) -> [State; 2] {
    let first = samples[0];
    let second = samples.get(1).copied().unwrap_or(first);
    [0, 1].map(|c| State::initial(first[c], second[c], flash))
}

fn wave(samples: &[[i16; 2]]) -> Vec<u8> {
    let mut channels = states(samples, false);
    let mut packet = Vec::with_capacity(DVI_BYTES as usize);
    for channel in channels {
        packet.extend((channel.sample as i16).to_le_bytes());
        packet.extend([channel.index as u8, 0]);
    }
    // Each channel contributes four bytes at a time, low nibble first.
    for group in samples[1..].chunks_exact(8) {
        for (c, state) in channels.iter_mut().enumerate() {
            for pair in group.chunks_exact(2) {
                let lo = state.encode(pair[0][c]);
                let hi = state.encode(pair[1][c]);
                packet.push(lo | hi << 4);
            }
        }
    }
    packet
}

fn flash(samples: &[[i16; 2]]) -> Vec<u8> {
    let mut channels = states(samples, true);
    let mut packet = Vec::with_capacity(samples.len() + 5);
    // Two bits for the 4-bit code size, then (s16 predictor, u6 index)
    // twice. Each following stereo pair occupies exactly eight bits.
    let mut bits = 2u64;
    for channel in channels {
        bits = bits << 16 | channel.sample as u16 as u64;
        bits = bits << 6 | channel.index as u64;
    }
    bits <<= 2;
    packet.extend(&bits.to_be_bytes()[2..]);
    for [left, right] in &samples[1..] {
        let pair = channels[0].encode(*left) << 4 | channels[1].encode(*right);
        let tail = packet.len() - 1;
        packet[tail] |= pair >> 6;
        packet.push(pair << 2);
    }
    packet
}

#[derive(Default)]
pub(super) struct Encoder {
    pending: VecDeque<[i16; 2]>,
    emitted: u64,
}

impl Encoder {
    pub(super) fn push(&mut self, pcm: &[u8]) {
        self.pending.extend(pcm.chunks_exact(4).map(|p| {
            [
                i16::from_le_bytes([p[0], p[1]]),
                i16::from_le_bytes([p[2], p[3]]),
            ]
        }));
    }

    /// Emit whole blocks while recording. Only the final AVI block needs
    /// padding. The FLV header carries no implicit fixed block duration.
    pub(super) fn next(&mut self, flv: bool, flush: bool) -> Option<(u64, Vec<u8>)> {
        let n = if flv {
            FLASH_SAMPLES
        } else {
            DVI_SAMPLES as usize
        };
        if self.pending.is_empty() || (!flush && self.pending.len() < n) {
            return None;
        }
        let first = self.emitted;
        let count = self.pending.len().min(n);
        self.emitted += count as u64;
        if !flv && count < n {
            self.pending.resize(n, *self.pending.back()?);
        }
        let len = n.min(self.pending.len());
        let samples = &self.pending.make_contiguous()[..len];
        let data = if flv { flash(samples) } else { wave(samples) };
        self.pending.drain(..len);
        Some((first, data))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wave_blocks_span_calls_and_zero_deltas_are_lossless() {
        let zero = [0u8; 4];
        let mut stream = Encoder::default();
        stream.push(&zero.repeat(DVI_SAMPLES as usize - 1));
        assert!(stream.next(false, false).is_none());
        stream.push(&zero.repeat(2));
        let (start, block) = stream.next(false, false).unwrap();
        assert_eq!(start, 0);
        assert_eq!(block, vec![0; DVI_BYTES as usize]);
        assert_eq!(stream.next(false, true).unwrap().0, DVI_SAMPLES as u64);
        assert!(stream.next(false, true).is_none());
    }

    #[test]
    fn flash_tags_have_independent_headers_and_no_trailing_samples() {
        let mut stream = Encoder::default();
        stream.push(&[0, 0, 0, 0].repeat(FLASH_SAMPLES + 2));
        let (_, block) = stream.next(true, false).unwrap();
        assert_eq!(block.len(), FLASH_SAMPLES + 5);
        assert_eq!(block[0], 0x80);
        assert_eq!(
            stream.next(true, true).unwrap(),
            (FLASH_SAMPLES as u64, vec![0x80, 0, 0, 0, 0, 0, 0])
        );
    }
}
