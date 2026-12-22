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
    bytes[..4].copy_from_slice(&oh_formats::types::CLIP.to_le_bytes());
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
fn reads_the_name_of_the_source_file() {
    let mut bytes = fixture();
    assert_eq!(clip::source_name(&bytes).unwrap(), "source");
    // The section starts at 56 and has the offset of the name at 44.
    for offset in [47u32, 4096, u32::MAX] {
        bytes[100..104].copy_from_slice(&offset.to_le_bytes());
        assert!(clip::source_name(&bytes).is_err());
    }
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

fn word_at(bytes: &mut [u8], offset: usize, value: usize) {
    bytes[offset..offset + 4].copy_from_slice(&(value as u32).to_le_bytes());
}

fn ik_fixture() -> (Vec<u8>, usize) {
    let mut bytes = fixture();
    bytes.resize(bytes.len().next_multiple_of(4), 0);
    let start = bytes.len();
    word_at(&mut bytes, 16, start - 16);
    // The directory lists the populated chain first even though the empty
    // chain precedes it on disk. Target offsets are also in reverse order.
    for value in [2u32, 16, 8, 0x7e7e_7e7e, 0, 0x7e7e_7e7e, 2, 1036, 8] {
        bytes.extend(value.to_le_bytes());
    }
    for (index, actor, slot) in [(2u32, "", "jointB"), (7, "Role_A", "hingeSlot")] {
        bytes.extend(index.to_le_bytes());
        for name in [actor, slot] {
            let mut field = [b'!'; 512];
            field[..name.len()].copy_from_slice(name.as_bytes());
            field[name.len()] = 0;
            bytes.extend(field);
        }
    }
    let end = bytes.len();
    word_at(&mut bytes, 20, end - 20);
    bytes.extend(b"owner\0");
    (bytes, start)
}

#[test]
fn ik_preserves_directory_order_and_the_separate_rig_indices() {
    let (mut bytes, _) = ik_fixture();
    let chains = clip::parse_ik_chains(&bytes).unwrap();
    assert_eq!(chains.len(), 2);
    assert!(chains[1].targets.is_empty());
    assert_eq!(chains[0].targets.len(), 2);
    let first = &chains[0].targets[0];
    assert_eq!(
        (first.index, first.actor, first.slot),
        (7, "Role_A", "hingeSlot")
    );
    assert_eq!(
        (first.actor_hash, first.slot_hash),
        (0xebbe_f7dd, 0xc5cf_2e9a)
    );
    let second = &chains[0].targets[1];
    assert_eq!((second.index, second.actor, second.slot), (2, "", "jointB"));
    assert_eq!(
        (second.actor_hash, second.slot_hash),
        (0x811c_9dc5, 0xd0be_09b3)
    );
    // Independent of the frame decoder, including unknown channel encodings.
    bytes[56 + 66..56 + 68].copy_from_slice(&u16::MAX.to_le_bytes());
    assert!(clip::parse(&bytes).is_err());
    assert_eq!(
        clip::parse_ik_chains(&bytes).unwrap()[0].targets[0].index,
        7
    );
}

#[test]
fn ik_distinguishes_absent_and_empty_tables_from_truncation() {
    let mut bytes = fixture();
    assert!(clip::parse_ik_chains(&bytes).unwrap().is_empty());
    let offset = bytes.len() - 16;
    word_at(&mut bytes, 16, offset);
    assert!(clip::parse_ik_chains(&bytes).is_err());
    bytes.extend(0u32.to_le_bytes());
    assert!(clip::parse_ik_chains(&bytes).unwrap().is_empty());
    let (mut bytes, _) = ik_fixture();
    word_at(&mut bytes, 20, 0);
    for end in 0..bytes.len() - 6 {
        assert!(
            clip::parse_ik_chains(&bytes[..end]).is_err(),
            "prefix length {end}"
        );
    }
}

#[test]
fn ik_uses_the_next_section_even_when_frames_follow_the_table() {
    let (mut bytes, start) = ik_fixture();
    let frames = bytes[56..start].to_vec();
    bytes.drain(56..start);
    let after_ik = bytes.len() - 6;
    bytes.truncate(after_ik);
    bytes.extend(frames);
    word_at(&mut bytes, 12, after_ik - 12);
    word_at(&mut bytes, 16, 56 - 16);
    word_at(&mut bytes, 20, 0);
    assert!(clip::parse(&bytes).is_ok());
    assert_eq!(clip::parse_ik_chains(&bytes).unwrap().len(), 2);
    word_at(&mut bytes, 12, after_ik - 13);
    assert!(clip::parse_ik_chains(&bytes).is_err());
}

#[test]
fn ik_bounds_both_directories_and_each_name_separately() {
    let (bytes, base) = ik_fixture();
    for (at, value) in [
        (0, 0),
        (16, 1),
        (16, usize::MAX),
        (16, 56 - 16),
        (20, bytes.len() - 27),
        (base, usize::MAX),
        (base + 4, 4),
        (base + 4, 8),
        (base + 4, usize::MAX),
        (base + 24, usize::MAX),
        (base + 28, 0),
        (base + 28, 8),
        (base + 28, 1035),
        (base + 32, usize::MAX),
    ] {
        let mut invalid = bytes.clone();
        word_at(&mut invalid, at, value);
        assert!(
            clip::parse_ik_chains(&invalid).is_err(),
            "field {at}, value {value}"
        );
    }
    for start in [base + 40, base + 552] {
        let mut invalid = bytes.clone();
        invalid[start..start + 512].fill(b'x');
        assert!(clip::parse_ik_chains(&invalid).is_err());
        invalid[start + 511] = 0;
        assert!(clip::parse_ik_chains(&invalid).is_ok());
        invalid[start] = 0xff;
        assert!(clip::parse_ik_chains(&invalid).is_err());
    }
}

proptest! {
    #[test]
    fn arbitrary_and_mutated_bytes_do_not_panic(
        input in proptest::collection::vec(any::<u8>(), 0..384),
        mutations in proptest::collection::vec((any::<usize>(), any::<u8>()), 0..12),
    ) {
        let _ = clip::parse(&input);
        let _ = clip::parse_ik_chains(&input);
        let mut bytes = fixture();
        let len = bytes.len();
        for &(offset, value) in &mutations {
            bytes[offset % len] = value;
        }
        let _ = clip::parse(&bytes);
        let _ = clip::parse_root_motion(&bytes);
        let (mut bytes, _) = ik_fixture();
        let len = bytes.len();
        for (offset, value) in mutations {
            bytes[offset % len] = value;
        }
        let _ = clip::parse_ik_chains(&bytes);
    }
}
