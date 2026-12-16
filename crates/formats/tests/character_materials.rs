use oh_dbpf::Tgi;
use oh_formats::{character_materials as material, types};
use proptest::prelude::*;

const IMAGE: Tgi = Tgi {
    type_id: types::DDS,
    group: 3,
    instance: 8,
};

#[test]
fn old_recipe_references_follow_versioned_header_and_names() {
    for version in 1u32..=5 {
        let mut bytes = version.to_le_bytes().to_vec();
        if version >= 3 {
            words(&mut bytes, &[1]);
        }
        if version >= 4 {
            words(&mut bytes, &[8]);
        }
        if version >= 5 {
            bytes.push(1);
        }
        words(&mut bytes, &[1, 11]);
        bytes.push(1); // absent property, immediately followed by the next id
        words(&mut bytes, &[14]);
        bytes.extend([0, 12]);
        bytes.extend(IMAGE.instance.to_le_bytes());
        words(&mut bytes, &[IMAGE.group, IMAGE.type_id, 0]);
        if matches!(version, 2 | 3) {
            bytes.extend([2, 0, b'a', b'b']);
            bytes.extend(23u64.to_le_bytes());
            bytes.extend([0, 0]);
            bytes.extend(0u64.to_le_bytes());
        }
        let recipe = material::parse_recipe(&bytes).unwrap();
        assert_eq!(recipe.version, version);
        assert_eq!(recipe.pattern_size, u32::from(version >= 3));
        assert_eq!(recipe.part_type, if version >= 4 { 8 } else { 0 });
        assert_eq!(recipe.steps[0].references.len(), 1);
        assert_eq!(recipe.steps[0].references[0].key, Some(IMAGE));
        assert!(material::parse_recipe(&bytes[..bytes.len() - 1]).is_err());
    }
}

#[test]
fn compositor_bounds_and_nonportable_steps() {
    let mut bytes = vec![];
    words(&mut bytes, &[1, 64]);
    bytes.resize(8 + 64 * 4, 0);
    assert_eq!(material::parse_recipe(&bytes).unwrap().steps.len(), 64);
    bytes[4] += 1;
    bytes.extend([0; 4]);
    assert!(material::parse_recipe(&bytes).is_err());

    let mut bytes = vec![];
    words(&mut bytes, &[8, 20]);
    bytes.extend([1, 0xff]);
    words(&mut bytes, &[0, 1, 4]);
    bytes.push(0);
    words(&mut bytes, &[0]);
    bytes.extend([0, 0]);
    let recipe = material::parse_recipe(&bytes).unwrap();
    assert!(recipe.embedded.is_empty());
    bytes[27] = 1;
    assert!(material::parse_recipe(&bytes).is_err());
}

#[test]
fn texture_steps_keep_unknown_ids_and_resolve_images() {
    let mut bytes = vec![];
    words(&mut bytes, &[8, 0]);
    bytes.push(0);
    words(&mut bytes, &[1, 2]);
    bytes.push(0);
    words(&mut bytes, &[2]);
    bytes.push(0);
    for operation in [0xa15200b1, 0xdeadbeef] {
        words(&mut bytes, &[0x687720a6]);
        bytes.extend([0, 7]);
        words(&mut bytes, &[operation, 0xf6cc8471]);
        bytes.extend([0, 12, 0]);
        words(&mut bytes, &[0]);
    }
    let offset = bytes.len() as u32 - 8;
    bytes[4..8].copy_from_slice(&offset.to_le_bytes());
    bytes.push(1);
    bytes.extend(IMAGE.instance.to_le_bytes());
    words(&mut bytes, &[IMAGE.group, IMAGE.type_id]);
    let recipe = material::parse_recipe(&bytes).unwrap();
    assert_eq!(recipe.steps[0].id, Some(0xa15200b1));
    assert_eq!(recipe.steps[1].id, Some(0xdeadbeef));
    assert_eq!(recipe.steps[1].references[0].key, Some(IMAGE));
    assert_eq!(recipe.steps[1].references[0].property, 0xf6cc8471);
    for end in 0..bytes.len() {
        assert!(material::parse_recipe(&bytes[..end]).is_err());
    }
}

