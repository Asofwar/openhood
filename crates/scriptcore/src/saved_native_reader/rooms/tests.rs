use super::*;

fn grid(size: [u32; 3], labels: &[[i16; 4]]) -> Vec<u8> {
    [1, size[0], size[1], size[2]]
        .into_iter()
        .flat_map(u32::to_le_bytes)
        .chain(labels.iter().flatten().flat_map(|v| v.to_le_bytes()))
        .collect()
}

#[test]
fn room_position_uses_the_named_lot_signed_cell_and_requested_definition() -> Result<()> {
    use crate::{
        route_search::{height::terrain::Terrain, world_lot::tests::lot_package},
        save_resource_scope::mount_saved_world,
        saved_lot_groups::SavedLotBinding,
        saved_native_reader::{routes::direct_test::flat_ground, SavedNativeReader, TEST_WORLD},
        saved_world_routing::routing_fixture,
    };
    use oh_world::native_objects::NativeObjects;

    let id = 0x1234_0000_0000_0077;
    let base = lot_package(0., [0, 0]);
    let mut writer = oh_dbpf::PackageWriter::new();
    for entry in base.entries() {
        let mut key = entry.tgi;
        if key == lot::rooms::resource_key(0x77) {
            continue;
        }
        key.instance = id;
        let mut bytes = base.read(entry)?;
        if key.type_id == types::LDES {
            bytes.to_mut()[38..42].copy_from_slice(&(-256_f32).to_le_bytes());
        }
        writer.add(key, &bytes, false)?;
    }
    for definition in 0..4 {
        let mut labels = [[0; 4]; 8];
        labels[0] = [11, 12, 13, -2];
        labels[4] = [21 + definition as i16, 22, 23, 24];
        writer.add(
            lot::rooms::definition_key(id, definition),
            &grid([2, 2, 2], &labels),
            false,
        )?;
    }
    let (ground, map) = flat_ground();
    let mut routing = routing_fixture(0, false);
    routing.terrain = Terrain::read(&ground, &ground, &map)?;
    routing.heightmap = map;
    routing.extents = Some([0., 0., 16., 16.]);
    let _guard = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let _mount = mount_saved_world(Package::from_bytes(writer.finish()?)?.into(), None, None)?;
    let at = |x: f32, y, z, definition| at_position(id, [x - 256., y, z], definition);
    assert_eq!(at(0.75, 5., 0.125, 0), -1);
    let reader = SavedNativeReader::mount(
        NativeObjects::from_saved([])?,
        [],
        vec![],
        1,
        vec![SavedLotBinding {
            id,
            editable: 1,
            reserved: 0,
        }],
        Default::default(),
        Some(routing),
    )?;
    assert_eq!(at_position(0, [-255.25, 5., 0.125], 0), -1);
    assert_eq!(at_position(0x77, [-255.25, 5., 0.125], 0), -1);
    assert_eq!(at(0.75, 6.5, 0.125, 0), 11);
    assert_eq!(at(0.75, 6.5, 0.25, 0), 12);
    assert_eq!(at(0.5, 6.5, 0.5, 0), 13);
    assert_eq!(at(0.25, 6.5, 0.25, 0), -2);
    assert_eq!(at(1.5, 6.5, 0.5, 0), 0);
    for (definition, room) in [(0, 21), (1, 22), (2, 23), (3, 24), (-1, 23), (4, 23)] {
        assert_eq!(at(0.75, 6.625, 0.125, definition), room);
    }
    assert_eq!(at(-0.125, 5., 0.25, 0), -1);
    assert_eq!(at(2., 5., 0.25, 0), -1);
    // The same signed cell over terrain at Y=1 has its midpoint at 2.5.
    assert_eq!(at(256.75, 2.5, 0.125, 0), 11);
    assert_eq!(at(256.75, 2.625, 0.125, 0), 21);
    assert!(reader.unsupported_calls()?.is_empty());
    Ok(())
}

