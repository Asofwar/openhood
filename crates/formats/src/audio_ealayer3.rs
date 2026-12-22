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
pub(crate) const MAX_CHANNELS: usize = 2;
pub(crate) const RATES: [u32; 3] = [44_100, 48_000, 32_000];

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
/// loop flag in bit 29, frame count below), the first frame of the loop when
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
    let stream = Stream::open(snr, sns)?;
    let mut samples = vec![0.; stream.frames * stream.channels];
    stream.read(0, &mut samples)?;
    Ok(Decoded {
        sample_rate: stream.sample_rate,
        channels: stream.channels,
        samples,
        loop_start: stream.loop_start,
    })
}

/// An EA Layer 3 sound with a checked layout, decoded range by range.
#[derive(Debug)]
pub struct Stream {
    sample_rate: u32,
    channels: usize,
    frames: usize,
    loop_start: Option<usize>,
    rate_index: usize,
    segments: Vec<Segment>,
}

/// A run of granules with its own filter history and lead-in.
#[derive(Debug)]
struct Segment {
    /// First frame of the sound that comes from this segment.
    first: usize,
    payload: Vec<u8>,
    /// Payload offset of each granule.
    granules: Vec<u32>,
    /// Uncompressed samples that open the segment, interleaved.
    head: Vec<f32>,
}

impl Stream {
    /// Check the headers and the block and granule layout, with the stream
    /// of an external sample in `sns`. Only corrupt granule data is left for
    /// [`Self::read`] to find.
    pub fn open(snr: &[u8], sns: Option<&[u8]>) -> Result<Self, Error> {
        let format = word(snr, 0)?;
        let info = word(snr, 4)?;
        if format >> 24 != 0x05 || info >> 30 != u32::from(sns.is_some()) {
            return Err(Error::Unsupported);
        }
        let channels = ((format >> 18) & 0x3f) as usize + 1;
        if channels > MAX_CHANNELS {
            return Err(Error::Unsupported);
        }
        let sample_rate = format & 0x3_ffff;
        let frames = (info & 0x1fff_ffff) as usize;
        if frames == 0 {
            return Err(Error::Layout);
        }
        let looping = info & 0x2000_0000 != 0;
        let mut loop_start = looping.then_some(0);
        let segment = |bytes: &[u8], first: usize, count: usize| {
            Segment::open(bytes, first, count, channels, sample_rate, sns.is_some())
        };
        let (bytes, start, offset) = if let Some(bytes) = sns {
            let (start, offset) = match (looping, snr.len()) {
                (false, 8) => (0, 0),
                (true, 16) => (word(snr, 8)? as usize, word(snr, 12)? as usize),
                _ => return Err(Error::Layout),
            };
            if offset >= bytes.len() {
                return Err(Error::Layout);
            }
            (bytes, start, offset)
        } else if looping {
            let start = word(snr, 8)? as usize;
            let blocks = &snr[12..];
            (blocks, start, loop_block(blocks, start)?)
        } else {
            (&snr[8..], 0, 0)
        };
        if start >= frames || (start == 0) != (offset == 0) {
            return Err(Error::Layout);
        }
        let segments = if start == 0 {
            vec![segment(bytes, 0, frames)?]
        } else {
            // The introduction and the repeating part have independent
            // filter histories, each with its own lead-in and PCM prefix.
            loop_start = Some(start);
            vec![
                segment(&bytes[..offset], 0, start)?,
                segment(&bytes[offset..], start, frames - start)?,
            ]
        };
        Ok(Self {
            sample_rate,
            channels,
            frames,
            loop_start,
            rate_index: rate_index(sample_rate)?,
            segments,
        })
    }

    /// Decode the interleaved frames from `first` on into `out`, the same
    /// samples whatever the range. The range must lie inside the sound.
    pub fn read(&self, first: usize, out: &mut [f32]) -> Result<(), Error> {
        let end = first + out.len() / self.channels;
        if end > self.frames {
            return Err(Error::Layout);
        }
        let mut limit = self.frames;
        for segment in self.segments.iter().rev() {
            let (from, to) = (first.max(segment.first), end.min(limit));
            if from < to {
                let range = (from - first) * self.channels..(to - first) * self.channels;
                segment.read(
                    from - segment.first,
                    &mut out[range],
                    self.channels,
                    self.rate_index,
                )?;
            }
            limit = segment.first;
        }
        Ok(())
    }
}

/// Offset of the data block that begins with frame `start`. A resident
/// header has only the frame of the loop, which opens a block.
fn loop_block(bytes: &[u8], start: usize) -> Result<usize, Error> {
    let (mut at, mut frames) = (0, 0);
    while frames < start {
        let size = (word(bytes, at)? & 0xff_ffff) as usize;
        if size < 8 {
            return Err(Error::Layout);
        }
        frames += word(bytes, at + 4)? as usize;
        at += size;
    }
    if frames != start {
        return Err(Error::Layout);
    }
    Ok(at)
}

fn rate_index(sample_rate: u32) -> Result<usize, Error> {
    RATES
        .iter()
        .position(|&r| r == sample_rate)
        .ok_or(Error::Unsupported)
}

