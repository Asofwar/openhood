use oh_formats::{lot, types};
use proptest::prelude::*;

#[test]
fn roof_versions_preserve_directed_corners_and_require_complete_records() {
    for (version, header_tail) in [(4u32, 5), (5, 9), (6, 10)] {
        let mut bytes = version.to_le_bytes().to_vec();
        bytes.extend([5u16, 9].into_iter().flat_map(u16::to_le_bytes));
        bytes.extend(0.5f32.to_le_bytes());
        bytes.resize(bytes.len() + header_tail, 0x55);
        if version == 6 {
            bytes[21] = 0;
        }
        words(
            &mut bytes,
            &[
                1,
                7,
                18f32.to_bits(),
                9f32.to_bits(),
                2,
                3f32.to_bits(),
                6f32.to_bits(),
                2,
            ],
        );
        bytes.extend(8u16.to_le_bytes());
        bytes.extend(0.25f32.to_le_bytes());
        let roof = lot::parse_roof(&bytes).unwrap();
        assert_eq!(roof.material_refs, [5, 9]);
        assert_eq!(
            roof.pagoda_curve,
            if version == 4 { 0 } else { 0x5555_5555 }
        );
        assert!(roof.square_ridge_x);
        let [piece] = roof.pieces.as_slice() else {
            panic!("expected one roof piece");
        };
        assert_eq!(piece.id, 7);
        assert_eq!(piece.start, [18.0, 9.0]);
        assert_eq!(piece.end, [3.0, 6.0]);
        assert_eq!(piece.floors, [2, 2]);
        assert_eq!(piece.shape_ref, 8);
        assert_eq!(piece.height, 0.25);
        for end in 0..bytes.len() {
            assert!(lot::parse_roof(&bytes[..end]).is_err());
        }
        bytes.push(1);
        assert!(lot::parse_roof(&bytes).is_err());
    }
}

#[test]
#[ignore = "requires the Aurora Skies P01 saved world"]
fn restores_ceiling_light_dimmer_and_resource_from_its_saved_placement() {
    use oh_dbpf::{Package, Tgi};
    let path = std::env::var_os("OPENHOOD_TEST_SAVE_WORLD").expect("set OPENHOOD_TEST_SAVE_WORLD");
    let package = Package::open(std::path::PathBuf::from(path)).unwrap();
    let read = |type_id, group| {
        let key = Tgi {
            type_id,
            group,
            instance: 0xae66_0050_4969_08f0,
        };
        package
            .read(
                package
                    .entries()
                    .iter()
                    .find(|entry| entry.tgi == key)
                    .unwrap(),
            )
            .unwrap()
    };
    let keys = read(0x05ed_1226, 0x00f0_b54d);
    let keys = lot::parse_key_table(&keys).unwrap();
    let placements = read(0x4d1a_5589, 0);
    let mut found = Vec::new();
    lot::parse_placements(&placements)
        .unwrap()
        .read_records(&keys, |object| {
            if object.prefix.id == 0xae66_0050_4b91_4040 {
                found.push((
                    object.lighting_dimmer,
                    keys.keys[&object.lighting_ref.unwrap()],
                ));
            }
        })
        .unwrap();
    assert_eq!(
        found,
        [(
            Some(1.5),
            Tgi {
                type_id: 0x03b4_c61d,
                group: 0,
                instance: 0xc858_85c7_9605_0a0a
            }
        )]
    );
}

#[test]
fn reads_common_descriptors_and_keeps_uninterpreted_tail() {
    for version in [31u16, 32, 35, 38, 39, 43, 44, 45, 56, 57, 65, 67, 69] {
        let bytes = descriptor(version);
        let lot = lot::parse_description(&bytes).unwrap();
        assert_eq!(lot.version, version);
        assert_eq!(lot.dimensions, [25, 40]);
        assert_eq!(lot.origin, [10., 2., -15.]);
        assert_eq!(lot.heading, 1.);
        assert_eq!(lot.display_level, 3);
        assert_eq!(lot.class, 1);
        assert_eq!(lot.subtype, (version >= 35).then_some(9));
        assert_eq!(lot.beautiful_vista, 7.25);
        assert_eq!(lot.additional_property_value, 0.75);
        assert_eq!(lot.build_buy_enabled, version < 34);
        assert_eq!(lot.houseboat, version >= 62);
        assert!(lot.tail.ends_with(&[7, 8]));
        assert_eq!(lot.text_keys, ["N", "", "A"]);
        assert_eq!(lot.text_ids, [11, 22, 0x1_0000_0003]);
        let deeper = lot::description_with_level_below(&bytes, -3.5).unwrap();
        let read = lot::parse_description(&deeper).unwrap();
        let [low, high] = lot.level_range;
        assert_eq!(read.level_range, [low - 1, high]);
        // Only the level and the lower one of the heights are new.
        let differ = (0..bytes.len()).filter(|&at| bytes[at] != deeper[at]);
        let [first, last] = [differ.clone().min(), differ.max()].map(Option::unwrap);
        assert!(last - first < 12);
        assert!(deeper
            .windows(4)
            .any(|word| word == (-3.5_f32).to_le_bytes()));
        for end in 0..bytes.len() - 2 {
            assert!(lot::parse_description(&bytes[..end]).is_err());
        }
    }
}

