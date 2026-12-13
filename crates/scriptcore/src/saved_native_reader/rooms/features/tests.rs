use super::*;
use crate::{
    route_search::world_lot::tests::lot_package,
    save_resource_scope::mount_saved_world,
    saved_lot_groups::SavedLotBinding,
    saved_native_reader::{SavedNativeReader, TEST_WORLD},
};
use oh_dbpf::PackageWriter;
use oh_world::native_objects::NativeObjects;

const ID: u64 = 0x8111_2222_3333_0077;

fn location(x: i32, z: i32, level: i8) -> [u8; 12] {
    let mut bytes = [0xcc; 12];
    bytes[..4].copy_from_slice(&x.to_le_bytes());
    bytes[4..8].copy_from_slice(&z.to_le_bytes());
    bytes[8] = level as u8;
    bytes
}

fn package(version: u16, lowest: i32, masks: bool) -> Result<Package> {
    let base = lot_package(0., [0, 0]);
    let mut writer = PackageWriter::new();
    for entry in base.entries() {
        let key = Tgi {
            instance: ID,
            ..entry.tgi
        };
        let mut bytes = base.read(entry)?.into_owned();
        if key.type_id == types::LDES {
            bytes[..2].copy_from_slice(&version.to_le_bytes());
            bytes[62..66].copy_from_slice(&lowest.to_le_bytes());
            bytes[66..70].copy_from_slice(&(lowest + 1).to_le_bytes());
        } else if key == lot::floors::floor_pattern_key(ID) {
            bytes[16..].fill(0);
        }
        writer.add(key, &bytes, false)?;
    }
    let key = |group| Tgi {
        type_id: types::LOT_GRID,
        group,
        instance: ID,
    };
    let mut states: Vec<u8> = [1u32, 2, 2, 2]
        .into_iter()
        .flat_map(u32::to_le_bytes)
        .collect();
    let mut coverage = states.clone();
    states.extend([0, 9, 0, 0, 0, 0, 2, 0]);
    writer.add(key(0x0033_3e35), &states, false)?;
    if masks {
        coverage.extend(
            [0u16, 0x8001, 0, 0, 0, 0, 0, 0]
                .into_iter()
                .flat_map(u16::to_le_bytes),
        );
        writer.add(key(0x0033_3e36), &coverage, false)?;
    }
    Ok(Package::from_bytes(writer.finish()?)?)
}

fn mount() -> Result<SavedNativeReader> {
    SavedNativeReader::mount(
        NativeObjects::from_saved([])?,
        [],
        vec![],
        1,
        vec![SavedLotBinding {
            id: ID,
            editable: 1,
            reserved: 0,
        }],
        Default::default(),
        None,
    )
}

#[test]
fn impact_changes_the_mounted_room_and_keeps_marks_on_other_levels() -> Result<()> {
    let _guard = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let _mount = mount_saved_world(package(69, 0, true)?.into(), None, None)?;
    let reader = mount()?;
    let counts = || {
        let room = super::super::information(ID, 0, 0);
        [12, 16].map(|n| u32::from_le_bytes(room[n..n + 4].try_into().unwrap()))
    };
    let impact = location(0, 1, 0);
    assert_eq!(counts(), [1, 1]);
    assert_eq!(has(ID, impact, 9, 0x8000), 1);
    assert_eq!(has(ID, impact, 9, 2), 0);
    assert_eq!(has(ID, impact, 3, 1), 0);
    assert_eq!(mask(ID, impact), 0x8001);
    assert_eq!(mask(0x77, impact), 0);
    set(0x77, impact, 9, false, 1);
    set(ID, impact, 2, true, u16::MAX);
    for x in -3..=3 {
        for z in -2..=4 {
            let point = location(x, z, 0);
            set(ID, point, 8, false, u16::MAX);
            if has(ID, point, 1, u16::MAX) != 0 {
                set(ID, point, 1, false, u16::MAX);
            }
        }
    }
    assert_eq!(counts(), [0, 2]);
    assert_eq!(has(ID, impact, 8, u16::MAX), 0);
    assert_eq!(mask(ID, impact), u16::MAX);
    assert_eq!(has(ID, location(256, 257, 0), 2, 0), 1);
    assert_eq!(has(ID, location(1, 0, 1), 2, 0), 1);
    set(ID, impact, 2, false, 0);
    assert_eq!(counts(), [0, 1]);
    assert!(reader.unsupported_calls()?.is_empty());
    drop(reader);
    let other = mount()?;
    assert_eq!(counts(), [1, 1]);
    assert_eq!(mask(ID, impact), 0x8001);
    assert!(other.unsupported_calls()?.is_empty());
    Ok(())
}