#[test]
fn tone_preserves_ramp_and_texture_slots() {
    let mut body = Vec::new();
    words(
        &mut body,
        &[0, 0, u32::MAX, 1, 0x1030, 1, 0, 0, 0, 0, u32::MAX, 0, 0],
    );
    body.push(1);
    let mut bytes = Vec::new();
    words(&mut bytes, &[6, body.len() as u32 + 4, 20]);
    bytes.extend(body);
    words(&mut bytes, &[1, IMAGE.type_id, IMAGE.group]);
    bytes.extend(IMAGE.instance.to_le_bytes());
    let tone = material::parse_tone(&bytes).unwrap();
    assert_eq!(tone.ramp, Some(IMAGE));
    assert_eq!(tone.subsurface_ramp, None);
    assert_eq!(tone.maps[0].applicability, 0x1030);
    assert_eq!(tone.maps[0].keys[4], None);
    assert_eq!(tone.maps[0].keys[6], Some(IMAGE));
}

#[test]
fn tone_colors_cover_inline_and_table_versions() {
    for version in 2u32..=6 {
        let mut body = Vec::new();
        words(&mut body, &[2, 0x1120, 7, 8, 9]);
        body.push(0);
        words(&mut body, &[0x1120, 10, 11, 12]);
        body.push(3);
        let key = |data: &mut Vec<u8>| {
            if version == 2 {
                data.extend(IMAGE.instance.to_le_bytes());
                words(data, &[IMAGE.group, IMAGE.type_id]);
            } else {
                words(data, &[0]);
            }
        };
        key(&mut body);
        key(&mut body);
        words(&mut body, &[1, 0x1120, 4]);
        let count = (version as usize + 1).max(4);
        for _ in 0..count {
            key(&mut body);
        }
        body.push(1);
        let mut bytes = version.to_le_bytes().to_vec();
        if version >= 3 {
            words(&mut bytes, &[body.len() as u32 + 4, 20]);
        }
        bytes.extend(body);
        if version >= 3 {
            words(&mut bytes, &[1, IMAGE.type_id, IMAGE.group]);
            bytes.extend(IMAGE.instance.to_le_bytes());
        }
        let tone = material::parse_tone(&bytes).unwrap();
        assert!(tone.dominant);
        assert_eq!(tone.ramp, Some(IMAGE));
        assert_eq!(tone.colors[0].shader, [7, 8, 9]);
        assert!(!tone.colors[0].genetic);
        assert_eq!(tone.colors[1].applicability, 0x1120);
        assert!(tone.colors[1].genetic);
        assert_eq!(tone.maps[0].keys.iter().flatten().count(), count);
        assert!(material::parse_tone(&bytes[..bytes.len() - 1]).is_err());
    }
}

#[test]
fn skin_region_selects_species_and_most_specific_age_gender_mask() {
    use material::{SkinRegion, Tone, ToneMaps};

    let entry = |region: SkinRegion, applicability| ToneMaps {
        applicability,
        region: region as u32,
        keys: [None; 7],
    };
    let tone = Tone {
        version: 6,
        ramp: None,
        subsurface_ramp: None,
        colors: Vec::new(),
        maps: vec![
            entry(SkinRegion::Body, 0x13078),
            entry(SkinRegion::Body, 0x11020),
            entry(SkinRegion::Face, 0x11020),
            entry(SkinRegion::Body, 0x0327f),
        ],
        dominant: false,
    };
    assert_eq!(
        tone.maps_for(SkinRegion::Body, 0x20, 0x1000, 0x10000)
            .unwrap()
            .applicability,
        0x11020
    );
    assert_eq!(
        tone.maps_for(SkinRegion::Body, 0x20, 0x2000, 0x10000)
            .unwrap()
            .applicability,
        0x13078
    );
    assert_eq!(
        tone.maps_for(SkinRegion::Body, 0x20, 0x1000, 0x200)
            .unwrap()
            .applicability,
        0x0327f
    );
    assert!(tone
        .maps_for(SkinRegion::Face, 0x20, 0x2000, 0x10000)
        .is_none());
}

#[test]
fn embedded_recipe_reads_references_from_its_parent_table() {
    let mut child = Vec::new();
    words(&mut child, &[8, 0]);
    child.push(0);
    words(&mut child, &[0, 0]);
    child.push(0);
    words(&mut child, &[1]);
    child.push(0);
    words(&mut child, &[0xf6cc8471]);
    child.extend([0, 12, 0]);
    words(&mut child, &[0]);
    let offset = child.len() as u32 - 8;
    child[4..8].copy_from_slice(&offset.to_le_bytes());
    child.push(0);
    let mut body = vec![1, 0];
    words(&mut body, &[child.len() as u32 + 3]);
    body.extend(child);
    body.extend([0; 3]);
    words(&mut body, &[0, 0]);
    body.push(0);
    words(&mut body, &[0]);
    body.push(0);
    let mut outer = Vec::new();
    words(&mut outer, &[8, body.len() as u32]);
    outer.extend(body);
    outer.push(1);
    outer.extend(IMAGE.instance.to_le_bytes());
    words(&mut outer, &[IMAGE.group, IMAGE.type_id]);
    let root = material::parse_recipe(&outer).unwrap();
    assert_eq!(
        root.embedded[0].recipe.steps[0].references[0].key,
        Some(IMAGE)
    );
}