#[test]
fn old_residential_lots_past_subtype_four_are_houseboats() {
    for (class, subtype, houseboat, kept) in [(0, 9, true, 0), (0, 4, false, 4), (1, 9, false, 9)] {
        let mut bytes = descriptor_with(45, class, subtype);
        let lot = lot::parse_description(&bytes).unwrap();
        assert_eq!((lot.houseboat, lot.subtype), (houseboat, Some(kept)));
        bytes.truncate(bytes.len() - 2);
        assert!(lot::parse_description(&bytes).is_ok());
    }
}

#[test]
fn compositor_keeps_external_ordinals_and_internal_rule_ids() {
    let mut bytes = Vec::new();
    words(&mut bytes, &[5, 37, 1]);
    bytes.extend(7u16.to_le_bytes());
    words(&mut bytes, &[8, 19, 0]);
    bytes.extend([0; 6]);
    words(&mut bytes, &[1]);
    bytes.push(1);
    words(&mut bytes, &[32]);
    bytes.push(0);
    words(&mut bytes, &[0]);
    let offset = bytes.len() as u32;
    bytes[4..8].copy_from_slice(&offset.to_le_bytes());
    words(&mut bytes, &[2, 8, 0, 0]);
    let result = lot::parse_compositor(&bytes).unwrap();
    assert_eq!(result.entries[0].external_ordinal, 7);
    assert_eq!(result.entries[0].rules, [32]);
    bytes[offset as usize + 4..offset as usize + 8].copy_from_slice(&9u32.to_le_bytes());
    assert!(lot::parse_compositor(&bytes).is_err());
}

#[test]
fn rejects_descriptor_text_that_is_not_utf16() {
    let mut bytes = descriptor(69);
    let name = bytes.iter().rposition(|&byte| byte == b'N').unwrap();
    bytes[name..name + 2].copy_from_slice(&0xd800u16.to_le_bytes());
    assert!(lot::parse_description(&bytes).is_err());
}

#[test]
fn reads_a_version_four_roof_and_rejects_incomplete_records() {
    let mut bytes = 4u32.to_le_bytes().to_vec();
    bytes.extend([5u16, 9].into_iter().flat_map(u16::to_le_bytes));
    words(&mut bytes, &[0.5f32.to_bits(), 7]);
    bytes.push(1);
    words(
        &mut bytes,
        &[
            1,
            7,
            18.5f32.to_bits(),
            9f32.to_bits(),
            2,
            3f32.to_bits(),
            6f32.to_bits(),
            2,
        ],
    );
    bytes.extend(8u16.to_le_bytes());
    bytes.extend(0.25f32.to_le_bytes());

    let roof = lot::parse_roof(&bytes).unwrap();
    assert_eq!(roof.material_refs, [5, 9]);
    assert_eq!(roof.default_height, 0.5);
    assert_eq!(roof.pieces.len(), 1);
    let piece = &roof.pieces[0];
    assert_eq!(piece.id, 7);
    assert_eq!(piece.start, [18.5, 9.]);
    assert_eq!(piece.end, [3., 6.]);
    assert_eq!(piece.floors, [2, 2]);
    assert_eq!(piece.shape_ref, 8);
    assert_eq!(piece.height, 0.25);
    for end in 0..bytes.len() {
        assert!(lot::parse_roof(&bytes[..end]).is_err());
    }
    bytes.extend([1]);
    assert!(lot::parse_roof(&bytes).is_err());
}

#[test]
fn reads_version_six_roof_pieces_after_the_longer_header() {
    let mut bytes = 6u32.to_le_bytes().to_vec();
    bytes.extend([11u16, 12].into_iter().flat_map(u16::to_le_bytes));
    bytes.extend(0.5f32.to_le_bytes());
    bytes.extend(1..=8);
    bytes.extend([0, 1]); // default ridge direction, extra six-byte field
    bytes.extend([4, 0, 0, 0, 1, 2]);
    words(&mut bytes, &[2]);
    for id in [20, 41] {
        words(
            &mut bytes,
            &[
                id,
                2f32.to_bits(),
                6f32.to_bits(),
                1,
                7f32.to_bits(),
                9f32.to_bits(),
                1,
            ],
        );
        bytes.extend(13u16.to_le_bytes());
        bytes.extend(0.25f32.to_le_bytes());
    }

    let roof = lot::parse_roof(&bytes).unwrap();
    assert_eq!(roof.material_refs, [11, 12]);
    assert_eq!(roof.pagoda_curve, 0x0403_0201);
    assert!(!roof.square_ridge_x);
    assert_eq!(roof.default_height, 0.5);
    assert_eq!(roof.pieces.len(), 2);
    let [first, last] = roof.pieces.as_slice() else {
        panic!("expected two roof pieces");
    };
    assert_eq!(first.id, 20);
    assert_eq!(last.id, 41);
    assert_eq!(last.start, [2., 6.]);
    assert_eq!(last.end, [7., 9.]);
    assert_eq!(last.floors, [1, 1]);
    assert_eq!(last.shape_ref, 13);
    assert_eq!(last.height, 0.25);
    for end in 0..bytes.len() {
        assert!(lot::parse_roof(&bytes[..end]).is_err());
    }
    bytes.extend([1]);
    assert!(lot::parse_roof(&bytes).is_err());
}

