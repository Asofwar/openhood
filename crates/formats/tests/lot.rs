use oh_formats::lot;
use proptest::prelude::*;

#[test]
#[ignore = "requires the Aurora Skies P01 saved world"]
fn restores_ceiling_light_dimmer_and_resource_from_its_saved_placement() {
    use oh_dbpf::{Package, Tgi};
    let path = std::env::var_os("OPENHOOD_TEST_SAVE_WORLD").expect("set OPENHOOD_TEST_SAVE_WORLD");
    let package = Package::open(std::path::PathBuf::from(path)).unwrap();
    let read = |type_id, group| {
        let key = Tgi {
            type_id,
            group,
            instance: 0xae66_0050_4969_08f0,
        };
        package
            .read(
                package
                    .entries()
                    .iter()
                    .find(|entry| entry.tgi == key)
                    .unwrap(),
            )
            .unwrap()
    };
    let keys = read(0x05ed_1226, 0x00f0_b54d);
    let keys = lot::parse_key_table(&keys).unwrap();
    let placements = read(0x4d1a_5589, 0);
    let mut found = Vec::new();
    lot::parse_placements(&placements)
        .unwrap()
        .read_records(&keys, |object| {
            if object.prefix.id == 0xae66_0050_4b91_4040 {
                found.push((
                    object.lighting_dimmer,
                    keys.keys[&object.lighting_ref.unwrap()],
                ));
            }
        })
        .unwrap();
    assert_eq!(
        found,
        [(
            Some(1.5),
            Tgi {
                type_id: 0x03b4_c61d,
                group: 0,
                instance: 0xc858_85c7_9605_0a0a
            }
        )]
    );
}

#[test]
fn reads_common_descriptors_and_keeps_uninterpreted_tail() {
    for version in [31u16, 32, 35, 39, 43, 45, 69] {
        let bytes = descriptor(version);
        let lot = lot::parse_description(&bytes).unwrap();
        assert_eq!(lot.version, version);
        assert_eq!(lot.dimensions, [25, 40]);
        assert_eq!(lot.origin, [10., 2., -15.]);
        assert_eq!(lot.heading, 1.);
        assert_eq!(lot.class, 1);
        assert_eq!(lot.subtype, (version >= 43).then_some(9));
        assert_eq!(lot.tail, [7, 8]);
        for end in 0..bytes.len() - 2 {
            assert!(lot::parse_description(&bytes[..end]).is_err());
        }
    }
}

#[test]
fn compositor_keeps_external_ordinals_and_internal_rule_ids() {
    let mut bytes = Vec::new();
    words(&mut bytes, &[5, 37, 1]);
    bytes.extend(7u16.to_le_bytes());
    words(&mut bytes, &[8, 19, 0]);
    bytes.extend([0; 6]);
    words(&mut bytes, &[1]);
    bytes.push(1);
    words(&mut bytes, &[32]);
    bytes.push(0);
    words(&mut bytes, &[0]);
    let offset = bytes.len() as u32;
    bytes[4..8].copy_from_slice(&offset.to_le_bytes());
    words(&mut bytes, &[2, 8, 0, 0]);
    let result = lot::parse_compositor(&bytes).unwrap();
    assert_eq!(result.entries[0].external_ordinal, 7);
    assert_eq!(result.entries[0].rules, [32]);
    bytes[offset as usize + 4..offset as usize + 8].copy_from_slice(&9u32.to_le_bytes());
    assert!(lot::parse_compositor(&bytes).is_err());
}

fn descriptor(version: u16) -> Vec<u8> {
    let mut bytes = version.to_le_bytes().to_vec();
    bytes.extend([0; 24]);
    words(&mut bytes, &[2]);
    bytes.extend([b'O', 0, b'H', 0]);
    if version >= 32 {
        bytes.extend([0; 8]);
    }
    bytes.extend([10f32, 2., -15., 1.].into_iter().flat_map(f32::to_le_bytes));
    words(&mut bytes, &[25, 40]);
    bytes.extend([0; 24]);
    words(&mut bytes, &[0, 0, 0, 1]);
    if version >= 43 {
        words(&mut bytes, &[9]);
    }
    bytes.extend([0; 12]);
    bytes.extend([7, 8]);
    bytes
}

fn words(bytes: &mut Vec<u8>, values: &[u32]) {
    bytes.extend(values.iter().copied().flat_map(u32::to_le_bytes));
}

proptest! {
    #[test]
    fn arbitrary_lot_resources_do_not_panic(bytes in prop::collection::vec(any::<u8>(), 0..600)) {
        let _ = lot::parse_description(&bytes);
        let _ = lot::parse_compositor(&bytes);
    }
}
