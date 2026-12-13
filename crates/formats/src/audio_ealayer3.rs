//! EA AudioCore version 0 EA Layer 3 (codec 5) in SNR and SNS resources.
//!
//! The payload is a sequence of EA frames, each carrying one MPEG-1 Layer III
//! granule with its own side information and main data (no bit reservoir).
//! Layout notes are in `docs/formats/audio.md`.

use thiserror::Error;

use crate::{
    audio_xas::Decoded,
    layer3::{self, Bits, ChannelSide, Decoder, Mode, GRANULE},
};

/// Samples a standard Layer III decoder outputs before the first encoded
/// sample: the filter bank delay (529) and one granule of encoder lead-in.
const LEAD_IN: usize = 529 + GRANULE;
const RATES: [u32; 3] = [44_100, 48_000, 32_000];

#[derive(Debug, Error, PartialEq, Eq)]
pub enum Error {
    #[error("truncated or inconsistent EA Layer 3 data")]
    Layout,
    #[error("unsupported MPEG-1 EA Layer 3 v1 format or storage")]
    Unsupported,
    #[error("corrupt Layer III granule")]
    Bitstream,
}

impl From<layer3::Error> for Error {
    fn from(error: layer3::Error) -> Self {
        match error {
            layer3::Error::Bitstream => Self::Bitstream,
        }
    }
}

fn word(data: &[u8], offset: usize) -> Result<u32, Error> {
    let bytes = data.get(offset..offset + 4).ok_or(Error::Layout)?;
    Ok(u32::from_be_bytes(bytes.try_into().unwrap()))
}

/// Decode a resident EA Layer 3 SNR into interleaved samples.
///
/// Header: format word (version 0, codec 5, channels − 1 in bits 18–23,
/// sample rate in the low 18 bits), info word (storage 0 in bits 30–31,
/// loop flag in bit 29, frame count below), a zero loop start when
/// looping, then data blocks (`flag << 24 | size`, frame count, payload).
pub fn decode(bytes: &[u8]) -> Result<Decoded, Error> {
    decode_sample(bytes, None)
}

/// Decode an external EA Layer 3 stream. The SNR supplies the sample
/// description and, for a loop, both its frame and byte offsets in the SNS.
pub fn decode_stream(snr: &[u8], sns: &[u8]) -> Result<Decoded, Error> {
    decode_sample(snr, Some(sns))
}

fn decode_sample(snr: &[u8], sns: Option<&[u8]>) -> Result<Decoded, Error> {
    let format = word(snr, 0)?;
    let info = word(snr, 4)?;
    if format >> 24 != 0x05 || info >> 30 != u32::from(sns.is_some()) {
        return Err(Error::Unsupported);
    }
    let channels = ((format >> 18) & 0x3f) as usize + 1;
    if channels > 2 {
        return Err(Error::Unsupported);
    }
    let sample_rate = format & 0x3_ffff;
    let frames = (info & 0x1fff_ffff) as usize;
    if frames == 0 {
        return Err(Error::Layout);
    }
    let looping = info & 0x2000_0000 != 0;
    let mut loop_start = looping.then_some(0);
    let segment = |bytes: &[u8], count: usize| {
        decode_segment(bytes, count, channels, sample_rate, sns.is_some())
    };
    let samples = if let Some(bytes) = sns {
        let (start, offset) = match (looping, snr.len()) {
            (false, 8) => (0, 0),
            (true, 16) => (word(snr, 8)? as usize, word(snr, 12)? as usize),
            _ => return Err(Error::Layout),
        };
        if start >= frames || offset >= bytes.len() || (start == 0) != (offset == 0) {
            return Err(Error::Layout);
        }
        if start == 0 {
            segment(bytes, frames)?
        } else {
            // The introduction and the repeating part have independent
            // filter histories, each with its own lead-in and PCM prefix.
            loop_start = Some(start);
            let mut intro = segment(&bytes[..offset], start)?;
            intro.extend(segment(&bytes[offset..], frames - start)?);
            intro
        }
    } else {
        if looping && word(snr, 8)? != 0 {
            return Err(Error::Unsupported);
        }
        segment(&snr[if looping { 12 } else { 8 }..], frames)?
    };
    Ok(Decoded {
        sample_rate,
        channels,
        samples,
        loop_start,
    })
}

fn decode_segment(
    bytes: &[u8],
    frames: usize,
    channels: usize,
    sample_rate: u32,
    streamed: bool,
) -> Result<Vec<f32>, Error> {
    let mut at = 0;
    let mut payload = Vec::new();
    let mut counted = 0;
    let mut final_stream_block = None;
    while counted < frames {
        let block = word(bytes, at)?;
        let last = match block >> 24 {
            0x00 => false,
            0x80 => true,
            _ => return Err(Error::Unsupported),
        };
        let size = (block & 0xff_ffff) as usize;
        let block_frames = word(bytes, at + 4)? as usize;
        if size < 8 || block_frames > frames - counted || bytes.len() < at + size {
            return Err(Error::Layout);
        }
        if streamed && last {
            final_stream_block = Some(payload.len());
        }
        payload.extend_from_slice(&bytes[at + 8..at + size]);
        counted += block_frames;
        at += size;
        if last && counted < frames {
            return Err(Error::Layout);
        }
    }
    if at != bytes.len() || (streamed && final_stream_block.is_none()) {
        return Err(Error::Layout);
    }
    let rate_index = RATES
        .iter()
        .position(|&r| r == sample_rate)
        .ok_or(Error::Unsupported)?;
    let stream = decode_frames(&payload, channels, rate_index, final_stream_block)?;
    // Reuse the larger buffer. A streamed music clip can have millions
    // of samples. The PCM prefix replaces the first decoded samples.
    let mut samples = stream.decoded;
    let delay = LEAD_IN * channels;
    let length = frames * channels;
    if samples.len() < delay + length {
        return Err(Error::Layout);
    }
    samples.copy_within(delay..delay + length, 0);
    samples.truncate(length);
    let head = length.min(stream.head.len());
    samples[..head].copy_from_slice(&stream.head[..head]);
    Ok(samples)
}