#[test]
fn wall_graph_resolves_sparse_vertex_ids_and_preserves_edge_labels() {
    let mut bytes = Vec::new();
    words(&mut bytes, &[1, 0, 9, 7, 4, 53, 14, 2]);
    words(&mut bytes, &[52, 1f32.to_bits(), 4f32.to_bits(), 1]);
    words(&mut bytes, &[7, 6f32.to_bits(), 4f32.to_bits(), 1]);
    words(&mut bytes, &[2, 11, 22, 1, 13, 7, 11, 52, 22]);

    let walls = lot::parse_walls(&bytes).unwrap();
    assert_eq!(walls.grid_size, [9, 7]);
    assert_eq!(walls.vertices[&52].position, [1., 4.]);
    assert_eq!(walls.vertices[&7].floor, 1);
    assert_eq!(walls.edges[0].vertices, [7, 52]);
    assert_eq!(walls.edges[0].labels, [11, 22]);
    for end in 0..bytes.len() {
        assert!(lot::parse_walls(&bytes[..end]).is_err());
    }
    let unknown_vertex = bytes.len() - 8;
    bytes[unknown_vertex..unknown_vertex + 4].copy_from_slice(&99u32.to_le_bytes());
    assert!(lot::parse_walls(&bytes).is_err());
}

#[test]
fn lot_key_table_uses_stored_ordinals() {
    let mut bytes = vec![3, 0, 0];
    words(&mut bytes, &[2, 100, 3]);
    bytes.extend(71u64.to_le_bytes());
    bytes.extend(7u16.to_le_bytes());
    words(&mut bytes, &[200, 4]);
    bytes.extend(72u64.to_le_bytes());
    bytes.extend(2u16.to_le_bytes());
    bytes.extend([1, 2, 3]);
    let keys = lot::parse_key_table(&bytes).unwrap();
    assert_eq!(keys.keys[&7].instance, 71);
    assert_eq!(keys.keys[&2].type_id, 200);
    assert_eq!(keys.tail, [1, 2, 3]);
    assert!(lot::parse_key_table(&bytes[..42]).is_err());
}

/// The older tables of one installed world lack the service byte.
#[test]
fn older_lot_key_table_is_read_but_not_offered_for_edits() {
    let mut bytes = vec![2, 0];
    words(&mut bytes, &[1, 100, 3]);
    bytes.extend(71u64.to_le_bytes());
    bytes.extend(7u16.to_le_bytes());
    words(&mut bytes, &[0]);
    let older = bytes.clone();
    let keys = lot::parse_key_table(&older).unwrap();
    assert_eq!(keys.keys[&7].instance, 71);
    assert_eq!(keys.tail, [0; 4]);
    assert!(lot::parse_editable_key_table(&older).is_err());
    bytes[0] = 3;
    bytes.insert(2, 0);
    assert_eq!(
        lot::parse_editable_key_table(&bytes).unwrap().keys,
        keys.keys
    );
    bytes[0] = 4;
    assert!(lot::parse_key_table(&bytes).is_err());
}

#[test]
fn terrain_mask_checks_partial_blocks_at_the_texture_edges() {
    let mut bytes = Vec::new();
    words(&mut bytes, &[1, 9, 5, 16]);
    bytes.extend(
        [0u16, 0x8001, 0x8000, 0x8000, 0x8000, 0x8000]
            .into_iter()
            .flat_map(u16::to_le_bytes),
    );
    // Uniform values for every block come before the explicit sample blocks.
    bytes.extend(200..206);
    bytes.extend(0..16);
    let mask = lot::parse_terrain_mask(&bytes).unwrap();
    assert_eq!(mask.size, [9, 5]);
    assert_eq!(mask.explicit_blocks(), 1);
    assert_eq!(mask.block(0), Some(std::array::from_fn(|i| i as u8)));
    assert_eq!(mask.block(1), Some([201; 16]));
    assert_eq!(mask.block(5), Some([205; 16]));
    assert_eq!(mask.block(6), None);
    assert_eq!(mask.sample(2, 3), Some(14));
    assert_eq!(mask.sample(4, 0), Some(201));
    assert_eq!(mask.sample(8, 4), Some(205));
    assert_eq!(mask.sample(9, 4), None);
    assert!(lot::parse_terrain_mask(&bytes[..bytes.len() - 1]).is_err());
    bytes[16..18].copy_from_slice(&1u16.to_le_bytes());
    assert!(lot::parse_terrain_mask(&bytes).is_err());
}

