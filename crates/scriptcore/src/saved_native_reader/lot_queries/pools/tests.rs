use super::*;
use crate::route_search::world_lot::tests::lot_package;
use oh_dbpf::{Package, PackageWriter, Tgi};
use oh_formats::{lot, types};
use oh_world::native_objects::NativeObjects;

const ID: u64 = 0x8888_1234_0000_0077;

fn location(x: i32, z: i32, level: i8) -> [u8; 12] {
    let mut bytes = [0xcd; 12];
    bytes[..4].copy_from_slice(&x.to_le_bytes());
    bytes[4..8].copy_from_slice(&z.to_le_bytes());
    bytes[8] = level as u8;
    bytes
}

fn package(curves: Option<&[u8]>) -> anyhow::Result<Package> {
    let base = lot_package(0., [0, 0]);
    let mut writer = PackageWriter::new();
    for entry in base.entries() {
        let mut bytes = base.read(entry)?.into_owned();
        if entry.tgi.type_id == types::LDES {
            // A quarter turn about (10, 5, 10), floors at world Y = 5 and 8.
            bytes[38..42].copy_from_slice(&10_f32.to_le_bytes());
            bytes[46..50].copy_from_slice(&10_f32.to_le_bytes());
            bytes[50..54].copy_from_slice(&std::f32::consts::FRAC_PI_2.to_le_bytes());
            bytes[62..66].copy_from_slice(&(-1_i32).to_le_bytes());
            bytes[66..70].copy_from_slice(&0_i32.to_le_bytes());
        }
        writer.add(
            Tgi {
                instance: ID,
                ..entry.tgi
            },
            &bytes,
            false,
        )?;
    }
    let cells = [
        [10, 11, 10, 11],
        [12; 4],
        [10, 10, 10, -1],
        [10; 4],
        [-1; 4],
        [13; 4],
        [14; 4],
        [-1; 4],
    ];
    let bytes: Vec<_> = [1, 2, 2, 2]
        .into_iter()
        .chain(cells.into_iter().flatten())
        .flat_map(i32::to_le_bytes)
        .collect();
    writer.add(lot::floors::deck_foundation_key(ID), &bytes, false)?;
    if let Some(curves) = curves {
        writer.add(lot::pools::resource_key(ID), curves, false)?;
    }
    Ok(Package::from_bytes(writer.finish()?)?)
}

fn products(lot: &LotView) {
    for (product, kind) in [(10, 3), (11, 3), (12, 6), (13, 5), (14, 1)] {
        lot.deck.cache_kind(product, Some(kind));
    }
}

#[test]
fn location_uses_the_named_level_and_the_one_below_with_signed_byte_tiles() -> anyhow::Result<()> {
    let package = package(None)?;
    let lot = LotView::read(&package, ID).unwrap();
    products(&lot);
    let check = |x, z, level| tile(&lot, location(x, z, level));
    assert_eq!(check(0, 0, -1), Ok(true));
    assert_eq!(check(0, 0, 0), Ok(true));
    assert_eq!(check(0, 0, 1), Ok(false));
    assert_eq!(check(0, 1, 0), Ok(true)); // raised pool
    assert_eq!(check(0, 1, 1), Ok(false)); // fountain only
    assert_eq!(check(1, 0, 0), Ok(false)); // one empty sector
    assert_eq!(check(-1, 0, 0), Ok(false));
    assert_eq!(check(0, 2, 0), Ok(false));
    assert_eq!(check(256, -256, -1), Ok(true));
    assert_eq!(check(16_777_217, 0, -1), Ok(true)); // rounded to an even float
    assert_eq!(check(i32::MAX, 0, -1), Ok(true));
    Ok(())
}

#[test]
fn world_height_selects_one_floor_and_rotates_into_the_lot() -> anyhow::Result<()> {
    let package = package(None)?;
    let objects = NativeObjects::from_saved([])?;
    let world = SavedSearchWorld::new(&objects, &package, [ID], None, &|_, _| None).unwrap();
    products(world.lot(ID).unwrap());
    let check = |point| position(&world, point);
    assert_eq!(check([10.5, 7.90, 9.5]), Ok(true));
    assert_eq!(check([10.5, 7.95, 9.5]), Ok(false));
    assert_eq!(check([11.5, 5., 9.5]), Ok(true));
    assert_eq!(check([11.5, 8., 9.5]), Ok(false));
    assert_eq!(check([10.5, 5., 8.5]), Ok(false));
    assert_eq!(check([0.5, 5., 0.5]), Ok(false));
    Ok(())
}

#[test]
fn the_origin_and_world_position_can_select_different_curved_edge_sectors() -> anyhow::Result<()> {
    let mut curve: Vec<_> = [1, 1, 0, 0, -1, 2, 2, 0]
        .into_iter()
        .flat_map(i32::to_le_bytes)
        .collect();
    curve.extend([0, 0, 1]);
    let package = package(Some(&curve))?;
    let objects = NativeObjects::from_saved([])?;
    let world = SavedSearchWorld::new(&objects, &package, [ID], None, &|_, _| None).unwrap();
    let lot = world.lot(ID).unwrap();
    products(lot);
    // Only sector 8 of the two tested triangles touches the quarter circle.
    assert_eq!(tile(lot, location(1, 1, 0)), Ok(true));
    assert_eq!(position(&world, [11.5, 5., 8.9]), Ok(true));
    assert_eq!(position(&world, [11.9, 5., 8.5]), Ok(false));
    Ok(())
}