#[test]
fn connected_area_uses_a_signed_room_or_the_exterior_level() {
    assert_eq!(routing_area(0, -3), 1);
    assert_eq!(routing_area(0x1_0000, 1), 5);
    assert_eq!(routing_area(10, -3), 26);
    assert_eq!(routing_area(0xffff, 2), u16::MAX);
    assert_eq!(routing_area(i32::from(i16::MIN), 0), u16::MAX);
}

#[test]
fn inside_rooms_keep_bucket_order_and_the_first_tile_on_the_lowest_level() {
    // Four distinct labels grow the hash table to five buckets. Room 7
    // precedes room 2 in the same bucket, because it was inserted last.
    let data = grid(
        [2, 2, 2],
        &[
            [0, 0, 0, 0],
            [2, 2, 2, 2],
            [2, 2, 2, 2],
            [7, 7, 3, 3],
            [2, 2, 2, 2],
            [0, 0, 0, 0],
            [0, 0, 0, 0],
            [0, 0, 0, 0],
        ],
    );
    let grid = lot::room_grid::parse(&data).unwrap();
    assert_eq!(inside_ids(&grid, 0, 0, None).unwrap(), [7, 2, 3]);
    assert!(inside_ids(&grid, 0, 1, None).unwrap().is_empty());
    assert!(inside_ids(&grid, -1, -1, None).unwrap().is_empty());
    let mut mask = [1u32, 2, 2, 1]
        .into_iter()
        .flat_map(u32::to_le_bytes)
        .collect::<Vec<_>>();
    mask.extend([0, 0, 1, 8]);
    let basement = floors::FloorMask::parse_basement(&mask).unwrap();
    // First tile of 2 is at (1,0). Room 7 occupies the two low bits,
    // so the basement covers only room 3 on their shared tile.
    assert_eq!(inside_ids(&grid, -1, -1, Some(&basement)).unwrap(), [2, 3]);
}

#[test]
fn inside_excludes_absent_and_exterior_and_sign_extends_the_other_ids() {
    let data = grid([1, 1, 1], &[[-1, -2, 0, 0]]);
    let grid = lot::room_grid::parse(&data).unwrap();
    assert_eq!(inside_ids(&grid, 0, 0, None).unwrap(), [u32::MAX - 1]);
}

/// A small product with an empty inline preset list and one reference.
fn finish(surface: u32) -> Vec<u8> {
    finish_with_material(surface, "")
}

pub(super) fn finish_with_material(surface: u32, material: &str) -> Vec<u8> {
    let mut bytes = [13u32, 0, 20, 0, 15]
        .into_iter()
        .flat_map(u32::to_le_bytes)
        .collect::<Vec<_>>();
    bytes.extend([0; 16 + 2 + 13 + 8 + 1 + 4 + 4 + 1 + 1 + 4 + 1 + 1 + 4]);
    bytes.extend([1u32, 0, 4].into_iter().flat_map(u32::to_le_bytes));
    let name = material
        .encode_utf16()
        .flat_map(u16::to_be_bytes)
        .collect::<Vec<_>>();
    assert!(name.len() < 128);
    bytes.push(name.len() as u8);
    bytes.extend(name);
    bytes.extend([surface, 0].into_iter().flat_map(u32::to_le_bytes));
    let offset = bytes.len() as u32 - 8;
    bytes[4..8].copy_from_slice(&offset.to_le_bytes());
    bytes.extend(1u32.to_le_bytes());
    bytes.extend([0; 16]);
    bytes
}

