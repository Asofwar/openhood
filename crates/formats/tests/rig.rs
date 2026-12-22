use oh_formats::rig::{self, Error};
use proptest::prelude::*;

fn fixture(major: u32) -> Vec<u8> {
    let mut data = Vec::new();
    for value in [major, 1, 2] {
        data.extend(value.to_le_bytes());
    }
    for (name, parent, hash, translation) in [
        ("tip", 1i32, 0x8123_abcd_u32, [1.25f32, 2., 3.]),
        ("base", -1, 0xf123_0001, [0., 0., 0.]),
    ] {
        for value in translation.into_iter().chain([0., 0., 0., 1., 1., 2., 1.]) {
            data.extend(value.to_le_bytes());
        }
        data.extend((name.len() as u32).to_le_bytes());
        data.extend(name.as_bytes());
        data.extend((-1i32).to_le_bytes());
        data.extend(parent.to_le_bytes());
        data.extend(hash.to_le_bytes());
        data.extend(3u32.to_le_bytes());
    }
    let name: &[u8] = if major == 3 { b"" } else { b"example" };
    data.extend((name.len() as u32).to_le_bytes());
    data.extend(name);
    if major == 4 {
        data.extend(0u32.to_le_bytes());
    }
    data
}

#[test]
fn reads_parent_indices_stored_hashes_and_local_transforms() {
    for major in [3, 4] {
        let bytes = fixture(major);
        let rig = rig::parse(&bytes).unwrap();
        assert_eq!((rig.major, rig.minor), (major, 1));
        assert_eq!(rig.bones.len(), 2);
        let tip = &rig.bones[0];
        assert_eq!(tip.name, "tip");
        assert_eq!(tip.parent, Some(1));
        assert_eq!((tip.opposite, tip.flags), (None, 3));
        assert_eq!(tip.hash, 0x8123_abcd);
        assert_eq!(tip.translation, [1.25, 2., 3.]);
        assert_eq!(tip.rotation, [0., 0., 0., 1.]);
        assert_eq!(tip.scale, [1., 2., 1.]);
        assert_eq!(rig.bones[1].parent, None);
        assert_eq!(rig.name, if major == 3 { "" } else { "example" });
    }
}

#[test]
fn reads_the_bone_of_the_other_side() {
    let mut bytes = fixture(4);
    let opposite = 12 + 40 + 4 + "tip".len();
    for (stored, expected) in [(1u32, Some(1)), (0, Some(0)), (2, None)] {
        bytes[opposite..][..4].copy_from_slice(&stored.to_le_bytes());
        assert_eq!(rig::parse(&bytes).unwrap().bones[0].opposite, expected);
    }
}

#[test]
fn rejects_bad_table_bounds_parent_and_transforms() {
    let bytes = fixture(3);
    for end in 0..bytes.len() {
        assert!(rig::parse(&bytes[..end]).is_err(), "prefix length {end}");
    }
    let mut corrupt = bytes.clone();
    corrupt[8..12].copy_from_slice(&u32::MAX.to_le_bytes());
    assert!(matches!(rig::parse(&corrupt), Err(Error::Truncated(_))));
    let mut corrupt = bytes.clone();
    corrupt[63..67].copy_from_slice(&2i32.to_le_bytes());
    assert!(matches!(rig::parse(&corrupt), Err(Error::Parent { .. })));
    let mut corrupt = bytes;
    corrupt[12..16].copy_from_slice(&f32::NAN.to_le_bytes());
    assert!(matches!(rig::parse(&corrupt), Err(Error::Transform(0))));
}

#[test]
fn distinguishes_legacy_formats_and_unknown_versions() {
    let raw_granny = [
        0xb8, 0x67, 0xb0, 0xca, 0xf8, 0x6d, 0xb1, 0x0f, 0x84, 0x72, 0x8c, 0x7e, 0x5e, 0x19, 0x00,
        0x1e,
    ];
    assert!(matches!(rig::parse(&raw_granny), Err(Error::LegacyGranny)));
    assert!(matches!(
        rig::parse(&oh_formats::types::RIG.to_le_bytes()),
        Err(Error::LegacyWrapper)
    ));
    assert!(matches!(
        rig::parse(&5u32.to_le_bytes()),
        Err(Error::Version(5))
    ));
    let mut future = fixture(4);
    future[4..8].copy_from_slice(&3u32.to_le_bytes());
    assert!(matches!(
        rig::parse(&future),
        Err(Error::Minor { major: 4, minor: 3 })
    ));
}

fn ik_fixture(joints: &[u32], span: u32) -> Vec<u8> {
    let mut data = fixture(4);
    data[4..8].copy_from_slice(&2u32.to_le_bytes());
    data.truncate(data.len() - 4);
    data.extend(1u32.to_le_bytes());
    append_chain(&mut data, joints, span, u32::MAX, 0);
    data
}

fn append_chain(data: &mut Vec<u8>, joints: &[u32], span: u32, pole: u32, world: u32) {
    let mut words = vec![joints.len() as u32];
    words.extend_from_slice(joints);
    let mut info = [u32::MAX; 11];
    info[0] = 1;
    info[10] = world;
    words.extend(info);
    words.extend([pole, 0, 1, span]);
    for word in words {
        data.extend(word.to_le_bytes());
    }
}

