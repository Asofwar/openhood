//! EA AudioCore version 0 inline XAS: one to six channels in resident data blocks.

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
    #[error("expected a resident XAS v1 stream")]
    Unsupported,
    #[error("invalid XAS predictor index {0}")]
    Predictor(u8),
}

/// Decoded samples at the resource's original clock, before gain and mixing.
#[derive(Debug)]
pub struct Decoded {
    pub sample_rate: u32,
    /// Channels in the mixer's order (see `docs/formats/audio.md`).
    pub channels: usize,
    /// Interleaved frames, `channels` samples each.
    pub samples: Vec<f32>,
    /// A present value repeats from this frame to the end.
    pub loop_start: Option<usize>,
}

fn word(data: &[u8], offset: usize) -> Result<u32, Error> {
    let bytes = data.get(offset..offset + 4).ok_or(Error::Layout)?;
    Ok(u32::from_be_bytes(bytes.try_into().unwrap()))
}

/// Decode the inline layout of resident SNR resources.
pub fn decode(bytes: &[u8]) -> Result<Decoded, Error> {
    let stream = Stream::open(bytes)?;
    let mut samples = vec![0.; stream.frames * stream.channels];
    stream.read(0, &mut samples)?;
    Ok(Decoded {
        samples,
        channels: stream.channels,
        sample_rate: stream.sample_rate,
        loop_start: stream.loop_start,
    })
}

/// The mixer places up to six channels.
pub(crate) const MAX_CHANNELS: usize = 6;

/// A resident XAS sound with a checked layout, decoded range by range.
#[derive(Debug)]
pub struct Stream {
    sample_rate: u32,
    channels: usize,
    frames: usize,
    loop_start: Option<usize>,
    data: Vec<u8>,
    /// First frame and byte offset of the packets of each data block.
    blocks: Vec<(usize, usize)>,
}

impl Stream {
    /// Check the header and the block layout. Only a wrong predictor index
    /// is left for [`Self::read`] to find.
    pub fn open(bytes: &[u8]) -> Result<Self, Error> {
        let format = word(bytes, 0)?;
        let info = word(bytes, 4)?;
        // Version 0, codec 4 (XAS v1); bits 18..24 hold the channel count
        // minus one.
        if format >> 24 != 0x04 || info >> 30 != 0 {
            return Err(Error::Unsupported);
        }
        let channels = ((format >> 18) & 0x3f) as usize + 1;
        if channels > MAX_CHANNELS {
            return Err(Error::Unsupported);
        }
        let sample_rate = format & 0x3_ffff;
        let frames = (info & 0x1fff_ffff) as usize;
        if sample_rate == 0 || frames == 0 {
            return Err(Error::Layout);
        }
        // A looping header adds the first frame of the loop; the loop runs
        // to the last frame.
        let loop_start = if info & 0x2000_0000 != 0 {
            let start = word(bytes, 8)? as usize;
            if start >= frames {
                return Err(Error::Layout);
            }
            Some(start)
        } else {
            None
        };
        let mut at = if loop_start.is_some() { 12 } else { 8 };
        let mut blocks = Vec::new();
        let mut counted = 0;
        // Data blocks follow until the header's frame count is reached; the
        // last one may carry the end flag 0x80 in its top byte.
        while counted < frames {
            let block = word(bytes, at)?;
            let last = match block >> 24 {
                0x00 => false,
                0x80 => true,
                _ => return Err(Error::Unsupported),
            };
            let size = (block & 0xff_ffff) as usize;
            let block_frames = word(bytes, at + 4)? as usize;
            let payload = block_frames.div_ceil(PACKET_FRAMES) * PACKET_BYTES * channels;
            if block_frames == 0
                || block_frames > frames - counted
                || size != 8 + payload
                || bytes.len() < at + size
            {
                return Err(Error::Layout);
            }
            blocks.push((counted, at + 8));
            counted += block_frames;
            at += size;
            if last && counted < frames {
                return Err(Error::Layout);
            }
        }
        if at != bytes.len() {
            return Err(Error::Layout);
        }
        Ok(Self {
            sample_rate,
            channels,
            frames,
            loop_start,
            data: bytes.to_vec(),
            blocks,
        })
    }

    /// Decode the interleaved frames from `first` on into `out`. The range
    /// must lie inside the sound.
    pub fn read(&self, first: usize, out: &mut [f32]) -> Result<(), Error> {
        let end = first + out.len() / self.channels;
        if end > self.frames {
            return Err(Error::Layout);
        }
        let mut block = self.blocks.partition_point(|&(start, _)| start <= first) - 1;
        let mut pcm = [0.; PACKET_FRAMES];
        let mut at = first;
        while at < end {
            let (start, offset) = self.blocks[block];
            let limit = self.blocks.get(block + 1).map_or(self.frames, |b| b.0);
            // One packet per channel covers 128 frames of the block.
            let packet = (at - start) / PACKET_FRAMES;
            let packet_start = start + packet * PACKET_FRAMES;
            let to = end.min(limit).min(packet_start + PACKET_FRAMES);
            for channel in 0..self.channels {
                let from = offset + (packet * self.channels + channel) * PACKET_BYTES;
                decode_packet(&self.data[from..from + PACKET_BYTES], &mut pcm)?;
                for frame in at..to {
                    out[(frame - first) * self.channels + channel] = pcm[frame - packet_start];
                }
            }
            at = to;
            block += usize::from(at == limit);
        }
        Ok(())
    }
}

fn decode_packet(packet: &[u8], output: &mut [f32; PACKET_FRAMES]) -> Result<(), Error> {
    for (group, dest) in output.chunks_exact_mut(32).enumerate() {
        let at = 4 * group;
        let predictor = packet[at] & 15;
        let &[first, second] = COEFFICIENTS
            .get(usize::from(predictor))
            .ok_or(Error::Predictor(predictor))?;
        let history = |i| f32::from(i16::from_le_bytes([packet[i] & 0xf0, packet[i + 1]])) / 32768.;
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
    Ok(())
}