#[test]
fn room_information_separates_sectors_from_tiles_and_uses_the_first_standard_room() {
    let base = crate::route_search::world_lot::tests::lot_package(0., [9, 0]);
    let mut writer = oh_dbpf::PackageWriter::new();
    let id = 0x77;
    for entry in base
        .entries()
        .iter()
        .filter(|entry| entry.tgi != floors::floor_pattern_key(id))
    {
        writer
            .add(entry.tgi, &base.read(entry).unwrap(), false)
            .unwrap();
    }
    let key = |type_id, group| Tgi {
        type_id,
        group,
        instance: id,
    };
    let labels = grid(
        [2, 2, 2],
        &[
            [11, 0, 0, 0],
            [11, 11, 11, 0],
            [11, 0, 0, 0],
            [0; 4],
            [0; 4],
            [0; 4],
            [0; 4],
            [0; 4],
        ],
    );
    writer
        .add(lot::rooms::definition_key(id, 2), &labels, false)
        .unwrap();
    let mut patterns = [[0i16; 4]; 18];
    patterns[0] = [2, 0, 0, 0];
    patterns[1] = [3, 1, 0, 2];
    patterns[3] = [4, 0, 0, 0];
    writer
        .add(
            floors::floor_pattern_key(id),
            &grid([3, 3, 2], &patterns),
            false,
        )
        .unwrap();
    let mut palette = [4u32, 0, 0, 0, 0, 4]
        .into_iter()
        .flat_map(u32::to_le_bytes)
        .collect::<Vec<_>>();
    for i in 1..=4u16 {
        palette.extend([i, 4, 4, 4].into_iter().flat_map(u16::to_le_bytes));
        palette.extend([u32::from(i), 1].into_iter().flat_map(u32::to_le_bytes));
    }
    writer
        .add(key(0x0553_ead4, 0x0093_d9d1), &palette, false)
        .unwrap();
    let mut keys = vec![3, 0, 0, 4, 0, 0, 0];
    let product = oh_formats::catalog_wall::FINISH_TYPE;
    for (index, kind, instance) in [
        (1u16, 0xdeadu32, 0xdeadu64),
        (2, product, 2),
        (3, product, 3),
        (4, 0, 0),
    ] {
        keys.extend(kind.to_le_bytes());
        keys.extend(0u32.to_le_bytes());
        keys.extend(instance.to_le_bytes());
        keys.extend(index.to_le_bytes());
        if kind == product {
            let surface = if index == 2 { 0 } else { 2 };
            writer
                .add(
                    Tgi {
                        type_id: kind,
                        group: 0,
                        instance,
                    },
                    &finish(surface),
                    false,
                )
                .unwrap();
        }
    }
    writer.add(key(types::LOT_KEYS, 0), &keys, false).unwrap();
    let mut state = [1u32, 2, 2, 2]
        .into_iter()
        .flat_map(u32::to_le_bytes)
        .collect::<Vec<_>>();
    let mut masks = state.clone();
    state.extend([3, 1, 2, 3, 0, 0, 0, 0]);
    masks.extend(
        [0u16, 0x8000, 1, 0, 0, 0, 0, 0]
            .into_iter()
            .flat_map(u16::to_le_bytes),
    );
    writer
        .add(key(types::LOT_GRID, 0x0033_3e35), &state, false)
        .unwrap();
    writer
        .add(key(types::LOT_GRID, 0x0033_3e36), &masks, false)
        .unwrap();
    writer
        .add(
            lot::rooms::classification_key(id),
            &[13, 0, 1, 0, 0, 0, 9, 0, 0, 0, 0, 0],
            false,
        )
        .unwrap();
    let package = Package::from_bytes(writer.finish().unwrap()).unwrap();
    let lot = Lot::read(&package, id).unwrap();
    let features = features::Grid::read(&lot).unwrap();
    let data = information::read(&lot, &features, 11, 2).unwrap();
    let words = data
        .chunks_exact(4)
        .map(|b| u32::from_le_bytes(b.try_into().unwrap()))
        .collect::<Vec<_>>();
    assert_eq!(words, [5, 0.4f32.to_bits(), 0.2f32.to_bits(), 1, 2, 1]);
    assert_eq!(information::read(&lot, &features, 12, 2).unwrap(), [0; 24]);
    assert_eq!(information::read(&lot, &features, 11, 0).unwrap(), [0; 24]);
}