#[test]
fn reads_ik_positions_without_compacting_the_info_slots() {
    let bytes = ik_fixture(&[1, 0], 0);
    let (rig, chains) = rig::parse_with_ik(&bytes).unwrap();
    assert_eq!((rig.major, rig.minor), (4, 2));
    assert_eq!(rig.name, "example");
    assert_eq!(rig.bones, rig::parse(&bytes).unwrap().bones);
    assert_eq!(chains.len(), 1);
    let chain = &chains[0];
    assert_eq!(chain.bones, [1, 0]);
    assert_eq!(chain.info[0], Some(1));
    assert_eq!(chain.info[1..10], [None; 9]);
    assert_eq!(chain.info[10], Some(0));
    assert_eq!(chain.pole, None);
    assert_eq!(chain.slot, Some(0));
    assert_eq!(chain.slot_offset, Some(1));
    // Only later descendants can extend the contiguous update interval.
    assert_eq!(chain.span, 0);
}

#[test]
fn reads_multiple_chains_and_resolves_an_omitted_span_over_nested_descendants() {
    let mut data = Vec::new();
    for word in [4u32, 2, 3] {
        data.extend(word.to_le_bytes());
    }
    for (id, parent) in [1i32, -1, 0].into_iter().enumerate() {
        for v in [0f32, 0., 0., 0., 0., 0., 1., 1., 1., 1.] {
            data.extend(v.to_le_bytes());
        }
        for word in [0u32, u32::MAX, parent as u32, id as u32, 0] {
            data.extend(word.to_le_bytes());
        }
    }
    data.extend(0u32.to_le_bytes()); // empty rig name
    data.extend(2u32.to_le_bytes());
    append_chain(&mut data, &[0], 0, u32::MAX, 0);
    let first_span = data.len() - 4;
    append_chain(&mut data, &[1], 0, 1, 2);
    let (_, chains) = rig::parse_with_ik(&data).unwrap();
    assert_eq!(chains.len(), 2);
    assert_eq!(chains[0].bones, [0]);
    assert_eq!(chains[0].span, 2);
    assert_eq!(chains[1].bones, [1]);
    assert_eq!(chains[1].span, 1);
    assert_eq!(chains[1].info[10], Some(2));
    assert_eq!(chains[1].pole, Some(1));
    data[first_span..first_span + 4].copy_from_slice(&1u32.to_le_bytes());
    assert_eq!(rig::parse_with_ik(&data).unwrap().1[0].span, 1);
}

#[test]
fn ordinary_pose_reads_ignore_ik_but_the_ik_reader_checks_all_fields() {
    use rig::IkError;
    for major in [3, 4] {
        let data = fixture(major);
        let (parsed, chains) = rig::parse_with_ik(&data).unwrap();
        assert_eq!(parsed.major, major);
        assert!(chains.is_empty());
    }
    let bytes = ik_fixture(&[0], 0);
    let start = fixture(4).len() - 4;
    for end in start..bytes.len() {
        assert!(rig::parse(&bytes[..end]).is_ok());
        assert!(rig::parse_with_ik(&bytes[..end]).is_err(), "end={end}");
    }
    for (word, bad) in [
        (0, u32::MAX),
        (1, u32::MAX),
        (1, 0),
        (2, u32::MAX),
        (2, 2),
        (3, 2),
        (13, 2),
        (14, 2),
        (15, 2),
        (16, 2),
        (17, 2),
        (17, u32::MAX),
    ] {
        let mut data = bytes.clone();
        let index = start + word * 4;
        data[index..index + 4].copy_from_slice(&bad.to_le_bytes());
        assert!(rig::parse_with_ik(&data).is_err(), "field={word} bad={bad}");
    }
    let mut cyclic = bytes;
    cyclic[127..131].copy_from_slice(&0i32.to_le_bytes());
    assert!(matches!(
        rig::parse_with_ik(&cyclic),
        Err(IkError::Cycle(_))
    ));
}

proptest! {
    #[test]
    fn arbitrary_bytes_do_not_panic(
        major in 3u32..=4,
        input in proptest::collection::vec(any::<u8>(), 0..512),
        mutations in proptest::collection::vec((any::<usize>(), any::<u8>()), 0..16),
    ) {
        let _ = rig::parse(&input);
        let mut clear = major.to_le_bytes().to_vec();
        clear.extend(2u32.to_le_bytes());
        clear.extend(input);
        let _ = rig::parse(&clear);
        let mut bones = fixture(major);
        let length = bones.len();
        for (offset, byte) in mutations {
            bones[offset % length] = byte;
        }
        let _ = rig::parse(&bones);
        let _ = rig::parse_with_ik(&bones);
        let mut row = ik_fixture(&[1, 0], 0);
        let start = fixture(4).len() - 4;
        let n = row.len() - start;
        for (i, b) in clear[8..].iter().enumerate() {
            row[start + i % n] ^= b;
        }
        let _ = rig::parse_with_ik(&row);
        row.truncate(start);
        row.extend(&clear[8..]);
        let _ = rig::parse_with_ik(&row);
    }
}
