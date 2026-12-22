use super::super::cover;
use super::*;
use crate::{
    route_search::{geometry::tests::Fixture, world_lot::tests::lot_package_at},
    save_resource_scope::mount_saved_world,
    saved_native_reader::{SavedNativeReader, READERS, TEST_WORLD},
    saved_world_routing::routing_fixture,
};
use oh_dbpf::{Package, PackageWriter};
use oh_formats::{
    footprint::{Area, Footprint},
    lot, lot_routing,
};
use oh_world::native_objects::{
    NativeGroupFrame, NativeLocation, NativeObjectState, NativeObjects, NativeSpatialComponents,
    NativeTransform,
};
use std::{f32::consts::FRAC_PI_4, sync::Arc};

const LOT: u64 = 73;
const CATALOG: Tgi = Tgi {
    type_id: types::OBJD,
    group: 0,
    instance: 1,
};

fn cut(start: [f32; 2], end: [f32; 2]) -> DirectedWallCutout {
    DirectedWallCutout {
        start,
        end,
        mode: 0,
        mask_key_index: 0,
        mask: None,
    }
}

#[test]
fn only_passages_and_flagged_products_keep_snow_away() {
    let product = |object_flags, secondary_flags, build_categories| objd::Object {
        object_flags,
        secondary_flags,
        build_categories,
        wall_cutouts: vec![cut([0., 0.], [1., 0.])],
        ..Default::default()
    };
    let shelter = |a, b, c| Shelter::of(product(a, b, c));
    let openings = Some(Shelter::Openings(vec![cut([0., 0.], [1., 0.])]));
    // A window, a plain object and one whose model takes no snow.
    assert_eq!(shelter(0x10, 0, 0), None);
    assert_eq!(shelter(0, 0, 0), None);
    assert_eq!(shelter(0, 0x2000, 0), None);
    // A door is a door by its category, which its flags can imply.
    assert_eq!(shelter(0x8, 0, 0), openings);
    assert_eq!(shelter(0x20, 0, 0), openings);
    assert_eq!(shelter(0, 0x1000, 0x2), openings);
    assert_eq!(shelter(0x10_0000, 0x1000, 0x400), openings);
    assert_eq!(shelter(0x8, 0x1000, 0x400), Some(Shelter::Areas(5)));
    assert_eq!(shelter(0, 0x1000, 0), Some(Shelter::Areas(6)));
}

fn quarters(mask: &[u8]) -> Vec<([usize; 2], u8)> {
    let tiles = mask.iter().enumerate().filter(|(_, &bits)| bits != 0);
    tiles
        .map(|(i, &bits)| ([i % SIDE, i / SIDE], bits))
        .collect()
}

#[test]
fn a_door_clears_a_square_on_both_sides_of_its_opening() {
    let row = [
        cut([-0.5, -0.5], [0.5, -0.5]),
        cut([0.5, -0.5], [-0.5, -0.5]),
    ];
    let covered = |octant: f32, cutouts: &[DirectedWallCutout]| {
        let mut mask = Mask::default();
        mask.openings(Placement::at([2.5, 3.5], octant * FRAC_PI_4), cutouts);
        quarters(&mask.0)
    };
    assert_eq!(covered(0., &row), [([2, 2], 15), ([2, 3], 15)]);
    assert_eq!(covered(0., &row[..1]), [([2, 3], 15)]);
    // A diagonal door: a square of two tiles' area on each side.
    assert_eq!(
        covered(1., &row[..1]),
        [
            ([2, 3], 2 | 4),
            ([3, 3], 4 | 8),
            ([2, 4], 1 | 2),
            ([3, 4], 1 | 8)
        ]
    );
    assert_eq!(
        covered(1., &row),
        [
            ([1, 2], 2 | 4),
            ([2, 2], 4 | 8),
            ([1, 3], 1 | 2),
            ([2, 3], 15),
            ([3, 3], 4 | 8),
            ([2, 4], 1 | 2),
            ([3, 4], 1 | 8)
        ]
    );
    // Tiles outside the mask are left out.
    let mut mask = Mask::default();
    mask.openings(Placement::at([0.5, 0.5], 0.), &row);
    assert_eq!(quarters(&mask.0), [([0, 0], 15)]);
}

