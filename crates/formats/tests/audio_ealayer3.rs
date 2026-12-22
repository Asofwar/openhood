use oh_formats::{
    audio_ealayer3::{decode, decode_stream, Error},
    audio_snr,
};
use proptest::prelude::*;

/// Pack `(value, width)` fields MSB-first, zero-padded to a byte.
fn pack(fields: &[(u32, u32)]) -> Vec<u8> {
    let mut bits = Vec::new();
    for &(value, width) in fields {
        for i in (0..width).rev() {
            bits.push((value >> i & 1) as u8);
        }
    }
    bits.chunks(8)
        .map(|c| c.iter().enumerate().fold(0, |b, (i, &v)| b | v << (7 - i)))
        .collect()
}

/// A silent EA frame: one granule with empty main data.
fn silent_frame(
    flag: u8,
    channels: usize,
    rate_index: u32,
    second: bool,
    extension: u32,
) -> Vec<u8> {
    let mode = if channels == 1 { 3 } else { 1 };
    let mut fields = vec![
        (3, 2),
        (rate_index, 2),
        (mode, 2),
        (extension, 2),
        (second as u32, 1),
    ];
    if second {
        fields.extend(std::iter::repeat((0, 4)).take(channels));
    }
    // 59 bits of side information per channel, all zero.
    fields.extend(std::iter::repeat((0, 30)).take(channels));
    fields.extend(std::iter::repeat((0, 29)).take(channels));
    let mut frame = vec![flag];
    frame.extend(pack(&fields));
    frame
}

struct Snr {
    channels: usize,
    rate: u32,
    frames: u32,
    looping: bool,
    granules: usize,
    head: Vec<i16>,
}

impl Snr {
    fn bytes(&self) -> Vec<u8> {
        let rate_index = match self.rate {
            44_100 => 0,
            48_000 => 1,
            _ => 2,
        };
        let mut payload = Vec::new();
        for g in 0..self.granules {
            let pcm = g == 1 && !self.head.is_empty();
            let flag = if pcm { 0xee } else { 0 };
            let extension = if self.channels == 2 { 2 } else { 0 };
            payload.extend(silent_frame(
                flag,
                self.channels,
                rate_index,
                g % 2 == 1,
                extension,
            ));
            if pcm {
                let count = self.head.len() / self.channels;
                payload.extend((0u16).to_be_bytes());
                payload.extend((count as u16).to_be_bytes());
                payload.extend(0u32.to_be_bytes());
                // Planar: every sample of channel 0, then channel 1.
                for ch in 0..self.channels {
                    for i in 0..count {
                        payload.extend(self.head[i * self.channels + ch].to_be_bytes());
                    }
                }
            }
        }
        let mut bytes = Vec::new();
        let format = 0x0500_0000 | ((self.channels as u32 - 1) << 18) | self.rate;
        bytes.extend(format.to_be_bytes());
        bytes.extend((self.frames | (self.looping as u32) << 29).to_be_bytes());
        if self.looping {
            bytes.extend(0u32.to_be_bytes());
        }
        bytes.extend((8 + payload.len() as u32).to_be_bytes());
        bytes.extend(self.frames.to_be_bytes());
        bytes.extend(payload);
        bytes
    }
}

fn stereo_head() -> Vec<i16> {
    (0..94)
        .map(|i| if i % 2 == 0 { 1000 + i } else { -2000 - i })
        .collect()
}

