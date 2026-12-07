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
        let _ = objd::parse_objk(&data);
        let _ = objd::parse_vpxy(&data);
    }
}

fn catalog_fields(body: &mut Vec<u8>, version: u32) {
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
    body.extend([0; 20]);
    if version >= 0x1A {
        body.extend([0; 4]);
    }
    body.extend([0; 14]);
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
