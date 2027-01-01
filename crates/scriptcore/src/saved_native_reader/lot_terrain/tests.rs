use super::*;
use crate::{
    route_search::{geometry::tests::Fixture, world_lot::tests::lot_package},
    save_resource_scope::{active_package, mount_saved_world},
    saved_lot_groups::SavedLotBinding,
    saved_native_reader::{
        footprints::ObjectFootprint, lot_queries::level_height, scene_media, terrain_height,
        tool_edit, SavedNativeReader, SavedPlacedLocation, SavedSpatialShape, TEST_WORLD,
    },
    saved_world_routing::routing_fixture,
    script_events::take_lot_events,
};
use oh_dbpf::PackageWriter;
use oh_world::native_objects::{
    NativeGroupFrame, NativeLocation, NativeObjectState, NativeObjects, NativeParent,
    NativeSpatialComponents, NativeTransform,
};

const ID: u64 = 0x77;
const SIZE: [u32; 2] = [6, 5];

fn package(covered: bool) -> Result<Package> {
    package_with(covered, -1., vec![])
}

fn package_with(covered: bool, pond: f32, more: Vec<(Tgi, Vec<u8>)>) -> Result<Package> {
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
    for (key, data) in more {
        writer.add(key, &data, false)?;
    }
    writer.add(key, &desc, false)?;
    let mut grid = words(&[1, 7, 6, 3]);
    for height in [-3_f32, 0., 3.] {
        grid.extend(height.to_le_bytes().repeat(42));
    }
    writer.add(floors::height_grid_key(ID), &grid, true)?;
    let mut water = words(&[1, 7, 6]);
    water.extend(pond.to_le_bytes().repeat(42));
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
    mount_with(vec![])
}

