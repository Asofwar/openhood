use oh_formats::audio_snr;
use oh_formats::audio_xas::{decode, Error, Stream};
use proptest::prelude::*;

proptest! {
    #[test]
    fn arbitrary_headers_and_packets_do_not_panic(
        bytes in prop::collection::vec(any::<u8>(), 0..256),
        payload in prop::collection::vec(any::<u8>(), 76),
    ) {
        let _ = decode(&bytes);
        let mut inside = one_packet(128);
        inside[16..].copy_from_slice(&payload);
        let _ = decode(&inside);
    }
}

fn one_packet(frames: u32) -> Vec<u8> {
    let mut bytes = Vec::new();
    for word in [0x0400_7d00, frames, 84, frames] {
        bytes.extend(word.to_be_bytes());
    }
    bytes.resize(92, 0);
    bytes
}

#[test]
fn decodes_seed_order_predictor_nibbles_shift_and_last_packet_padding() {
    let mut bytes = one_packet(35);
    bytes[16..20].copy_from_slice(&[1, 0xc0, 0x00, 0x20]);
    bytes[32] = 0x1f;
    bytes[20..24].copy_from_slice(&[0, 0, 13, 0]);
    bytes[33] = 0x77;
    let audio = decode(&bytes).unwrap();
    assert_eq!(audio.samples.len(), 35);
    assert_eq!(&audio.samples[..4], &[-0.5, 0.25, 0.359375, 217. / 1024.]);
    assert_eq!(audio.samples[34], 0.);
    assert_eq!(audio.loop_start, None);
}

#[test]
fn refuses_truncation_extra_data_external_streams_and_invalid_predictors() {
    let bytes = one_packet(32);
    for n in 0..bytes.len() {
        assert!(decode(&bytes[..n]).is_err());
    }
    let mut trailing = bytes.clone();
    trailing.push(0);
    assert_eq!(decode(&trailing).unwrap_err(), Error::Layout);
    let mut other = bytes.clone();
    other[4] = 0x40;
    assert_eq!(decode(&other).unwrap_err(), Error::Unsupported);
    let mut broken = bytes;
    broken[16] = 4;
    assert_eq!(decode(&broken).unwrap_err(), Error::Predictor(4));
    assert_eq!(decode(&one_packet(129)).unwrap_err(), Error::Layout);
}

/// A packet whose first frame is `seed / 128` and whose other frames are
/// silent (predictor 0, zero nibbles).
fn seeded_packet(seed: u8) -> [u8; 76] {
    let mut packet = [0; 76];
    packet[1] = seed;
    packet
}

#[test]
fn stereo_packets_alternate_per_128_frames_and_blocks_chain() {
    // Two channels, 32 kHz, 200 frames: two packet pairs in one block.
    let mut bytes = Vec::new();
    for word in [0x0404_7d00u32, 200, 8 + 4 * 76, 200] {
        bytes.extend(word.to_be_bytes());
    }
    for seed in [0x10, 0x20, 0x30, 0x40] {
        bytes.extend(seeded_packet(seed));
    }
    let audio = decode(&bytes).unwrap();
    assert_eq!((audio.channels, audio.samples.len()), (2, 400));
    let at = |frame: usize, channel: usize| audio.samples[2 * frame + channel];
    assert_eq!((at(0, 0), at(0, 1)), (0.125, 0.25));
    assert_eq!((at(128, 0), at(128, 1)), (0.375, 0.5));
    assert_eq!(at(1, 0), 0.);

    // The same frames split over two blocks, the last flagged as the end.
    let mut chained = Vec::new();
    for word in [0x0404_7d00u32, 200, 8 + 2 * 76, 128] {
        chained.extend(word.to_be_bytes());
    }
    chained.extend(seeded_packet(0x10));
    chained.extend(seeded_packet(0x20));
    for word in [0x8000_0000u32 | (8 + 2 * 76), 72] {
        chained.extend(word.to_be_bytes());
    }
    chained.extend(seeded_packet(0x30));
    chained.extend(seeded_packet(0x40));
    let split = decode(&chained).unwrap();
    assert_eq!(split.samples, audio.samples[..400]);

    // An end block before the frame count is reached is refused.
    let mut early = chained.clone();
    early[8] = 0x80;
    assert_eq!(decode(&early).unwrap_err(), Error::Layout);
    // So are a seventh channel and a stray block flag.
    let mut seven = bytes.clone();
    seven[1] = 0x18;
    assert_eq!(decode(&seven).unwrap_err(), Error::Unsupported);
    let mut flagged = bytes;
    flagged[8] = 0x48;
    assert_eq!(decode(&flagged).unwrap_err(), Error::Unsupported);
}

