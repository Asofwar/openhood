use oh_dbpf::Tgi;
use oh_formats::{objd, types};
use proptest::prelude::*;

const OBJK: Tgi = Tgi {
    type_id: 0x02DC_343F,
    group: 0,
    instance: 0x1000,
};

#[test]
fn reads_localization_and_model_link_from_catalog_entry() {
    let mut body = 0u32.to_le_bytes().to_vec(); // Material count.
    catalog_fields(&mut body, 0x21);
    let bytes = keyed_resource(0x21, body, &[OBJK]);
    let object = objd::parse(&bytes).unwrap();
    assert_eq!(object.name_key, 0x1234);
    assert_eq!(object.internal_name, "Fixture");
    assert_eq!(object.price, 42.5);
    assert_eq!(object.function_categories, 0x800);
    assert_eq!(object.model_link, Some(OBJK));
    assert!(object.in_buy_catalog());
    assert!(object.materials.is_empty());
    for len in 0..bytes.len() {
        assert!(objd::parse(&bytes[..len]).is_err(), "length {len}");
    }
}

#[test]
fn reads_the_wall_placement_word_in_both_block_sizes_and_hides_sliding_wall_objects() {
    for version in [0x19, 0x21] {
        for (wall, cutouts, on_wall) in [
            (0, 0, false),
            (0x0002, 0, false),
            (0xCC02, 0, false),
            (0x4002, 0, false),
            (0x2C002, 0, true),
            (0x2CC02, 0, true),
            (0xCC02, 2, true),
            (0x4000, 0, false),
            (0x24000, 0, false),
            (0x0002, 2, true),
            (0x1002, 2, false),
        ] {
            let mut body = 0u32.to_le_bytes().to_vec();
            placed_catalog_fields(&mut body, version, wall, cutouts);
            let object = objd::parse(&keyed_resource(version, body, &[OBJK])).unwrap();
            assert_eq!(object.wall_placement, wall);
            assert_eq!(object.wall_cutouts.len(), usize::from(cutouts));
            assert_eq!(object.function_categories, 0x800);
            assert_eq!(
                object.hidden_by_lowered_walls(),
                on_wall,
                "{version:#x} {wall:#x} {cutouts}"
            );
        }
    }
}

#[test]
fn distinguishes_complate_texture_inputs() {
    let diffuse = Tgi {
        type_id: types::DDS,
        group: 0,
        instance: 1,
    };
    let specular = Tgi {
        instance: 2,
        ..diffuse
    };
    let mut block = vec![255, 0, 0]; // No XML, name, or pattern.
    block.extend(2u32.to_le_bytes());
    block.extend([0x14, 3, 0]); // Multiplier, key index 0.
    block.extend([0x17, 3, 1]); // Specular, key index 1.
    block.extend(0u32.to_le_bytes()); // No children.
    let keys = key_list(&[diffuse, specular]);
    let mut material = vec![1];
    material.extend(
        u32::try_from(10 + block.len() + keys.len())
            .unwrap()
            .to_le_bytes(),
    );
    material.extend(0u16.to_le_bytes());
    material.extend(u32::try_from(4 + block.len()).unwrap().to_le_bytes());
    material.extend(u32::try_from(keys.len()).unwrap().to_le_bytes());
    material.extend(block);
    material.extend(keys);
    material.extend(0u32.to_le_bytes());

    let mut body = 1u32.to_le_bytes().to_vec();
    body.extend(material);
    catalog_fields(&mut body, 0x21);
    let bytes = keyed_resource(0x21, body, &[OBJK]);
    let object = objd::parse(&bytes).unwrap();
    assert_eq!(object.materials[0].textures, vec![diffuse, specular]);
    assert_eq!(object.materials[0].diffuse, vec![diffuse]);
}

#[test]
fn reads_inline_complate_with_external_keys_and_exact_bounds() {
    let template = Tgi {
        type_id: types::XML,
        group: 0,
        instance: 1,
    };
    let texture = Tgi {
        type_id: types::DDS,
        instance: 2,
        ..template
    };
    let mut nodes = vec![0, 0, 0]; // Root template, name and pattern.
    nodes.extend(0u32.to_le_bytes()); // No root properties.
    nodes.extend(1u32.to_le_bytes()); // One child.
    nodes.extend([0, 0, 0]); // Same template, name and pattern.
    nodes.extend(1u32.to_le_bytes());
    nodes.extend([0x14, 3, 1]); // Multiplier, external key index 1.
    nodes.extend(0u32.to_le_bytes()); // No grandchildren.

    let keys = [template, texture];
    let mut body = 0x42u16.to_le_bytes().to_vec();
    body.extend(u32::try_from(nodes.len() + 4).unwrap().to_le_bytes());
    body.extend(4u32.to_le_bytes());
    body.extend(nodes);
    body.extend(0u32.to_le_bytes());
    let material = objd::parse_inline_material(&body, &keys).unwrap();
    assert_eq!(material.templates, [template]);
    assert_eq!(material.textures, [texture]);
    assert_eq!(material.diffuse, [texture]);

    for (keys, kind) in [(&keys[..0], "template"), (&keys[..1], "texture property")] {
        assert_eq!(
            objd::parse_inline_material(&body, keys).unwrap_err(),
            objd::Error::Invalid("inline Complate key index"),
            "{kind}"
        );
    }

    for len in 0..body.len() {
        assert!(objd::parse_inline_material(&body[..len], &keys).is_err());
    }
    for offset in [0, 2, 6, body.len() - 1] {
        let mut invalid = body.clone();
        invalid[offset] ^= 1;
        assert!(objd::parse_inline_material(&invalid, &keys).is_err());
    }
    // A correct wrapper length still requires the node stream to end exactly.
    body.push(0);
    let size = u32::try_from(body.len() - 10).unwrap();
    body[2..6].copy_from_slice(&size.to_le_bytes());
    assert!(objd::parse_inline_material(&body, &keys).is_err());
}

