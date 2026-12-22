use super::*;
use crate::{
    road_network::Roads,
    route_search::height::terrain::Terrain,
    save_resource_scope::mount_saved_world,
    saved_native_reader::{routes::direct_test::flat_ground, SavedNativeReader, TEST_WORLD},
    saved_world_routing::routing_fixture,
};
use oh_dbpf::{PackageWriter, Tgi};
use oh_formats::{
    types,
    world_roads::{Spline, WorldRoads},
};
use oh_world::native_objects::NativeObjects;

#[test]
fn placement_prioritizes_the_narrower_filter_and_resolves_default_ground_by_world() {
    use Filter::*;
    assert_eq!(Filter::from_options(0), None);
    assert_eq!(Filter::from_options(0x2_1800), Some(DryGround));
    assert_eq!(Filter::from_options(0x2_1000), Some(Terrain));
    assert_eq!(Filter::from_options(0x2_0000), Some(Carpet));
    assert_eq!(DryGround.accepts(0, None), None);
    assert_eq!(DryGround.accepts(0, Some(0x0859_db48)), Some(false));
    assert_eq!(DryGround.accepts(0, Some(-1)), Some(true));
    for index in 1..=38 {
        assert_eq!(
            DryGround.accepts(index, None),
            Some([12, 13].contains(&index))
        );
        assert_eq!(
            Terrain.accepts(index, None),
            Some([7, 8, 12, 13, 22, 23].contains(&index))
        );
        assert_eq!(Carpet.accepts(index, None), Some(index == 6));
    }
}

#[test]
fn road_pieces_precede_water_then_only_ground_level_uses_the_material_map() -> Result<()> {
    let _guard = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    assert_eq!(index(0., 0., 0), 0);
    let mut writer = PackageWriter::new();
    let mut bytes = [1u32, 4, 4, 0, 0x8000_0000]
        .into_iter()
        .flat_map(u32::to_le_bytes)
        .collect::<Vec<_>>();
    bytes.push(14);
    writer.add(
        Tgi {
            type_id: types::LOT_TERRAIN_PAINT,
            group: 0,
            instance: 1,
        },
        &bytes,
        false,
    )?;
    let package = Package::from_bytes(writer.finish()?)?;
    let mut routing = routing_fixture(0, false);
    let (ground, map) = flat_ground();
    routing.terrain = Terrain::read(&package, &ground, &map)?;
    routing.heightmap = map;
    routing.extents = Some([0., 0., 256., 256.]);
    routing.sea_level = Some(1.);
    let spline = |z| Spline {
        points: [[2., z], [6., z], [10., z], [14., z]],
        texture_set: 0,
        flag: false,
        flag_b: false,
        flag_c: false,
        links: vec![],
    };
    routing.roads = Some(Roads::new(WorldRoads {
        version: 13,
        roads: vec![spline(7.)],
        sidewalks: vec![spline(18.)],
        ..Default::default()
    }));
    let _resources = mount_saved_world(package.into(), None, None)?;
    let _reader = SavedNativeReader::mount(
        NativeObjects::from_saved([])?,
        [],
        vec![],
        1,
        vec![],
        Default::default(),
        Some(routing),
    )?;
    assert_eq!(index(8., 7., 2), 31);
    assert_eq!(index(8., 12., -1), 32);
    assert_eq!(index(8., 18., 0), 10);
    assert_eq!(index(1., 1., 0), 35);
    let step = |x, z| crate::saved_native_reader::rooms::surface::tests::step([x, 0., z]);
    assert_eq!(step(8., 7.), "cment");
    assert_eq!(step(8., 12.), "cment");
    // The material of a footpath is gravel, but steps on it are not.
    assert_eq!(step(8., 18.), "cment");
    assert_eq!(step(1., 1.), "puddle");
    {
        let package = crate::save_resource_scope::active_package()?.unwrap();
        let mut readers = READERS.lock().unwrap();
        let reader = readers.active.as_mut().unwrap();
        assert_eq!(resolve(reader, &package, [1., 1.], 0, Layers::Finish)?, 14);
        assert_eq!(resolve(reader, &package, [8., 7.], 0, Layers::Ground)?, 31);
    }
    assert_eq!(index(-1., 1., 1), 35);
    READERS
        .lock()
        .unwrap()
        .active
        .as_mut()
        .unwrap()
        .routing
        .as_mut()
        .unwrap()
        .sea_level = Some(0.);
    assert_eq!(index(1., 1., 0), 14);
    assert_eq!(step(1., 1.), "gravel");
    assert_eq!(index(1., 1., 1), 0);
    assert_eq!(index(5., 15., 0), 0);
    Ok(())
}