#[test]
fn the_pcm_block_opens_the_sound_and_the_lead_in_is_skipped() {
    // 8 granules = 4608 decoded frames; 1105 lead-in + 47 replaced by the
    // PCM block leave 3456 + 47 = 3503 frames, of which 3000 are wanted.
    let snr = Snr {
        channels: 2,
        rate: 32_000,
        frames: 3000,
        looping: true,
        granules: 8,
        head: stereo_head(),
    };
    let audio = decode(&snr.bytes()).unwrap();
    assert_eq!((audio.channels, audio.sample_rate), (2, 32_000));
    assert_eq!(audio.samples.len(), 6000);
    assert_eq!(audio.loop_start, Some(0));
    assert_eq!(
        &audio.samples[..4],
        &[
            1000. / 32768.,
            -2001. / 32768.,
            1002. / 32768.,
            -2003. / 32768.
        ]
    );
    assert_eq!(audio.samples[93], -2093. / 32768.);
    assert!(audio.samples[94..].iter().all(|s| *s == 0.));
    // The dispatcher picks this decoder from the codec byte.
    assert_eq!(
        audio_snr::decode(&snr.bytes()).unwrap().samples,
        audio.samples
    );

    let mono = Snr {
        channels: 1,
        rate: 44_100,
        frames: 100,
        looping: false,
        granules: 4,
        head: (0..47).collect(),
    };
    let audio = decode(&mono.bytes()).unwrap();
    assert_eq!(
        (audio.channels, audio.samples.len(), audio.loop_start),
        (1, 100, None)
    );
    assert_eq!(audio.samples[46], 46. / 32768.);
}

#[test]
fn streamed_blocks_keep_decoder_state_and_skip_the_last_blocks_zero_padding() {
    let (snr, sns) = split_sample(123);
    let audio = decode_stream(&snr, &sns).unwrap();
    assert_eq!(
        (audio.channels, audio.sample_rate, audio.loop_start),
        (1, 44_100, None)
    );
    assert_eq!(audio.samples.len(), 1000);
    assert_eq!(audio.samples[0], 123. / 32768.);
    assert!(audio.samples[47..].iter().all(|&s| s == 0.));
    assert_eq!(decode(&snr).unwrap_err(), Error::Unsupported);
    for size in 0..sns.len() {
        assert!(decode_stream(&snr, &sns[..size]).is_err(), "{size}");
    }
    let mut corrupt = sns.clone();
    *corrupt.last_mut().unwrap() = 1;
    assert!(decode_stream(&snr, &corrupt).is_err());
    let mut early = sns.clone();
    early[0] = 0x80;
    assert!(decode_stream(&snr, &early).is_err());
    let mut missing = sns;
    let second = u32::from_be_bytes(missing[..4].try_into().unwrap()) as usize;
    missing[second] = 0;
    assert!(decode_stream(&snr, &missing).is_err());
}

fn split_sample(first: i16) -> (Vec<u8>, Vec<u8>) {
    let mut inline = Snr {
        channels: 1,
        rate: 44_100,
        frames: 1000,
        looping: false,
        granules: 6,
        head: vec![first; 47],
    }
    .bytes();
    let head = silent_frame(0, 1, 0, false, 0).len()
        + silent_frame(0xee, 1, 0, true, 0).len()
        + 8
        + 2 * 47;
    let rest = inline.split_off(16 + head);
    let mut sns = inline.split_off(8);
    inline[4] |= 0x40;
    sns[..4].copy_from_slice(&(8 + head as u32).to_be_bytes());
    sns[4..8].copy_from_slice(&47_u32.to_be_bytes());
    let end = (sns.len() + 8 + rest.len()).next_multiple_of(64);
    sns.extend((0x8000_0000 | (end - sns.len()) as u32).to_be_bytes());
    sns.extend(953_u32.to_be_bytes());
    sns.extend(rest);
    sns.resize(end, 0);
    (inline, sns)
}