impl Segment {
    fn open(
        bytes: &[u8],
        first: usize,
        frames: usize,
        channels: usize,
        sample_rate: u32,
        streamed: bool,
    ) -> Result<Self, Error> {
        let mut at = 0;
        let mut payload = Vec::with_capacity(bytes.len());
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
        let rate_index = rate_index(sample_rate)?;
        let (granules, head) = index_granules(&payload, channels, rate_index, final_stream_block)?;
        if granules.len() * GRANULE < LEAD_IN + frames {
            return Err(Error::Layout);
        }
        Ok(Self {
            first,
            payload,
            granules,
            head,
        })
    }

    fn read(
        &self,
        first: usize,
        out: &mut [f32],
        channels: usize,
        rate_index: usize,
    ) -> Result<(), Error> {
        let mut decoder = Decoder::new(rate_index).ok_or(Error::Unsupported)?;
        let mut pcm = [[0f32; GRANULE]; 2];
        let from = LEAD_IN + first;
        let end = from + out.len() / channels;
        // The filter bank remembers two granules. The scalefactors a second
        // granule keeps are those of the first one of its pair.
        let primed = (from / GRANULE).saturating_sub(2) & !1;
        for (index, &at) in self.granules.iter().enumerate().skip(primed) {
            let start = index * GRANULE;
            if start >= end {
                break;
            }
            let mut granule = Granule::read(&self.payload[at as usize..], channels, rate_index)?;
            decoder.granule(
                granule.second,
                granule.mode,
                granule.scfsi,
                &granule.sides[..channels],
                &mut granule.main,
                &mut pcm,
            )?;
            for frame in from.max(start)..end.min(start + GRANULE) {
                let to = (frame - from) * channels;
                for (out, pcm) in out[to..to + channels].iter_mut().zip(&pcm) {
                    *out = pcm[frame - start];
                }
            }
        }
        let head = self.head.get(first * channels..).unwrap_or_default();
        for (out, &sample) in out.iter_mut().zip(head) {
            *out = sample;
        }
        Ok(())
    }
}

/// One EA frame: flag byte (0x00, or 0xEE when a PCM block follows), then
/// the granule: version, rate index, channel mode and mode extension
/// (2 bits each, as in an MPEG header), the granule bit, the scalefactor
/// selection (second granule only, 4 bits per channel), 59 bits of side
/// information per channel and the main data, padded to a byte.
struct Granule<'a> {
    pcm_follows: bool,
    second: bool,
    mode: Mode,
    scfsi: [u8; 2],
    sides: [ChannelSide; 2],
    /// Positioned at the main data.
    main: Bits<'a>,
    /// Bytes up to the PCM block or the next frame.
    size: usize,
}

impl<'a> Granule<'a> {
    fn read(bytes: &'a [u8], channels: usize, rate_index: usize) -> Result<Self, Error> {
        let flag = *bytes.first().ok_or(Error::Layout)?;
        if flag != 0x00 && flag != 0xee {
            return Err(Error::Layout);
        }
        let mut bits = Bits::new(&bytes[1..]);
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
        let size = 1 + (bits.position() + main_bits).div_ceil(8);
        if size > bytes.len() {
            return Err(Error::Layout);
        }
        Ok(Self {
            pcm_follows: flag == 0xee,
            second,
            mode,
            scfsi,
            sides,
            main: bits,
            size,
        })
    }
}

/// Offset of every granule and the PCM block that may open the segment.
fn index_granules(
    payload: &[u8],
    channels: usize,
    rate_index: usize,
    final_stream_block: Option<usize>,
) -> Result<(Vec<u32>, Vec<f32>), Error> {
    let mut granules = Vec::new();
    let mut opening = Vec::new();
    let mut pos = 0;
    while pos < payload.len() {
        // Only the last SNS block pads its final complete pair to the
        // stream boundary. Never discard a granule's own trailing zeros.
        if final_stream_block.is_some_and(|start| pos > start)
            && granules.len() % 2 == 0
            && payload.len() - pos <= 64
            && payload[pos..].iter().all(|&byte| byte == 0)
        {
            break;
        }
        let granule = Granule::read(&payload[pos..], channels, rate_index)?;
        if granule.second != (granules.len() % 2 == 1) {
            return Err(Error::Layout);
        }
        granules.push(u32::try_from(pos).map_err(|_| Error::Layout)?);
        pos += granule.size;
        if granule.pcm_follows {
            // PCM block: sample offset (u16), sample count (u16), a zero
            // word, then big-endian 16-bit samples, channel after channel.
            let header = payload.get(pos..pos + 8).ok_or(Error::Layout)?;
            let offset = u16::from_be_bytes([header[0], header[1]]);
            let count = usize::from(u16::from_be_bytes([header[2], header[3]]));
            let extra = u32::from_be_bytes(header[4..8].try_into().unwrap());
            // Only the opening block of the first frame is understood.
            if offset != 0 || extra != 0 || granules.len() != 2 || !opening.is_empty() {
                return Err(Error::Unsupported);
            }
            let block = payload
                .get(pos + 8..pos + 8 + 2 * count * channels)
                .ok_or(Error::Layout)?;
            opening = (0..count * channels)
                .map(|i| {
                    let (frame, ch) = (i / channels, i % channels);
                    let at = 2 * (ch * count + frame);
                    f32::from(i16::from_be_bytes([block[at], block[at + 1]])) / 32768.
                })
                .collect();
            pos += 8 + block.len();
        }
    }
    Ok((granules, opening))
}