#[test]
fn a_looping_header_names_the_first_frame_of_the_loop() {
    let looping = |start: u32| {
        let mut bytes = Vec::new();
        for word in [0x0400_7d00, 0x2000_0000 | 100, start, 84, 100] {
            bytes.extend(word.to_be_bytes());
        }
        bytes.resize(96, 0);
        bytes
    };
    assert_eq!(decode(&looping(0)).unwrap().loop_start, Some(0));
    let tail = decode(&looping(37)).unwrap();
    assert_eq!((tail.samples.len(), tail.loop_start), (100, Some(37)));
    assert_eq!(decode(&looping(100)).unwrap_err(), Error::Layout);
}

#[test]
fn a_stream_reads_any_range_as_the_whole_sound() {
    // Two blocks of 200 and 100 stereo frames, two and one packets each.
    let mut bytes = (0x0404_0000u32 | 32_000).to_be_bytes().to_vec();
    bytes.extend(300u32.to_be_bytes());
    let mut seed = 0;
    for frames in [200u32, 100] {
        let packets = 2 * frames.div_ceil(128);
        bytes.extend((8 + 76 * packets).to_be_bytes());
        bytes.extend(frames.to_be_bytes());
        for _ in 0..packets {
            seed += 1;
            bytes.extend(seeded_packet(seed));
        }
    }
    let whole = decode(&bytes).unwrap().samples;
    let stream = Stream::open(&bytes).unwrap();
    for first in 0..300 {
        for count in [1, 7, 128, 300] {
            let count = count.min(300 - first);
            let mut out = vec![f32::NAN; 2 * count];
            stream.read(first, &mut out).unwrap();
            assert_eq!(out, whole[2 * first..2 * (first + count)]);
        }
    }
    assert_eq!(stream.read(299, &mut [0.; 4]), Err(Error::Layout));
}

#[test]
fn a_header_with_an_unknown_storage_is_refused() {
    let read = |codec: u32, storage: u32| {
        let words = [codec << 24 | 48_000, storage << 30 | 100];
        audio_snr::Header::read(&words.map(u32::to_be_bytes).concat()).map(|h| h.streamed)
    };
    assert_eq!((read(4, 0), read(5, 0)), (Ok(false), Ok(false)));
    assert_eq!(read(5, 1), Ok(true));
    for (codec, storage) in [(4, 1), (4, 2), (5, 2), (5, 3)] {
        assert_eq!(
            read(codec, storage),
            Err(audio_snr::Error::Storage(storage))
        );
    }
}

#[test]
fn a_header_names_the_channels_and_the_rate_it_cannot_decode() {
    let read = |codec: u32, channels: u32, rate: u32| {
        let words = [codec << 24 | (channels - 1) << 18 | rate, 100];
        audio_snr::Header::read(&words.map(u32::to_be_bytes).concat()).map(|h| h.channels)
    };
    assert_eq!((read(4, 6, 22_050), read(5, 2, 32_000)), (Ok(6), Ok(2)));
    assert_eq!(read(5, 3, 48_000), Err(audio_snr::Error::Channels(3)));
    assert_eq!(read(4, 7, 48_000), Err(audio_snr::Error::Channels(7)));
    assert_eq!(read(5, 1, 22_050), Err(audio_snr::Error::Rate(22_050)));
    assert_eq!(read(4, 1, 0), Err(audio_snr::Error::Rate(0)));
}
