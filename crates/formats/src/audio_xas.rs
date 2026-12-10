//! EA AudioCore version 0 inline mono XAS with a single data block.

use thiserror::Error;

const PACKET_BYTES: usize = 76;
const PACKET_FRAMES: usize = 128;
const COEFFICIENTS: [[f32; 2]; 4] = [
    [0.0, 0.0],
    [0.9375, 0.0],
    [1.796875, -0.8125],
    [1.53125, -0.859375],
];

#[derive(Debug, Error, PartialEq, Eq)]
pub enum Error {
    #[error("truncated or inconsistent inline SNR")]
    Layout,
    #[error("expected a mono, single-block, resident XAS v1 stream")]
    Unsupported,
    #[error("invalid XAS predictor index {0}")]
    Predictor(u8),
}

/// Decoded samples at the resource's original clock, before gain and mixing.
#[derive(Debug)]
pub struct Decoded {
    pub sample_rate: u32,
    pub samples: Vec<f32>,
    /// A present value repeats from this frame to the end.
    pub loop_start: Option<usize>,
}

fn word(data: &[u8], offset: usize) -> Result<u32, Error> {
    let bytes = data.get(offset..offset + 4).ok_or(Error::Layout)?;
    Ok(u32::from_be_bytes(bytes.try_into().unwrap()))
}

/// Decode the inline layout observed in resident fridge motor loops.
pub fn decode(bytes: &[u8]) -> Result<Decoded, Error> {
    let format = word(bytes, 0)?;
    let info = word(bytes, 4)?;
    // Only v0, codec 4, one channel, resident data.
    if format & !0x3_ffff != 0x0400_0000 || info >> 30 != 0 {
        return Err(Error::Unsupported);
    }
    let sample_rate = format & 0x3_ffff;
    let frames = (info & 0x1fff_ffff) as usize;
    if sample_rate == 0 || frames == 0 {
        return Err(Error::Layout);
    }
    let looping = info & 0x2000_0000 != 0;
    let start = if looping {
        if word(bytes, 8)? != 0 {
            return Err(Error::Unsupported);
        }
        12
    } else {
        8
    };
    let block = word(bytes, start)?;
    if block >> 24 != 0 {
        return Err(Error::Unsupported);
    }
    let storage = &bytes[start..];
    let expected = frames.div_ceil(PACKET_FRAMES) * PACKET_BYTES;
    if block as usize != storage.len()
        || word(storage, 4)? as usize != frames
        || storage.len() != 8 + expected
    {
        return Err(Error::Layout);
    }
    let mut samples = Vec::with_capacity(frames);
    for packet in storage[8..].chunks_exact(PACKET_BYTES) {
        let mut output = [0.; PACKET_FRAMES];
        for (group, dest) in output.chunks_exact_mut(32).enumerate() {
            let at = 4 * group;
            let predictor = packet[at] & 15;
            let &[first, second] = COEFFICIENTS
                .get(usize::from(predictor))
                .ok_or(Error::Predictor(predictor))?;
            let history =
                |i| f32::from(i16::from_le_bytes([packet[i] & 0xf0, packet[i + 1]])) / 32768.;
            dest[0] = history(at);
            dest[1] = history(at + 2);
            let shift = packet[at + 2] & 15;
            let scale = if shift <= 12 {
                0.125 / (1u32 << shift) as f32
            } else {
                0.
            };
            for i in 2..32 {
                let packed = packet[16 + group + 4 * ((i - 2) / 2)];
                let nibble = if i % 2 == 0 {
                    (packed as i8) >> 4
                } else {
                    ((packed << 4) as i8) >> 4
                };
                let excitation = f32::from(nibble) * scale;
                dest[i] = (excitation + first * dest[i - 1]) + second * dest[i - 2];
            }
        }
        samples.extend_from_slice(&output[..(frames - samples.len()).min(PACKET_FRAMES)]);
    }
    Ok(Decoded {
        samples,
        sample_rate,
        loop_start: looping.then_some(0),
    })
}
