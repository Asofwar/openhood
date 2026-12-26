use super::*;
use crate::{
    route_search::{geometry::tests::Fixture, world_lot::tests::lot_package},
    save_resource_scope::{mount_saved_world, SavedWorldMount},
    saved_native_reader::{Reader, SavedNativeReader, TEST_WORLD},
    saved_world_routing::routing_fixture,
};
use anyhow::Result;
use oh_dbpf::{PackageWriter, Tgi};
use oh_formats::{lot::floors, types};
use oh_world::native_objects::{NativeLocation, NativeObjectState, NativeObjects, NativeTransform};
use std::sync::PoisonError;

const ID: u64 = 0x77;
const GABLE: Tgi = Tgi {
    type_id: types::ROOF_STYLE,
    group: 0,
    instance: 0xA4A4_0594_A5F2_C200,
};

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

fn at(package: &Arc<Package>, position: [f32; 3]) -> bool {
    let view = LotView::read(package, ID).unwrap();
    shelter(&view, view.local(position), package).unwrap()
}

fn shelter(lot: &LotView, point: LotPoint, package: &Arc<Package>) -> Result<bool, Unsupported> {
    covered(lot, point, package, &mut Cache::default())
}

#[test]
fn the_closest_storey_uses_only_the_sector_directly_overhead() {
    let lot = Arc::new(lot_package(0., [0, 0]));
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
    let lot = Arc::new(Package::from_bytes(writer.finish()?)?);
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
    let package = Arc::new(with_roof()?);
    // This sector centre lies on the overhang at x = 0.5.
    assert!(at(&package, [0.49, 5., 0.875]));
    assert!(!at(&package, [0.49, 8., 0.875]));
    assert!(!at(&package, [0.125, 5., 0.5]));
    assert!(at(&package, [1.5, 8., 0.25]));
    Ok(())
}