/// Two by two tiles with open ground at the world's origin.
fn package() -> Arc<Package> {
    let base = lot_package_at(LOT, [0., 5., 0.], 0., [0, 0], &[0]);
    let mut writer = PackageWriter::new();
    for entry in base.entries() {
        writer
            .add(entry.tgi, &base.read(entry).unwrap(), false)
            .unwrap();
    }
    let terrain: Vec<u8> = [1_u32, 3, 3]
        .into_iter()
        .chain([0; 9])
        .flat_map(u32::to_le_bytes)
        .collect();
    let key = lot::floors::terrain_grid_key(LOT);
    writer.add(key, &terrain, false).unwrap();
    Arc::new(Package::from_bytes(writer.finish().unwrap()).unwrap())
}

fn object(guid: u64, catalog: Tgi, [x, z]: [f32; 2]) -> NativeObjectState {
    NativeObjectState {
        guid,
        group: LOT,
        group_origin: [0.; 3],
        group_heading: 0.,
        destination_frame: Some(NativeGroupFrame::default()),
        spatial: NativeSpatialComponents {
            footprint: true,
            ..Default::default()
        },
        lighting_dimmer: None,
        sacs: false,
        audio: false,
        catalog: Some(catalog),
        preset: None,
        visual: None,
        slot_resource: None,
        managed_record: None,
        transform: Some(NativeTransform {
            position: [x, 5., z],
            rotation: [0., 0., 0., 1.],
            parent: None,
        }),
        location: Some(NativeLocation {
            flags: 0,
            x,
            z,
            level: 0,
        }),
    }
}

/// A 0.2 m square in front of the origin, where only the quarter towards +x
/// of a tile lies when the object stands in its middle.
fn footprint(flags: u32) -> FootprintState {
    let area = Area {
        name: 1,
        priority: 0,
        flags,
        intersection: 0,
        surface_type: 1,
        extra_mask: None,
        surface_attributes: 0,
        level_offset: 0,
        height: None,
        bounds: [0.2, -0.1, 0.4, 0.1],
        points: vec![[0.2, -0.1], [0.4, -0.1], [0.4, 0.1], [0.2, 0.1]],
    };
    let resource = Footprint {
        version: 6,
        areas: vec![area],
        slots: vec![],
    };
    FootprintState::created([None; 2], [Some(&resource), None]).unwrap()
}

