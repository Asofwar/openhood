use oh_formats::{stbl, types};
use proptest::prelude::*;

fn table(entries: &[(u64, &str)]) -> Vec<u8> {
    let mut bytes = b"STBL\x02\0\0".to_vec();
    bytes.extend((entries.len() as u32).to_le_bytes());
    bytes.extend([0; 6]);
    for &(key, value) in entries {
        bytes.extend(key.to_le_bytes());
        bytes.extend((value.encode_utf16().count() as u32).to_le_bytes());
        bytes.extend(value.encode_utf16().flat_map(u16::to_le_bytes));
    }
    bytes
}

#[test]
fn reads_utf16_keys_and_keeps_the_first_duplicate() {
    let bytes = table(&[(0x1234_fedc_5678_abcd, "Строка 🧪"), (4, ""), (4, "later")]);
    let parsed = stbl::parse(&bytes).unwrap();
    assert_eq!(parsed.get(&0x1234_fedc_5678_abcd), Some("Строка 🧪"));
    assert_eq!(parsed.get(&4), Some(""));
    assert_eq!(parsed.len(), 2);
}

#[test]
fn rejects_cut_fields_bad_version_and_surrogates() {
    let bytes = table(&[(1, "a")]);
    for limit in 0..bytes.len() {
        assert!(stbl::parse(&bytes[..limit]).is_err());
    }
    let mut wrong_version = bytes.clone();
    wrong_version[4] = 3;
    assert!(matches!(
        stbl::parse(&wrong_version),
        Err(stbl::Error::Version(3))
    ));
    let mut malformed_string = bytes;
    malformed_string[29..31].copy_from_slice(&0xd800u16.to_le_bytes());
    assert!(matches!(
        stbl::parse(&malformed_string),
        Err(stbl::Error::Utf16 { key: 1 })
    ));
}

#[test]
fn identifies_known_types_and_locales() {
    assert_eq!(types::name(0x2205_57da), Some("STBL"));
    assert_eq!(types::name(0x015a_1849), Some("GEOM"));
    assert_eq!(types::name(0xffff_ffff), None);
    assert_eq!(stbl::locale_id("pt-BR"), Some(0x11));
    assert_eq!(stbl::locale_id("ru"), Some(0x12));
    assert_eq!(stbl::locale_id("zz"), None);
}

proptest! {
    #[test]
    fn arbitrary_stbl_inputs_do_not_panic(bytes in prop::collection::vec(any::<u8>(), 0..512)) {
        let _ = stbl::parse(&bytes);
        let mut framed = table(&[]);
        framed[7..11].copy_from_slice(&2u32.to_le_bytes());
        framed.extend(bytes);
        let _ = stbl::parse(&framed);
    }
}
