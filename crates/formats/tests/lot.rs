use oh_formats::lot;
use proptest::prelude::*;

#[test]
fn roof_versions_preserve_directed_corners_and_require_complete_records() {
    for (version, header_tail) in [(4u32, 5), (6, 10)] {
        let mut bytes = version.to_le_bytes().to_vec();
        bytes.extend([5u16, 9].into_iter().flat_map(u16::to_le_bytes));
        bytes.extend(0.5f32.to_le_bytes());
        bytes.resize(bytes.len() + header_tail, 0x55);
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
    for version in [31u16, 32, 35, 39, 43, 45, 69] {
        let bytes = descriptor(version);
        let lot = lot::parse_description(&bytes).unwrap();
        assert_eq!(lot.version, version);
        assert_eq!(lot.dimensions, [25, 40]);
        assert_eq!(lot.origin, [10., 2., -15.]);
        assert_eq!(lot.heading, 1.);
        assert_eq!(lot.class, 1);
        assert_eq!(lot.subtype, (version >= 43).then_some(9));
        assert_eq!(lot.tail, [7, 8]);
        assert_eq!(lot.text_keys, ["N", "", "A"]);
        for end in 0..bytes.len() - 2 {
            assert!(lot::parse_description(&bytes[..end]).is_err());
        }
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

fn descriptor(version: u16) -> Vec<u8> {
    let mut bytes = version.to_le_bytes().to_vec();
    bytes.extend([0; 24]);
    words(&mut bytes, &[2]);
    bytes.extend([b'O', 0, b'H', 0]);
    if version >= 32 {
        bytes.extend([0; 8]);
    }
    bytes.extend([10f32, 2., -15., 1.].into_iter().flat_map(f32::to_le_bytes));
    words(&mut bytes, &[25, 40]);
    bytes.extend([0; 24]);
    words(&mut bytes, &[1]);
    bytes.extend([b'N', 0]);
    words(&mut bytes, &[0, 1]);
    bytes.extend([b'A', 0]);
    words(&mut bytes, &[1]);
    if version >= 43 {
        words(&mut bytes, &[9]);
    }
    bytes.extend([0; 12]);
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