#[test]
fn the_mask_follows_only_the_objects_that_keep_snow_away() {
    let _guard = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let package = package();
    let _resources = mount_saved_world(package.clone(), None, None).unwrap();
    let plain = Tgi {
        instance: 2,
        ..CATALOG
    };
    let mut geometry = Fixture::on_floor(0);
    geometry.leaf(0, &[]);
    let mut routing = routing_fixture(7, false);
    let placement = lot_routing::parse(&geometry.bytes()).unwrap().placement();
    routing.lots.push(placement);
    let _mount = SavedNativeReader::mount(
        NativeObjects::from_saved([]).unwrap(),
        [],
        vec![],
        2,
        vec![crate::saved_lot_groups::SavedLotBinding {
            id: LOT,
            editable: 1,
            reserved: 0,
        }],
        Default::default(),
        Some(routing),
    )
    .unwrap();
    let mut readers = READERS.lock().unwrap();
    let reader = readers.active.as_mut().unwrap();
    // Only created objects can be turned.
    for object in [object(8, CATALOG, [0.5, 0.5]), object(9, plain, [1.5, 0.5])] {
        reader.world.insert_dynamic(object).unwrap();
    }
    reader.presentation.snow_shelters =
        Catalog::from([(CATALOG, Some(Shelter::Areas(6))), (plain, None)]);
    for guid in [8, 9] {
        reader
            .footprints
            .insert(guid, ObjectFootprint::Loaded(footprint(6)));
    }
    let snow = |reader: &mut Reader| -> Vec<_> {
        cover(reader, Some(&package), LOT, 1., &[8, 9])
            .unwrap()
            .iter()
            .map(|cell| (cell.cell, cell.snow, cell.snow_quarters))
            .collect()
    };
    let built = |reader: &Reader| {
        let cache = &reader.lot_state[&LOT].weather.ground;
        (cache.mask.as_ptr(), cache.covered.as_ptr())
    };
    let open = |x, z| ([x, z], 255, 15);
    // The object covers its whole tile, the plain one nothing.
    assert_eq!(snow(reader), [open(1, 0), open(0, 1), open(1, 1)]);
    let first = built(reader);
    assert_eq!(snow(reader).len(), 3);
    let turn = |reader: &mut Reader, guid, angle: f32| {
        let handle = reader.world.handle_for_guid(guid).unwrap();
        let (sin, cos) = (angle / 2.).sin_cos();
        reader
            .world
            .set_dynamic_rotation(handle, [0., sin, 0., cos])
            .expect("a created object turns");
    };
    turn(reader, 9, FRAC_PI_4);
    assert_eq!(snow(reader).len(), 3);
    assert_eq!(built(reader), first, "a plain object must not rebuild");

    // Diagonally it covers only what the area touches.
    turn(reader, 8, FRAC_PI_4);
    let cells = snow(reader);
    assert_eq!(cells.len(), 4);
    assert_eq!(cells[0].0, [0, 0]);
    assert!(![0, 15].contains(&cells[0].2), "{:?}", cells[0]);
    assert_eq!(built(reader).0, first.0, "the lot itself is not read again");
    assert_ne!(built(reader).1, first.1);

    // A switched-off area lets the snow back.
    let Some(ObjectFootprint::Loaded(state)) = reader.footprints.get_mut(&8) else {
        panic!("loaded above");
    };
    assert!(state.enable(1, false));
    assert_eq!(snow(reader)[0], open(0, 0));
    // No object, no mask; and leaves alone need none.
    assert_eq!(
        cover(reader, Some(&package), LOT, 1., &[]).unwrap().len(),
        4
    );
    assert!(reader.lot_state[&LOT].weather.ground.covered.is_empty());
}

/// How many objects of a played save matter, and what each frame in snow pays
/// for them.
#[test]
#[ignore = "requires the P01 Aurora Skies save in OPENHOOD_BOOT_SAVE and OPENHOOD_GAME_DIR"]
fn saved_lots_know_the_objects_that_keep_snow_away() {
    use crate::saved_native_reader::{lot_roster, placement::lot_mounted::tests::options};
    use std::time::Instant;
    options::with_p01(|package| {
        let mut readers = READERS.lock().unwrap();
        let reader = readers.active.as_mut().unwrap();
        let mut lots: Vec<_> = reader.lot_ids.iter().copied().collect();
        lots.sort_unstable();
        let mut catalog = Catalog::new();
        let (mut with, mut doors, mut others, mut tiles, mut unread) = (0, 0, 0, 0, 0);
        let [mut compare, mut rebuild] = [0.0_f64; 2];
        for id in lots {
            let owners = lot_roster::contents(reader, id);
            let found = find(reader, &mut catalog, &owners);
            let start = Instant::now();
            assert_eq!(find(reader, &mut catalog, &owners), found);
            compare = compare.max(start.elapsed().as_secs_f64() * 1e3);
            if found.is_empty() {
                continue;
            }
            with += 1;
            for blocker in &found {
                match catalog[&blocker.catalog] {
                    Some(Shelter::Openings(_)) => doors += 1,
                    _ => others += 1,
                }
            }
            let start = Instant::now();
            let view = LotView::read(package, id).unwrap();
            let (mask, failed) = covered(reader, &catalog, &view, &found);
            rebuild = rebuild.max(start.elapsed().as_secs_f64() * 1e3);
            tiles += quarters(&mask).len();
            unread += failed;
        }
        println!(
            "snow: {with} lots with {doors} doors and {others} other objects cover {tiles} tiles, \
             {unread} unread; slowest lot: compare {compare:.3} ms, rebuild {rebuild:.3} ms"
        );
        assert!(doors > 0);
        assert_eq!(unread, 0);
    });
}