#[test]
fn a_streamed_loop_restarts_the_decoder_at_the_header_offset() {
    let (mut snr, mut sns) = split_sample(10);
    snr[4] |= 0x20;
    snr.extend([0; 8]);
    let audio = decode_stream(&snr, &sns).unwrap();
    assert_eq!(audio.loop_start, Some(0));
    assert_eq!(audio.samples.len(), 1000);
    let offset = sns.len() as u32;
    snr[4..8].copy_from_slice(&(0x6000_0000_u32 | 2000).to_be_bytes());
    snr[8..12].copy_from_slice(&1000_u32.to_be_bytes());
    snr[12..].copy_from_slice(&offset.to_be_bytes());
    sns.extend(split_sample(15).1);
    let audio = decode_stream(&snr, &sns).unwrap();
    assert_eq!(audio.loop_start, Some(1000));
    assert_eq!(audio.samples.len(), 2000);
    assert_eq!(audio.samples[0], 10. / 32768.);
    assert_eq!(audio.samples[1000], 15. / 32768.);
    for invalid in [0, offset - 1, offset + 1, u32::MAX] {
        snr[12..].copy_from_slice(&invalid.to_be_bytes());
        assert!(decode_stream(&snr, &sns).is_err());
    }
}

#[test]
fn refuses_what_it_cannot_place_or_decode() {
    let base = Snr {
        channels: 1,
        rate: 32_000,
        frames: 500,
        looping: false,
        granules: 4,
        head: (0..47).collect(),
    };
    let bytes = base.bytes();
    for n in 0..bytes.len() {
        assert!(decode(&bytes[..n]).is_err(), "{n}");
    }
    let mut trailing = bytes.clone();
    trailing.push(0);
    assert_eq!(decode(&trailing).unwrap_err(), Error::Layout);
    // More frames than the granules hold.
    let short = Snr {
        frames: 5000,
        ..base
    };
    assert_eq!(decode(&short.bytes()).unwrap_err(), Error::Layout);
    // The second granule must carry the granule bit.
    let mut order = bytes.clone();
    let first = silent_frame(0, 1, 2, true, 0);
    order.splice(16..16 + first.len(), first);
    assert!(decode(&order).is_err());
    // MPEG-2 granules, intensity stereo, a foreign rate and a stray flag.
    let mut mpeg2 = bytes.clone();
    mpeg2[17] &= 0x3f;
    mpeg2[17] |= 0x80;
    assert_eq!(decode(&mpeg2).unwrap_err(), Error::Unsupported);
    let stereo = Snr {
        channels: 2,
        rate: 32_000,
        frames: 100,
        looping: false,
        granules: 4,
        head: stereo_head(),
    }
    .bytes();
    let mut intensity = stereo.clone();
    intensity[17] |= 1;
    assert_eq!(decode(&intensity).unwrap_err(), Error::Unsupported);
    let mut rate = bytes.clone();
    rate[17] &= !0x30;
    assert_eq!(decode(&rate).unwrap_err(), Error::Layout);
    let mut flag = bytes.clone();
    flag[16] = 0x48;
    assert_eq!(decode(&flag).unwrap_err(), Error::Layout);
    let mut codec = bytes;
    codec[0] = 0x06;
    assert_eq!(decode(&codec).unwrap_err(), Error::Unsupported);
    assert_eq!(
        audio_snr::decode(&codec).unwrap_err(),
        audio_snr::Error::Codec(6)
    );
}

proptest! {
    #[test]
    fn arbitrary_payloads_do_not_panic(payload in prop::collection::vec(any::<u8>(), 0..600)) {
        let mut bytes = Snr {
            channels: 2,
            rate: 44_100,
            frames: 1,
            looping: false,
            granules: 0,
            head: Vec::new(),
        }
        .bytes();
        bytes[8..12].copy_from_slice(&(8 + payload.len() as u32).to_be_bytes());
        bytes.extend(&payload);
        let _ = decode(&bytes);
        let _ = decode(&payload);
        bytes[4] |= 0x40;
        let _ = decode_stream(&bytes[..8], &payload);
        let _ = decode_stream(&payload, &bytes);
    }
}