#[test]
fn follows_only_the_objk_model_property() {
    let proxy = Tgi {
        type_id: types::VPXY,
        group: 0,
        instance: 2,
    };
    let mut body = vec![0, 2]; // No component IDs, two data fields.
    for (name, index) in [("otherКлюч🔑", 0u32), ("modelKey", 1)] {
        body.extend((name.encode_utf16().count() as u32).to_le_bytes());
        body.extend(name.as_bytes());
        body.push(1);
        body.extend(index.to_le_bytes());
    }
    body.push(0); // Visibility.
    assert_eq!(
        objd::parse_objk(&keyed_resource(7, body, &[OBJK, proxy])).unwrap(),
        Some(proxy)
    );
}

#[test]
fn visual_proxy_resolves_model_entries_and_skips_other_keys() {
    let model = Tgi {
        type_id: types::MODL,
        group: 0,
        instance: 5,
    };
    let mut body = vec![2, 0, 0, 2]; // Two entries. First entry has two keys for LOD 0.
    body.extend(0u32.to_le_bytes());
    body.extend(1u32.to_le_bytes());
    body.push(1);
    body.extend(1u32.to_le_bytes()); // Second entry repeats the model key.
    body.extend([0; 30]); // Bounds and footprint flag.
    let mut proxy = b"VPXY".to_vec();
    proxy.extend(keyed_resource(4, body, &[OBJK, model]));
    assert_eq!(objd::parse_vpxy(&proxy).unwrap(), [model]);
}

proptest! {
    #[test]
    fn malformed_catalog_resources_never_panic(data in prop::collection::vec(any::<u8>(), 0..512)) {
        let _ = objd::parse(&data);
        let _ = objd::parse_inline_material(&data, &[]);
        let _ = objd::parse_objk(&data);
        let _ = objd::parse_vpxy(&data);
    }
}

fn catalog_fields(body: &mut Vec<u8>, version: u32) {
    placed_catalog_fields(body, version, 0, 0);
}

fn placed_catalog_fields(body: &mut Vec<u8>, version: u32, wall_placement: u32, cutouts: u8) {
    body.push(0); // InstanceName (empty).
    body.extend(0x0Fu32.to_le_bytes());
    body.extend(0x1234u64.to_le_bytes());
    body.extend(0x5678u64.to_le_bytes());
    body.push(14);
    body.extend("Fixture".encode_utf16().flat_map(u16::to_be_bytes));
    body.push(0); // Description.
    body.extend(42.5f32.to_le_bytes());
    body.extend([0; 8]);
    body.push(1); // ShowInCatalog.
    body.extend([0; 29]);
    body.extend(0u32.to_le_bytes()); // OBJK index.
    if version >= 0x1A {
        body.extend([0; 4]);
    }
    body.extend([0; 4]);
    body.extend(wall_placement.to_le_bytes());
    body.extend([0; 12]);
    body.push(cutouts);
    for _ in 0..cutouts {
        body.extend([0; 20]);
        body.extend(u32::MAX.to_le_bytes()); // No mask.
    }
    body.extend([0; 13]);
    body.extend(0x800u32.to_le_bytes());
    body.extend([0; 28]); // Subcategories and build category.
}

fn keyed_resource(version: u32, body: Vec<u8>, keys: &[Tgi]) -> Vec<u8> {
    let keys = key_list(keys);
    let mut bytes = version.to_le_bytes().to_vec();
    bytes.extend(u32::try_from(4 + body.len()).unwrap().to_le_bytes());
    bytes.extend(u32::try_from(keys.len()).unwrap().to_le_bytes());
    bytes.extend(body);
    bytes.extend(keys);
    bytes
}

fn key_list(keys: &[Tgi]) -> Vec<u8> {
    let mut bytes = u32::try_from(keys.len()).unwrap().to_le_bytes().to_vec();
    for key in keys {
        bytes.extend(key.type_id.to_le_bytes());
        bytes.extend(key.group.to_le_bytes());
        bytes.extend(key.instance.to_le_bytes());
    }
    bytes
}
