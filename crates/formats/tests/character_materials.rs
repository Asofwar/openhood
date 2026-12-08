use oh_dbpf::Tgi;
use oh_formats::{character_materials as material, types};
use proptest::prelude::*;

const IMAGE: Tgi = Tgi {
    type_id: types::DDS,
    group: 3,
    instance: 8,
};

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

proptest! {
    #[test]
    fn malformed_material_resources_do_not_panic(bytes in prop::collection::vec(any::<u8>(), 0..384)) {
        let _ = material::parse_recipe(&bytes);
        let _ = material::parse_tone(&bytes);
        let _ = material::parse_complate(&bytes);
        let pattern = material::Pattern { template: None, values: Default::default() };
        let _ = material::parse_pattern_paint(&bytes, &pattern);
    }
}