#[test]
fn malformed_curve_data_is_an_error_only_for_an_applicable_pool() -> anyhow::Result<()> {
    let package = package(Some(&[0; 5]))?;
    let lot = LotView::read(&package, ID).unwrap();
    products(&lot);
    assert_eq!(tile(&lot, location(0, 0, 0)), Err(Unsupported));
    assert_eq!(tile(&lot, location(1, 0, 0)), Ok(false));
    Ok(())
}

#[cfg(native_stubs)]
#[test]
fn mounted_calls_share_the_lot_cache_and_release_it_with_the_world() -> anyhow::Result<()> {
    use crate::{
        route_search::geometry::tests::Fixture,
        save_resource_scope::mount_saved_world,
        saved_lot_groups::SavedLotBinding,
        saved_native_reader::{SavedNativeReader, TEST_WORLD},
        saved_world_routing::routing_fixture,
    };

    let _guard = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let _resources = mount_saved_world(package(None)?.into(), None, None)?;
    let mut routing = routing_fixture(0, false);
    let mut bytes = Fixture::on_floor(0).bytes();
    bytes[20..28].copy_from_slice(&ID.to_le_bytes());
    routing
        .lots
        .push(oh_formats::lot_routing::parse(&bytes)?.placement());
    let reader = SavedNativeReader::mount(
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
        Some(routing),
    )?;
    super::super::lot_query(ID, "World_HasPoolImpl", |_, lot| {
        products(lot);
        Ok(())
    });
    let point = [10.5, 5., 9.5];
    let cell = location(0, 0, 0);
    assert!(has_pool(ID, cell));
    assert!(!has_pool(ID as u32 as u64, cell));
    assert!(is_in_pool(point));
    assert!(!is_in_pool([10.5, 8., 9.5]));
    assert!(reader.unsupported_calls()?.is_empty());
    drop(reader);
    assert!(!has_pool(ID, cell));
    assert!(!is_in_pool(point));
    Ok(())
}

#[cfg(native_stubs)]
#[test]
#[ignore = "requires OPENHOOD_GAME_DIR and OPENHOOD_BOOT_SCRATCH"]
fn installed_world_compares_pool_tiles_with_their_saved_floor_heights() -> anyhow::Result<()> {
    use anyhow::Context;
    use std::path::PathBuf;

    let path =
        PathBuf::from(std::env::var_os("OPENHOOD_GAME_DIR").context("missing game directory")?)
            .join("GameData/Shared/NonPackaged/Worlds/Sunset Valley.world");
    let package = Package::open(path)?;
    let objects = NativeObjects::from_saved([])?;
    let mut pools = 0;
    let mut dry = 0;
    for entry in package
        .entries()
        .iter()
        .filter(|e| e.tgi.type_id == types::LDES)
    {
        let bytes = package.read(entry)?;
        let desc = lot::parse_description(&bytes)?;
        if desc.version >= 40 || desc.level_range[0] != -1 {
            continue;
        }
        let id = entry.tgi.instance;
        let key = lot::floors::deck_foundation_key(id);
        let deck = package
            .entries()
            .iter()
            .find(|e| e.tgi == key)
            .context("missing deck")?;
        let bytes = package.read(deck)?;
        let original = lot::floors::DeckFoundationLayer::parse(&bytes)?;
        let world = SavedSearchWorld::new(&objects, &package, [id], None, &|_, _| None)
            .context("missing lot")?;
        let lot = world.lot(id).unwrap();
        let [width, depth] = desc.dimensions;
        for x in 0..width as i32 {
            for z in 0..depth as i32 {
                // Read the old grid independently, before the migration of pool
                // foundations below ground. No curved edges exist on these lots.
                let cell = original.products([x, z], 0).unwrap();
                if cell == [-1; 4] {
                    assert_eq!(tile(lot, location(x, z, 0)), Ok(false));
                    dry += 1;
                } else if cell == [cell[0]; 4]
                    && crate::saved_native_reader::foundation_kind(cell[0])? == Some(3)
                {
                    assert_eq!(tile(lot, location(x, z, 0)), Ok(true));
                    assert_eq!(tile(lot, location(x, z, -1)), Ok(true));
                    let local = LotPoint {
                        x: x as f32 + 0.5,
                        y: 0.,
                        z: z as f32 + 0.5,
                    };
                    let [wx, wz] = lot.world_xz([local.x, local.z]);
                    for (level, expected) in [(-1, true), (0, false)] {
                        let y = lot.floor_at(local, level, true).unwrap();
                        assert_eq!(
                            position(&world, [wx, y, wz]),
                            Ok(expected),
                            "lot {id:016X}, level {level}"
                        );
                    }
                    pools += 1;
                }
            }
        }
    }
    eprintln!("Checked {pools} pool and {dry} dry tiles");
    assert!(pools > 0 && dry > 0);
    Ok(())
}
