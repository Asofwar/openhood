use oh_formats::audio_xas::{decode, Error};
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