fn words(bytes: &mut Vec<u8>, values: &[u32]) {
    bytes.extend(values.iter().copied().flat_map(u32::to_le_bytes));
}

#[test]
fn comp_keeps_nested_destinations_and_attributes_in_document_order() {
    let bytes = br#"<?xml version="1.0"?>
    <complate name="Stone &amp; Wool">
      <GUID>a&amp;b&#x21;<![CDATA[<c>]]></GUID>
      <variables>
        <param type="color" name="Tint" default="0,0,0,1"/>
        <param type="bool" name="Paint" default="false"/>
      </variables>
      <texturePart part="front">
        <destination textureName="color">
          <!-- Do not turn text or comments into steps. -->
          spare text
          <step type="fill" enabled="($Paint)" color="($Tint)"/>
          <step type="fill" Mask="one" mask="two"/>
        </destination>
        <destination textureName="height"/>
      </texturePart>
      <texturePart part="back"/>
    </complate>"#;
    let root = material::parse_comp(bytes).unwrap();
    assert_eq!(root.tag, "complate");
    assert_eq!(root.attr("name"), Some("Stone & Wool"));
    assert_eq!(root.attr("Name"), None);
    assert_eq!(root.children[0].text, "a&b!<c>");
    let parts: Vec<_> = root.named("texturePart").collect();
    assert_eq!(parts.len(), 2);
    assert_eq!(parts[0].attr("part"), Some("front"));
    assert_eq!(parts[1].attr("part"), Some("back"));
    let destinations: Vec<_> = parts[0].named("destination").collect();
    assert_eq!(destinations.len(), 2);
    assert_eq!(destinations[0].text.trim(), "spare text");
    assert!(destinations[1].children.is_empty());
    let steps: Vec<_> = destinations[0].named("step").collect();
    assert_eq!(steps.len(), 2);
    assert_eq!(
        steps[0].attributes,
        [
            ("type".to_owned(), "fill".to_owned()),
            ("enabled".to_owned(), "($Paint)".to_owned()),
            ("color".to_owned(), "($Tint)".to_owned()),
        ]
    );
    assert_eq!(steps[1].attr("Mask"), Some("one"));
    assert_eq!(steps[1].attr("mask"), Some("two"));
}

#[test]
fn comp_accepts_a_template_without_variables_and_rejects_malformed_documents() {
    assert!(material::parse_comp(b"\xef\xbb\xbf<complate><texturePart/></complate>").is_ok());
    for xml in [
        "".as_bytes(),
        b"<complate>",
        b"<complate><value></complate>",
        b"<complate/><complate/>",
        b"text<complate/>",
        b"<complate/>tail",
        b"<complate a='1' a='2'/>",
        b"<complate name='&unknown;'/>",
        b"<complate>&unknown;</complate>",
        b"<complate>\xff</complate>",
        b"<!DOCTYPE h><complate/>",
    ] {
        assert!(material::parse_comp(xml).is_err(), "{xml:?}");
    }
    let nested = |depth| {
        format!(
            "<complate>{}{}</complate>",
            "<x>".repeat(depth),
            "</x>".repeat(depth)
        )
    };
    assert!(material::parse_comp(nested(31).as_bytes()).is_ok());
    assert!(material::parse_comp(nested(32).as_bytes()).is_err());
}

#[test]
fn ordered_preset_keeps_repeated_pattern_inputs_even_without_resource_keys() {
    let xml = br#"<preset><complate name="Textile">
        <pattern variable="slot" name="blue"/>
        <pattern variable="slot" name="yellow"/>
    </complate></preset>"#;
    let preset = material::parse_comp(xml).unwrap();
    assert_eq!(preset.tag, "preset");
    let names: Vec<_> = preset.children[0]
        .named("pattern")
        .map(|p| p.attr("name"))
        .collect();
    assert_eq!(names, [Some("blue"), Some("yellow")]);
}

proptest! {
    #[test]
    fn malformed_material_resources_do_not_panic(bytes in prop::collection::vec(any::<u8>(), 0..384)) {
        let _ = material::parse_recipe(&bytes);
        let _ = material::parse_tone(&bytes);
        let _ = material::parse_complate(&bytes);
        let _ = material::parse_comp(&bytes);
        let pattern = material::Pattern { template: None, values: Default::default() };
        let _ = material::parse_pattern_paint(&bytes, &pattern);
    }
}