#[test]
fn world_surface_uses_wide_selectors_and_round_trips_edge_blocks() {
    let mut bytes = Vec::new();
    words(
        &mut bytes,
        &[1, 5, 6, 16, 0x8000_0001, 0, 0x8000_0000, 0x8000_0000],
    );
    bytes.extend([6, 7, 8, 9]);
    bytes.extend(10..26);
    let map = lot::parse_world_surface_mask(&bytes).unwrap();
    assert_eq!(map.sample(2, 2), Some(6));
    assert_eq!(map.sample(4, 3), Some(22));
    assert_eq!(map.sample(4, 5), Some(9));
    assert_eq!(map.sample(1, 4), Some(8));
    assert_eq!(map.sample(5, 3), None);
    assert!(lot::parse_world_surface_mask(&bytes[..bytes.len() - 1]).is_err());
    bytes[20..24].copy_from_slice(&0x1_0000_u32.to_le_bytes());
    assert_eq!(
        lot::parse_world_surface_mask(&bytes).unwrap().sample(4, 3),
        None
    );
}

#[test]
fn terrain_layers_preserve_texture_order() {
    let mut bytes = Vec::new();
    words(&mut bytes, &[12, 2]);
    for (reference, count) in [(21u16, 100), (9, 20)] {
        bytes.extend(reference.to_le_bytes());
        words(&mut bytes, &[count]);
    }
    words(&mut bytes, &[u32::MAX, 2]);
    let header = lot::parse_terrain_layers(&bytes).unwrap();
    assert_eq!(header.version, 12);
    assert_eq!(header.layers[0].texture_ref, 21);
    assert_eq!(header.layers[1].coverage_count, 20);
    assert_eq!(header.trailer, [u32::MAX, 2]);
    assert!(header.segments.is_empty());
    for end in 0..bytes.len() {
        assert!(lot::parse_terrain_layers(&bytes[..end]).is_err());
    }
    let mut longer = bytes.clone();
    longer.extend([0; 4]);
    assert!(lot::parse_terrain_layers(&longer).is_err());
}

#[test]
fn version_13_terrain_layers_keep_two_trailer_words_even_when_empty() {
    let layers = [(31u16, 1700u32), (12, 52)];
    for records in [&layers[..0], &layers[..]] {
        let mut bytes = Vec::new();
        let count = records.len() as u32;
        words(&mut bytes, &[13, count]);
        for &(texture, coverage) in records {
            bytes.extend(texture.to_le_bytes());
            words(&mut bytes, &[coverage]);
        }
        words(&mut bytes, &[u32::MAX, count]);
        let parsed = lot::parse_terrain_layers(&bytes).unwrap();
        assert_eq!(parsed.version, 13);
        assert!(parsed.segments.is_empty());
        assert_eq!(parsed.trailer, [u32::MAX, count]);
        assert_eq!(
            parsed
                .layers
                .iter()
                .map(|layer| (layer.texture_ref, layer.coverage_count))
                .collect::<Vec<_>>(),
            records
        );
        for end in 0..bytes.len() {
            assert!(lot::parse_terrain_layers(&bytes[..end]).is_err());
        }
        bytes.push(0);
        assert!(lot::parse_terrain_layers(&bytes).is_err());
    }
}

#[test]
fn unknown_terrain_layer_versions_reject_an_otherwise_valid_header() {
    for version in [11, 15] {
        let mut bytes = Vec::new();
        words(&mut bytes, &[version, 0, u32::MAX, 0]);
        assert!(matches!(
            lot::parse_terrain_layers(&bytes),
            Err(lot::Error::Version { version: found, .. }) if found == version
        ));
    }
}

#[test]
fn version_14_terrain_layers_keep_segments_between_the_trailer_words() {
    let mut bytes = Vec::new();
    words(&mut bytes, &[14, 1]);
    bytes.extend(7u16.to_le_bytes());
    words(&mut bytes, &[30, 3, 0, 1]);
    let header = lot::parse_terrain_layers(&bytes).unwrap();
    assert_eq!(header.version, 14);
    assert_eq!(header.layers.len(), 1);
    assert_eq!(header.layers[0].texture_ref, 7);
    assert_eq!(header.trailer, [3, 1]);
    assert!(header.segments.is_empty());
    for end in 0..bytes.len() {
        assert!(lot::parse_terrain_layers(&bytes[..end]).is_err());
    }
    let mut lined = bytes[..18].to_vec();
    words(
        &mut lined,
        &[2, 0x0001_1000, 0x0001_0001, 0x0102_803f, 0x0102_9040, 1],
    );
    let header = lot::parse_terrain_layers(&lined).unwrap();
    assert_eq!(header.trailer, [3, 1]);
    assert_eq!(
        header.segments,
        [[[0, 17, 0], [1, 16, 0]], [[63, 40, 1], [64, 41, 1]]]
    );
    for end in 0..lined.len() {
        assert!(lot::parse_terrain_layers(&lined[..end]).is_err());
    }
    // The older versions have no room for a segment count.
    bytes[0] = 12;
    assert!(lot::parse_terrain_layers(&bytes).is_err());
    bytes[0] = 13;
    assert!(lot::parse_terrain_layers(&bytes).is_err());
}

