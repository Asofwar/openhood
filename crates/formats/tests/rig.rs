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
        assert_eq!(tip.hash, 0x8123_abcd);
        assert_eq!(tip.translation, [1.25, 2., 3.]);
        assert_eq!(tip.rotation, [0., 0., 0., 1.]);
        assert_eq!(tip.scale, [1., 2., 1.]);
        assert_eq!(rig.bones[1].parent, None);
        assert_eq!(rig.name, if major == 3 { "" } else { "example" });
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
    }
}