/// The towns of the base game come from a time without platforms.
#[test]
fn a_lot_of_an_earlier_version_has_no_platform_rooms() {
    let id = 0x77;
    let lot = |version: u8| {
        let lists = vec![version, 0, 0, 0, 0, 0, 0, 0, 0, 0];
        crate::route_search::world_lot::tests::lot_package(0., [9, 0])
            .with_overlay([(lot::rooms::classification_key(id), Some(lists))])
            .unwrap()
    };
    let room = |package, tile, definition| {
        crate::save_handles::room_at_lot_tile(package, id, tile, 0, definition).ok()
    };
    let old = lot(9);
    assert_eq!(room(&old, [1, 1], 3), Some(0));
    assert_eq!(room(&old, [2, 1], 3), Some(-1));
    let platforms = Lot::read(&old, id).unwrap().grid(3).unwrap();
    assert!(platforms[16..].iter().all(|&byte| byte == 0));
    // An old house brings no such grid and takes away the one of the lot.
    let grid = [1_u32, 2, 2, 2].map(u32::to_le_bytes).concat();
    let grid = [grid, [9, 0].repeat(32)].concat();
    let key = lot::rooms::definition_key(id, 3);
    let placed = old.with_overlay([(key, Some(grid))]).unwrap();
    assert_eq!(room(&placed, [1, 1], 3), Some(9));
    let placed = placed.with_overlay([(key, None)]).unwrap();
    assert_eq!(room(&placed, [1, 1], 3), Some(0));
    // The other grids are as old as the lots, and later lots have all four.
    assert_eq!(room(&old, [1, 1], 2), None);
    assert_eq!(room(&lot(13), [1, 1], 3), None);
}

/// Room 0 stands only for a grid that is not there.
#[test]
fn a_damaged_platform_grid_of_an_old_lot_stays_an_error() -> Result<()> {
    let id = 0x77;
    let key = lot::rooms::definition_key(id, lot::rooms::PLATFORM);
    let mut writer = oh_dbpf::PackageWriter::new();
    writer.add(
        lot::rooms::classification_key(id),
        &[9, 0, 0, 0, 0, 0, 0, 0, 0, 0],
        false,
    )?;
    writer.add(key, &[0; 512], true)?;
    let mut bytes = writer.finish()?;
    let whole = Package::from_bytes(bytes.clone())?;
    let read = |package: &Package| {
        crate::save_handles::room_grid(package, id, lot::rooms::PLATFORM, [2, 2, 2])
            .map(|grid| grid.len())
            .ok()
    };
    assert_eq!(read(&whole), Some(512));
    let entry = whole.entries().iter().find(|entry| entry.tgi == key);
    let start = entry.context("missing grid")?.offset as usize;
    bytes[start..start + 8].fill(0xff);
    assert_eq!(read(&Package::from_bytes(bytes)?), None);
    Ok(())
}

/// Exercise construction data without mounting scripts or starting a world.
#[test]
#[ignore = "requires an installed game and OPENHOOD_TEST_ROUTE_WORLD"]
fn installed_lot_rooms() -> Result<()> {
    let package = Package::open(
        std::env::var_os("OPENHOOD_TEST_ROUTE_WORLD").context("missing test world")?,
    )?;
    let mut lots = 0usize;
    let mut rooms = 0usize;
    let mut carpeted = 0usize;
    for entry in package
        .entries()
        .iter()
        .filter(|e| e.tgi.type_id == types::LOT_LOCATION)
    {
        let id = entry.tgi.instance;
        let lot = Lot::read(&package, id)?;
        let bytes = lot.grid(2)?;
        let grid = lot::room_grid::parse(&bytes)?;
        let mut members = Vec::new();
        for level in lot.levels[0].max(0)..=lot.levels[1] {
            members.extend(inside_ids(&grid, lot.levels[0], level, None)?);
        }
        let features = features::Grid::read(&lot)?;
        lots += 1;
        for room in members {
            let data = information::read(&lot, &features, room as i16, 2)?;
            let word = |i: usize| u32::from_le_bytes(data[i * 4..i * 4 + 4].try_into().unwrap());
            let (covered, carpet) = (f32::from_bits(word(1)), f32::from_bits(word(2)));
            assert!((0.0..=1.0).contains(&covered));
            assert!((0.0..=covered).contains(&carpet));
            assert!(word(5) <= 7);
            rooms += 1;
            carpeted += usize::from(carpet > 0.);
        }
    }
    eprintln!("Room queries checked {lots} lots, {rooms} rooms, {carpeted} carpeted");
    ensure!(rooms > 0, "no rooms in test world");
    Ok(())
}
