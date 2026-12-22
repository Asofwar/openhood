use super::*;
use crate::{
    route_search::{geometry::tests::Fixture, world_lot::tests::lot_package},
    save_resource_scope::{active_package, mount_saved_world},
    saved_lot_groups::SavedLotBinding,
    saved_native_reader::{
        lot_queries::level_height, terrain_height, SavedNativeReader, TEST_WORLD,
    },
    saved_world_routing::routing_fixture,
    script_events::take_lot_events,
};
use oh_dbpf::PackageWriter;
use oh_world::native_objects::NativeObjects;

const ID: u64 = 0x77;
const SIZE: [u32; 2] = [6, 5];

fn package(covered: bool) -> Result<Package> {
    let base = lot_package(0., [0; 2]);
    let key = Tgi {
        type_id: types::LDES,
        group: 0,
        instance: ID,
    };
    let mut desc = bytes(&base, key)?.unwrap();
    let words = |rows: &[u32]| {
        rows.iter()
            .flat_map(|v| v.to_le_bytes())
            .collect::<Vec<_>>()
    };
    desc[54..70].copy_from_slice(&words(&[6, 5, u32::MAX, 1]));
    let mut writer = PackageWriter::new();
    writer.add(key, &desc, false)?;
    let mut grid = words(&[1, 7, 6, 3]);
    for height in [-3_f32, 0., 3.] {
        grid.extend(height.to_le_bytes().repeat(42));
    }
    writer.add(floors::height_grid_key(ID), &grid, true)?;
    let mut water = words(&[1, 7, 6]);
    water.extend((-1_f32).to_le_bytes().repeat(42));
    writer.add(floors::terrain_grid_key(ID), &water, true)?;
    let mut patterns = words(&[1, 7, 6, 3]);
    for level in -1..=1 {
        for x in 0..7 {
            for z in 0..6 {
                let pattern = u16::from(
                    covered && level == 0 && (1..=3).contains(&x) && (1..=3).contains(&z),
                );
                patterns.extend(pattern.to_le_bytes().repeat(4));
            }
        }
    }
    writer.add(floors::floor_pattern_key(ID), &patterns, false)?;
    let mut mask = words(&[1, 6, 5, 3]);
    mask.extend([15u8; 90]);
    writer.add(floors::floor_mask_key(ID), &mask, false)?;
    Ok(Package::from_bytes(writer.finish()?)?)
}

fn mount() -> Result<SavedNativeReader> {
    let mut routing = routing_fixture(0, false);
    routing.extents = Some([0., 0., 16., 16.]);
    let mut location = Fixture::on_floor(0).bytes();
    location[20..28].copy_from_slice(&ID.to_le_bytes());
    // A 6 by 4 m lot: its bounds are half a metre outside.
    for (at, bound) in [-0.5_f32, -0.5, 6.5, 4.5].into_iter().enumerate() {
        location[223 + at * 4..227 + at * 4].copy_from_slice(&bound.to_le_bytes());
    }
    routing
        .lots
        .push(oh_formats::lot_routing::parse(&location)?.placement());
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
        Some(routing),
    )
}

fn copy(previous: u64, output: &mut [f32; 42]) -> u64 {
    // SAFETY: a 6 by 5 lot has exactly 42 vertices.
    #[allow(unsafe_code)]
    unsafe {
        openhood_copy_lot_terrain_v1(ID, previous, SIZE[0], SIZE[1], output.as_mut_ptr())
    }
}

