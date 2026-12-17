//! MPEG-1 Layer III files. Frame, CRC and bit-reservoir boundaries are
//! different from the game's SNR and SNS containers.

use crate::{
    audio_xas::Decoded,
    layer3::{Bits, ChannelSide, Decoder, Mode, GRANULE},
};

const RATES: [u32; 3] = [44100, 48000, 32000];
const KBPS: [usize; 15] = [
    0, 32, 40, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320,
];

struct Frame<'a> {
    rate: usize,
    mode: Mode,
    side: &'a [u8],
    main: &'a [u8],
}

fn frame(bytes: &[u8]) -> Option<(Frame<'_>, &[u8])> {
    let &[0xff, sync, flags, opts] = bytes.first_chunk::<4>()? else {
        return None;
    };
    if sync & 0xfe != 0xfa {
        return None;
    }
    let rate = usize::from(flags >> 2 & 3);
    let bitrate = *KBPS.get(usize::from(flags >> 4))?;
    let size = 144000 * bitrate / *RATES.get(rate)? as usize + usize::from(flags >> 1 & 1);
    let data = bytes.get(..size)?;
    let mode = match opts >> 6 {
        3 => Mode::Mono,
        1 if opts & 0x10 != 0 => return None, // intensity stereo
        1 => Mode::Stereo {
            mid_side: opts & 0x20 != 0,
        },
        _ => Mode::Stereo { mid_side: false },
    };
    let start = if sync & 1 == 0 { 6 } else { 4 };
    let end = start + if mode == Mode::Mono { 17 } else { 32 };
    Some((
        Frame {
            rate,
            mode,
            side: data.get(start..end)?,
            main: &data[end..],
        },
        &bytes[size..],
    ))
}

fn music(mut bytes: &[u8]) -> Option<&[u8]> {
    while bytes.starts_with(b"ID3") {
        let tag = bytes.first_chunk::<10>()?;
        let mut size = 0usize;
        for &byte in &tag[6..] {
            if byte >= 128 {
                return None;
            }
            size = size * 128 + usize::from(byte);
        }
        let footer = tag[3] == 4 && tag[5] & 0x10 != 0;
        bytes = bytes.get(10 + size + if footer { 10 } else { 0 }..)?;
    }
    if bytes.len() >= 128 && bytes[bytes.len() - 128..].starts_with(b"TAG") {
        bytes = &bytes[..bytes.len() - 128];
    }
    Some(bytes)
}

// A Xing/Info frame carries no program samples. The encoder's extension
// packs the leading delay and final padding in two 12-bit fields.
fn gapless(main: &[u8]) -> Option<(usize, usize)> {
    let flags = u32::from_be_bytes(main.get(4..8)?.try_into().ok()?);
    let offset = 8 + [4, 4, 100, 4]
        .iter()
        .enumerate()
        .filter_map(|(i, &size)| (flags & (1 << i) != 0).then_some(size))
        .sum::<usize>();
    let tag = main.get(offset..)?;
    if !tag.starts_with(b"LAME") && !tag.starts_with(b"Lavc") && !tag.starts_with(b"Lavf") {
        return None;
    }
    let delay = usize::from(tag.get(21).copied()?) * 16 + usize::from(*tag.get(22)? >> 4);
    let pad = usize::from(tag[22] & 15) * 256 + usize::from(*tag.get(23)?);
    (delay + pad != 0).then_some((delay, pad))
}

struct Stream {
    decoder: Decoder,
    reservoir: Vec<u8>,
    samples: Vec<f32>,
}

impl Stream {
    fn append(&mut self, frame: Frame<'_>) -> Option<()> {
        let channels = frame.mode.channels();
        let mut side = Bits::new(frame.side);
        let back = side.read(9).ok()? as usize;
        side.read(if channels == 1 { 5 } else { 3 }).ok()?;
        let mut scfsi = [0u8; 2];
        for mask in &mut scfsi[..channels] {
            *mask = side.read(4).ok()? as u8;
        }
        let start = self.reservoir.len().checked_sub(back)?;
        self.reservoir.extend_from_slice(frame.main);
        let end = self.reservoir.len();
        // Decoding the discarded tail of the final Huffman quadruple can
        // look past the declared bit count. Never count that guard as data.
        self.reservoir.resize(end + 4, 0);
        let mut main = Bits::new(&self.reservoir[start..]);
        let mut out = [[0.; GRANULE]; 2];
        self.samples.try_reserve(2 * GRANULE * channels).ok()?;
        for second in [false, true] {
            let mut sides = [ChannelSide::default(); 2];
            for info in &mut sides[..channels] {
                *info = ChannelSide::read(&mut side).ok()?;
            }
            self.decoder
                .granule(
                    second,
                    frame.mode,
                    scfsi,
                    &sides[..channels],
                    &mut main,
                    &mut out,
                )
                .ok()?;
            if main.position() > (end - start) * 8 {
                return None;
            }
            for i in 0..GRANULE {
                for channel in &out[..channels] {
                    self.samples.push(channel[i]);
                }
            }
        }
        self.reservoir.truncate(end);
        self.reservoir.drain(..end.saturating_sub(511));
        Some(())
    }
}