/// Decode files directly, without a running world, script host or simulator.
#[test]
#[ignore = "requires an installed game and OPENHOOD_TEST_WORLD"]
fn installed_materials_and_lot_paint() -> Result<()> {
    use oh_formats::{lot, world_heightmap::WorldHeightmap};
    use std::{collections::BTreeSet, path::PathBuf};
    let path = PathBuf::from(std::env::var_os("OPENHOOD_TEST_WORLD").context("base world")?);
    let base = Package::open(&path)?;
    let data = if let Some(path) = std::env::var_os("OPENHOOD_TEST_ROUTE_WORLD") {
        Package::open(path)?
    } else {
        Package::open(&path)?
    };
    let entry = base
        .entries()
        .iter()
        .find(|e| e.tgi.type_id == types::WORLD_HEIGHTMAP)
        .context("world heightmap")?;
    let map = WorldHeightmap::parse(&base.read(entry)?)?;
    let terrain = Terrain::read_named(
        &data,
        &base,
        &map,
        path.file_stem().and_then(|n| n.to_str()),
    )?;
    let [width, depth] = map.dimensions();
    let mut world = BTreeSet::new();
    for z in (0..depth - 1).step_by(16) {
        for x in (0..width - 1).step_by(16) {
            world.insert(
                terrain
                    .surface_at([x as f32, z as f32])
                    .ok()
                    .context("world sample")?,
            );
        }
    }
    let mut lots = 0;
    let mut masks = 0;
    let mut materials = BTreeSet::new();
    for entry in data
        .entries()
        .iter()
        .filter(|e| e.tgi.type_id == types::LOT_TERRAIN_LAYERS)
    {
        let id = entry.tgi.instance;
        let lot = Lot::read(&data, id)?;
        let paint = paint::Paint::read(&lot)?;
        let list = lot::parse_terrain_layers(&data.read(entry)?)?;
        lots += 1;
        masks += list.layers.len();
        for z in (0..lot.dimensions[1]).step_by(3) {
            for x in (0..lot.dimensions[0]).step_by(3) {
                for sector in [1, 2, 4, 8] {
                    let part = Part {
                        tile: [x as i32, z as i32],
                        sector,
                        level: 0,
                    };
                    if let Some(texture) = paint.texture(part)? {
                        materials.insert(brush_surface(texture)?);
                    }
                }
            }
        }
    }
    eprintln!(
        "{lots} lots, {masks} masks, {} lot materials, {} world materials",
        materials.len(),
        world.len()
    );
    assert!(lots > 0 && masks > 0 && materials.iter().any(|&v| v != 0));
    if let Some(trace) = std::env::var_os("OPENHOOD_TEST_SURFACE_TRACE") {
        replay(&base, &data, terrain, &std::fs::read_to_string(trace)?)?;
    }
    Ok(())
}

/// Feed recorded arguments into an empty test reader with only the static
/// geometry attached. Never open a save slot or mount its objects/scripts.
fn replay(base: &Package, data: &Package, terrain: Terrain, trace: &str) -> Result<()> {
    use crate::saved_world_routing::{world_extents, WORLD_DESCRIPTION};
    use oh_formats::{lot_routing, world_roads, world_water};
    let resource = |type_id| -> Result<Vec<u8>> {
        let key = Tgi {
            type_id,
            group: 0,
            instance: 1,
        };
        for package in [data, base] {
            if let Some(bytes) = super::super::resource(package, key)? {
                return Ok(bytes.into_owned());
            }
        }
        anyhow::bail!("missing world geometry {key}")
    };
    let _guard = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut routing = routing_fixture(0, false);
    routing.extents = world_extents(&resource(WORLD_DESCRIPTION)?, 1.);
    routing.sea_level = Some(world_water::parse(&resource(world_water::TYPE_ID)?)?.sea_level);
    routing.roads = Some(Roads::new(world_roads::parse(&resource(
        world_roads::TYPE_ID,
    )?)?));
    routing.terrain = terrain;
    for entry in data
        .entries()
        .iter()
        .filter(|e| e.tgi.type_id == types::LOT_LOCATION)
    {
        routing
            .lots
            .push(lot_routing::parse(&data.read(entry)?)?.placement());
    }
    let _reader = SavedNativeReader::mount(
        NativeObjects::from_saved([])?,
        [],
        vec![],
        1,
        vec![],
        Default::default(),
        Some(routing),
    )?;
    let mut readers = READERS.lock().unwrap();
    let reader = readers.active.as_mut().unwrap();
    let mut counts = std::collections::BTreeMap::new();
    for line in trace.lines().filter_map(|s| s.strip_prefix("surface\t")) {
        let mut words = line.split_whitespace();
        let x = words.next().context("X")?.parse()?;
        let z = words.next().context("Z")?.parse()?;
        let level = words.next().context("level")?.parse()?;
        let sample = resolve(reader, data, [x, z], level, Layers::All)
            .with_context(|| format!("sample {line}"))?;
        *counts.entry(sample).or_insert(0usize) += 1;
    }
    eprintln!("Surface histogram {counts:?}");
    assert!(!counts.is_empty());
    Ok(())
}