#[test]
fn the_first_puddle_replaces_default_coverage_then_combines_until_cleared() -> Result<()> {
    let base = lot_package(0., [0; 2]);
    let mut grid = Grid::read(&Lot::read(&base, 0x77)?)?;
    let point = [1, 1, 1];
    for outside in [[-1, 1, 1], [0, 2, 0], [0, 1, -1], [1, 0, 2]] {
        grid.set(outside, 1, true, 2);
    }
    grid.set(point, 1, false, 0);
    assert!(!grid.has(point, 0, 0));
    grid.set([0, 0, 0], 0, true, 0);
    grid.set([0, 0, 0], 0, false, 0);
    assert!(grid.has(point, 0, 0));
    assert!(!grid.has([1, 1, 2], 0, 0));
    grid.set(point, 2, true, 0);
    assert!(grid.has(point, 0, 0));
    assert_eq!(grid.mask(point), u16::MAX);
    grid.set(point, 1, true, 0);
    assert!(!grid.has(point, 1, u16::MAX));
    assert_eq!(grid.mask(point), 0);
    grid.set(point, 1, true, 0x8100);
    grid.set(point, 1, true, 0x4001);
    assert_eq!(grid.mask(point), 0xc101);
    assert!(grid.has(point, 3, 0x3));
    assert!(!grid.has(point, 0x103, 1));
    grid.set(point, 1, false, 1);
    assert_eq!(grid.mask(point), u16::MAX);
    assert!(!grid.has(point, 1, 0x8100));
    grid.set(point, 1, true, 4);
    assert_eq!(grid.mask(point), 4);
    grid.set(point, 255, false, 0);
    assert!(!grid.has(point, 0, 0));
    Ok(())
}

#[test]
fn legacy_masks_cover_the_whole_tile_and_malformed_modern_masks_fail() -> Result<()> {
    let old = package(44, -1, false)?;
    let grid = Grid::read(&Lot::read(&old, ID)?)?;
    assert!(grid.has([0, 1, -1], 9, 2));
    assert_eq!(grid.mask([0, 1, -1]), u16::MAX);
    assert!(grid.has([1, 0, 0], 2, 0));
    assert!(!grid.has([1, 0, 1], 2, 0));
    let missing = package(45, -1, false)?;
    assert!(Grid::read(&Lot::read(&missing, ID)?).is_err());
    let current = package(45, -1, true)?;
    let grid = Grid::read(&Lot::read(&current, ID)?)?;
    assert_eq!(grid.mask(point(location(0, 1, -1))), 0x8001);
    assert!(!grid.has([0, 1, -1], 1, 2));
    Ok(())
}

#[test]
fn burn_draws_only_on_support_and_survives_cleaning_until_the_fade_finishes() -> Result<()> {
    let world = std::sync::Arc::new(package(69, -1, true)?);
    let mut grid = Grid::read(&Lot::read(&world, ID)?)?;
    // The stored burn is on a hole. A new one is on the only supported ground cell.
    assert!(grid.burns.frame(&world, ID)?.is_empty());
    let point = [0, 0, 0];
    grid.set([1, 1, 0], 2, true, u16::MAX);
    assert!(grid.burns.frame(&world, ID)?.is_empty());
    grid.set(point, 2, true, u16::MAX);
    grid.burns.advance(1.);
    let first = grid.burns.frame(&world, ID)?;
    assert_eq!(first.len(), 1);
    assert_eq!(first[0].heights, [3.; 4]);
    assert_eq!(first[0].strength, 63);
    grid.set(point, 2, true, u16::MAX);
    grid.burns.advance(3.);
    assert_eq!(grid.burns.frame(&world, ID)?[0].strength, 255);
    grid.set(point, 2, false, 0);
    assert!(!grid.has(point, 2, 0));
    grid.burns.advance(1.);
    assert_eq!(grid.burns.frame(&world, ID)?[0].strength, 191);
    grid.burns.advance(3.);
    assert!(grid.burns.frame(&world, ID)?.is_empty());
    Ok(())
}

#[test]
fn adjacent_marks_share_one_border_and_refresh_with_the_active_height_grid() -> Result<()> {
    let with_height = |height: f32| -> Result<std::sync::Arc<Package>> {
        let base = package(69, -1, true)?;
        let mut writer = PackageWriter::new();
        for entry in base.entries() {
            let key = entry.tgi;
            let mut bytes = base.read(entry)?;
            if key == lot::floors::floor_mask_key(ID) {
                bytes.to_mut()[20..].fill(15);
            } else if key == lot::floors::height_grid_key(ID) {
                bytes.to_mut()[52..56].copy_from_slice(&height.to_le_bytes());
            }
            writer.add(key, &bytes, false)?;
        }
        Ok(Package::from_bytes(writer.finish()?)?.into())
    };
    let world = with_height(2.)?;
    let mut grid = Grid::read(&Lot::read(&world, ID)?)?;
    // Existing flags on a surface without a finish are not restored as marks.
    assert!(grid.burns.frame(&world, ID)?.is_empty());
    grid.set([1, 0, 0], 2, false, 0);
    assert!(grid.burns.frame(&world, ID)?.is_empty());
    for point in [[0, 0, 0], [0, 1, 0]] {
        grid.set(point, 2, true, 0);
    }
    grid.advance_marks(4.);
    let frame = grid.burns.frame(&world, ID)?;
    assert_eq!(frame.len(), 4);
    assert_eq!(
        frame.iter().map(|t| t.strength).collect::<Vec<_>>(),
        [255, 255, 0, 0]
    );
    assert_eq!(frame[0].heights, [2., 3., 3., 3.]);
    let changed = grid.burns.frame(&with_height(2.5)?, ID)?;
    assert_eq!(changed[0].heights, [2.5, 3., 3., 3.]);
    Ok(())
}
