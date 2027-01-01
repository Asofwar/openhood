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
    assert_eq!(object.description_key, 0x5678);
    assert_eq!(object.catalog_status, 1);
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
fn modular_key_indices_reorder_and_repeat_entries() {
    let other = Tgi {
        instance: 52,
        ..OBJK
    };
    let mut body = 7u16.to_le_bytes().to_vec();
    body.extend(3u16.to_le_bytes());
    body.extend([1u32, 0, 1].into_iter().flat_map(u32::to_le_bytes));
    let mut bytes = 1u16.to_le_bytes().to_vec();
    bytes.extend(&keyed_resource(0, body, &[OBJK, other])[4..]);
    let item = objd::modular_object(&bytes).unwrap();
    assert_eq!(item.kind, 7);
    assert_eq!(item.keys, [other, OBJK, other]);
    bytes[14] = 2;
    assert!(objd::modular_object(&bytes).is_err());
}

#[test]
fn both_preset_encodings_keep_the_following_id_aligned() {
    let original =
        r#"<preset><complate name="a" reskey="key:0333406c:00000000:0000000000000055"/></preset>"#;
    let units: Vec<u16> = original.encode_utf16().collect();
    let mut body = 2u32.to_le_bytes().to_vec();
    body.push(0);
    body.extend((units.len() as u32).to_le_bytes());
    body.extend(units.iter().flat_map(|u| u.to_le_bytes()));
    body.extend(41u32.to_le_bytes());
    let block = vec![0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
    let mut binary = 0x42u16.to_le_bytes().to_vec();
    binary.extend(&keyed_resource(0, block, &[OBJK])[4..]);
    body.push(1);
    body.extend((binary.len() as u32).to_le_bytes());
    body.extend(binary);
    body.extend(99u32.to_le_bytes());
    catalog_fields(&mut body, 0x21);
    let bytes = keyed_resource(0x21, body, &[OBJK]);
    let product = objd::catalog_entry(&bytes).unwrap();
    assert_eq!(product.preset_ids, [41, 99]);
    for i in 0..2 {
        let text = objd::object_preset_xml(&bytes, i).unwrap().unwrap();
        assert!(String::from_utf16(&text).unwrap().contains("<preset>"));
    }
    assert_eq!(objd::object_preset_xml(&bytes, 2).unwrap(), None);
}

#[test]
fn reads_model_link_without_decoding_the_material_preset() {
    let mut body = 1u32.to_le_bytes().to_vec();
    body.push(1);
    body.extend(1u32.to_le_bytes()); // Declared preset size.
    body.push(0); // Preset payload too short for a Complate.
    body.extend(0x0004_0001u32.to_le_bytes()); // Stable preset ID.
    catalog_fields(&mut body, 0x21);
    let bytes = keyed_resource(0x21, body, &[OBJK]);
    assert!(objd::parse(&bytes).is_err());
    assert_eq!(
        objd::catalog_entry(&bytes).unwrap().preset_ids,
        [0x0004_0001]
    );
    assert_eq!(objd::model_link(&bytes), Ok(Some(OBJK)));
    assert_eq!(
        objd::model_link_and_routing(&bytes),
        Ok((Some(OBJK), objd::Routing::default()))
    );
    assert_eq!(objd::routing(&bytes), Ok(objd::Routing::default()));
    assert_eq!(objd::thumbnail_instance(&bytes), Ok(None));
    assert_eq!(objd::routing(&bytes), Ok(objd::Routing::default()));
}

#[test]
fn reads_the_fire_type_between_environment_score_and_theft_flags() {
    for (version, fire_type) in [(0x19, 0u32), (0x21, 0xfedc_ba98)] {
        let mut body = 0u32.to_le_bytes().to_vec();
        let flags = catalog_fields(&mut body, version);
        let score = flags - 4 - 29 + 8 + 1;
        body[score..score + 4].copy_from_slice(&9.5f32.to_le_bytes());
        body[score + 4..score + 8].copy_from_slice(&fire_type.to_le_bytes());
        body[score + 8..score + 10].copy_from_slice(&[1, 1]);
        body[score + 10..score + 14].copy_from_slice(&(-11i32).to_le_bytes());
        body[score + 15] = 1;
        body[score + 16..score + 20].copy_from_slice(&0xa012_3456u32.to_le_bytes());
        let levels = flags + if version >= 0x1a { 20 } else { 16 };
        body[levels..levels + 4].copy_from_slice(&3u32.to_le_bytes());
        let bytes = keyed_resource(version, body, &[OBJK]);
        let object = objd::parse(&bytes).unwrap();
        assert_eq!(object.fire_type, fire_type);
        assert_eq!(object.environment_score, 9.5);
        assert!(object.stealable && object.repossessable);
        assert_eq!(object.sort_priority, -11);
        assert_eq!(object.product_set, 0xa012_3456);
        assert!(object.visible_in_world_builder);
        assert_eq!(object.levels, 3);
        assert_eq!(object.model_link, Some(OBJK));
    }
}

#[test]
fn reads_route_flags_in_both_placement_layouts() {
    for version in [0x19, 0x21] {
        let mut body = 0u32.to_le_bytes().to_vec();
        let flags = placed_catalog_fields(&mut body, version, 0x4000, 1);
        let expected = objd::Routing {
            object_flags: 1 << 25,
            secondary_flags: if version < 0x1a { 0 } else { 1 << 19 },
            wall_placement: 0x4000,
            movement_flags: 0x80,
            passage_width: 2,
            build_categories: 0x50000,
        };
        body[flags..flags + 4].copy_from_slice(&expected.object_flags.to_le_bytes());
        if version >= 0x1a {
            body[flags + 4..flags + 8].copy_from_slice(&expected.secondary_flags.to_le_bytes());
        }
        let movement = flags + if version < 0x1a { 8 } else { 12 };
        body[movement..movement + 4].copy_from_slice(&expected.movement_flags.to_le_bytes());
        body[movement + 4..movement + 8].copy_from_slice(&expected.passage_width.to_le_bytes());
        let categories = body.len() - if version < 0x1c { 12 } else { 4 };
        body[categories..categories + 4].copy_from_slice(&expected.build_categories.to_le_bytes());
        let bytes = keyed_resource(version, body, &[OBJK]);
        assert_eq!(objd::routing(&bytes), Ok(expected));
        assert_eq!(objd::parse(&bytes).unwrap().routing(), expected);
        assert_eq!(
            objd::model_link_and_routing(&bytes),
            Ok((Some(OBJK), expected))
        );
    }
}

#[test]
fn reads_the_thumbnail_override_after_the_catalog_visibility_byte() {
    for version in [0x19, 0x21] {
        let mut body = 0u32.to_le_bytes().to_vec();
        let flags = catalog_fields(&mut body, version);
        let start = flags - 4 - 29; // OBJK index and remaining common fields.
        let instance = 0x1234_5678_9abc_def0_u64;
        body[start..start + 8].copy_from_slice(&instance.to_le_bytes());
        let bytes = keyed_resource(version, body, &[OBJK]);
        assert_eq!(objd::thumbnail_instance(&bytes), Ok(Some(instance)));
        assert!(objd::parse(&bytes).unwrap().show_in_catalog);
    }
}

#[test]
fn selects_wall_cutouts_before_the_catalog_floor_cutout_bit() {
    for version in [0x19, 0x21] {
        for (flags, walls, expected) in [
            (0_u32, 0, None),
            (1 << 24, 0, None),
            (1 << 25, 0, Some(objd::Cutout::Floor)),
            (0, 2, Some(objd::Cutout::Wall)),
            (1 << 25, 1, Some(objd::Cutout::Wall)),
        ] {
            let mut body = 0u32.to_le_bytes().to_vec();
            let flags_offset = catalog_fields(&mut body, version);
            body[flags_offset..flags_offset + 4].copy_from_slice(&flags.to_le_bytes());
            let count = flags_offset + if version >= 0x1a { 24 } else { 20 };
            body[count] = walls;
            body.splice(count + 1..count + 1, vec![0; 24 * usize::from(walls)]);
            assert_eq!(
                objd::spatial_cutout(&keyed_resource(version, body, &[OBJK])).unwrap(),
                expected
            );
        }
    }
}

#[test]
fn reads_the_wall_placement_word_in_both_block_sizes() {
    for version in [0x19, 0x21] {
        for (wall, cutouts, backs) in [
            (0, 0, false),
            (0x0002, 0, true),
            (0xCC02, 0, true),
            (0x2C002, 2, true),
            // No side named: only an object that hangs on a wall has one behind it.
            (0x4000, 0, true),
            (0x24000, 0, true),
            (0x0200, 0, false),
            (0x4200, 0, false),
            (0x4010, 2, false),
        ] {
            let mut body = 0u32.to_le_bytes().to_vec();
            placed_catalog_fields(&mut body, version, wall, cutouts);
            let object = objd::parse(&keyed_resource(version, body, &[OBJK])).unwrap();
            assert_eq!(object.wall_placement, wall);
            assert_eq!(object.wall_cutouts.len(), usize::from(cutouts));
            assert_eq!(object.function_categories, 0x800);
            assert_eq!(
                object.backs_onto_wall(),
                backs,
                "{version:#x} {wall:#x} {cutouts}"
            );
        }
    }
}

#[test]
fn one_catalog_flag_hides_a_product_with_its_wall_and_a_fence_gate_never_goes() {
    let object = |object_flags, wall_placement| objd::Object {
        object_flags,
        wall_placement,
        ..Default::default()
    };
    // A curtain, a painting and a sconce carry the flag; a mirror and a smoke alarm in
    // the same places do not.
    for wall in [0x8002, 0xCC02, 0x2C002, 0x4002] {
        assert!(object(0x40, wall).hidden_by_lowered_walls());
        assert!(!object(!0x40, wall).hidden_by_lowered_walls());
    }
    assert!(!object(0x40, 0x1002).hidden_by_lowered_walls());
    // A garden sculpture with the flag stands on no wall.
    assert!(!object(0x40, 0).hidden_by_lowered_walls());
}

#[test]
fn doors_and_windows_are_told_from_other_wall_objects() {
    let object = |object_flags, build_categories| objd::Object {
        object_flags,
        build_categories,
        ..Default::default()
    };
    for categories in [2, 4, 8, 0x100, 0x4000_0000] {
        assert!(object(0x40, categories).fills_opening());
    }
    assert!(object(0x40, 4).is_window());
    assert!(!object(0x40, 0x4000_010a).is_window());
    assert!(object(0x10_0000, 0).fills_opening());
    assert!(!object(0x40, 0).fills_opening());
    assert!(!object(0x40, 0x10).fills_opening());
}

#[test]
fn bit_17_of_the_secondary_flags_marks_a_greenhouse() {
    for (version, flags, expected) in [
        (0x21, 1_u32 << 17, true),
        (0x21, 1 << 13, false),
        (0x19, 0, false),
    ] {
        let mut body = 0u32.to_le_bytes().to_vec();
        let flags_offset = catalog_fields(&mut body, version);
        if version >= 0x1a {
            body[flags_offset + 4..flags_offset + 8].copy_from_slice(&flags.to_le_bytes());
        }
        let bytes = keyed_resource(version, body, &[OBJK]);
        assert_eq!(objd::catalog_marks_greenhouse(&bytes).unwrap(), expected);
        assert_eq!(objd::catalog_blocks_snow(&bytes).unwrap(), flags == 1 << 13);
    }
}

#[test]
fn water_routing_reads_the_first_subcategory_mask_after_both_categories() {
    for version in [0x19, 0x1a, 0x1c, 0x21] {
        for (flags, mask, expected) in [
            (0_u32, 0_u64, false),
            (1, 0, true),
            (1 << 23 | 1, 0, false),
            (1, 1 << 5, false),
            (1, 1 << 6, false),
            (1, 1 << 9, false),
            (1, 1 << 16, false),
            (1, 1 << 37 | 1 << 8, true),
            (1, 1 << 55, true),
        ] {
            let mut body = 0u32.to_le_bytes().to_vec();
            let pos = placed_catalog_fields(&mut body, version, 0, 1);
            body[pos..pos + 4].copy_from_slice(&flags.to_le_bytes());
            let first = body.len() - 28;
            body[first..first + 8].copy_from_slice(&mask.to_le_bytes());
            body[first + 8..].fill(0xff);
            if version < 0x1c {
                body.truncate(first + 20);
            }
            let bytes = keyed_resource(version, body, &[OBJK]);
            assert_eq!(objd::catalog_blocks_water(&bytes).unwrap(), expected);
            let stroller = mask == 1 << 55;
            assert_eq!(objd::catalog_is_stroller(&bytes).unwrap(), stroller);
        }
    }
}

#[test]
fn preserves_directed_wall_cutout_rows_in_catalog_order() {
    let version = 0x19;
    let mut body = 0u32.to_le_bytes().to_vec();
    let flags_offset = catalog_fields(&mut body, version);
    let count = flags_offset + 20;
    body[count] = 2;
    let mut records = Vec::new();
    for x in [-0.5_f32, 0.5] {
        for value in [x, -0.5, -x, -0.5] {
            records.extend(value.to_le_bytes());
        }
        records.extend(u32::from(x > 0.).to_le_bytes()); // Storey.
        records.extend(u32::from(x < 0.).to_le_bytes()); // Mask key index.
    }
    body.splice(count + 1..count + 1, records);
    let mask = Tgi {
        type_id: 0x00B2_D882,
        group: 0,
        instance: 9,
    };
    let bytes = keyed_resource(version, body, &[OBJK, mask]);
    let cutouts = objd::wall_cutouts(&bytes).unwrap();
    assert_eq!(objd::parse(&bytes).unwrap().wall_cutouts, cutouts);
    assert_eq!([cutouts[0].storey, cutouts[1].storey], [0, 1]);
    assert_eq!(cutouts[0].mask, Some(mask));
    assert_eq!(cutouts[1].mask, Some(OBJK));
    assert_eq!(cutouts[0].start, [-0.5, -0.5]);
    assert_eq!(cutouts[0].end, [0.5, -0.5]);
    assert_eq!(cutouts[1].start, cutouts[0].end);
    assert_eq!(cutouts[1].end, cutouts[0].start);
}

#[test]
fn reads_the_ambient_emitter_type_after_the_wall_cutout_rows() {
    for (version, walls) in [(0x19, 0_u8), (0x21, 1)] {
        let mut body = 0u32.to_le_bytes().to_vec();
        let flags_offset = catalog_fields(&mut body, version);
        let count = flags_offset + if version >= 0x1a { 24 } else { 20 };
        body[count] = walls;
        body.splice(count + 1..count + 1, vec![0; 24 * usize::from(walls)]);
        let ambience = count + 1 + 24 * usize::from(walls) + 5;
        body[ambience..ambience + 4].copy_from_slice(&0xC602_CD31_u32.to_le_bytes());
        let bytes = keyed_resource(version, body, &[OBJK]);
        assert_eq!(objd::ambience(&bytes), Ok(0xC602_CD31));
        assert_eq!(objd::parse(&bytes).unwrap().ambience, 0xC602_CD31);
    }
}

#[test]
#[ignore = "requires OPENHOOD_GAME_DIR and the base game catalog"]
fn installed_trees_register_as_tree_emitters() -> Result<(), Box<dyn std::error::Error>> {
    let game = std::path::PathBuf::from(
        std::env::var_os("OPENHOOD_GAME_DIR").ok_or("missing installation")?,
    );
    let tree = oh_formats::audio_layers::name_hash("tree");
    for (package, instances) in [
        (
            "FullBuild0",
            &[0x46A_u64, 0x46B, 0x46C, 0x46D, 0x46E, 0x92F][..],
        ),
        (
            "DeltaBuild0",
            &[0x46A, 0x46B, 0x46C, 0x46F, 0x76A, 0x93B][..],
        ),
    ] {
        let package = oh_dbpf::Package::open(
            game.join(format!("GameData/Shared/Packages/{package}.package")),
        )?;
        let mut trees = 0;
        let mut checked = 0;
        for entry in package.entries() {
            if entry.tgi.type_id != types::OBJD || entry.tgi.group != 0 {
                continue;
            }
            let Ok(kind) = objd::ambience(&package.read(entry)?) else {
                continue;
            };
            checked += 1;
            trees += usize::from(kind == tree);
            if instances.contains(&entry.tgi.instance) {
                assert_eq!(kind, tree, "{:X}", entry.tgi.instance);
            }
        }
        println!("{checked} OBJD read, {trees} tree emitters");
    }
    Ok(())
}

#[test]
#[ignore = "requires OPENHOOD_GAME_DIR and the base game catalog"]
fn installed_library_books_have_no_architectural_cutouts() -> Result<(), Box<dyn std::error::Error>>
{
    let game = std::path::PathBuf::from(
        std::env::var_os("OPENHOOD_GAME_DIR").ok_or("missing installation")?,
    );
    let package = oh_dbpf::Package::open(game.join("GameData/Shared/Packages/FullBuild0.package"))?;
    for instance in [0x3a6, 0x3d3, 0x9af] {
        let key = Tgi {
            type_id: types::OBJD,
            group: 0,
            instance,
        };
        let entry = package
            .entries()
            .iter()
            .find(|entry| entry.tgi == key)
            .ok_or("missing book OBJD")?;
        assert_eq!(objd::spatial_cutout(&package.read(entry)?)?, None);
    }
    Ok(())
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
    material.extend(0x42u16.to_le_bytes()); // Binary Complate tag.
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
    for (name, index) in [("otherРљР»СЋС‡рџ”‘", 0u32), ("modelKey", 1)] {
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
fn distinguishes_explicit_objk_slot_keys_from_a_vpxy_fallback() {
    let table = Tgi {
        type_id: oh_formats::lot::RSLT_TYPE,
        group: 1,
        instance: 7,
    };
    let no_property = keyed_resource(7, vec![0, 0, 0], &[]);
    assert_eq!(objd::parse_objk_slot_key(&no_property), Ok(None));

    let mut body = vec![0, 1];
    body.extend(7u32.to_le_bytes());
    body.extend(b"slotKey");
    body.push(1);
    body.extend(0u32.to_le_bytes());
    body.push(0);
    assert_eq!(
        objd::parse_objk_slot_key(&keyed_resource(7, body.clone(), &[table])),
        Ok(Some(Some(table)))
    );
    assert_eq!(
        objd::parse_objk_slot_key(&keyed_resource(7, body, &[])),
        Ok(Some(None))
    );
}

#[test]
fn reads_the_outfit_an_objk_names_for_its_sim() {
    let outfit = Tgi {
        type_id: types::SIMO,
        group: 0x4800_0000,
        instance: 9,
    };
    let body = |kind: u8| {
        let mut body = vec![0, 1];
        body.extend(12u32.to_le_bytes());
        body.extend(b"simOutfitKey");
        body.push(kind);
        body.extend(0u32.to_le_bytes());
        body.push(0);
        body
    };
    let read = |body, keys: &[Tgi]| objd::parse_objk_sim_outfit_key(&keyed_resource(7, body, keys));
    assert_eq!(read(vec![0, 0, 0], &[]), Ok(None));
    assert_eq!(read(body(1), &[outfit]), Ok(Some(outfit)));
    // The number of another property type is not a reference.
    assert!(read(body(4), &[outfit]).is_err());
}

#[test]
fn reads_the_footprint_key_by_its_lowercased_name_hash() {
    let placement = Tgi {
        type_id: 0xd382_bf57,
        group: 0,
        instance: 9,
    };
    let mut body = vec![0, 2];
    for (name, index) in [("FootprintKEY", 1u32), ("modelKey", 0)] {
        body.extend((name.len() as u32).to_le_bytes());
        body.extend(name.as_bytes());
        body.push(1);
        body.extend(index.to_le_bytes());
    }
    body.push(0);
    assert_eq!(
        objd::parse_objk_footprint_keys(&keyed_resource(7, body, &[OBJK, placement])),
        Ok([Some(placement), None])
    );
    assert_eq!(
        objd::parse_objk_footprint_keys(&keyed_resource(7, vec![0, 0, 0], &[])),
        Ok([None, None])
    );
    let mut text = vec![0, 1];
    objk_text(&mut text, "footprintKey", "x");
    text.push(0);
    assert!(objd::parse_objk_footprint_keys(&keyed_resource(7, text, &[])).is_err());
}

#[test]
fn reads_the_objk_script_class_independently_of_its_model() {
    let mut body = vec![1]; // One component.
    body.extend(0x1234_5678u32.to_le_bytes());
    body.push(2);
    objk_text(&mut body, "scriptClass", "Fixture.Phone");
    body.extend(8u32.to_le_bytes());
    body.extend(b"modelKey");
    body.push(1);
    body.extend(0u32.to_le_bytes());
    body.push(0); // Visibility.
    let bytes = keyed_resource(7, body, &[OBJK]);
    assert!(objd::objk_has_component(&bytes, 0x1234_5678).unwrap());
    assert!(!objd::objk_has_component(&bytes, 0).unwrap());
    assert_eq!(
        objd::parse_objk_script_class(&bytes).unwrap(),
        Some("Fixture.Phone")
    );
    assert_eq!(objd::parse_objk(&bytes).unwrap(), Some(OBJK));
    assert_eq!(objd::parse_objk_visibility(&bytes).unwrap(), 0);
    assert_eq!(
        objd::parse_objk_visibility(&keyed_resource(7, vec![0, 0, 2], &[])).unwrap(),
        2
    );
    assert_eq!(
        objd::parse_objk_script_class(&keyed_resource(7, vec![0, 0, 0], &[])).unwrap(),
        None
    );
}

#[test]
fn rejects_an_ambiguous_objk_script_class_without_changing_model_lookup() {
    let mut body = vec![0, 2];
    objk_text(&mut body, "scriptClass", "Fixture.First");
    objk_text(&mut body, "scriptClass", "Fixture.Second");
    body.push(0);
    let bytes = keyed_resource(7, body, &[]);
    assert!(objd::parse_objk_script_class(&bytes).is_err());
    assert_eq!(objd::parse_objk(&bytes).unwrap(), None);
}

#[test]
#[ignore = "requires the installed base game and EP9 packages"]
fn installed_objk_supplies_the_catalog_script_class() -> Result<(), Box<dyn std::error::Error>> {
    let root = std::env::var("OPENHOOD_GAME_DIR")?;
    let root = std::path::Path::new(&root);
    let cases = [
        (
            "GameData/Shared/Packages/FullBuild0.package",
            0,
            0x0383,
            ".FailureObject",
        ),
        (
            "EP9/GameData/Shared/Packages/FullBuild_p18.package",
            0x8800_0000,
            0x0098_db49,
            ".PhoneSmart",
        ),
    ];
    for (path, group, instance, class_suffix) in cases {
        let package = oh_dbpf::Package::open(root.join(path))?;
        let object_key = Tgi {
            type_id: types::OBJD,
            group,
            instance,
        };
        let object = package
            .entries()
            .iter()
            .find(|entry| entry.tgi == object_key)
            .ok_or("missing installed catalog object")?;
        let bytes = package.read(object)?;
        let script_key = objd::parse(&bytes)?
            .model_link
            .filter(|key| key.type_id == OBJK.type_id)
            .ok_or("missing installed catalog object link")?;
        let script = package
            .entries()
            .iter()
            .find(|entry| entry.tgi == script_key)
            .ok_or("missing installed object script data")?;
        let bytes = package.read(script)?;
        assert!(objd::parse_objk_script_class(&bytes)?
            .is_some_and(|class| class.ends_with(class_suffix)));
    }
    Ok(())
}

fn objk_text(body: &mut Vec<u8>, key: &str, value: &str) {
    body.extend(
        u32::try_from(key.encode_utf16().count())
            .unwrap()
            .to_le_bytes(),
    );
    body.extend(key.as_bytes());
    body.push(0);
    body.extend(
        u32::try_from(value.encode_utf16().count())
            .unwrap()
            .to_le_bytes(),
    );
    body.extend(value.as_bytes());
}

#[test]
fn reads_the_numeric_visual_state_hiding_setting() {
    let fixture = |kind: u8, values: &[u32]| {
        let mut body = vec![0, values.len() as u8];
        for value in values {
            let name = b"AllowObjectHiding";
            body.extend((name.len() as u32).to_le_bytes());
            body.extend(name);
            body.push(kind);
            body.extend(value.to_le_bytes());
        }
        body.push(0);
        keyed_resource(7, body, &[])
    };
    let read = |tag, values: &[u32]| objd::parse_objk_allows_hiding(&fixture(tag, values));
    assert_eq!(read(4, &[]).unwrap(), None);
    assert_eq!(read(4, &[0]).unwrap(), Some(false));
    assert_eq!(read(4, &[u32::MAX]).unwrap(), Some(true));
    assert!(read(4, &[1, 1]).is_err());
    assert!(read(0, &[0]).is_err());
}

#[test]
fn reads_only_one_typed_steering_instance_from_an_object_key() {
    let fixture = |tag: u8, count: u8, value: &str| {
        let mut body = vec![0, count];
        for _ in 0..count {
            let offset = body.len() + 4 + "steeringInstance".len();
            objk_text(&mut body, "steeringInstance", value);
            body[offset] = tag;
        }
        body.push(0);
        keyed_resource(7, body, &[])
    };
    let read = |tag, count, value| {
        objd::parse_objk_steering_instance(&fixture(tag, count, value))
            .map(|name| name.map(str::to_owned))
    };
    assert_eq!(read(3, 1, "Sim").unwrap().as_deref(), Some("Sim"));
    assert_eq!(read(3, 0, "Sim").unwrap(), None);
    assert!(read(3, 2, "Sim").is_err());
    assert!(read(0, 1, "Sim").is_err());
    assert!(read(3, 1, "S\0im").is_err());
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
    body.push(2); // Bounds tag.
    for value in [-0.5f32, 0.0, -0.25, 0.5, 1.75, 0.25] {
        body.extend(value.to_le_bytes());
    }
    body.extend([0; 5]); // Unused word and footprint flag.
    let mut slotted = body.clone();
    *slotted.last_mut().unwrap() = 1;
    slotted.extend(0u32.to_le_bytes());
    let proxy = |body| {
        let mut proxy = b"VPXY".to_vec();
        proxy.extend(keyed_resource(4, body, &[OBJK, model]));
        proxy
    };
    let slotted = objd::parse_vpxy_slot_footprint(&proxy(slotted));
    assert_eq!(slotted.unwrap(), Some(OBJK));
    let proxy = proxy(body);
    assert_eq!(objd::parse_vpxy_slot_footprint(&proxy).unwrap(), None);
    assert_eq!(objd::parse_vpxy(&proxy).unwrap(), [model]);
    assert_eq!(
        objd::parse_vpxy_bounds(&proxy).unwrap(),
        [[-0.5, 0.0, -0.25], [0.5, 1.75, 0.25]]
    );
}

proptest! {
    #[test]
    fn malformed_catalog_resources_never_panic(data in prop::collection::vec(any::<u8>(), 0..512)) {
        let _ = objd::parse(&data);
        let _ = objd::thumbnail_instance(&data);
        let _ = objd::moodlets(&data);
        let _ = objd::parse_inline_material(&data, &[]);
        let _ = objd::parse_objk(&data);
        let _ = objd::parse_vpxy(&data);
        let _ = objd::parse_vpxy_bounds(&data);
        let _ = objd::parse_vpxy_slot_footprint(&data);
        let _ = objd::parse_objk_visibility(&data);
        let _ = objd::parse_objk_steering_instance(&data);
        let _ = objd::parse_objk_allows_hiding(&data);
    }
}

fn catalog_fields(body: &mut Vec<u8>, version: u32) -> usize {
    placed_catalog_fields(body, version, 0, 0)
}

/// Returns the offset of the placement block, which starts with the object flags.
fn placed_catalog_fields(
    body: &mut Vec<u8>,
    version: u32,
    wall_placement: u32,
    cutouts: u8,
) -> usize {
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
    let flags_offset = body.len();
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
    flags_offset
}

#[test]
fn slot_mask_follows_the_versioned_catalog_tail() {
    for (version, size) in [
        (0x16, 4),
        (0x17, 16),
        (0x18, 28),
        (0x19, 32),
        (0x1a, 32),
        (0x1b, 36),
        (0x1c, 36),
        (0x1d, 40),
        (0x1e, 44),
        (0x1f, 60),
        (0x20, 64),
        (0x21, 72),
    ] {
        let mut body = 0u32.to_le_bytes().to_vec();
        placed_catalog_fields(&mut body, version, 0, 2);
        if version < 0x1c {
            body.truncate(body.len() - 8);
        }
        let mut tail = vec![0xa5; size];
        if version >= 0x18 {
            let count = match version {
                0x21 => 28,
                0x20 => 20,
                _ => 16,
            };
            tail[count..count + 4].copy_from_slice(&2u32.to_le_bytes());
        }
        body.extend(tail);
        let prefix = keyed_resource(version, body.clone(), &[OBJK]);
        assert!(objd::parse(&prefix).is_ok());
        assert!(objd::slot_placement_flags(&prefix).is_err());
        body.extend(0x0200_0048u32.to_le_bytes());
        body.extend(0xdead_beefu32.to_le_bytes());
        assert_eq!(
            objd::slot_placement_flags(&keyed_resource(version, body, &[OBJK])).unwrap(),
            0x0200_0048,
            "version {version:x}"
        );
    }
}

#[test]
fn level_one_key_follows_the_shell_hashes() {
    // The lot test compares all sixteen bytes, so a zero type still counts.
    let level = Tgi {
        type_id: 0,
        group: 0,
        instance: 7,
    };
    let empty = Tgi {
        type_id: 0,
        group: 0,
        instance: 0,
    };
    for version in [0x16, 0x17, 0x18, 0x19, 0x1a, 0x1c, 0x20, 0x21] {
        let mut body = 0u32.to_le_bytes().to_vec();
        placed_catalog_fields(&mut body, version, 0, 0);
        if version < 0x1c {
            body.truncate(body.len() - 8);
        }
        body.extend(0u32.to_le_bytes()); // Cutout texture.
        if version >= 0x17 {
            body.extend([0; 12]);
            if version >= 0x20 {
                body.extend([0; 4]);
            }
            if version >= 0x21 {
                body.extend([0; 8]);
            }
        }
        if version >= 0x18 {
            body.extend(1u32.to_le_bytes());
            body.extend(0xabcdu32.to_le_bytes());
        }
        body.extend(1u32.to_le_bytes());
        let read = |body: &[u8], key| {
            objd::has_level_one_key(&keyed_resource(version, body.to_vec(), &[OBJK, key]))
        };
        assert_eq!(read(&body, level).unwrap(), version >= 0x19, "{version:x}");
        assert!(!read(&body, empty).unwrap(), "{version:x}");
        if version >= 0x19 {
            let last = body.len() - 4;
            body[last..].copy_from_slice(&2u32.to_le_bytes());
            assert!(read(&body, level).is_err(), "{version:x}");
            body.truncate(last);
            assert!(read(&body, level).is_err(), "{version:x}");
        }
    }
}

#[test]
fn sound_fields_follow_the_mask_and_stay_out_of_the_key_table() {
    let mut body = 0u32.to_le_bytes().to_vec();
    placed_catalog_fields(&mut body, 0x21, 0, 1);
    body.extend([0; 28 + 4 + 16 + 16 + 4]);
    for word in ["xy", "z"] {
        body.push((2 * word.len()) as u8);
        body.extend(word.encode_utf16().flat_map(u16::to_be_bytes));
    }
    let fields = objd::sound_types(&keyed_resource(0x21, body.clone(), &[OBJK])).unwrap();
    assert_eq!(
        (fields.surface.as_str(), fields.source.as_str()),
        ("xy", "z")
    );
    body.pop();
    assert!(objd::sound_types(&keyed_resource(0x21, body, &[OBJK])).is_err());
}

#[test]
fn a_build_category_or_a_secondary_flag_marks_a_rug() {
    for (build_categories, secondary_flags, expected) in [
        (0, 0, false),
        (1 << 12, 0, true),
        (0, 1 << 6, true),
        (!(1 << 12), !(1 << 6), false),
    ] {
        let routing = objd::Routing {
            build_categories,
            secondary_flags,
            ..objd::Routing::default()
        };
        assert_eq!(routing.covers_floor(), expected, "{routing:?}");
    }
}

#[test]
fn effect_id_terminates_the_query_but_not_the_counted_record() {
    let mut body = 0u32.to_le_bytes().to_vec();
    placed_catalog_fields(&mut body, 0x21, 0, 1);
    body.extend([0; 28 + 4 + 16 + 16 + 4]);
    body.extend([2, 0, b'a', 0]);
    let base = body.len();
    body.extend(
        [14u32, 0, 4, 11, u32::MAX, 11, 0, 0, 4, 7, 3, 0]
            .into_iter()
            .flat_map(u32::to_le_bytes),
    );
    let bytes = keyed_resource(0x21, body.clone(), &[OBJK]);
    let effects = objd::moodlets(&bytes).unwrap();
    assert_eq!((effects.icon, effects.degree), (14, 0));
    assert_eq!(
        effects.effects().collect::<Vec<_>>(),
        [[11, u32::MAX], [11, 0]]
    );
    assert_eq!(objd::fallback_object(&bytes).unwrap(), Some(OBJK));
    body.truncate(base + 12 + 3 * 8);
    assert!(objd::moodlets(&keyed_resource(0x21, body.clone(), &[OBJK])).is_err());
    body[base + 8..base + 12].copy_from_slice(&u32::MAX.to_le_bytes());
    assert!(objd::moodlets(&keyed_resource(0x21, body, &[OBJK])).is_err());
}

#[test]
fn slot_mask_cannot_walk_a_bad_shell_count_into_the_key_table() {
    let mut body = 0u32.to_le_bytes().to_vec();
    placed_catalog_fields(&mut body, 0x21, 0, 1);
    body.extend([0; 28]);
    body.extend(u32::MAX.to_le_bytes());
    let bytes = keyed_resource(0x21, body, &[OBJK]);
    assert!(objd::slot_placement_flags(&bytes).is_err());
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