fn mount_with(objects: Vec<NativeObjectState>) -> Result<SavedNativeReader> {
    let locations = objects.iter().map(|object| {
        let level = object.location.map_or(0, |at| at.level);
        let placed = SavedPlacedLocation {
            lot: ID,
            level,
            room: Some(0),
        };
        (object.guid, placed)
    });
    let locations = locations.collect();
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
    // What hangs on another object hangs at its origin.
    let origin = [[1., 0., 0., 0.], [0., 1., 0., 0.], [0., 0., 1., 0.]];
    let parents = objects.iter().filter_map(|object| object.transform?.parent);
    let slots: Vec<_> = parents.map(|p| ((p.guid, p.slot_hash), origin)).collect();
    SavedNativeReader::mount(
        NativeObjects::from_saved_with_slots(objects, slots)?,
        [],
        vec![],
        1,
        vec![SavedLotBinding {
            id: ID,
            editable: 1,
            reserved: 0,
        }],
        locations,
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
fn an_edit_at_the_water_shows_the_lot_anew() -> Result<()> {
    let _guard = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let shown = || crate::saved_native_reader::scene_media::compositor_revision(ID);
    // The whole lot lies half a metre under water.
    let base = Arc::new(package_with(false, 0.5, vec![])?);
    let resources = mount_saved_world(base, None, None)?;
    let reader = mount()?;
    let mut last = shown();
    for z in 1..=4 {
        for x in 1..=4 {
            set_height(ID, x as f32, z as f32, 4.);
            assert!(shown() > last, "{x} {z}");
            last = shown();
        }
    }
    // Dry itself, but the water of the rim begins beside it.
    set_height(ID, 1., 1., 4.5);
    assert!(shown() > last);
    last = shown();
    set_height(ID, 2., 2., 4.5);
    assert_eq!(shown(), last, "no water near");
    drop((reader, resources));

    let _resources = mount_saved_world(Arc::new(package(false)?), None, None)?;
    let _reader = mount()?;
    let dry = shown();
    set_height(ID, 1., 1., 4.);
    assert_eq!(shown(), dry);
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

/// An object with a footprint over the lot point, at a height over level 0 of
/// the unedited lot.
fn object(guid: u64, [x, z]: [f32; 2], height: f32, level: i32) -> NativeObjectState {
    NativeObjectState {
        guid,
        group: ID,
        group_origin: [0.; 3],
        group_heading: 0.,
        destination_frame: Some(NativeGroupFrame::default()),
        spatial: NativeSpatialComponents {
            footprint: true,
            model: true,
            ..Default::default()
        },
        lighting_dimmer: None,
        sacs: false,
        audio: false,
        catalog: None,
        preset: None,
        visual: None,
        slot_resource: None,
        managed_record: None,
        transform: Some(NativeTransform {
            position: [x, 5. + height, z],
            rotation: [0., 0., 0., 1.],
            parent: None,
        }),
        location: Some(NativeLocation {
            flags: 0,
            x,
            z,
            level,
        }),
    }
}

/// Gives the object an area of 0.8 m, which can lie on a slope or not.
fn give_area(guid: u64, slope: bool) {
    give_surface(guid, if slope { 4 } else { 0 });
}

fn give_surface(guid: u64, surface_attributes: u32) {
    use oh_formats::footprint::{Area, Footprint, AREA_ENABLED};
    let area = Area {
        name: 1,
        priority: 0,
        flags: 5 | AREA_ENABLED,
        intersection: 0,
        surface_type: 1,
        extra_mask: None,
        surface_attributes,
        level_offset: 0,
        height: None,
        bounds: [-0.4, -0.4, 0.4, 0.4],
        points: vec![[-0.4, -0.4], [0.4, -0.4], [0.4, 0.4], [-0.4, 0.4]],
    };
    let resource = Footprint {
        version: 6,
        areas: vec![area],
        slots: vec![],
    };
    let resources = [Some(&resource), None];
    let mut state = crate::footprints::FootprintState::created([None; 2], resources).unwrap();
    state.angle = Some(0.);
    let mut readers = READERS.lock().unwrap();
    let reader = readers.active.as_mut().unwrap();
    let state = ObjectFootprint::Loaded(state);
    reader.footprints.insert(guid, state);
}

fn height(guid: u64) -> f32 {
    let readers = READERS.lock().unwrap();
    let world = &readers.active.as_ref().unwrap().world;
    world.world_pose(guid).unwrap().position[1]
}

/// The level in the Location, the resolved one and the height over the ground
/// that a save keeps.
fn place(guid: u64) -> (i32, i32, f32) {
    let readers = READERS.lock().unwrap();
    let reader = readers.active.as_ref().unwrap();
    let handle = reader.world.handle_for_guid(guid).unwrap();
    let location = reader.world.get(handle).unwrap().location.unwrap();
    let elevation = reader.components.get(&guid).map_or(0., |c| c.elevation);
    (location.level, reader.locations[&guid].level, elevation)
}

/// Levels every inner vertex of the lot.
fn level_lot(height: f32) -> bool {
    let start = [2., height, 2.];
    let stroke = tools::Stroke {
        tool: 14,
        key: floors::height_grid_key(ID),
        mode: 0,
        modifiers: 0,
        start,
        end: start,
        trail: &[],
        width: None,
        softness: None,
    };
    tool_edit::terrain(ID, stroke)
}

const SLOPED: u64 = 20;
const TREE: u64 = 21;
const UPSTAIRS: u64 = 22;

fn mount_garden() -> Result<SavedNativeReader> {
    let mut tree = object(TREE, [3.5, 2.5], -0.25, 0);
    tree.spatial.tree = true;
    tree.spatial.model = false;
    let sloped = object(SLOPED, [2.5, 2.5], 0., 0);
    let upstairs = object(UPSTAIRS, [2.5, 2.5], 3., 1);
    let mounted = mount_with(vec![sloped, tree, upstairs])?;
    for guid in [SLOPED, TREE, UPSTAIRS] {
        give_area(guid, true);
    }
    Ok(mounted)
}

#[test]
fn what_can_stand_on_a_slope_and_plants_follow_an_edited_vertex() -> Result<()> {
    let _guard = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let _resources = mount_saved_world(Arc::new(package(false)?), None, None)?;
    let reader = mount_garden()?;
    let ground = |x| level_height(x, 2.5, 0);
    // This vertex touches the tile of neither.
    set_height(ID, 1., 4., 6.);
    assert_eq!([SLOPED, TREE].map(height), [5., 4.75]);
    // This one only that of the first.
    set_height(ID, 2., 2., 6.);
    assert!(ground(2.5) > 5.);
    assert_eq!([SLOPED, TREE].map(height), [ground(2.5), 4.75]);
    set_height(ID, 3., 2., 6.5);
    assert_eq!(
        [SLOPED, TREE].map(height),
        [ground(2.5), ground(3.5) - 0.25]
    );
    assert_ne!(height(TREE), 4.75);
    assert_eq!(height(UPSTAIRS), 8.);
    assert!(reader.unsupported_calls()?.is_empty());
    Ok(())
}

/// Undo and redo put the objects on the ground of that moment.
#[test]
fn objects_follow_a_levelled_lot_and_its_undo_and_redo() -> Result<()> {
    let _guard = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let _resources = mount_saved_world(Arc::new(package(false)?), None, None)?;
    let reader = mount_garden()?;
    let heights = || [SLOPED, TREE, UPSTAIRS].map(height);
    let marked = || {
        let mut readers = READERS.lock().unwrap();
        let routing = readers.active.as_mut().unwrap().routing.as_mut();
        std::mem::take(&mut routing.unwrap().dirty_lots).contains(&ID)
    };
    assert!(level_lot(7.));
    assert_eq!((heights(), marked()), ([7., 6.75, 8.], true));
    tool_edit::change_history(false);
    assert_eq!((heights(), marked()), ([5., 4.75, 8.], true));
    tool_edit::change_history(true);
    assert_eq!((heights(), marked()), ([7., 6.75, 8.], true));
    assert!(reader.unsupported_calls()?.is_empty());
    Ok(())
}

/// The ground may rise over the floor of the next level. What stands on it stays
/// an object of the ground, with what it holds, and so comes back with it.
#[test]
fn an_edit_of_many_vertices_reads_what_stands_on_the_lot_once() -> Result<()> {
    let _guard = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let _resources = mount_saved_world(Arc::new(package(false)?), None, None)?;
    let _reader = mount()?;
    super::READ.take();
    assert!(level_lot(6.));
    let read = super::READ.take();
    let walls = Tgi {
        type_id: types::LOT_WALL,
        group: crate::save_handles::WALL_QUERY_GRAPH_GROUP,
        instance: ID,
    };
    for key in [floors::floor_pattern_key(ID), walls] {
        assert_eq!(read.iter().filter(|&&one| one == key).count(), 1, "{key:?}");
    }
    Ok(())
}

#[test]
fn an_object_raised_over_the_next_level_keeps_its_own() -> Result<()> {
    const HELD: u64 = 23;
    let _guard = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let _resources = mount_saved_world(Arc::new(package(false)?), None, None)?;
    let sloped = object(SLOPED, [2.5, 2.5], 0., 0);
    let mut tree = object(TREE, [3.5, 2.5], -0.25, 0);
    tree.spatial.tree = true;
    let mut held = object(HELD, [2.5, 2.5], 0., 0);
    held.transform = Some(NativeTransform {
        position: [0., 1., 0.],
        rotation: [0., 0., 0., 1.],
        parent: Some(NativeParent {
            guid: SLOPED,
            slot_hash: 0,
            flags: [0; 2],
        }),
    });
    let reader = mount_with(vec![sloped, tree, held])?;
    give_area(SLOPED, true);
    give_area(TREE, true);
    let state = || {
        let all = [SLOPED, TREE, HELD];
        (all.map(height), all.map(place))
    };
    let places = [(0, 0, 0.), (0, 0, -0.25), (0, 0, 0.)];
    assert!(level_lot(8.5));
    assert_eq!(state(), ([8.5, 8.25, 9.5], places));
    tool_edit::change_history(false);
    assert_eq!(state(), ([5., 4.75, 6.], places));
    tool_edit::change_history(true);
    assert_eq!(state(), ([8.5, 8.25, 9.5], places));
    set_height(ID, 2., 2., 5.);
    assert_eq!(height(SLOPED), level_height(2.5, 2.5, 0));
    assert!(reader.unsupported_calls()?.is_empty());
    Ok(())
}

/// A Sim refuses an edit, but not the undo of one made before it came. It moves
/// with the ground even over the height of the next level.
#[test]
fn a_sim_moves_with_the_ground_of_an_undone_and_a_repeated_edit() -> Result<()> {
    const SIM: u64 = 31;
    let _guard = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let _resources = mount_saved_world(Arc::new(package(false)?), None, None)?;
    let mut sim = object(SIM, [4.5, 3.5], 0., 0);
    sim.spatial.sim = true;
    let reader = mount_with(vec![sim])?;
    give_area(SIM, false);
    // Without a body it is not there yet.
    assert!(level_lot(8.5));
    assert_eq!(height(SIM), 5.);
    {
        let mut readers = READERS.lock().unwrap();
        let active = readers.active.as_mut().unwrap();
        crate::saved_native_reader::motion::set_height(active, SIM, 8.5).unwrap();
        active.spatial_shapes.insert(SIM, SavedSpatialShape::Human);
    }
    tool_edit::change_history(false);
    assert_eq!((height(SIM), place(SIM).0), (5., 0));
    tool_edit::change_history(true);
    assert_eq!((height(SIM), place(SIM).0), (8.5, 0));
    set_height(ID, 4., 3., 9.);
    assert_eq!(level_height(4., 3., 0), 8.5);
    assert!(reader.unsupported_calls()?.is_empty());
    Ok(())
}

#[test]
fn a_lot_without_routing_data_is_edited_without_its_objects() -> Result<()> {
    let _guard = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let _resources = mount_saved_world(Arc::new(package(false)?), None, None)?;
    let reader = mount_garden()?;
    READERS.lock().unwrap().active.as_mut().unwrap().routing = None;
    set_height(ID, 2., 2., 6.);
    let mut vertices = [0.; 42];
    assert_eq!(copy(0, &mut vertices), 1);
    assert_eq!(vertices[2 * 7 + 2], 1.);
    assert_eq!(height(SLOPED), 5.);
    assert!(reader.unsupported_calls()?.is_empty());
    Ok(())
}

/// A product with these placement words of OBJD 0x1a.
fn product(words: [u32; 6]) -> (Tgi, Vec<u8>) {
    use crate::saved_native_reader::placement::lot_mounted::tests::catalog_definition;
    let key = Tgi {
        type_id: types::OBJD,
        group: 0,
        instance: 0x152,
    };
    (key, catalog_definition(0x1a, &words))
}

/// What floats lies on the pond, on the ground beside it and on the sea.
#[test]
fn a_floating_object_keeps_to_the_water_when_the_ground_changes() -> Result<()> {
    const LILY: u64 = 40;
    let _guard = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let product = product([0x8_0000, 0, 0, 0, 0, 0]);
    let mut lily = object(LILY, [2.25, 2.5], 0.5, 0);
    lily.catalog = Some(product.0);
    let base = package_with(false, 0.5, vec![product])?;
    let _resources = mount_saved_world(Arc::new(base), None, None)?;
    let reader = mount_with(vec![lily])?;
    give_area(LILY, true);
    let near = |expected: f32| (height(LILY) - expected).abs() < 0.001;
    // The edited vertex loses its water, the pond gets lower beside it.
    set_height(ID, 2., 3., 4.8);
    assert!(level_height(2.25, 2.5, 0) < 5. && near(5.075));
    set_height(ID, 2., 2., 4.);
    let ground = level_height(2.25, 2.5, 0);
    assert!(ground < 4.7 && near(ground));
    {
        let mut readers = READERS.lock().unwrap();
        let routing = readers.active.as_mut().unwrap().routing.as_mut();
        routing.unwrap().sea_level = Some(5.2);
    }
    set_height(ID, 3., 3., 4.9);
    assert!(near(5.2));
    assert!(reader.unsupported_calls()?.is_empty());
    Ok(())
}

/// The post at the nearest grid point carries the lamp, at the height of the
/// post model and of the low wall under it.
#[test]
fn an_object_on_a_fence_keeps_to_the_top_of_its_post() -> Result<()> {
    use crate::saved_native_reader::sight;
    use oh_formats::{
        lot::fence_posts::{self, Post},
        objd::build,
    };
    const LAMP: u64 = 41;
    const NO_POST: u64 = 42;
    let key = |type_id, instance| Tgi {
        type_id,
        group: 0,
        instance,
    };
    let fence = key(build::FENCE, 0x153);
    let [model, wall] = [0x154, 0x155].map(|id| key(types::VPXY, id));
    let words = |rows: &[u32]| {
        rows.iter()
            .flat_map(|v| v.to_le_bytes())
            .collect::<Vec<_>>()
    };
    let mut body = words(&[0, 15]);
    body.extend([0; 16 + 2 + 12 + 1 + 29]);
    // Two missing segments and the post, then the wall.
    body.extend(words(&[u32::MAX, u32::MAX, 0]));
    body.extend([0; 4 + 1 + 1 + 1 + 16]);
    body.extend([1, 1, 1, 0, 0, 0]);
    let mut record = words(&[10, body.len() as u32 + 4, 36]);
    record.extend(body);
    record.extend(words(&[2]));
    let mut keys = vec![3, 0, 0];
    keys.extend(words(&[1]));
    for tgi in [model, wall] {
        record.extend(words(&[tgi.type_id, tgi.group]));
        record.extend(tgi.instance.to_le_bytes());
    }
    keys.extend(words(&[fence.type_id, fence.group]));
    keys.extend(fence.instance.to_le_bytes());
    keys.extend(7_u16.to_le_bytes());
    let post = Post {
        floor: 0,
        position: [3., 2.],
        preset: 7,
        finish: 0,
    };
    let lot = vec![
        (key(fence_posts::TYPE, ID), fence_posts::encode(&[post])),
        (key(types::LOT_KEYS, ID), keys),
        (fence, record),
        product([0; 6]),
    ];
    let _guard = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let base = package_with(false, -1., lot)?;
    let _resources = mount_saved_world(Arc::new(base), None, None)?;
    sight::bridge::remember_bounds(model, [[0.; 3], [0.1, 0.75, 0.1]]);
    let lamps = [(LAMP, [2.75, 2.25]), (NO_POST, [1.25, 2.25])];
    let lamps = lamps.map(|(guid, at)| {
        let mut lamp = object(guid, at, 1.75, 0);
        lamp.catalog = Some(product([0; 6]).0);
        lamp
    });
    let reader = mount_with(lamps.to_vec())?;
    for guid in [LAMP, NO_POST] {
        give_surface(guid, 0x14);
    }
    set_height(ID, 2., 2., 6.);
    let ground = |x| level_height(x, 2.25, 0);
    assert!(ground(2.75) > 5.);
    assert!((height(LAMP) - ground(2.75) - 1.75).abs() < 0.001);
    assert!((height(NO_POST) - ground(1.25)).abs() < 0.001);
    // A model without a height counts as 3 m, higher than the next level.
    sight::bridge::remember_bounds(model, [[0.; 3], [0.1, 0., 0.1]]);
    for target in [6.5, 5.5] {
        set_height(ID, 2., 2., target);
        assert!((height(LAMP) - ground(2.75) - 4.).abs() < 0.001);
        assert_eq!(place(LAMP), (0, 0, 4.));
    }
    assert!(reader.unsupported_calls()?.is_empty());
    Ok(())
}

/// Without its product an object that can stand on a slope still follows the
/// ground, and one that needs level ground still refuses the edit.
#[test]
#[ignore = "requires OPENHOOD_GAME_DIR and OPENHOOD_BOOT_SCRATCH to look in all packages"]
fn an_object_whose_product_is_missing_follows_the_ground() -> Result<()> {
    const LOOSE: u64 = 51;
    let _guard = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let _resources = mount_saved_world(Arc::new(package(false)?), None, None)?;
    let missing = Tgi {
        instance: 0xDEAD_BEEF_0BAD_F00D,
        ..product([0; 6]).0
    };
    assert!(crate::object_factory::saved_or_catalog(missing)?.is_none());
    let mut loose = object(LOOSE, [2.5, 2.5], 0., 0);
    loose.catalog = Some(missing);
    let reader = mount_with(vec![loose])?;
    give_area(LOOSE, true);
    set_height(ID, 2., 2., 6.);
    let ground = level_height(2.5, 2.5, 0);
    assert!(ground > 5.);
    assert!((height(LOOSE) - ground).abs() < 0.001);
    give_area(LOOSE, false);
    set_height(ID, 2., 2., 7.);
    assert_eq!(level_height(2.5, 2.5, 0), ground);
    assert!(reader.unsupported_calls()?.is_empty());
    Ok(())
}

/// Such an object stands where the ground meets the wall half a metre behind
/// it, unless it is turned to a corner of the grid. One that hangs there keeps
/// its height over that point.
#[test]
fn an_object_at_a_wall_takes_the_ground_at_the_wall() -> Result<()> {
    const STANDING: u64 = 43;
    const TURNED: u64 = 44;
    const CORNER: u64 = 45;
    const HUNG: u64 = 49;
    let _guard = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let shelf = product([0, 0, 2, 0, 0, 0]);
    let (key, mut data) = product([0, 0, 0x2_4002, 0, 0, 0]);
    let hung = Tgi {
        instance: 0x156,
        ..key
    };
    // The subcategory that follows the ground, in the high byte of the fifth
    // word after the placement.
    let at = data.len() - 100 + 19;
    data[at] = 0x80;
    let base = package_with(false, -1., vec![shelf.clone(), (hung, data)])?;
    let _resources = mount_saved_world(Arc::new(base), None, None)?;
    let turns = [(STANDING, 0_f32), (TURNED, 90.), (CORNER, 45.)];
    let shelves = turns.map(|(guid, degrees)| {
        let mut object = object(guid, [2.5, 2.5], 0., 0);
        let (sin, cos) = (degrees.to_radians() / 2.).sin_cos();
        object.transform.as_mut().unwrap().rotation = [0., sin, 0., cos];
        object.catalog = Some(shelf.0);
        object
    });
    let mut picture = object(HUNG, [2.5, 2.5], 1.5, 0);
    picture.catalog = Some(hung);
    let mut objects = shelves.to_vec();
    objects.push(picture);
    let reader = mount_with(objects)?;
    for (guid, _) in turns {
        give_area(guid, true);
    }
    give_area(HUNG, true);
    set_height(ID, 2., 2., 6.);
    set_height(ID, 3., 2., 5.5);
    set_height(ID, 2., 3., 5.4);
    let ground = |x, z| level_height(x, z, 0);
    assert!((height(HUNG) - ground(2.5, 2.) - 1.5).abs() < 0.001);
    let expected = [ground(2.5, 2.), ground(2., 2.5), ground(2.5, 2.5)];
    assert!(expected[0] != expected[1] && expected[1] != expected[2]);
    for ((guid, _), expected) in turns.into_iter().zip(expected) {
        assert!((height(guid) - expected).abs() < 0.001, "{guid}");
    }
    assert!(reader.unsupported_calls()?.is_empty());
    Ok(())
}

/// The floor above does not move with the ground. An object of the ceiling keeps
/// to it, and to nothing on a lot with a building shell.
#[test]
fn an_object_of_the_ceiling_keeps_to_the_floor_above() -> Result<()> {
    const FAN: u64 = 46;
    const PLATE: u64 = 47;
    const SHELL: u64 = 48;
    let _guard = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let named = |instance, flags| {
        let (key, data) = product([flags, 0, 0, 0, 0, 0]);
        (Tgi { instance, ..key }, data)
    };
    let products = [named(1, 0x800_0000), named(2, 0x400), named(3, 1 << 26)];
    let keys = [products[0].0, products[1].0, products[2].0];
    let base = package_with(false, -1., products.to_vec())?;
    let _resources = mount_saved_world(Arc::new(base), None, None)?;
    let made = |guid, key, height| {
        let mut object = object(guid, [2.5, 2.5], height, 0);
        object.catalog = Some(key);
        object
    };
    for shell in [false, true] {
        let mut objects = vec![made(FAN, keys[0], 2.5), made(PLATE, keys[1], 0.5)];
        if shell {
            objects.push(made(SHELL, keys[2], 0.));
        }
        let reader = mount_with(objects)?;
        for guid in [FAN, PLATE] {
            give_area(guid, true);
        }
        set_height(ID, 2., 2., if shell { 5.5 } else { 6. });
        let expected = if shell { [7.5, 5.5] } else { [7.85, 5.] };
        for (guid, expected) in [FAN, PLATE].into_iter().zip(expected) {
            assert!((height(guid) - expected).abs() < 0.001, "{guid} {shell}");
        }
        assert!(reader.unsupported_calls()?.is_empty());
    }
    Ok(())
}

#[test]
fn level_furniture_and_sims_refuse_an_edit_of_their_tiles() -> Result<()> {
    const CHAIR: u64 = 30;
    const SIM: u64 = 31;
    const UNREAD: u64 = 32;
    let _guard = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let _resources = mount_saved_world(Arc::new(package(false)?), None, None)?;
    let mut sim = object(SIM, [4.5, 3.5], 0., 0);
    sim.spatial.sim = true;
    sim.spatial.footprint = false;
    let chair = object(CHAIR, [1.5, 1.5], 0., 0);
    let unread = object(UNREAD, [4.5, 0.5], 0., 0);
    let reader = mount_with(vec![chair, sim, unread])?;
    give_area(CHAIR, false);
    {
        let mut readers = READERS.lock().unwrap();
        let active = readers.active.as_mut().unwrap();
        active.spatial_shapes.insert(SIM, SavedSpatialShape::Human);
    }
    take_lot_events();
    for [x, z] in [[1., 1.], [2., 2.], [1., 2.], [4., 3.], [5., 4.]] {
        set_height(ID, x, z, 6.);
        assert_eq!(level_height(x, z, 0), 5., "{x} {z}");
    }
    // Leaving the ground as it is does no harm.
    set_height(ID, 2., 2., 5.);
    assert_eq!(take_lot_events(), [(15, ID, 0)]);
    set_height(ID, 3., 2., 6.);
    assert_eq!(level_height(3., 2., 0), 6.);
    assert_eq!([CHAIR, SIM].map(height), [5.; 2]);
    assert!(reader.unsupported_calls()?.is_empty());
    // Whether an object without a readable footprint needs level ground is
    // not known. It stays.
    set_height(ID, 4., 1., 6.);
    assert_eq!(level_height(4., 1., 0), 6.);
    assert_eq!(height(UNREAD), 5.);
    assert!(reader.unsupported_calls()?.is_empty());
    Ok(())
}

#[test]
fn a_point_beside_a_turned_lot_is_brought_to_ground_of_that_lot() -> Result<()> {
    use crate::route_search::world_lot::{on_lot, LotPoint, LotView};
    use std::f32::consts::{FRAC_PI_2, PI};
    let _guard = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    for origin in [[0., 5., 0.], [1830.7, 5., -2011.3]] {
        for heading in [0., FRAC_PI_2, PI, -FRAC_PI_2, 0.3] {
            let source = package(false)?;
            let mut writer = PackageWriter::new();
            for entry in source.entries() {
                let mut data = bytes(&source, entry.tgi)?.unwrap().to_vec();
                if entry.tgi.type_id == types::LDES {
                    let place = [origin[0], origin[1], origin[2], heading];
                    data[38..54].copy_from_slice(&place.map(f32::to_le_bytes).concat());
                }
                writer.add(entry.tgi, &data, false)?;
            }
            let turned = Arc::new(Package::from_bytes(writer.finish()?)?);
            let _resources = mount_saved_world(turned.clone(), None, None)?;
            let view = LotView::read(&turned, ID).unwrap();
            for i in 0..100 {
                let along = 0.05 * i as f32;
                for [x, z] in [[-2., along], [8., along], [along, -2.], [along, 7.]] {
                    let beside = view.world_point(LotPoint { x, y: 0., z });
                    let point = tool_edit::on_ground(ID, beside).unwrap();
                    let local = view.local(point);
                    assert!(view.contains(local), "{origin:?} {heading} {local:?}");
                    let [x, z] = on_lot([x, z], SIZE);
                    assert!((local.x - x).abs() < 0.002 && (local.z - z).abs() < 0.002);
                    assert_eq!(point[1], 5.);
                }
            }
        }
    }
    Ok(())
}

/// What the application draws of the frame: the owner, the image, the corners and the limits of
/// the image of each strip on the ground.
type Marks = Vec<(u64, u64, [[f32; 3]; 4], [f32; 4])>;

fn marks() -> Marks {
    use crate::particle_frame::ParticlePacketV4;
    #[allow(unsafe_code)]
    extern "C" fn keep(context: *mut std::ffi::c_void, packet: *const ParticlePacketV4) {
        // SAFETY: the list below and the packet live through the visit.
        let (out, packet) = unsafe { (&mut *context.cast::<Marks>(), &*packet) };
        let base = &packet.base.base.base;
        // It leaves out a strip with a second picture and one that needs light.
        if packet.ribbon == 1 && (base.secondary, base.flags) == (u64::MAX, 1) {
            out.push((base.owner, base.primary, packet.quad.corners, base.uv));
        }
    }
    {
        let mut readers = READERS.lock().unwrap();
        let reader = readers.active.as_mut().unwrap();
        let (world, sounds) = (&reader.world, &mut reader.sounds);
        reader
            .particle_scene
            .advance(0., world, sounds, &|_| Some(ID));
    }
    let mut out = Marks::new();
    let context = std::ptr::from_mut(&mut out).cast();
    assert!(
        crate::saved_native_reader::swarm::openhood_visit_particle_frame_v4(Some(keep), context)
            >= 0
    );
    out
}

/// A brush product of a tool with a round or a square tip. One for the height
/// raises the ground.
fn brush_product(tool: u32, type_id: u32, square: bool) -> Tgi {
    let squares = [
        0xc936_3bc5_0b11_5156,
        0x1937_9451_e093_7c1c,
        0x4dff_22c7_2899_b2bf,
    ];
    let fits = |key: &Tgi| {
        tool_edit::brush(tool, *key).is_some_and(|brush| {
            (tool != 15 || brush.operations[0] == 1)
                && squares.contains(&brush.tip.instance) == square
        })
    };
    let mut keys = crate::resources::keys_of_type(type_id).into_iter();
    keys.find(fits).unwrap()
}

#[test]
#[ignore = "requires OPENHOOD_GAME_DIR and OPENHOOD_BOOT_SCRATCH for the brushes and their marks"]
fn a_brush_shows_its_width_and_state_on_the_ground() -> Result<()> {
    use crate::{scene_pick::kind, user_tools, windows::pick};
    use oh_formats::objd::build::{PAINT, SCULPT, WATER};
    extern "system" fn no_xml(_: *const u8, _: usize, _: *const u16) -> *mut std::ffi::c_void {
        std::ptr::null_mut()
    }
    // Another test of this process may have mounted the packages already.
    crate::resources::oh_xml_enable(Some(no_xml));
    let _guard = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let own = |type_id| Tgi {
        type_id,
        group: 0,
        instance: ID,
    };
    // A lot without paint: version 14 and no layer, version 3 and no key.
    let paints = [14_u32, 0, u32::MAX, 0, 0];
    let paints = paints.iter().flat_map(|word| word.to_le_bytes()).collect();
    let more = vec![
        (own(types::LOT_TERRAIN_LAYERS), paints),
        (own(types::LOT_KEYS), vec![3, 0, 0, 0, 0, 0, 0]),
    ];
    let _resources = mount_saved_world(Arc::new(package_with(false, -1., more)?), None, None)?;
    let _reader = mount()?;
    set_height(ID, 3., 2., 6.);
    set_height(ID, 2., 3., 4.5);
    crate::display_levels::set_active(ID);
    user_tools::init_manager();
    assert_eq!(
        crate::saved_native_reader::swarm::openhood_set_swarm_view_v1(3., 9., -3., 0., -0.6, 0.8),
        1
    );
    let pointer = |event: u32, [x, z]: [f32; 2]| {
        let [x, y] = pick::point_at(kind::TERRAIN, 0, [x, 5., z]);
        let button = if event == 2 { 0 } else { 1000 };
        user_tools::input::mouse(event, x, y, button, 0);
    };
    let name = || {
        let guid = marks().first().map(|mark| mark.0)?;
        let readers = READERS.lock().unwrap();
        let world = &readers.active.as_ref().unwrap().world;
        world.effect(guid).map(|effect| effect.name.clone())
    };
    let message = |id, value| user_tools::input::generic(id, value, 0., 0, 0);
    let states = [
        (15, SCULPT, false, "terrainRaiseCir", "Active"),
        (15, SCULPT, true, "terrainRaiseSq", "Active"),
        (18, PAINT, false, "terrainPaintCir", "Add"),
        (23, WATER, false, "waterPondCir", "Active"),
    ];
    for (tool, type_id, square, shape, active) in states {
        let product = brush_product(tool, type_id, square);
        assert!(user_tools::input::set(
            tool as i32,
            [product, user_tools::input::EMPTY, user_tools::input::EMPTY],
            None,
            0
        ));
        assert!(marks().is_empty(), "no mark before the pointer is there");
        let own = tool_edit::brush(tool, product).unwrap().width;
        message(79_094_647, 3. / own);
        message(79_094_705, 5.);
        pointer(2, [3., 2.5]);
        assert_eq!(name(), Some(format!("{shape}Inactive")));
        let marks_now = marks();
        // Both contours lie around the pointer, and the outer one has the
        // whole width of the brush.
        let span = |axis: usize| {
            let all = marks_now.iter().flat_map(|mark| mark.2);
            let values: Vec<_> = all.map(|corner| corner[axis]).collect();
            let low = values.iter().copied().fold(f32::MAX, f32::min);
            (low, values.into_iter().fold(f32::MIN, f32::max))
        };
        let near = |(a, b): (f32, f32), c: f32, d: f32| (a - c).abs() < 0.1 && (b - d).abs() < 0.1;
        assert!(
            near(span(0), 1.5, 4.5) && near(span(2), 1., 4.),
            "{shape} {:?}",
            span(0)
        );
        pointer(0, [3., 2.5]);
        assert_eq!(name(), Some(format!("{shape}{active}")));
        pointer(3, [3., 2.5]);
        pointer(2, [3.2, 2.5]);
        assert_eq!(name(), Some(format!("{shape}Inactive")));
        let owners: std::collections::BTreeSet<_> = marks().iter().map(|mark| mark.0).collect();
        assert_eq!(owners.len(), 1, "the mark before it is gone");
    }
    // A stroke changes the ground below its mark and nothing beside it.
    let product = brush_product(15, SCULPT, true);
    assert!(user_tools::input::set(
        15,
        [product, user_tools::input::EMPTY, user_tools::input::EMPTY],
        None,
        0
    ));
    message(79_094_705, 0.);
    let before = [1., 2., 3., 4., 5.].map(|x| level_height(x, 2., 0));
    let package = || save_resource_scope::active_package().unwrap().unwrap();
    let undos = || {
        let readers = READERS.lock().unwrap();
        let reader = readers.active.as_ref().unwrap();
        reader.tool_history.visible_counts(reader.play_mode, false)
    };
    // The heights that the scene gets, as the app asks for them every frame.
    let mut revision = 0;
    let mut seen = [0.; 42];
    let mut look = || {
        let next = copy(revision, &mut seen);
        let fresh = next != revision;
        revision = next;
        (fresh, seen)
    };
    let middle = 2 * (SIZE[0] as usize + 1) + 3;
    let (_, still) = look();
    let base = package();
    let recorded = undos();
    // Steps are due at times that the test gives, not at those of the clock.
    let mut now = std::time::Instant::now();
    let mut hold = || {
        now += std::time::Duration::from_secs(3600);
        user_tools::input::hold(now);
    };

    pointer(0, [3., 2.]);
    let mut last = look();
    assert!(
        last.1[middle] > still[middle],
        "the press is the first step"
    );
    for _ in 0..3 {
        hold();
        let next = look();
        assert!(next.1[middle] > last.1[middle], "every step is seen");
        last = next;
    }
    // A step is not made before its time.
    user_tools::input::hold(std::time::Instant::now());
    assert!(!look().0);
    assert!(Arc::ptr_eq(&base, &package()), "the save knows nothing yet");
    assert_eq!(before, [1., 2., 3., 4., 5.].map(|x| level_height(x, 2., 0)));
    assert_eq!(undos(), recorded);

    pointer(1, [3., 2.]);
    assert_eq!(look().1, last.1, "the release adds no step");
    let after = [1., 2., 3., 4., 5.].map(|x| level_height(x, 2., 0));
    let changed: Vec<_> = (0..5).filter(|&i| before[i] != after[i]).collect();
    assert_eq!(changed, [1, 2, 3]);
    assert_eq!(undos().0, recorded.0 + 1);
    tool_edit::change_history(false);
    assert_eq!(look().1, still, "one undo takes the whole stroke back");
    assert_eq!(before, [1., 2., 3., 4., 5.].map(|x| level_height(x, 2., 0)));

    // A lost pointer and another tool drop the stroke.
    let base = package();
    for end in 0..2 {
        pointer(0, [3., 2.]);
        // A lot that comes or goes empties the tables of the route search.
        {
            let mut readers = READERS.lock().unwrap();
            let routes = &mut readers.active.as_mut().unwrap().routes;
            routes.invalidate_lot_layout();
        }
        hold();
        assert_ne!(look().1, still);
        if end == 0 {
            pointer(3, [3., 2.]);
        } else {
            user_tools::on_close();
        }
        assert_eq!(look().1, still);
        assert!(Arc::ptr_eq(&base, &package()));
        let readers = READERS.lock().unwrap();
        let reader = readers.active.as_ref().unwrap();
        let saved = bytes(&base, floors::height_grid_key(ID))?;
        let searched = reader.routes.cache.heights(ID);
        assert!(searched.is_some());
        assert!(
            searched == saved.as_deref(),
            "the searches have the saved ground"
        );
    }
    // A stroke of paint shows a package of its own until the release.
    let product = brush_product(18, PAINT, false);
    let keys = [product, user_tools::input::EMPTY, user_tools::input::EMPTY];
    assert!(user_tools::input::set(18, keys, None, 0));
    pointer(0, [3., 2.]);
    let first = tool_edit::ground::package(ID, &base);
    pointer(2, [4., 2.]);
    hold();
    let second = tool_edit::ground::package(ID, &base);
    let (Some(first), Some(second)) = (first, second) else {
        anyhow::bail!("the paint is not seen during the stroke");
    };
    assert!(!Arc::ptr_eq(&first, &second));
    // Another edit below the stroke has the lot read without the paint.
    for redo in [true, false] {
        tool_edit::change_history(redo);
        assert!(tool_edit::ground::package(ID, &package()).is_none());
        let before = scene_media::compositor_revision(ID);
        hold();
        assert!(tool_edit::ground::package(ID, &package()).is_some());
        let after = scene_media::compositor_revision(ID);
        assert!(after > before, "the scene reads the paint again");
    }
    let base = package();
    assert!(Arc::ptr_eq(&base, &package()));
    pointer(1, [4., 2.]);
    assert!(tool_edit::ground::package(ID, &package()).is_none());
    let paint = |package: &Package| -> Result<Vec<_>> {
        let edited = package.entries().iter().filter(|e| package.is_edited(e));
        edited
            .map(|e| Ok((e.tgi, package.read(e)?.into_owned())))
            .collect()
    };
    assert!(
        paint(&package())? == paint(&second)?,
        "the release keeps what is seen"
    );
    user_tools::shutdown_manager();
    assert!(marks().is_empty());
    pick::leave_scene();
    crate::display_levels::set_active(0);
    Ok(())
}
