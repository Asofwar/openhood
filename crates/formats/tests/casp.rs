use oh_dbpf::Tgi;
use oh_formats::{casp, types};
use proptest::prelude::*;

const PROXY: Tgi = Tgi {
    type_id: types::VPXY,
    group: 0x1234,
    instance: 0x5566,
};
const RECIPE: Tgi = Tgi {
    type_id: types::TXTC,
    group: 1,
    instance: 7,
};
const FUTURE: Tgi = Tgi {
    type_id: 0x1234_5678,
    group: 4,
    instance: 9,
};

#[test]
fn decodes_slot_roles_lods_and_igt_keys() {
    let bytes = part(6, 0xff);
    let item = casp::parse(&bytes).unwrap();
    assert_eq!(item.version, 18);
    assert_eq!(item.category.0, 6);
    assert_eq!(item.category.name(), Some("Bottom"));
    assert_eq!(item.applicability, 0x0000_1048);
    assert_eq!(item.data_flags, 0x8000_0000);
    assert_eq!(item.clothing_flags, 0x0004_0001);
    assert_eq!(
        item.lods.iter().map(|lod| lod.level).collect::<Vec<_>>(),
        [0, 2]
    );
    assert_eq!(item.lods[0].assets[0].sorting, 11);
    assert_eq!(item.presets[0].marker, 0x1234);
    assert_eq!(item.presets[0].xml_utf16le, [b'X', 0]);
    use casp::Role;
    assert!(item
        .links
        .iter()
        .any(|link| link.role == Role::Visual && link.target == Some(PROXY)));
    assert!(item
        .links
        .iter()
        .any(|link| link.role == Role::Diffuse && link.target == Some(RECIPE)));
    assert!(item
        .links
        .iter()
        .any(|link| link.role == Role::Fat && link.target == Some(FUTURE)));
    assert!(item
        .links
        .iter()
        .any(|link| link.role == Role::Naked && link.target.is_none()));
    assert_eq!(
        casp::parse(&part(5, 0xff)).unwrap().category.name(),
        Some("Top")
    );
}

#[test]
fn rejects_corrupt_indices_and_truncated_records() {
    assert!(matches!(
        casp::parse(&part(6, 3)),
        Err(casp::Error::KeyIndex {
            index: 3,
            count: 3,
            ..
        })
    ));
    let bytes = part(6, 0xff);
    for size in 0..bytes.len() {
        assert!(casp::parse(&bytes[..size]).is_err(), "accepted size {size}");
    }
}

fn part(category: u32, naked: u8) -> Vec<u8> {
    let mut data = 18u32.to_le_bytes().to_vec();
    data.extend([0; 4]);
    data.extend(1u32.to_le_bytes());
    data.extend(1u32.to_le_bytes());
    data.extend([b'X', 0]);
    data.extend(0x1234u32.to_le_bytes());
    data.extend([2, 0, b'N']);
    data.extend(2.0f32.to_le_bytes());
    data.push(0);
    for value in [category, 0x8000_0000, 0x1048, 0x0004_0001] {
        data.extend(value.to_le_bytes());
    }
    data.extend([naked, 255, 2, 255, 255, 255]);
    data.extend(0u32.to_le_bytes());
    data.extend([1, 0]); // VPXY list.
    data.extend([2, 0]); // Two LODs; first level.
    data.extend(9u32.to_le_bytes());
    data.push(1);
    for value in [11u32, 12, 13] {
        data.extend(value.to_le_bytes());
    }
    data.push(2);
    data.extend(7u32.to_le_bytes());
    data.push(0);
    data.extend([1, 1, 0, 0, 0, 0]); // One diffuse key, four empty lists.
    data.push(0); // Empty shoe material string.
    let offset = (data.len() - 8) as u32;
    data[4..8].copy_from_slice(&offset.to_le_bytes());
    data.push(3);
    for key in [PROXY, RECIPE, FUTURE] {
        data.extend(key.instance.to_le_bytes());
        data.extend(key.group.to_le_bytes());
        data.extend(key.type_id.to_le_bytes());
    }
    data
}

proptest! {
    #[test]
    fn parse_never_panics_on_random_or_mutated_bytes(
        bytes in prop::collection::vec(any::<u8>(), 0..512),
        mutations in prop::collection::vec((any::<usize>(), any::<u8>()), 0..12),
    ) {
        let _ = casp::parse(&bytes);
        let mut record = part(6, 255);
        for (index, byte) in mutations {
            let index = index % record.len();
            record[index] = byte;
        }
        let _ = casp::parse(&record);
    }
}