struct Stream {
    /// Uncompressed samples that open the sound, interleaved.
    head: Vec<f32>,
    /// Every decoded granule, interleaved, including the decoder lead-in.
    decoded: Vec<f32>,
}

/// Walk the EA frames: flag byte (0x00, or 0xEE when a PCM block follows),
/// then the granule: version, rate index, channel mode and mode extension
/// (2 bits each, as in an MPEG header), the granule bit, the scalefactor
/// selection (second granule only, 4 bits per channel), 59 bits of side
/// information per channel and the main data, padded to a byte.
fn decode_frames(
    payload: &[u8],
    channels: usize,
    rate_index: usize,
    final_stream_block: Option<usize>,
) -> Result<Stream, Error> {
    let mut decoder = Decoder::new(rate_index).ok_or(Error::Unsupported)?;
    let mut stream = Stream {
        head: Vec::new(),
        decoded: Vec::with_capacity(payload.len() * 12),
    };
    let mut out = [[0f32; GRANULE]; 2];
    let mut pos = 0;
    let mut granules = 0usize;
    while pos < payload.len() {
        // Only the last SNS block pads its final complete pair to the
        // stream boundary. Never discard a granule's own trailing zeros.
        if final_stream_block.is_some_and(|start| pos > start)
            && granules % 2 == 0
            && payload.len() - pos <= 64
            && payload[pos..].iter().all(|&byte| byte == 0)
        {
            break;
        }
        let flag = payload[pos];
        if flag != 0x00 && flag != 0xee {
            return Err(Error::Layout);
        }
        let mut bits = Bits::new(&payload[pos + 1..]);
        let version = bits.read(2)?;
        let rate = bits.read(2)? as usize;
        let channel_mode = bits.read(2)?;
        let extension = bits.read(2)?;
        if version != 3 {
            return Err(Error::Unsupported);
        }
        if rate != rate_index {
            return Err(Error::Layout);
        }
        let mode = match channel_mode {
            3 => Mode::Mono,
            // Joint stereo: bit 1 of the extension is mid/side, bit 0
            // intensity stereo.
            1 if extension & 1 != 0 => return Err(Error::Unsupported),
            1 => Mode::Stereo {
                mid_side: extension & 2 != 0,
            },
            _ => Mode::Stereo { mid_side: false },
        };
        if mode.channels() != channels {
            return Err(Error::Layout);
        }
        let second = bits.bit()? == 1;
        if second != (granules % 2 == 1) {
            return Err(Error::Layout);
        }
        let mut scfsi = [0u8; 2];
        if second {
            for s in &mut scfsi[..channels] {
                *s = bits.read(4)? as u8;
            }
        }
        let mut sides = [ChannelSide::default(); 2];
        for side in &mut sides[..channels] {
            *side = ChannelSide::read(&mut bits)?;
        }
        let main_bits: usize = sides[..channels]
            .iter()
            .map(|s| s.part2_3_length as usize)
            .sum();
        let common = (bits.position() + main_bits).div_ceil(8);
        if pos + 1 + common > payload.len() {
            return Err(Error::Layout);
        }
        decoder.granule(second, mode, scfsi, &sides[..channels], &mut bits, &mut out)?;
        for i in 0..GRANULE {
            stream
                .decoded
                .extend(out[..channels].iter().map(|ch| ch[i]));
        }
        granules += 1;
        pos += 1 + common;
        if flag == 0xee {
            // PCM block: sample offset (u16), sample count (u16), a zero
            // word, then big-endian 16-bit samples, channel after channel.
            let header = payload.get(pos..pos + 8).ok_or(Error::Layout)?;
            let offset = u16::from_be_bytes([header[0], header[1]]);
            let count = usize::from(u16::from_be_bytes([header[2], header[3]]));
            let extra = u32::from_be_bytes(header[4..8].try_into().unwrap());
            // Only the opening block of the first frame is understood.
            if offset != 0 || extra != 0 || granules != 2 || !stream.head.is_empty() {
                return Err(Error::Unsupported);
            }
            let block = payload
                .get(pos + 8..pos + 8 + 2 * count * channels)
                .ok_or(Error::Layout)?;
            stream.head = (0..count * channels)
                .map(|i| {
                    let (frame, ch) = (i / channels, i % channels);
                    let at = 2 * (ch * count + frame);
                    f32::from(i16::from_be_bytes([block[at], block[at + 1]])) / 32768.
                })
                .collect();
            pos += 8 + block.len();
        }
    }
    Ok(stream)
}