#[test]
fn lot_height_grid_keeps_planes_separate() {
    let mut bytes = Vec::new();
    words(&mut bytes, &[1, 2, 2, 2]);
    bytes.extend(
        [-0.25f32, 0., 0.25, 0.5, 1., 1.25, 1.5, 1.75]
            .into_iter()
            .flat_map(f32::to_le_bytes),
    );
    let grid = lot::parse_height_grid(&bytes).unwrap();
    assert_eq!(grid.size, [2, 2]);
    assert_eq!(
        grid.level(0).unwrap().collect::<Vec<_>>(),
        [-0.25, 0., 0.25, 0.5]
    );
    assert_eq!(
        grid.level(1).unwrap().collect::<Vec<_>>(),
        [1., 1.25, 1.5, 1.75]
    );
    assert!(grid.level(2).is_none());
    assert_eq!(grid.sample(1, 0, 1), Some(1.25));
    assert_eq!(grid.sample(1, 1, 0), Some(1.5));
    bytes[16..20].copy_from_slice(&f32::NAN.to_le_bytes());
    assert!(lot::parse_height_grid(&bytes).is_err());
}

#[test]
fn lot_object_container_checks_record_region_and_reads_component_versions() {
    let transform = 0x54cb_7ebb;
    let mut records = 0x1122u64.to_le_bytes().to_vec();
    words(&mut records, &[10, 1, transform]);
    records.extend([90u16, 1, 93].into_iter().flat_map(u16::to_le_bytes));
    records.extend(
        [4f32, 5., 6., 0., 0., 0., 1.]
            .into_iter()
            .flat_map(f32::to_le_bytes),
    );
    records.extend(0x3344u64.to_le_bytes());
    words(&mut records, &[0x5566]);
    records.extend([2, 1]);
    words(&mut records, &[0]); // Region trailer.
    let mut bytes = Vec::new();
    words(&mut bytes, &[20, 1, types::OBJK, 0, 1, types::VPXY, 0]);
    words(
        &mut bytes,
        &[1f32.to_bits(), 2f32.to_bits(), 3f32.to_bits(), 0],
    );
    let trailer_offset = 64 + records.len() as u32 + 12;
    words(
        &mut bytes,
        &[trailer_offset, 28, u32::MAX, records.len() as u32, 1],
    );
    bytes.extend(records);
    words(&mut bytes, &[transform, 4, 3 << 16]);
    bytes.extend(b"NOBJ");
    bytes.extend([0; 24]);

    let lot = lot::parse_placements(&bytes).unwrap();
    assert_eq!(lot.origin, [1., 2., 3.]);
    assert_eq!(lot.record_count, 1);
    assert_eq!(lot.component_versions[&transform], 3);
    let (object, remaining) = lot::parse_placement_prefix(lot.records).unwrap();
    assert_eq!(object.id, 0x1122);
    assert_eq!(object.components, [transform]);
    assert_eq!(
        [object.catalog_ref, object.preset_ref, object.visual_ref],
        [90, 1, 93]
    );
    assert_eq!(remaining.len(), 46);
    let keys = lot::KeyTable {
        keys: Default::default(),
        tail: &[],
    };
    let mut decoded = Vec::new();
    lot.read_records(&keys, |record| decoded.push(record))
        .unwrap();
    let pose = decoded[0].transform.as_ref().unwrap();
    assert_eq!(pose.position, [4., 5., 6.]);
    assert_eq!(pose.rotation, [0., 0., 0., 1.]);
    assert_eq!(
        pose.parent,
        Some(lot::ParentSlot {
            object_id: 0x3344,
            slot_hash: 0x5566,
            flags: [2, 1],
        })
    );
    assert!(lot::parse_placements(&bytes[..bytes.len() - 1]).is_err());

    let mut saved = bytes[..trailer_offset as usize].to_vec();
    saved[44..52].fill(0);
    saved[52..56].copy_from_slice(&123u32.to_le_bytes());
    let lot = lot::parse_placements(&saved).unwrap();
    assert_eq!(lot.record_count, 1);
    assert_eq!(lot.component_versions[&transform], 3);
    lot.read_records(&keys, |record| assert_eq!(record.prefix.id, 0x1122))
        .unwrap();

    assert!(lot::parse_placements(&saved[..saved.len() - 1]).is_err());
    saved[48..52].copy_from_slice(&28u32.to_le_bytes());
    assert!(lot::parse_placements(&saved).is_err());
    saved[48..52].fill(0);
    saved[44..48].copy_from_slice(&trailer_offset.to_le_bytes());
    assert!(lot::parse_placements(&saved).is_err());
}

/// An empty container with the table a lot of an installed world can bring.
fn container_with_natives(group: u32, natives: &[u8]) -> Vec<u8> {
    let mut bytes = Vec::new();
    words(&mut bytes, &[20, 1, types::OBJK, 0, 1, types::VPXY, 0]);
    words(&mut bytes, &[0; 4]);
    let length = u32::try_from(natives.len()).unwrap();
    words(&mut bytes, &[68, length, group, 4, 0, u32::MAX]);
    bytes.extend(natives);
    bytes
}