#[test]
fn a_roof_without_a_key_table_is_a_gable() -> Result<()> {
    let base = with_roof()?;
    let mut writer = PackageWriter::new();
    for entry in base
        .entries()
        .iter()
        .filter(|e| e.tgi.type_id != types::LOT_KEYS)
    {
        writer.add(entry.tgi, &base.read(entry)?, false)?;
    }
    let gable = words(&[2, 24, 0, 1, 0, 0, 0.5_f32.to_bits(), 0]);
    writer.add(GABLE, &gable, false)?;
    let package = Arc::new(Package::from_bytes(writer.finish()?)?);
    // A floor covers the first point, the roof the second.
    assert!(at(&package, [0.5, 5., 0.125]));
    let view = LotView::read(&package, ID).unwrap();
    for (position, covered) in [([1.5, 8., 0.25], true), ([0.125, 8., 0.5], false)] {
        let answer = shelter(&view, view.local(position), &package);
        assert_eq!(answer.ok(), Some(covered), "{position:?}");
    }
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

fn mount_lot() -> Result<SavedNativeReader> {
    let mut routing = routing_fixture(0, false);
    let mut location = Fixture::on_floor(0).bytes();
    location[20..28].copy_from_slice(&ID.to_le_bytes());
    // A lot of whole tiles with half a tile around it.
    for (index, bound) in [-0.5_f32, -0.5, 2.5, 2.5].into_iter().enumerate() {
        let at = 223 + index * 4;
        location[at..at + 4].copy_from_slice(&bound.to_le_bytes());
    }
    routing
        .lots
        .push(oh_formats::lot_routing::parse(&location)?.placement());
    routing.extents = Some([0., 0., 16., 16.]);
    SavedNativeReader::mount(
        NativeObjects::from_saved([])?,
        [],
        vec![],
        1,
        vec![],
        Default::default(),
        Some(routing),
    )
}

#[test]
fn live_query_resolves_a_lot_and_returns_false_in_open_world_space() -> Result<()> {
    let _guard = TEST_WORLD.lock().unwrap_or_else(PoisonError::into_inner);
    assert_eq!(at_position([0.49, 5., 0.875]), 0);
    let _resources = mount_saved_world(with_roof()?.into(), None, None)?;
    let reader = mount_lot()?;
    assert_eq!(at_position([0.49, 5., 0.875]), 1);
    assert_eq!(at_position([0.49, 8., 0.875]), 0);
    assert_eq!(at_position([0.5, 5., 0.125]), 1);
    assert_eq!(at_position([7., 5., 7.]), 0);
    // The trace gives the same answers in one value.
    for position in [[0.49, 5., 0.875], [0.49, 8., 0.875], [7., 5., 7.]] {
        assert_eq!(traced(position) >> 2, 1 + i32::from(at_position(position)));
    }
    assert_eq!(traced([-50., 5., -50.]), 2 + 4);
    assert!(reader.unsupported_calls()?.is_empty());
    Ok(())
}

/// A refused call can end the session, so a trace must not record one.
#[test]
fn the_trace_leaves_no_refusal_where_the_game_would() -> Result<()> {
    let _guard = TEST_WORLD.lock().unwrap_or_else(PoisonError::into_inner);
    // The lot has a location but no resources.
    let empty = Package::from_bytes(PackageWriter::new().finish()?)?;
    let _resources = mount_saved_world(empty.into(), None, None)?;
    let reader = mount_lot()?;
    assert_eq!(traced([0.5, 5., 0.5]), 0);
    assert!(reader.unsupported_calls()?.is_empty());
    assert_eq!(at_position([0.5, 5., 0.5]), 0);
    assert_eq!(
        crate::saved_native_reader::is_position_outside([0.5, 5., 0.5]),
        0
    );
    assert_eq!(reader.unsupported_calls()?.len(), 2);
    Ok(())
}

const GREENHOUSE: Tgi = Tgi {
    type_id: types::OBJD,
    group: 0,
    instance: 0x6E,
};

/// A version 0x1A catalog entry with the greenhouse bit.
fn greenhouse_definition() -> Vec<u8> {
    let mut body = words(&[0]); // No material presets.
    body.push(0); // Empty instance name.
    body.extend(words(&[12, 0, 0, 0, 0])); // Common product, two string keys.
    body.extend([0; 2]); // Empty internal name and description.
    body.extend(words(&[0; 3]));
    body.push(0);
    body.extend(0_u64.to_le_bytes()); // Thumbnail.
    body.push(0);
    body.extend(words(&[0; 2]));
    body.extend([0; 2]);
    body.extend(words(&[0; 2])); // Sort priority and model link.
    body.extend(words(&[0, 1 << 17, 0, 0, 0, 0])); // Placement and flags.
    body.extend([0; 2]); // No wall cutouts or script.
    body.extend(words(&[0; 15]));
    let mut definition = words(&[0x1a, 4 + body.len() as u32, 20]);
    definition.extend(body);
    definition.extend(words(&[1, 0, 0, 0, 0]));
    definition
}

fn state(guid: u64, catalog: Tgi, x: f32) -> NativeObjectState {
    NativeObjectState {
        guid,
        group: ID,
        group_origin: [0.; 3],
        group_heading: 0.,
        destination_frame: Some(Default::default()),
        spatial: Default::default(),
        lighting_dimmer: None,
        sacs: false,
        audio: false,
        catalog: Some(catalog),
        preset: None,
        visual: None,
        slot_resource: None,
        managed_record: None,
        location: Some(NativeLocation {
            flags: 0,
            x,
            z: 1.,
            level: 0,
        }),
        transform: Some(pose([x, 0., 1.])),
    }
}

fn pose(position: [f32; 3]) -> NativeTransform {
    NativeTransform {
        position,
        rotation: [0., 0., 0., 1.],
        parent: None,
    }
}

fn with_reader<T>(query: impl FnOnce(&mut Reader) -> T) -> T {
    let mut readers = READERS.lock().unwrap_or_else(PoisonError::into_inner);
    query(readers.active.as_mut().unwrap())
}

/// Answer once with what is kept from earlier queries and once without.
fn compared<T: PartialEq + std::fmt::Debug>(query: impl Fn() -> T) -> T {
    let kept = query();
    let cache = with_reader(|reader| reader.shelter.take());
    let fresh = query();
    with_reader(|reader| *reader.shelter.get_mut() = cache);
    assert_eq!(kept, fresh);
    kept
}

fn synthetic_world(package: Package) -> Result<(SavedWorldMount, SavedNativeReader)> {
    let resources = mount_saved_world(package.into(), None, None)?;
    let mut routing = routing_fixture(0, false);
    let mut location = Fixture::on_floor(0).bytes();
    location[20..28].copy_from_slice(&ID.to_le_bytes());
    routing
        .lots
        .push(oh_formats::lot_routing::parse(&location)?.placement());
    routing.extents = Some([0., 0., 16., 16.]);
    let plain = Tgi {
        instance: 0x6F,
        ..GREENHOUSE
    };
    let reader = SavedNativeReader::mount(
        NativeObjects::from_saved([state(10, GREENHOUSE, 1.), state(11, plain, 2.)])?,
        [],
        vec![],
        1,
        vec![crate::saved_native_reader::SavedLotBinding {
            id: ID,
            editable: 1,
            reserved: 0,
        }],
        Default::default(),
        Some(routing),
    )?;
    Ok((resources, reader))
}

#[test]
fn a_kept_greenhouse_follows_every_change_of_the_lots_objects() -> Result<()> {
    let _guard = TEST_WORLD.lock().unwrap_or_else(PoisonError::into_inner);
    let base = with_roof()?;
    let package = base.with_overlay([(GREENHOUSE, Some(greenhouse_definition()))])?;
    let _world = synthetic_world(package)?;
    let centre = || compared(|| with_reader(|reader| greenhouse_center(reader, ID)));
    let elsewhere = |guid, group| {
        with_reader(|reader| {
            let at = state(guid, GREENHOUSE, 1.).location.unwrap();
            reader.world.set_placement(guid, group, at).unwrap();
        });
    };
    assert_eq!(centre(), Some([1., 0., 1.]));
    let inside = || crate::saved_native_reader::is_pos_inside_greenhouse([1., 0., 1.]);
    assert_eq!(inside(), 1);
    // A saved one that changes its group, there and back.
    elsewhere(10, 0x99);
    assert_eq!(centre(), None);
    assert_eq!(inside(), 0);
    elsewhere(10, ID);
    assert_eq!(centre(), Some([1., 0., 1.]));

    // A new one replaces it from its first moment on the lot.
    let created = crate::saved_native_reader::stage_object(
        GREENHOUSE,
        None,
        None,
        None,
        true,
        oh_world::native_objects::appearance::Appearance::from_catalog(true, true),
    )?;
    assert_eq!(centre(), Some([1., 0., 1.]));
    with_reader(|reader| {
        crate::saved_native_reader::register_created_object(
            reader,
            created.handle,
            created.guid,
            ID,
            Some(pose([3., 0., 2.])),
        )
        .unwrap();
    });
    assert_eq!(centre(), Some([3., 0., 2.]));
    with_reader(|reader| {
        let at = Some(pose([2., 0., 2.5]));
        assert!(reader.world.place_dynamic(created.handle, ID, at));
    });
    assert_eq!(centre(), Some([2., 0., 2.5]));
    with_reader(|reader| {
        assert!(reader.world.remove_dynamic(created.handle));
        reader.dynamic.remove(&created.guid);
    });
    assert_eq!(centre(), Some([1., 0., 1.]));
    Ok(())
}

#[test]
fn a_kept_roof_and_catalog_give_way_to_an_edited_lot() -> Result<()> {
    let _guard = TEST_WORLD.lock().unwrap_or_else(PoisonError::into_inner);
    let _world = synthetic_world(with_roof()?)?;
    let edit = |change: (Tgi, Option<Vec<u8>>)| {
        let package = crate::save_resource_scope::active_package()
            .unwrap()
            .unwrap();
        let changed = [change.0].into();
        let next = package.with_overlay([change]).unwrap();
        crate::save_resource_scope::install_lot(&package, next, &changed, || Some(())).unwrap();
    };
    let roofed = || compared(|| at_position([1.5, 8., 0.25]));
    assert_eq!(roofed(), 1);
    let bytes = {
        let package = with_roof()?;
        let entry = package
            .entries()
            .iter()
            .find(|e| e.tgi == key(types::LOT_ROOF))
            .unwrap();
        package.read(entry)?.into_owned()
    };
    edit((key(types::LOT_ROOF), None));
    assert_eq!(roofed(), 0);
    edit((key(types::LOT_ROOF), Some(bytes)));
    assert_eq!(roofed(), 1);
    // The floor above is not kept here; the lot views follow their own edits.
    let centre = || compared(|| with_reader(|reader| greenhouse_center(reader, ID)));
    assert_eq!(centre(), None);
    edit((GREENHOUSE, Some(greenhouse_definition())));
    assert_eq!(centre(), Some([1., 0., 1.]));
    Ok(())
}

/// The seasons scripts ask about every Sim, puddle and lightning target, so
/// the answer must exist for each tile of a saved world, and what earlier
/// queries keep must not change it.
#[test]
#[ignore = "requires OPENHOOD_BOOT_SAVE and OPENHOOD_GAME_DIR"]
fn saved_world_answers_the_shelter_query_on_every_tile() -> Result<()> {
    use std::time::{Duration, Instant};

    let _guard = TEST_WORLD.lock().unwrap_or_else(PoisonError::into_inner);
    let path = std::env::var_os("OPENHOOD_BOOT_SAVE").expect("missing save slot");
    let slot = crate::save_slot::IndexedSaveSlot::open(std::path::Path::new(&path))?;
    let graph = slot.active_world_objects()?;
    let graph = oh_formats::save_objects::parse(&graph)?;
    let saved = crate::saved_world_objects::parse(slot.active_world(), &graph)?;
    let routing = crate::saved_world_routing::SavedWorldRouting::open(&slot)?;
    let package = slot.active_world_package();
    let _mount = mount_saved_world(package.clone(), None, None)?;
    let objects = saved.objects.iter().filter_map(|object| {
        let at = object.transform.as_ref()?;
        Some(NativeObjectState {
            group: object.group_id,
            location: object.location,
            transform: Some(NativeTransform {
                position: at.position,
                rotation: at.rotation,
                parent: None,
            }),
            catalog: object.catalog,
            ..state(object.guid, GREENHOUSE, 0.)
        })
    });
    let reader = SavedNativeReader::mount(
        NativeObjects::from_saved(objects)?,
        [],
        vec![],
        1,
        vec![],
        Default::default(),
        Some(routing),
    )?;
    let [mut lots, mut points, mut repeated, mut sheltered, mut greenhouses] = [0_u32; 5];
    let mut total = [Duration::ZERO; 2];
    let mut slowest = [Duration::ZERO; 2];
    for entry in package
        .entries()
        .iter()
        .filter(|entry| entry.tgi.type_id == types::LDES && entry.tgi.group == 0)
    {
        let id = entry.tgi.instance;
        let lot = LotView::read(&package, id).expect("unreadable lot");
        let [width, depth, _] = lot.grid_dimensions().expect("missing lot dimensions");
        let mut asked = Vec::new();
        for [x, z] in (0..width).flat_map(|x| (0..depth).map(move |z| [x, z])) {
            let [x, z] = [x, z].map(|v| v as f32 + 0.4);
            for level in 0..3 {
                let Ok(y) = lot.floor_at(LotPoint { x, y: 0., z }, level, true) else {
                    continue; // the lot has no such storey
                };
                let [world_x, world_z] = lot.world_xz([x, z]);
                asked.push([world_x, y, world_z]);
            }
        }
        at_position(asked[0]);
        let mut spent = [Duration::ZERO; 2];
        let mut count = 0;
        for (index, &at) in asked.iter().enumerate() {
            let clock = Instant::now();
            let kept = at_position(at);
            let elapsed = clock.elapsed();
            sheltered += u32::from(kept != 0);
            // Repeating every point without the cache would take minutes.
            if index % 37 != 0 {
                continue;
            }
            let cache = with_reader(|reader| reader.shelter.take());
            let clock = Instant::now();
            assert_eq!(kept, at_position(at), "lot {id:016X} at {at:?}");
            spent = [spent[0] + clock.elapsed(), spent[1] + elapsed];
            with_reader(|reader| *reader.shelter.get_mut() = cache);
            count += 1;
        }
        greenhouses += u32::from(with_reader(|r| greenhouse_center(r, id)).is_some());
        points += asked.len() as u32;
        repeated += count;
        lots += 1;
        total = [0, 1].map(|i| total[i] + spent[i]);
        if spent[0] / count > slowest[0] {
            slowest = spent.map(|time| time / count);
        }
    }
    eprintln!(
        "{lots} lots, {greenhouses} with a greenhouse, {points} points, {sheltered} sheltered, \
         {repeated} repeated; a query without and with the cache: {:?} on average, \
         {slowest:?} on the slowest lot",
        total.map(|time| time / repeated),
    );
    assert!(sheltered > 0 && sheltered < points);
    assert!(reader.unsupported_calls()?.is_empty());
    Ok(())
}
