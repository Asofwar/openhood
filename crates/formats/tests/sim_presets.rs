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
fn sime_selects_outfits_by_category_and_preserves_key_table_slots() {
    let casual = key(types::SIMO, 17);
    let formal = key(types::SIMO, 18);
    let bytes = definition_with_categories(casual, formal, 2);
    let categories = presets::parse_sime_outfits(&bytes).unwrap();
    assert_eq!(categories[0].category, 4);
    assert_eq!(categories[0].outfits, [formal]);
    assert_eq!(categories[1].category, presets::EVERYDAY_OUTFIT);
    assert_eq!(categories[1].outfits, [casual, formal]);
    for index in [1, 5, u32::MAX] {
        assert!(
            presets::parse_sime_outfits(&definition_with_categories(casual, formal, index))
                .is_err()
        );
    }
    for size in 0..bytes.len() {
        assert!(
            presets::parse_sime_outfits(&bytes[..size]).is_err(),
            "truncation at {size}"
        );
    }
}

fn definition_with_categories(casual: Tgi, formal: Tgi, casual_index: u32) -> Vec<u8> {
    let outfit_entry = |category: u32, slots: &[u32]| {
        let mut indices = (slots.len() as u32).to_le_bytes().to_vec();
        indices.extend(slots.iter().flat_map(|slot| slot.to_le_bytes()));
        property_stream(&[
            (0x50ae_d9e7, &category.to_le_bytes()),
            (0xb013_af73, &indices),
        ])
    };
    let categories = property_stream(&[
        (0x899c_9a6d, &2u32.to_le_bytes()),
        (0xfff7_5a95, &outfit_entry(4, &[0])),
        (0xfff7_5a94, &outfit_entry(2, &[casual_index, 0])),
    ]);
    let stream = property_stream(&[(0xa7a4_9cef, &categories)]);
    let mut bytes = vec![4, 0, 3, 0];
    igt(&mut bytes, formal);
    igt(&mut bytes, key(types::TONE, 30));
    igt(&mut bytes, casual);
    bytes.extend([0, 0]);
    bytes.extend((stream.len() as u32).to_le_bytes());
    bytes.extend(stream);
    bytes
}

fn property_stream(properties: &[(u32, &[u8])]) -> Vec<u8> {
    let mut stream = vec![2, 0, 0, 0, 0, 0];
    let mut table = (properties.len() as u16).to_le_bytes().to_vec();
    for (key, value) in properties {
        table.extend(key.to_le_bytes());
        table.extend((stream.len() as u32).to_le_bytes());
        stream.extend_from_slice(value);
    }
    let offset = stream.len() as u32;
    stream[2..6].copy_from_slice(&offset.to_le_bytes());
    stream.extend(table);
    stream
}

fn check_morph_copy(source: &[u8]) {
    let before = presets::parse_simo(source).unwrap();
    let weights = [0.625, -1.25, 1.5, -0.0];
    let changed = presets::copy_simo_with_morph_weights(source, weights).unwrap();
    assert_eq!(changed.len(), source.len());
    let after = presets::parse_simo(&changed).unwrap();
    assert_eq!(after.appearance.body_weights, Some([0.625, -1.25, 1.5]));
    assert_eq!(
        after.appearance.morph_d.map(f32::to_bits),
        (before.version >= 10).then_some((-0.0_f32).to_bits())
    );
    let [a, b, c] = before.appearance.body_weights.unwrap();
    let old = [a, b, c, before.appearance.morph_d.unwrap_or_default()];
    assert_eq!(
        presets::copy_simo_with_morph_weights(&changed, old).unwrap(),
        source
    );
    assert!(presets::copy_simo_with_morph_weights(&source[..source.len() - 1], weights).is_err());
    let mut edits = presets::OutfitEdits::default();
    let units = "α🌿".encode_utf16().collect::<Vec<_>>();
    edits.presets.insert(0, units.clone().into());
    let snapshot = edits.snapshot(source).unwrap();
    let edited = presets::parse_simo(&snapshot).unwrap();
    assert_eq!(
        edited.xml_preset(0).unwrap().xml_utf16le,
        units
            .into_iter()
            .flat_map(u16::to_le_bytes)
            .collect::<Vec<_>>()
    );
    assert_eq!(edited.parts[0].key, before.parts[0].key);
    assert_eq!(edited.dependencies, before.dependencies);
    assert_eq!(edited.face_blends.len(), before.face_blends.len());
    assert_eq!(edited.binary_presets.len(), before.binary_presets.len());
}