fn two_natives() -> Vec<u8> {
    let mut bytes = b"NOBJ".to_vec();
    words(&mut bytes, &[0x101, 2, 28, 0, 44, 44]);
    words(&mut bytes, &[0x2860_b6d5, 0, 0x0535_970a, 3]);
    bytes.extend([1, 2, 3, 4, 5]);
    bytes
}

#[test]
fn lot_object_container_keeps_its_own_native_table_and_group_record() {
    let bytes = container_with_natives(u32::MAX, &two_natives());
    let lot = lot::parse_placements(&bytes).unwrap();
    assert_eq!(lot.group_record, None);
    let natives = lot.native_payloads().unwrap().unwrap();
    let bodies: Vec<_> = natives
        .iter()
        .map(|(at, row)| (at, row.type_id, row.bytes))
        .collect();
    assert_eq!(
        bodies,
        [
            (0, 0x2860_b6d5, &[1u8, 2, 3][..]),
            (1, 0x0535_970a, &[4, 5][..]),
        ]
    );

    let bytes = container_with_natives(0, &two_natives());
    let lot = lot::parse_placements(&bytes).unwrap();
    assert_eq!(lot.group_record, Some(0));

    let mut saved = container_with_natives(7, &[]);
    saved[44..48].fill(0);
    let lot = lot::parse_placements(&saved).unwrap();
    assert_eq!(lot.group_record, Some(7));
    assert!(lot.native_payloads().unwrap().is_none());
}

#[test]
fn lot_object_container_rejects_a_damaged_native_table() {
    let natives = two_natives();
    let mut other_tag = natives.clone();
    other_tag[0] = b'X';
    assert!(lot::parse_placements(&container_with_natives(0, &other_tag)).is_err());
    assert!(lot::parse_placements(&container_with_natives(0, &natives[..27])).is_err());

    let mut gap = container_with_natives(0, &natives);
    gap[44] -= 1;
    assert!(lot::parse_placements(&gap).is_err());

    let mut outside = natives;
    outside[40] = 6;
    let bytes = container_with_natives(0, &outside);
    let lot = lot::parse_placements(&bytes).unwrap();
    assert!(lot.native_payloads().is_err());
}

#[test]
#[ignore = "requires OPENHOOD_SAVED_LOT_PACKAGE with the Aurora Skies P01 save"]
fn reads_saved_aurora_skies_lot_placements() -> Result<(), Box<dyn std::error::Error>> {
    let path = std::env::var_os("OPENHOOD_SAVED_LOT_PACKAGE")
        .ok_or("set OPENHOOD_SAVED_LOT_PACKAGE to the saved Aurora Skies NHD")?;
    let package = oh_dbpf::Package::open(std::path::Path::new(&path))?;
    let key: oh_dbpf::Tgi = "D063545B:00000000:AE66005049690AF0".parse()?;
    let read = |key| {
        let entry = package
            .entries()
            .iter()
            .find(|entry| entry.tgi == key)
            .ok_or(oh_dbpf::DbpfError::OutOfBounds("saved lot resource"))?;
        package.read(entry)
    };
    let descriptor_data = read(key)?;
    let descriptor = lot::parse_description(&descriptor_data)?;
    let object_data = read(lot::companion_key(key, types::LOT_OBJECTS))?;
    let placements = lot::parse_placements(&object_data)?;
    let keys_data = read(oh_dbpf::Tgi {
        group: 0x00f0_b54d,
        ..lot::companion_key(key, types::LOT_KEYS)
    })?;
    let keys = lot::parse_key_table(&keys_data)?;
    assert_eq!(placements.origin, descriptor.origin);
    assert_eq!(placements.heading, descriptor.heading);
    assert_eq!(placements.record_count, 601);
    let mut records = 0;
    let mut catalog_transforms = 0;
    let result = placements.read_records(&keys, |placement| {
        records += 1;
        if placement.transform.is_some()
            && keys
                .keys
                .get(&placement.prefix.catalog_ref)
                .is_some_and(|key| key.type_id == types::OBJD)
        {
            catalog_transforms += 1;
        }
    });
    println!("Read {records} records with {catalog_transforms} catalog transforms");
    result?;
    assert_eq!(records, 601);
    assert_eq!(catalog_transforms, 598);
    Ok(())
}

fn descriptor(version: u16) -> Vec<u8> {
    descriptor_with(version, 1, 9)
}

