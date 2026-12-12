use oh_dbpf::{Package, Tgi};
use oh_formats::name_guid_map::{parse, Error, TYPE_ID};
use proptest::prelude::*;

fn table(version: u32, count: u32, records: &[(u64, u64)]) -> Vec<u8> {
    let mut bytes = Vec::new();
    bytes.extend(version.to_le_bytes());
    bytes.extend(count.to_le_bytes());
    for (name_hash, guid) in records {
        bytes.extend(name_hash.to_le_bytes());
        bytes.extend(guid.to_le_bytes());
    }
    bytes
}

#[test]
fn reads_both_words_and_preserves_file_order() {
    let rows = [
        (0xab01_4545_1234_0011, 0x0123_4567_89ab_cdef),
        (0x9001_0101_4321_0351, 0xdef0_9876_5473_2100),
        (0xab01_4545_1234_0011, 0xabba_baab_0000_0011),
    ];
    let bytes = table(1, 3, &rows);
    assert_eq!(parse(&bytes).unwrap().collect::<Vec<_>>(), rows);
    assert_eq!(parse(&table(1, 0, &[])).unwrap().count(), 0);
}

#[test]
fn rejects_invalid_headers_versions_and_lengths() {
    assert!(matches!(parse(&[0; 7]), Err(Error::TruncatedHeader)));
    assert!(matches!(
        parse(&table(2, 0, &[])),
        Err(Error::UnsupportedVersion(2))
    ));
    assert!(matches!(
        parse(&table(1, u32::MAX, &[])),
        Err(Error::LengthMismatch { .. })
    ));
    assert!(matches!(
        parse(&table(1, 0, &[(2, 3)])),
        Err(Error::LengthMismatch { .. })
    ));
    let mut partial = table(1, 1, &[(2, 3)]);
    partial.pop();
    assert!(matches!(parse(&partial), Err(Error::LengthMismatch { .. })));
}

proptest! {
    #[test]
    fn arbitrary_bytes_are_safe_to_parse(data in prop::collection::vec(any::<u8>(), 0..128)) {
        if let Ok(entries) = parse(&data) {
            prop_assert_eq!(8 + 16 * entries.count(), data.len());
        }
    }
}

#[test]
#[ignore = "requires the installed base game and EP9 packages"]
fn installed_maps_resolve_the_observed_object_keys() -> Result<(), Box<dyn std::error::Error>> {
    let root = std::env::var("OPENHOOD_GAME_DIR")?;
    let cases = [
        (
            "GameData/Shared/Packages/FullBuild0.package",
            0,
            0xe86d_b1cf_2da4_4fcc,
            0x0383,
        ),
        (
            "EP9/GameData/Shared/Packages/FullBuild_p18.package",
            0x8800_0000,
            0xa25e_1bb1_1b15_9b0e,
            0x0098_db49,
        ),
    ];
    for (path, group, hash, guid) in cases {
        let package = Package::open(std::path::Path::new(&root).join(path))?;
        let key = Tgi {
            type_id: TYPE_ID,
            group,
            instance: 0,
        };
        let entry = package
            .entries()
            .iter()
            .find(|entry| entry.tgi == key)
            .ok_or("missing installed NGMP table")?;
        let bytes = package.read(entry)?;
        assert!(parse(&bytes)?.any(|entry| entry == (hash, guid)));
    }
    Ok(())
}