/// A granule whose spectrum is a run of random bits in the fixed-length
/// code for groups of four small values.
fn noisy_frame(channels: usize, second: bool, random: &mut impl FnMut() -> u32) -> Vec<u8> {
    const MAIN: u32 = 600;
    let mut fields = vec![(3, 2), (0, 2), (if channels == 1 { 3 } else { 1 }, 2)];
    fields.extend([(if channels == 1 { 0 } else { 2 }, 2), (second as u32, 1)]);
    if second {
        fields.extend((0..channels).map(|_| (random() & 15, 4)));
    }
    for _ in 0..channels {
        // Length, no large values, gain, four-bit scalefactors.
        fields.extend([
            (MAIN, 12),
            (0, 9),
            (190 + random() % 20, 8),
            (15, 4),
            (0, 1),
        ]);
        fields.extend([(0, 22), (0, 2), (1, 1)]);
    }
    fields.extend((0..MAIN * channels as u32).map(|_| (random() & 1, 1)));
    let mut frame = vec![0];
    frame.extend(pack(&fields));
    frame
}

#[test]
fn a_stream_reads_any_range_as_the_whole_sound() {
    let mut state = 1u32;
    let mut random = move || {
        state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        state >> 16
    };
    for channels in [1usize, 2] {
        let mut block = |frames: u32| {
            let granules = (frames as usize + 1_105).div_ceil(1_152) * 2;
            let payload: Vec<u8> = (0..granules)
                .flat_map(|g| noisy_frame(channels, g % 2 == 1, &mut random))
                // The last code may run past its granule.
                .chain([0; 4])
                .collect();
            let mut bytes = (0x8000_0000 | (8 + payload.len() as u32))
                .to_be_bytes()
                .to_vec();
            bytes.extend(frames.to_be_bytes());
            bytes.extend(payload);
            bytes
        };
        // An introduction of 5000 frames and a loop with its own history.
        let (intro, repeated) = (block(5_000), block(9_000));
        let mut snr = Vec::new();
        let format = 0x0500_0000 | (channels as u32 - 1) << 18 | 44_100;
        for word in [format, 0x6000_0000 | 14_000, 5_000, intro.len() as u32] {
            snr.extend(word.to_be_bytes());
        }
        let sns = [intro, repeated].concat();
        let whole = decode_stream(&snr, &sns).unwrap();
        assert!(whole.samples.iter().filter(|s| s.abs() > 1e-6).count() > 10_000);
        let stream = audio_snr::Stream::open(&snr, Some(&sns)).unwrap();
        let header = audio_snr::Header::read(&snr).unwrap();
        let expected = audio_snr::Header {
            sample_rate: whole.sample_rate,
            channels,
            frames: 14_000,
            loop_start: whole.loop_start,
            streamed: true,
        };
        assert_eq!((header, header.loop_start), (expected, Some(5_000)));
        for first in (0..14_000).step_by(97) {
            for count in [1, 700, 6_000] {
                let count = count.min(14_000 - first);
                let mut out = vec![f32::NAN; channels * count];
                stream.read(first, &mut out).unwrap();
                assert_eq!(
                    out,
                    whole.samples[channels * first..channels * (first + count)]
                );
            }
        }
    }
}

#[test]
fn a_resident_loop_after_an_introduction_starts_at_its_own_block() {
    let block = |head: i16| {
        let sound = Snr {
            channels: 1,
            rate: 44_100,
            frames: 1_000,
            looping: false,
            granules: 4,
            head: vec![head; 47],
        };
        sound.bytes()[8..].to_vec()
    };
    let resident = |start: u32| {
        let mut bytes = (0x0500_0000u32 | 44_100).to_be_bytes().to_vec();
        bytes.extend((0x2000_0000u32 | 2_000).to_be_bytes());
        bytes.extend(start.to_be_bytes());
        bytes.extend([block(1_000), block(2_000)].concat());
        bytes
    };
    let audio = decode(&resident(1_000)).unwrap();
    assert_eq!(
        (audio.samples.len(), audio.loop_start),
        (2_000, Some(1_000))
    );
    // Both parts open with their own PCM block.
    assert_eq!(audio.samples[0], 1_000. / 32_768.);
    assert_eq!(audio.samples[1_000], 2_000. / 32_768.);
    for start in [999, 1_001, 2_000] {
        assert_eq!(decode(&resident(start)).unwrap_err(), Error::Layout);
    }
}