fn descriptor_with(version: u16, class: u32, subtype: u32) -> Vec<u8> {
    let mut bytes = version.to_le_bytes().to_vec();
    bytes.extend(
        [11u64, 22, 0x1_0000_0003]
            .into_iter()
            .flat_map(u64::to_le_bytes),
    );
    words(&mut bytes, &[2]);
    bytes.extend([b'O', 0, b'H', 0]);
    if version >= 32 {
        bytes.extend([0; 8]);
    }
    bytes.extend([10f32, 2., -15., 1.].into_iter().flat_map(f32::to_le_bytes));
    words(&mut bytes, &[25, 40]);
    // Level range, two floats, the display level and a word.
    bytes.extend([0; 16]);
    words(&mut bytes, &[3]);
    bytes.extend([0; 4]);
    words(&mut bytes, &[1]);
    bytes.extend([b'N', 0]);
    words(&mut bytes, &[0, 1]);
    bytes.extend([b'A', 0]);
    words(&mut bytes, &[class]);
    if version >= 35 {
        words(&mut bytes, &[subtype]);
    }
    words(&mut bytes, &[7.25f32.to_bits(), 0.75f32.to_bits(), 9]);
    if version >= 34 {
        bytes.push(0); // Build and buy disabled.
    }
    if version >= 43 {
        bytes.extend([0; 8]);
    }
    if version >= 58 {
        bytes.push(0);
    }
    if version >= 60 {
        bytes.extend([0; 4]);
    }
    if version >= 62 {
        bytes.push(1); // Houseboat.
    }
    bytes.extend([7, 8]);
    bytes
}

fn words(bytes: &mut Vec<u8>, values: &[u32]) {
    bytes.extend(values.iter().copied().flat_map(u32::to_le_bytes));
}

proptest! {
    #[test]
    fn arbitrary_lot_resources_do_not_panic(bytes in prop::collection::vec(any::<u8>(), 0..600)) {
        let _ = lot::parse_description(&bytes);
        let _ = lot::parse_compositor(&bytes);
        let _ = lot::parse_roof(&bytes);
        let _ = lot::parse_walls(&bytes);
        let _ = lot::parse_wall_edge_attributes(&bytes);
        let _ = lot::parse_key_table(&bytes);
        let _ = lot::parse_terrain_layers(&bytes);
        let _ = lot::parse_terrain_mask(&bytes);
        if let Ok(map) = lot::parse_world_surface_mask(&bytes) {
            let _ = map.sample(u32::MAX - 1, 1);
            let _ = map.block(0);
        }
        let _ = lot::parse_height_grid(&bytes);
        let _ = lot::room_grid::parse(&bytes);
        let _ = lot::room_grid::parse_index(&bytes);
        let _ = lot::parse_floor_flags(&bytes);
        let _ = lot::parse_floor_patterns(&bytes);
        let _ = lot::parse_wall_finish_palette(&bytes);
        let _ = lot::parse_floor_finish_palette(&bytes);
        let _ = lot::parse_compositor_presets(&bytes);
        let keys = lot::KeyTable { keys: Default::default(), tail: &[] };
        let _ = lot::parse_compositor_rules(&bytes, &keys);
        if let Ok(placements) = lot::parse_placements(&bytes) {
            let _ = placements.parse_texture_rules(&keys);
            let _ = placements.read_records(&keys, |_| {});
        }
        let _ = lot::parse_placement_prefix(&bytes);
        let _ = lot::world_ground::parse_layer_table(&bytes);
        let _ = lot::world_ground::parse_blend_map(&bytes);
        let _ = oh_formats::animated_texture::parse(&bytes);
        let _ = oh_formats::speedtree::billboard(&bytes, 0);
        if let Ok(rcol) = oh_formats::rcol::parse(&bytes) {
            let _ = oh_formats::slots::parse_containment(&rcol);
        }
        let _ = lot::floors::HeightGrid::parse(&bytes);
        let _ = lot::floors::TerrainGrid::parse(&bytes);
    }
}
#[test]
fn samples_lot_floor_triangles_and_selects_a_level() {
    use oh_formats::lot::floors::HeightGrid;

    let mut data = Vec::new();
    for field in [1_u32, 2, 2, 3] {
        data.extend(field.to_le_bytes());
    }
    for height in [
        -3.0_f32, -3.0, -3.0, -3.0, 0.0, 1.0, 2.0, 6.0, 3.0, 5.0, 5.0, 4.0,
    ] {
        data.extend(height.to_le_bytes());
    }
    let grid = HeightGrid::parse(&data).unwrap();
    assert_eq!(grid.dimensions(), [2, 2, 3]);
    assert_eq!(grid.height([0.75, 0.25], 1), Some(2.5));
    assert_eq!(grid.height([0.25, 0.75], 1), Some(2.0));
    assert_eq!(grid.height([0.25, 0.25], 2), Some(4.0));
    assert_eq!(grid.height([0.75, 0.75], 2), Some(4.5));
    assert_eq!(grid.height([1.0, 1.0], 1), Some(6.0));
    assert_eq!(grid.vertex([1, 0], 2), Some(5.0));
    assert_eq!(grid.vertex([0, 2], 0), None);
    assert_eq!(grid.level_at([0.75, 4.45, 0.75], -1, Some(4.0)), Some(1));
    assert_eq!(grid.level_at([0.75, 4.45, 0.75], -1, Some(4.5)), Some(0));
    assert_eq!(grid.level_at([0.25, -4.0, 0.25], -1, None), Some(-1));
    assert_eq!(grid.level_at([0.0, f32::NAN, 0.0], -1, None), None);
    assert_eq!(grid.nearest_level([0.0, 1.5, 0.0], -1, Some(-1.0)), Some(0));
    assert_eq!(
        grid.nearest_level([0.0, 1.51, 0.0], -1, Some(-1.0)),
        Some(1)
    );
    assert_eq!(grid.nearest_level([0.0, 1.51, 0.0], -1, Some(0.5)), Some(0));
    assert!(HeightGrid::parse(&data[..data.len() - 1]).is_err());
}

