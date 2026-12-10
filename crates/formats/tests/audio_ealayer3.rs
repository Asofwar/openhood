use oh_formats::{
    audio_ealayer3::{decode, Error},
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
    }
}
