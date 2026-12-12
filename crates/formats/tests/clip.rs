use oh_formats::clip::{self, Values};
use proptest::prelude::*;

fn fixture() -> Vec<u8> {
    let mut body = Vec::from(*b"_pilC3S_");
    for word in [2, 0, 0.125f32.to_bits(), 5, 3, 2, 48, 128, 108, 120] {
        body.extend(word.to_le_bytes());
    }
    for (offset, bone, bias, scale, count, kind) in [
        (136u32, 17u32, 1f32, 2f32, 1u16, 0x0103u16),
        (146, 18, 0., 1., 1, 0x0112),
        (154, 18, 0., 1., 1, 0x0214),
    ] {
        body.extend(offset.to_le_bytes());
        body.extend(bone.to_le_bytes());
        body.extend(bias.to_le_bytes());
        body.extend(scale.to_le_bytes());
        body.extend(count.to_le_bytes());
        body.extend(kind.to_le_bytes());
    }
    body.extend(b"a_example\0\0\0source\0\0");
    for value in [0.25f32, 0.75] {
        body.extend(value.to_le_bytes());
    }
    for word in [2u16, 2, 0, 1, 0, 4, 4] {
        body.extend(word.to_le_bytes());
    }
    body.extend((1023u32 | (1023 << 20)).to_le_bytes());
    for word in [0u16, 1, 4095, 0, 0, 4095] {
        body.extend(word.to_le_bytes());
    }
    let mut bytes = vec![0; 56];
    bytes[8..12].copy_from_slice(&(body.len() as u32).to_le_bytes());
    bytes[12..16].copy_from_slice(&44u32.to_le_bytes());
    bytes.extend(body);
    bytes
}

#[test]
fn reads_the_name_without_decoding_channels() {
    let bytes = fixture();
    assert_eq!(clip::name(&bytes).unwrap(), "a_example");
}

#[test]
fn decodes_indexed_vectors_packed_vectors_and_quaternions() {
    let bytes = fixture();
    let decoded = clip::parse(&bytes).unwrap();
    assert_eq!(decoded.name, "a_example");
    assert_eq!(decoded.seconds_per_frame, 0.125);
    assert_eq!(decoded.frame_count, 5);
    assert_eq!(decoded.channels[0].joint, 17);
    let Values::Translation(keys) = &decoded.channels[0].values else {
        panic!("expected translation")
    };
    assert_eq!(keys[0].frame, 2);
    assert_eq!(keys[0].value, [1.5, -0.5, 1.5]);
    let Values::Translation(keys) = &decoded.channels[1].values else {
        panic!("expected translation")
    };
    assert_eq!(keys[0].frame, 4);
    assert_eq!(keys[0].value, [1., 0., -1.]);
    let Values::Rotation(keys) = &decoded.channels[2].values else {
        panic!("expected rotation")
    };
    assert_eq!(keys[0].value, [-1., 0., 0., 1.]);
}

#[test]
fn selects_only_enabled_motion_channels_before_decoding_keys() {
    let mut bytes = fixture();
    let body = &mut bytes[56..];
    for offset in [68 + 4, 88 + 4] {
        body[offset..offset + 4].copy_from_slice(&0x2af0_a8aeu32.to_le_bytes());
    }
    body[66..68].copy_from_slice(&0xffffu16.to_le_bytes());
    body[148..150].copy_from_slice(&0x84u16.to_le_bytes());
    let disabled = clip::parse_root_motion(&bytes).unwrap();
    assert!(disabled.channels.is_empty());
    assert_eq!(disabled.frame_count, 5);
    assert_eq!(disabled.seconds_per_frame, 0.125);
    bytes[28] = 2;
    let enabled = clip::parse_root_motion(&bytes).unwrap();
    assert_eq!(enabled.channels.len(), 2);
    let Values::Translation(keys) = &enabled.channels[0].values else {
        panic!("expected root translation")
    };
    assert_eq!(keys[0].flags, 0x84);
    assert_eq!(keys[0].value, [1., 0., -1.]);
    assert!(clip::parse(&bytes).is_err());
    bytes[56 + 86..56 + 88].copy_from_slice(&0xffffu16.to_le_bytes());
    assert!(clip::parse_root_motion(&bytes).is_err());
}