#[test]
fn samples_lot_terrain_along_its_fixed_diagonal() {
    use oh_formats::lot::floors::TerrainGrid;

    let mut data = Vec::new();
    for field in [1_u32, 2, 2] {
        data.extend(field.to_le_bytes());
    }
    for height in [3.0_f32, 5.0, 5.0, 4.0] {
        data.extend(height.to_le_bytes());
    }
    let grid = TerrainGrid::parse(&data).unwrap();
    assert_eq!(grid.dimensions(), [2, 2]);
    assert_eq!(grid.height([0.25, 0.25]), Some(3.25));
    assert!((grid.height([0.4, 0.75]).unwrap() - 4.1).abs() < 1e-7);
    assert_eq!(grid.height([1.0, 1.0]), Some(4.0));
    assert_eq!(grid.height([1.01, 0.0]), None);
    assert_eq!(grid.vertex([0, 1]), Some(5.0));
    assert_eq!(grid.vertex([1, 1]), Some(4.0));
    assert_eq!(grid.vertex([2, 0]), None);
    assert!(TerrainGrid::parse(&data[..data.len() - 2]).is_err());
}

#[test]
fn reads_floor_pattern_tiles_by_layer_x_and_z() {
    use oh_formats::lot::floors::PatternLayer;

    let mut data = Vec::new();
    for field in [1_u32, 2, 3, 2] {
        data.extend(field.to_le_bytes());
    }
    for tile in 0..12_u16 {
        for corner in 0..4 {
            data.extend((tile * 10 + corner).to_le_bytes());
        }
    }
    let layer = PatternLayer::parse(&data).unwrap();
    assert_eq!(layer.dimensions(), [2, 3, 2]);
    assert_eq!(layer.tile([0, 0], 0), Some([0, 1, 2, 3]));
    assert_eq!(layer.tile([1, 2], 0), Some([50, 51, 52, 53]));
    assert_eq!(layer.tile([0, 1], 1), Some([70, 71, 72, 73]));
    assert_eq!(layer.tile([2, 0], 0), None);
    assert_eq!(layer.tile([0, 0], 2), None);
    assert!(PatternLayer::parse(&data[..data.len() - 1]).is_err());
}

#[test]
#[ignore = "requires the Aurora Skies P01 saved world"]
fn selects_saved_junkyard_levels_from_lot_elevations() {
    use lot::floors::{height_grid_key, terrain_grid_key, HeightGrid, TerrainGrid};
    use oh_dbpf::{Package, Tgi};

    let path = std::env::var_os("OPENHOOD_TEST_SAVE_WORLD").expect("set OPENHOOD_TEST_SAVE_WORLD");
    let package = Package::open(std::path::PathBuf::from(path)).unwrap();
    let id = 0xae66_0050_4969_0af0;
    let read = |key| {
        package
            .read(
                package
                    .entries()
                    .iter()
                    .find(|entry| entry.tgi == key)
                    .unwrap(),
            )
            .unwrap()
    };
    let lot_key = |type_id, group| Tgi {
        type_id,
        group,
        instance: id,
    };
    let description = read(lot_key(oh_formats::types::LDES, 0));
    let description = lot::parse_description(&description).unwrap();
    let floors = read(height_grid_key(id));
    let floors = HeightGrid::parse(&floors).unwrap();
    let terrain = read(terrain_grid_key(id));
    let terrain = TerrainGrid::parse(&terrain).unwrap();
    assert_eq!(floors.dimensions(), [65, 65, 5]);
    assert_eq!(terrain.dimensions(), [65, 65]);
    let keys = read(lot_key(0x05ed_1226, 0x00f0_b54d));
    let keys = lot::parse_key_table(&keys).unwrap();
    let placements = read(lot_key(0x4d1a_5589, 0));
    let mut saved = Vec::new();
    lot::parse_placements(&placements)
        .unwrap()
        .read_records(&keys, |object| {
            if let (Some(transform), Some(location)) = (object.transform, object.location) {
                if transform.parent.is_none() && location.flags == 0x82 {
                    saved.push((object.prefix.id, transform.position, location.level));
                }
            }
        })
        .unwrap();
    let (sin, cos) = description.heading.sin_cos();
    assert!(saved.len() >= 12);
    for (guid, world, expected) in saved.into_iter().take(12) {
        let [x, y, z] = std::array::from_fn(|axis| world[axis] - description.origin[axis]);
        let [x, z] = [cos * x - sin * z, sin * x + cos * z];
        let ground = terrain.height([x, z]).unwrap();
        let level = floors.level_at([x, y, z], description.level_range[0], Some(ground));
        assert_eq!(level, Some(expected), "saved placement {guid:016X}");
    }
}