#[test]
fn reads_current_outfit_and_checks_wide_material_indices() {
    let bytes = outfit(0);
    check_morph_copy(&bytes);
    let parsed = presets::parse_simo(&bytes).unwrap();
    assert_eq!(parsed.version, 21);
    assert_eq!(parsed.parts[0].key, Some(key(types::CASP, 1)));
    assert_eq!(parsed.parts[0].category, Some(5));
    assert_eq!(
        parsed.parts[0].material_pairs,
        [[Some(key(types::TXTC, 2)), None]]
    );
    assert!(parsed.dependencies.contains(&key(types::TONE, 3)));
    assert_eq!(parsed.appearance.skin_tone, Some(key(types::TONE, 3)));
    assert_eq!(parsed.appearance.skin_tone_position, Some(0.625));
    assert_eq!(parsed.appearance.body_weights, Some([0.25, 0.5, 0.]));
    assert_eq!(parsed.appearance.age, 0x20);
    assert_eq!(parsed.appearance.gender, 0x02);
    assert_eq!(parsed.appearance.species, Some(1));
    assert_eq!(
        parsed.appearance.hair_colors,
        Some([0xff00_0011, 0xff00_0022, 0xff00_0033])
    );
    assert_eq!(parsed.appearance.muscle, Some(0.375));
    assert_eq!(parsed.appearance.breast, Some(0.75));
    assert_eq!(parsed.face_blends[0].key, Some(key(types::FACE, 4)));
    assert_eq!(parsed.face_blends[0].weight, -0.25);
    assert_eq!(parsed.xml[0].marker, 0);
    assert_eq!(parsed.binary_presets.len(), 1);
    assert_eq!(parsed.binary_presets[0].marker, 1);
    assert_eq!(
        parsed.binary_presets[0].data,
        [4, 0, 0, 0, 0xAA, 0xBB, 0xCC, 0xDD]
    );
    assert!(parsed.binary_presets[0].key_records.is_empty());
    assert_eq!(
        parsed.xml[0].xml_utf16le,
        "<p/>"
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect::<Vec<_>>()
    );
    assert!(matches!(
        presets::parse_simo(&outfit(4)),
        Err(presets::Error::KeyIndex { index: 4, .. })
    ));
    assert!(presets::parse_simo(&bytes[..bytes.len() - 1]).is_err());
}