#[test]
fn constant_vectors_override_indexed_payload_before_scale_and_bias() {
    let mut bytes = fixture();
    let body = &mut bytes[56..];
    body[138..140].copy_from_slice(&0x22u16.to_le_bytes());
    body[140..146].fill(0xff);
    body[148..150].copy_from_slice(&0x30u16.to_le_bytes());
    body[156..158].copy_from_slice(&0x48u16.to_le_bytes());
    let decoded = clip::parse(&bytes).unwrap();
    let Values::Translation(indexed) = &decoded.channels[0].values else {
        panic!("expected translation")
    };
    assert_eq!(indexed[0].value, [3., -1., 3.]);
    let Values::Translation(packed) = &decoded.channels[1].values else {
        panic!("expected translation")
    };
    assert_eq!(packed[0].value, [0.; 3]);
    let Values::Rotation(rotation) = &decoded.channels[2].values else {
        panic!("expected rotation")
    };
    assert_eq!(rotation[0].value, [0., 0., 0., -1.]);
}

#[test]
fn packed_components_use_rounded_reciprocals() {
    let mut bytes = fixture();
    bytes[56 + 150..56 + 154].copy_from_slice(&17u32.to_le_bytes());
    bytes[56 + 158..56 + 160].copy_from_slice(&3u16.to_le_bytes());
    let decoded = clip::parse(&bytes).unwrap();
    let Values::Translation(keys) = &decoded.channels[1].values else {
        panic!("expected translation")
    };
    assert_eq!(keys[0].value[0].to_bits(), 0x3c88_2208);
    let Values::Rotation(keys) = &decoded.channels[2].values else {
        panic!("expected rotation")
    };
    assert_eq!(keys[0].value[0].to_bits(), 0xba40_0c02);
}

#[test]
fn checks_offsets_quantization_table_and_truncation() {
    let bytes = fixture();
    for end in 0..bytes.len() {
        assert!(clip::parse(&bytes[..end]).is_err(), "prefix length {end}");
    }
    let mut corrupt = bytes.clone();
    corrupt[56 + 48..56 + 52].copy_from_slice(&1u32.to_le_bytes());
    assert!(clip::parse(&corrupt).is_err());
    let mut corrupt = bytes.clone();
    corrupt[56 + 68..56 + 72].copy_from_slice(&136u32.to_le_bytes());
    assert!(matches!(
        clip::parse(&corrupt),
        Err(clip::Error::Invalid("overlapping channel keys"))
    ));
    let mut corrupt = bytes;
    corrupt[56 + 140..56 + 142].copy_from_slice(&u16::MAX.to_le_bytes());
    assert!(clip::parse(&corrupt).is_err());
}

#[test]
fn decodes_scalar_and_reports_an_unknown_channel() {
    let mut bytes = fixture();
    bytes[56 + 66..56 + 68].copy_from_slice(&0x0705u16.to_le_bytes());
    bytes[56 + 140..56 + 142].copy_from_slice(&u16::MAX.to_le_bytes());
    let decoded = clip::parse(&bytes).unwrap();
    let Values::Scalar(keys) = &decoded.channels[0].values else {
        panic!("expected scalar");
    };
    assert_eq!(keys[0].value, 3.);
    bytes[56 + 66..56 + 68].copy_from_slice(&0xffffu16.to_le_bytes());
    assert!(matches!(
        clip::parse(&bytes),
        Err(clip::Error::Channel(0xffff))
    ));
}

proptest! {
    #[test]
    fn arbitrary_and_mutated_bytes_do_not_panic(
        input in proptest::collection::vec(any::<u8>(), 0..384),
        mutations in proptest::collection::vec((any::<usize>(), any::<u8>()), 0..12),
    ) {
        let _ = clip::parse(&input);
        let mut bytes = fixture();
        let len = bytes.len();
        for (offset, value) in mutations {
            bytes[offset % len] = value;
        }
        let _ = clip::parse(&bytes);
        let _ = clip::parse_root_motion(&bytes);
    }
}
