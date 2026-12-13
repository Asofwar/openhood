use super::*;
use crate::route_search::world_lot::tests::lot_package;
use anyhow::Result;
use oh_dbpf::{PackageWriter, Tgi};
use oh_formats::{lot::floors, types};

const ID: u64 = 0x77;

fn words(values: &[u32]) -> Vec<u8> {
    values.iter().flat_map(|v| v.to_le_bytes()).collect()
}

fn key(type_id: u32) -> Tgi {
    Tgi {
        type_id,
        group: 0,
        instance: ID,
    }
}

fn at(package: &Package, position: [f32; 3]) -> bool {
    let view = LotView::read(package, ID).unwrap();
    covered(&view, view.local(position), package).unwrap()
}

#[test]
fn the_closest_storey_uses_only_the_sector_directly_overhead() {
    let lot = lot_package(0., [0, 0]);
    // The upper tile has mask bits north and east but only the north
    // sector carries a pattern. At the midpoint the lower floor wins.
    assert!(at(&lot, [0.5, 6.5, 0.125]));
    assert!(!at(&lot, [0.5, 6.501, 0.125]));
    assert!(!at(&lot, [0.875, 5., 0.5]));
    assert!(!at(&lot, [0.125, 5., 0.125]));
    assert!(!at(&lot, [0.5, 5., 0.5]));
    assert!(!at(&lot, [2., 5., 0.5]));
}

#[test]
fn below_the_first_basement_is_enclosed_and_ground_depends_on_its_mask() -> Result<()> {
    let base = lot_package(0., [0, 0]);
    let mut ldes = base
        .read(
            base.entries()
                .iter()
                .find(|e| e.tgi == key(types::LDES))
                .unwrap(),
        )?
        .into_owned();
    ldes[62..70].copy_from_slice(&words(&[(-2_i32) as u32, 1]));
    let mut writer = PackageWriter::new();
    writer.add(key(types::LDES), &ldes, false)?;
    let mut heights = words(&[1, 3, 3, 4]);
    for y in [-6_f32, -3., 0., 3.] {
        heights.extend(y.to_le_bytes().repeat(9));
    }
    writer.add(floors::height_grid_key(ID), &heights, false)?;
    let mut mask = words(&[1, 2, 2, 4]);
    let mut cells = [0; 16];
    cells[8] = 2;
    mask.extend(cells);
    writer.add(floors::floor_mask_key(ID), &mask, false)?;
    let lot = Package::from_bytes(writer.finish()?)?;
    assert!(at(&lot, [0.5, -1., 0.125]));
    assert!(!at(&lot, [0.5, 2., 0.125]));
    assert!(at(&lot, [0.875, 2., 0.5]));
    assert!(at(&lot, [2., 2., 0.5]));
    Ok(())
}

fn with_roof() -> Result<Package> {
    let base = lot_package(0., [0, 0]);
    let mut writer = PackageWriter::new();
    for entry in base.entries() {
        writer.add(entry.tgi, &base.read(entry)?, false)?;
    }
    let mut keys = vec![3, 0, 0];
    keys.extend(words(&[1, types::ROOF_STYLE, 0, ID as u32, 0]));
    keys.extend(2_u16.to_le_bytes());
    writer.add(key(types::LOT_KEYS), &keys, false)?;
    let style = words(&[2, 24, 0, 5, 0, 0, 0.5_f32.to_bits(), 0]);
    writer.add(key(types::ROOF_STYLE), &style, false)?;
    let mut roof = words(&[5, 0, 0.5_f32.to_bits(), 0, 0]);
    roof.push(1);
    roof.extend(words(&[
        1,
        10,
        1_f32.to_bits(),
        0,
        1,
        2_f32.to_bits(),
        1_f32.to_bits(),
        1,
    ]));
    roof.extend(2_u16.to_le_bytes());
    roof.extend(0.5_f32.to_le_bytes());
    writer.add(key(types::LOT_ROOF), &roof, false)?;
    Ok(Package::from_bytes(writer.finish()?)?)
}

#[test]
fn roof_tests_the_sector_centre_and_includes_eaves_only_from_below() -> Result<()> {
    let package = with_roof()?;
    // This sector centre lies on the overhang at x = 0.5.
    assert!(at(&package, [0.49, 5., 0.875]));
    assert!(!at(&package, [0.49, 8., 0.875]));
    assert!(!at(&package, [0.125, 5., 0.5]));
    assert!(at(&package, [1.5, 8., 0.25]));
    Ok(())
}

#[test]
fn solid_floor_is_decisive_before_looking_up_a_roof_style_above() -> Result<()> {
    let base = with_roof()?;
    let mut writer = PackageWriter::new();
    for entry in base
        .entries()
        .iter()
        .filter(|e| e.tgi.type_id != types::LOT_KEYS)
    {
        writer.add(entry.tgi, &base.read(entry)?, false)?;
    }
    let package = Package::from_bytes(writer.finish()?)?;
    assert!(at(&package, [0.5, 5., 0.125]));
    let view = LotView::read(&package, ID).unwrap();
    let point = view.local([0.49, 5., 0.875]);
    assert!(covered(&view, point, &package).is_err());
    Ok(())
}

#[test]
fn the_greenhouse_uses_a_strict_horizontal_circle() {
    let centre = LotPoint {
        x: 30.,
        y: 8.,
        z: 30.,
    };
    let point = |x| LotPoint { x, y: -6., z: 30. };
    assert!(inside_circle(point(52.999), centre));
    assert!(!inside_circle(point(53.), centre));
    assert!(!inside_circle(point(6.99), centre));
}

#[test]
fn live_query_resolves_a_lot_and_returns_false_in_open_world_space() -> Result<()> {
    use crate::{
        route_search::geometry::tests::Fixture,
        save_resource_scope::mount_saved_world,
        saved_native_reader::{SavedNativeReader, TEST_WORLD},
        saved_world_routing::routing_fixture,
    };
    use oh_world::native_objects::NativeObjects;

    let _guard = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    assert_eq!(at_position([0.49, 5., 0.875]), 0);
    let _resources = mount_saved_world(with_roof()?.into(), None, None)?;
    let mut routing = routing_fixture(0, false);
    let mut location = Fixture::on_floor(0).bytes();
    location[20..28].copy_from_slice(&ID.to_le_bytes());
    routing
        .lots
        .push(oh_formats::lot_routing::parse(&location)?.placement());
    routing.extents = Some([0., 0., 16., 16.]);
    let reader = SavedNativeReader::mount(
        NativeObjects::from_saved([])?,
        [],
        vec![],
        1,
        vec![],
        Default::default(),
        Some(routing),
    )?;
    assert_eq!(at_position([0.49, 5., 0.875]), 1);
    assert_eq!(at_position([0.49, 8., 0.875]), 0);
    assert_eq!(at_position([0.5, 5., 0.125]), 1);
    assert_eq!(at_position([7., 5., 7.]), 0);
    assert!(reader.unsupported_calls()?.is_empty());
    Ok(())
}