#[test]
fn consecutive_edits_update_both_grids_search_and_one_frame_snapshot() -> Result<()> {
    let base = Arc::new(package(false)?);
    let _guard = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let _resources = mount_saved_world(base.clone(), None, None)?;
    let reader = mount()?;
    assert_eq!(level_height(1., 1., 0), 5.);
    let mut expected = [0.; 42];
    take_lot_events();
    for z in 1..=4 {
        for x in 1..=4 {
            let local = -(x + z * 4) as f32 / 16.;
            set_height(ID, x as f32 + 0.875, z as f32 + 0.25, local + 5.);
            assert_eq!(level_height(x as f32, z as f32, 0), local + 5.);
            assert_eq!(terrain_height(x as f32, z as f32, false), local + 5.);
            expected[(z * 7 + x) as usize] = local;
        }
    }
    assert_eq!(take_lot_events(), [(15, ID, 0); 16]);
    // A permitted edit counts even when the ground already has that height.
    set_height(ID, 1., 1., expected[8] + 5.);
    assert_eq!(take_lot_events(), [(15, ID, 0)]);
    let mut output = [0.; 42];
    let revision = copy(0, &mut output);
    assert_eq!(revision, 16);
    assert_eq!(output, expected);
    output.fill(101.);
    assert_eq!(copy(revision, &mut output), revision);
    assert_eq!(output, [101.; 42]);
    let edited = active_package()?.unwrap();
    let water = bytes(&edited, floors::terrain_grid_key(ID))?.unwrap();
    let water = TerrainGrid::parse(&water)?;
    for z in 0..=5 {
        for x in 0..=6 {
            assert_eq!(
                water.vertex([x, z]),
                Some(expected[(z * 7 + x) as usize] - 1.)
            );
        }
    }
    assert_eq!(level_height(3., 2., 1), 8.);
    assert_eq!(level_height(3., 2., -1), 2.);
    let original = bytes(&base, floors::height_grid_key(ID))?.unwrap();
    assert_eq!(HeightGrid::parse(&original)?.vertex([2, 3], 1), Some(0.));
    assert!(reader.unsupported_calls()?.is_empty());
    Ok(())
}

#[test]
fn floor_coverage_rim_and_height_limits_refuse_edits_without_an_unsupported_call() -> Result<()> {
    let base = Arc::new(package(true)?);
    let _guard = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let _resources = mount_saved_world(base.clone(), None, None)?;
    let reader = mount()?;
    take_lot_events();
    for z in 1..=4 {
        for x in 1..=4 {
            set_height(ID, x as f32, z as f32, 4.);
        }
    }
    for [x, z] in [[0., 2.], [6., 2.], [5., 0.], [5., 5.], [-1., 1.], [7., 2.]] {
        set_height(ID, x, z, 4.);
    }
    set_height(ID, 5., 1., -26.);
    set_height(ID, 5., 1., 36.);
    set_height(ID + 1, 5., 1., 4.);
    assert!(Arc::ptr_eq(&base, &active_package()?.unwrap()));
    assert_eq!(copy(0, &mut [0.; 42]), 0);
    assert_eq!(take_lot_events(), []);
    set_height(ID, 5., 1., 4.);
    assert_eq!(take_lot_events(), [(15, ID, 0)]);
    assert_eq!(level_height(5., 1., 0), 4.);
    assert!(reader.unsupported_calls()?.is_empty());
    Ok(())
}

#[test]
fn grid_snapshots_keep_the_same_world_for_pending_resource_writers() -> Result<()> {
    let base = Arc::new(package(false)?);
    let _guard = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let resources = mount_saved_world(base.clone(), None, None)?;
    let reader = mount()?;
    let photo = Tgi {
        type_id: types::DDS,
        group: 1,
        instance: 1,
    };
    let outfit = Tgi {
        type_id: types::SIMO,
        group: 0,
        instance: 2,
    };
    set_height(ID, 1., 1., 4.);
    assert!(!Arc::ptr_eq(&base, &active_package()?.unwrap()));
    save_resource_scope::add_photo(&base, photo, vec![1])?;
    save_resource_scope::add_outfit(&base, outfit, vec![2])?;
    // Grid writes still require the current snapshot.
    assert!(save_resource_scope::replace_grids(&base, []).is_err());
    drop(reader);
    drop(resources);
    let _other = mount_saved_world(Arc::new(package(false)?), None, None)?;
    assert!(save_resource_scope::add_photo(&base, photo, vec![1]).is_err());
    assert!(save_resource_scope::add_outfit(&base, outfit, vec![2]).is_err());
    Ok(())
}

#[test]
fn malformed_water_grid_cannot_publish_a_partial_edit() -> Result<()> {
    let package = package(false)?;
    let index = package
        .entries()
        .iter()
        .position(|entry| entry.tgi == floors::terrain_grid_key(ID))
        .unwrap();
    let mut water = package.read(&package.entries()[index])?.into_owned();
    water[4..8].copy_from_slice(&0_u32.to_le_bytes());
    let base = Arc::new(package.with_replacements([(index, water)])?);
    let _guard = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let _resources = mount_saved_world(base.clone(), None, None)?;
    let reader = mount()?;
    set_height(ID, 1., 1., 4.);
    assert!(Arc::ptr_eq(&base, &active_package()?.unwrap()));
    assert_eq!(copy(0, &mut [0.; 42]), 0);
    assert_eq!(terrain_height(1., 1., false), 5.);
    assert_eq!(reader.unsupported_calls()?.len(), 1);
    Ok(())
}