/// Decode a local music track, checking cancellation between frames. The
/// caller supplies a resident memory budget in interleaved samples.
pub fn decode(bytes: &[u8], limit: usize, cancelled: impl Fn() -> bool) -> Option<Decoded> {
    let mut data = music(bytes)?;
    let (first, _) = frame(data)?;
    let rate = first.rate;
    let channels = first.mode.channels();
    let mut stream = Stream {
        decoder: Decoder::new(rate)?,
        reservoir: Vec::new(),
        samples: Vec::new(),
    };
    let mut trim = None;
    let mut initial = true;
    while !data.is_empty() {
        if cancelled() {
            return None;
        }
        if data.starts_with(b"APETAGEX") || data[0] == 0 && data.iter().all(|&b| b == 0) {
            break;
        }
        let (packet, rest) = frame(data)?;
        if packet.rate != rate || packet.mode.channels() != channels {
            return None;
        }
        data = rest;
        if initial && (packet.main.starts_with(b"Xing") || packet.main.starts_with(b"Info")) {
            trim = gapless(packet.main);
        } else {
            if stream.samples.len().checked_add(2 * GRANULE * channels)? > limit {
                return None;
            }
            stream.append(packet)?;
        }
        initial = false;
    }
    let mut samples = stream.samples;
    if let Some((delay, pad)) = trim {
        let frames = samples.len() / channels;
        let start = delay + 529;
        let length = frames.checked_sub(delay + pad)?;
        samples.truncate((start + length) * channels);
        if start >= frames {
            return None;
        }
        samples.drain(..start * channels);
    }
    (!samples.is_empty()).then_some(Decoded {
        channels,
        sample_rate: RATES[rate],
        samples,
        loop_start: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tags_crc_padding_and_previous_frame_reservoir() {
        let mut bytes = b"ID3\x04\0\0\0\0\0\x01x".to_vec();
        let mut a = [0; 417];
        a[..4].copy_from_slice(&[0xff, 0xfa, 0x90, 0xc0]);
        let mut b = [0; 418];
        b[..5].copy_from_slice(&[0xff, 0xfb, 0x92, 0xc0, 1]);
        assert!(decode(&b, 2304, || false).is_none());
        bytes.extend(a);
        bytes.extend(b);
        bytes.extend(b"TAG");
        bytes.extend([0; 125]);
        let track = decode(&bytes, 2304, || false).unwrap();
        assert_eq!(
            (track.channels, track.sample_rate, track.samples.len()),
            (1, 44100, 2304)
        );
        assert!(track.samples.iter().all(|&s| s == 0.));
        assert!(decode(&bytes, 2303, || false).is_none());
        assert!(decode(&bytes, 2304, || true).is_none());
    }

    #[test]
    fn requires_both_sync_bytes_before_decoding_a_frame() {
        let mut bytes = [0; 417];
        bytes[..4].copy_from_slice(&[0xff, 0xfb, 0x90, 0xc0]);
        assert!(frame(&bytes).is_some());
        bytes[0] = 0xfe;
        assert!(frame(&bytes).is_none());
        bytes[..2].copy_from_slice(&[0xff, 0xf9]);
        assert!(frame(&bytes).is_none());
        assert!(frame(&bytes[..3]).is_none());
    }

    #[test]
    fn skips_xing_and_trims_encoder_and_decoder_delay() {
        let mut frame = [0; 384];
        frame[..4].copy_from_slice(&[0xff, 0xfb, 0x94, 0x60]);
        let mut tag = frame;
        tag[36..40].copy_from_slice(b"Xing");
        tag[44..48].copy_from_slice(b"LAME");
        tag[65..68].copy_from_slice(&[0x24, 0x03, 0x00]);
        let track = decode(&[tag, frame, frame].concat(), 4608, || false).unwrap();
        assert_eq!(
            (track.channels, track.sample_rate, track.samples.len()),
            (2, 48000, 1920)
        );
    }
}