#[test]
fn mixed_prefix_preserves_slot_indices_for_both_material_forms() {
    let mut parsed = presets::parse_simo(&outfit(0)).unwrap();
    assert_eq!(parsed.xml_preset(0).unwrap().part_index, 0);
    assert!(parsed.xml_preset(1).is_none());
    assert!(parsed.compiled_preset_xml(0).unwrap().is_none());
    assert!(parsed.compiled_preset_xml(usize::MAX).unwrap().is_none());
    assert_eq!(parsed.binary_presets[0].part_index, 1);
    assert!(parsed.compiled_preset_xml(1).is_err());
    let mut data = 4u32.to_le_bytes().to_vec();
    parsed.binary_presets[0].data.clone_from(&data);
    assert!(parsed.compiled_preset_xml(1).unwrap().is_none());
    data.extend([0, 0x19, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
    parsed.binary_presets[0].data = data;
    parsed.binary_presets[0].key_records.push([0; 16]);
    let xml = parsed.compiled_preset_xml(1).unwrap().unwrap();
    assert!(String::from_utf16(&xml).unwrap().contains(&format!(
        r#"<complate name="Face" reskey="key:{}"/>"#,
        key(types::CASP, 1)
    )));
}

#[test]
fn compiled_materials_require_unambiguous_slot_order_and_keys() {
    let mut parsed = presets::parse_simo(&outfit(0)).unwrap();
    assert!(
        parsed.material(0).is_none(),
        "two presets cannot represent one part"
    );
    assert_eq!(parsed.preset_keys[0], Some(key(types::CASP, 1)));
    parsed.xml.clear();
    parsed.binary_presets[0].data = 4u32.to_le_bytes().to_vec();
    assert!(parsed.material(0).unwrap().unwrap().is_none());
    assert!(parsed.material(1).is_none());
    parsed.binary_presets[0].key_records.push([0; 16]);
    assert!(parsed.material(0).unwrap().is_err());
}

#[test]
fn compiled_presets_need_their_form_marker() {
    let mut bytes = outfit(0);
    assert_eq!(bytes[26], 0x42);
    bytes[26] = 0x41;
    assert!(matches!(
        presets::parse_simo(&bytes),
        Err(presets::Error::Invalid("SIMO binary preset marker"))
    ));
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
fn early_indexed_outfits_keep_tones_morphs_and_preset_positions() {
    let tone = key(types::TONE, 3);
    let hair = key(types::HAIR_TONE, 4);
    let part = key(types::CASP, 5);
    let face = key(types::FACE, 6);
    for version in 8..=15u32 {
        let mut body = Vec::new();
        if version >= 9 {
            body.extend(1u32.to_le_bytes());
            if version >= 15 {
                body.push(0);
            }
            body.extend(4u32.to_le_bytes());
            body.extend("<p/>".encode_utf16().flat_map(u16::to_le_bytes));
        }
        if version >= 14 {
            body.extend(0x0001_0000_0000_0008_u64.to_le_bytes());
        }
        for weight in [0.1f32, 0.2, 0.3] {
            body.extend(weight.to_le_bytes());
        }
        if version >= 10 {
            body.extend(0.4f32.to_le_bytes());
        }
        for word in [0x20u32, 0x1000, 0x100] {
            body.extend(word.to_le_bytes());
        }
        if version >= 13 {
            body.extend(2u32.to_le_bytes());
        }
        body.push(0);
        if version <= 10 {
            body.push(1);
        }
        body.extend(0.625f32.to_le_bytes());
        if version <= 10 {
            body.extend(0.75f32.to_le_bytes());
        }
        let colors = [0xff80_0040u32, 0xffff_0040, 0xff00_0040];
        if version >= 12 {
            body.extend(colors.into_iter().flat_map(u32::to_le_bytes));
        }
        body.extend([1, 2]);
        if version >= 13 {
            body.extend(5u32.to_le_bytes());
        }
        body.push(0);
        if version == 8 {
            body.extend(4u32.to_le_bytes());
            body.extend("<p/>".encode_utf16().flat_map(u16::to_le_bytes));
        }
        body.extend([0, 1, 3]);
        body.extend(7u32.to_le_bytes());
        body.extend((-0.5f32).to_le_bytes());
        let mut bytes = version.to_le_bytes().to_vec();
        bytes.extend((body.len() as u32).to_le_bytes());
        bytes.extend(body);
        bytes.push(4);
        for k in [tone, hair, part, face] {
            igt(&mut bytes, k);
        }
        let outfit =
            presets::parse_simo(&bytes).unwrap_or_else(|e| panic!("version {version}: {e}"));
        check_morph_copy(&bytes);
        let a = &outfit.appearance;
        assert_eq!(a.body_weights, Some([0.1, 0.2, 0.3]));
        assert_eq!(a.morph_d, (version >= 10).then_some(0.4));
        assert_eq!(a.age_gender_species(), 0x1120);
        assert_eq!(a.skin_tone, Some(tone));
        assert_eq!(a.hair_tone, (version <= 10).then_some(hair));
        assert_eq!(a.skin_tone_position, Some(0.625));
        assert_eq!(a.hair_colors, (version >= 12).then_some(colors));
        assert_eq!(outfit.parts[0].category, (version >= 13).then_some(5));
        assert_eq!(outfit.parts[0].key, Some(part));
        assert_eq!(outfit.face_blends[0].key, Some(face));
        assert_eq!(outfit.face_blends[0].weight, -0.5);
        assert_eq!(outfit.xml_preset(0).unwrap().xml_utf16le, b"<\0p\0/\0>\0");
        assert_eq!(
            outfit.uniform_components,
            if version >= 14 {
                0x1000_0000_0000_0008
            } else {
                u64::MAX
            }
        );
    }
}

#[test]
fn reads_version_seven_inline_casp_and_tones() {
    let mut bytes = 7u32.to_le_bytes().to_vec();
    bytes.extend([0.5f32, 0.875, 0.25].into_iter().flat_map(f32::to_le_bytes));
    bytes.extend(0x20u32.to_le_bytes());
    bytes.extend(0x1000u32.to_le_bytes());
    bytes.extend(0x10000u32.to_le_bytes());
    igt(&mut bytes, key(types::TONE, 3));
    igt(&mut bytes, key(types::HAIR_TONE, 4));
    bytes.extend(0.625f32.to_le_bytes());
    bytes.extend(0.125f32.to_le_bytes());
    bytes.push(1);
    tgi(&mut bytes, key(types::CASP, 1));
    bytes.push(1);
    tgi(&mut bytes, key(types::TXTC, 2));
    bytes.extend([0; 16]);
    bytes.extend(4u32.to_le_bytes());
    bytes.extend("<p/>".encode_utf16().flat_map(u16::to_le_bytes));
    bytes.extend(0u16.to_le_bytes());
    let outfit = presets::parse_simo(&bytes).unwrap();
    assert_eq!(outfit.parts[0].key, Some(key(types::CASP, 1)));
    assert_eq!(outfit.parts[0].category, None);
    assert_eq!(outfit.xml_preset(0).unwrap().xml_utf16le, b"<\0p\0/\0>\0");
    assert_eq!(
        outfit.parts[0].material_pairs,
        [[Some(key(types::TXTC, 2)), None]]
    );
    assert!(outfit.dependencies.contains(&key(types::HAIR_TONE, 4)));
    assert_eq!(outfit.appearance.skin_tone, Some(key(types::TONE, 3)));
    assert_eq!(outfit.appearance.hair_tone, Some(key(types::HAIR_TONE, 4)));
    assert_eq!(outfit.appearance.skin_tone_position, Some(0.625));
    assert_eq!(outfit.appearance.body_weights, Some([0.5, 0.875, 0.25]));
    assert_eq!(outfit.appearance.age, 0x20);
    assert_eq!(outfit.appearance.gender, 0x1000);
    assert_eq!(outfit.appearance.species, Some(0x10000));
    assert_eq!(outfit.appearance.age_gender_species(), 0x1120);
    check_morph_copy(&bytes);
    bytes[24..28].fill(0);
    let explicit_zero = presets::parse_simo(&bytes).unwrap().appearance;
    assert_eq!(explicit_zero.species, Some(0));
    assert_eq!(explicit_zero.age_gender_species(), 0x1020);
    bytes[16..20].copy_from_slice(&0x80a0u32.to_le_bytes());
    bytes[24..28].copy_from_slice(&0x2000_4200u32.to_le_bytes());
    let animal = presets::parse_simo(&bytes).unwrap().appearance;
    assert_eq!(animal.age_gender_species(), 0x5220);
}

fn outfit(part: u16) -> Vec<u8> {
    let mut body = 2u32.to_le_bytes().to_vec();
    body.push(0);
    body.extend(4u32.to_le_bytes());
    body.extend("<p/>".encode_utf16().flat_map(u16::to_le_bytes));
    // A compiled preset: marker, form, block size, block and no keys.
    body.push(1);
    body.extend(0x42u16.to_le_bytes());
    body.extend(8u32.to_le_bytes());
    body.extend([4, 0, 0, 0, 0xAA, 0xBB, 0xCC, 0xDD]);
    body.extend(0u32.to_le_bytes());
    body.extend([0; 8]); // Two prefix words before the body shape.
    for weight in [0.25f32, 0.5, 0.] {
        body.extend(weight.to_le_bytes());
    }
    for word in [0u32, 0x20, 2, 1, 0] {
        body.extend(word.to_le_bytes());
    }
    body.extend(2u16.to_le_bytes());
    body.extend(0.625f32.to_le_bytes());
    body.extend(0.375f32.to_le_bytes());
    body.extend(0.75f32.to_le_bytes());
    for color in [0xff00_0011u32, 0xff00_0022, 0xff00_0033] {
        body.extend(color.to_le_bytes());
    }
    body.extend([0; 24]); // Curl fields and null fur map.
    body.push(1);
    body.extend(part.to_le_bytes());
    body.extend(5u32.to_le_bytes());
    body.push(1);
    body.extend(1u16.to_le_bytes());
    body.extend(u16::MAX.to_le_bytes());
    body.extend([0, 1]); // Separator and one face blend.
    body.extend(3u16.to_le_bytes());
    body.extend((-0.25f32).to_le_bytes());
    let mut bytes = 21u32.to_le_bytes().to_vec();
    bytes.extend((body.len() as u32).to_le_bytes());
    bytes.extend(body);
    bytes.extend(4u16.to_le_bytes());
    for key in [
        key(types::CASP, 1),
        key(types::TXTC, 2),
        key(types::TONE, 3),
        key(types::FACE, 4),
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

fn builder_part(key: Tgi, preset: Vec<u16>) -> presets::BuilderPart {
    let null = Tgi {
        type_id: 0,
        group: 0,
        instance: 0,
    };
    presets::BuilderPart {
        key,
        category: 3,
        preset,
        materials: [[null; 2]; 5],
    }
}

fn cached<'a>(
    parts: &'a [presets::BuilderPart],
    face_blends: &'a [(Tgi, f32)],
) -> presets::BuilderOutfit<'a> {
    presets::BuilderOutfit {
        uniform_components: 0x10ab_1234_5678_9def,
        age_gender_species: 0x1180_2410,
        skin_tone: key(types::TONE, 40),
        skin_tone_index: 0.25,
        morph_weights: [0.5, 0.75, 0.0, 0.125],
        secondary_normal_map_weights: [0.125, 0.625],
        hair_colors: [0xff80_1000, 0xff04_0506, 0xff08_090a],
        num_curls: 4.5,
        curl_pixel_radius: 1.125,
        fur_map: key(types::DDS, 30),
        parts,
        face_blends,
    }
}

#[test]
fn builder_outfit_roundtrips_the_wide_directory_and_empty_xml_slots() {
    let part = key(types::CASP, 11);
    let xml: Vec<_> = "<preset value='Ω🌱'/>".encode_utf16().collect();
    let parts = [
        builder_part(part, xml.clone()),
        builder_part(part, Vec::new()),
    ];
    let blends = [(key(types::FACE, 5), 0.0), (key(types::PET_BLEND, 7), -0.5)];
    let source = cached(&parts, &blends);
    let bytes = source.encode().unwrap();
    let parsed = presets::parse_simo(&bytes).unwrap();
    assert_eq!(parsed.version, 21);
    assert_eq!(parsed.uniform_components, source.uniform_components);
    assert_eq!(parsed.appearance.age_gender_species(), 0x2410);
    assert_eq!(parsed.appearance.skin_tone, Some(source.skin_tone));
    assert_eq!(
        parsed.appearance.skin_tone_position,
        Some(source.skin_tone_index)
    );
    assert_eq!(parsed.appearance.body_weights, Some([0.5, 0.75, 0.0]));
    assert_eq!(parsed.appearance.morph_d, Some(0.125));
    assert_eq!(parsed.appearance.muscle, Some(0.125));
    assert_eq!(parsed.appearance.breast, Some(0.625));
    assert_eq!(parsed.appearance.hair_colors, Some(source.hair_colors));
    assert_eq!(parsed.appearance.num_curls, Some(4.5));
    assert_eq!(parsed.appearance.curl_pixel_radius, Some(1.125));
    assert_eq!(parsed.appearance.fur_map, Some(source.fur_map));
    assert_eq!(parsed.xml.len(), 2);
    assert_eq!(
        parsed.xml[0].xml_utf16le,
        xml.iter().flat_map(|x| x.to_le_bytes()).collect::<Vec<_>>()
    );
    assert!(parsed.xml[1].xml_utf16le.is_empty());
    assert_eq!(parsed.parts.len(), 2);
    for slot in &parsed.parts {
        assert_eq!(slot.key, Some(part));
        assert_eq!(slot.category, Some(3));
        assert_eq!(slot.material_pairs, [[None, None]; 5]);
    }
    assert_eq!(parsed.face_blends.len(), 1);
    assert_eq!(parsed.face_blends[0].key, Some(blends[1].0));
    assert_eq!(parsed.face_blends[0].weight, -0.5);
    let mut directory = 4u16.to_le_bytes().to_vec();
    igt(&mut directory, source.skin_tone);
    igt(&mut directory, part);
    directory.extend([0; 16]);
    igt(&mut directory, blends[1].0);
    assert!(bytes.ends_with(&directory));
}

#[test]
fn builder_outfit_keeps_both_channels_and_distinct_groups_in_atlas_order() {
    let mut slot = builder_part(key(types::CASP, 8), Vec::new());
    let main = key(types::TXTC, 7);
    let specular = Tgi {
        group: main.group + 1,
        ..main
    };
    let overlay = key(types::TXTF, 7);
    slot.materials[1] = [main, specular];
    slot.materials[2][0] = overlay;
    slot.materials[4][1] = main;
    let bytes = cached(&[slot], &[]).encode().unwrap();
    let parsed = presets::parse_simo(&bytes).unwrap();
    assert_eq!(
        parsed.parts[0].material_pairs,
        [
            [None, None],
            [Some(main), Some(specular)],
            [Some(overlay), None],
            [None, None],
            [None, Some(main)]
        ]
    );
    let table = 8 + u32::from_le_bytes(bytes[4..8].try_into().unwrap()) as usize;
    assert_eq!(&bytes[table..table + 2], &6u16.to_le_bytes());
}

#[test]
fn builder_outfit_checks_counts_and_uses_indices_beyond_one_byte() {
    let mut parts = (0..255)
        .map(|i| builder_part(key(types::CASP, i), Vec::new()))
        .collect::<Vec<_>>();
    let mut blends = (0..255)
        .map(|i| (key(types::FACE, i), 0.25))
        .collect::<Vec<_>>();
    let bytes = cached(&parts, &blends).encode().unwrap();
    let value = presets::parse_simo(&bytes).unwrap();
    assert_eq!(value.parts[254].key, Some(parts[254].key));
    assert_eq!(value.face_blends[254].key, Some(blends[254].0));
    parts.push(builder_part(parts[0].key, Vec::new()));
    blends.push(blends[0]);
    assert!(cached(&parts, &[]).encode().is_err());
    assert!(cached(&[], &blends).encode().is_err());
    let mut invalid = cached(&[], &[]);
    invalid.curl_pixel_radius = f32::NAN;
    assert!(invalid.encode().is_err());
}

proptest! {
    #[test]
    fn malformed_presets_do_not_panic(bytes in prop::collection::vec(any::<u8>(), 0..512)) {
        let _ = presets::parse_sime(&bytes);
        let _ = presets::parse_sime_outfits(&bytes);
        let _ = presets::parse_simo(&bytes);
    }
}
