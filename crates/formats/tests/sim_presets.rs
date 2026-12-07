use oh_dbpf::Tgi;
use oh_formats::{sim_presets as presets, types};
use proptest::prelude::*;

const fn key(type_id: u32, instance: u64) -> Tgi {
    Tgi {
        type_id,
        group: 0x1234,
        instance,
    }
}

#[test]
fn reads_two_outfits_from_a_definition_without_exposing_appearance() {
    let outfits = [key(types::SIMO, 10), key(types::SIMO, 20)];
    for version in [3u16, 4] {
        let mut bytes = version.to_le_bytes().to_vec();
        bytes.extend(3u16.to_le_bytes());
        igt(&mut bytes, outfits[0]);
        igt(&mut bytes, key(types::TONE, 30));
        igt(&mut bytes, outfits[1]);
        bytes.extend([0; 6]);
        let definition = presets::parse_sime(&bytes).unwrap();
        assert_eq!(definition.version, version);
        assert_eq!(
            definition.dependencies,
            [outfits[0], key(types::TONE, 30), outfits[1]]
        );
    }
    assert!(matches!(
        presets::parse_sime(&99u16.to_le_bytes()),
        Err(presets::Error::Version { version: 99, .. })
    ));
}

#[test]
fn reads_current_outfit_and_checks_wide_material_indices() {
    let bytes = outfit(0);
    let parsed = presets::parse_simo(&bytes).unwrap();
    assert_eq!(parsed.version, 21);
    assert_eq!(parsed.parts[0].key, Some(key(types::CASP, 1)));
    assert_eq!(parsed.parts[0].category, Some(5));
    assert_eq!(
        parsed.parts[0].material_pairs,
        [[Some(key(types::TXTC, 2)), None]]
    );
    assert!(parsed.dependencies.contains(&key(types::TONE, 3)));
    assert!(matches!(
        presets::parse_simo(&outfit(3)),
        Err(presets::Error::KeyIndex { index: 3, .. })
    ));
    assert!(presets::parse_simo(&bytes[..bytes.len() - 1]).is_err());
}

#[test]
fn version_fifteen_has_xml_prefix_and_one_byte_indices() {
    let mut body = 1u32.to_le_bytes().to_vec();
    body.push(0);
    body.extend(4u32.to_le_bytes());
    body.extend("<p/>".encode_utf16().flat_map(u16::to_le_bytes));
    body.extend([0; 40]);
    body.push(255); // No skin tone.
    body.extend([0; 16]); // Tone slider and three color words.
    body.extend([1, 0]); // One CAS part using key zero.
    body.extend(5u32.to_le_bytes());
    body.extend([0, 0, 0]); // No material pairs, separator, no face parts.
    let mut bytes = 15u32.to_le_bytes().to_vec();
    bytes.extend((body.len() as u32).to_le_bytes());
    bytes.extend(body);
    bytes.push(1);
    igt(&mut bytes, key(types::CASP, 1));
    let parsed = presets::parse_simo(&bytes).unwrap();
    assert_eq!(parsed.parts[0].key, Some(key(types::CASP, 1)));
}

#[test]
fn reads_version_seven_inline_casp_and_tones() {
    let mut bytes = 7u32.to_le_bytes().to_vec();
    bytes.extend([0; 24]);
    igt(&mut bytes, key(types::TONE, 3));
    igt(&mut bytes, key(types::HAIR_TONE, 4));
    bytes.extend([0; 8]);
    bytes.push(1);
    tgi(&mut bytes, key(types::CASP, 1));
    bytes.push(1);
    tgi(&mut bytes, key(types::TXTC, 2));
    bytes.extend([0; 16]);
    bytes.extend(5u32.to_le_bytes());
    bytes.extend(0u16.to_le_bytes());
    let outfit = presets::parse_simo(&bytes).unwrap();
    assert_eq!(outfit.parts[0].key, Some(key(types::CASP, 1)));
    assert_eq!(outfit.parts[0].category, Some(5));
    assert_eq!(
        outfit.parts[0].material_pairs,
        [[Some(key(types::TXTC, 2)), None]]
    );
    assert!(outfit.dependencies.contains(&key(types::HAIR_TONE, 4)));
}

fn outfit(part: u16) -> Vec<u8> {
    let mut body = vec![0; 44]; // XML count and fixed prefix through applicability.
    body.extend(2u16.to_le_bytes());
    body.extend([0; 48]); // Tone slider, detail fields and null fur map.
    body.push(1);
    body.extend(part.to_le_bytes());
    body.extend(5u32.to_le_bytes());
    body.push(1);
    body.extend(1u16.to_le_bytes());
    body.extend(u16::MAX.to_le_bytes());
    body.extend([0; 2]); // Separator and face count.
    let mut bytes = 21u32.to_le_bytes().to_vec();
    bytes.extend((body.len() as u32).to_le_bytes());
    bytes.extend(body);
    bytes.extend(3u16.to_le_bytes());
    for key in [
        key(types::CASP, 1),
        key(types::TXTC, 2),
        key(types::TONE, 3),
    ] {
        igt(&mut bytes, key);
    }
    bytes
}

fn igt(bytes: &mut Vec<u8>, key: Tgi) {
    bytes.extend(key.instance.to_le_bytes());
    bytes.extend(key.group.to_le_bytes());
    bytes.extend(key.type_id.to_le_bytes());
}

fn tgi(bytes: &mut Vec<u8>, key: Tgi) {
    bytes.extend(key.type_id.to_le_bytes());
    bytes.extend(key.group.to_le_bytes());
    bytes.extend(key.instance.to_le_bytes());
}

proptest! {
    #[test]
    fn malformed_presets_do_not_panic(bytes in prop::collection::vec(any::<u8>(), 0..512)) {
        let _ = presets::parse_sime(&bytes);
        let _ = presets::parse_simo(&bytes);
    }
}
