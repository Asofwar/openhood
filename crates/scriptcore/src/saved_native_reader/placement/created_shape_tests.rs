//! Routing shapes of objects that were created in play.

use super::*;
use crate::{
    footprints::FootprintState,
    route_search::world::SavedSearchWorld,
    saved_native_reader::{
        footprints::{self, ObjectFootprint},
        manager_for_position, object_position, remove_object_from_manager, set_object_position,
        slot_links,
    },
    saved_world_routing::Settled,
};
use oh_formats::{
    footprint::{Area, Footprint},
    lot_routing::{GeometryData, LotPlacement, ObjectShape},
};

const AREA: u32 = 0xB2;
/// The saved object of the scene that has no saved shape.
const SAVED: u64 = 11;
/// The same with a model that cannot be read, so its shapes are refused.
const SAVED_UNREADABLE: u64 = 12;
/// A tile without anything on it, and its neighbour.
const HERE: [f32; 3] = [0.5, 5., 2.5];
const THERE: [f32; 3] = [4.5, 5., 0.5];

/// A routing area that has no part in placement tests.
fn area(flags: u32, level_offset: i8) -> Area {
    Area {
        name: AREA,
        priority: 0,
        flags,
        intersection: 0,
        surface_type: 1,
        extra_mask: None,
        surface_attributes: 0,
        level_offset,
        height: None,
        bounds: [-0.3, -0.3, 0.3, 0.3],
        points: vec![[-0.3, -0.3], [0.3, -0.3], [0.3, 0.3], [-0.3, 0.3]],
    }
}

/// A created object with these areas, still outside every lot.
fn created(areas: Vec<Area>) -> u64 {
    with_areas(
        footprint_request(MOVABLE_MODEL, Some([None; 2])).object,
        areas,
    )
}

/// A created vehicle with these areas and the scene's slots.
fn vehicle(areas: Vec<Area>) -> u64 {
    staged(None, Some(3), areas)
}

/// A created object whose shapes are refused, as its model cannot be read.
fn unreadable(steering: Option<u32>, areas: Vec<Area>) -> u64 {
    let missing = Tgi {
        type_id: types::VPXY,
        group: 0,
        instance: 0xDEAD,
    };
    staged(Some(missing), steering, areas)
}

fn staged(visual: Option<Tgi>, steering: Option<u32>, areas: Vec<Area>) -> u64 {
    use crate::saved_native_reader::{
        add_object_to_managers, publish_object, stage_catalog_object, CatalogModel,
        DETACHED_POSITION,
    };
    use oh_world::native_objects::appearance::Appearance;
    let model = CatalogModel {
        visual,
        slots: Some(Some(SLOTS)),
        footprint: Some([None; 2]),
        has_transform: true,
        appearance: Appearance::from_catalog(true, true),
        steering,
        lighting: None,
    };
    let staged = stage_catalog_object(MOVABLE_MODEL, model, Default::default()).unwrap();
    assert!(publish_object(staged));
    let managed = add_object_to_managers(staged.guid, 0, DETACHED_POSITION, [0., 0., 1.]);
    assert_eq!(managed, 1);
    with_areas(staged.guid, areas)
}

fn with_areas(object: u64, areas: Vec<Area>) -> u64 {
    with_slot_areas(object, areas, vec![])
}

fn with_slot_areas(object: u64, areas: Vec<Area>, slots: Vec<Area>) -> u64 {
    let resource = Footprint {
        version: 6,
        areas,
        slots,
    };
    let mut state = FootprintState::created([None; 2], [Some(&resource); 2]).unwrap();
    state.registered = true;
    let mut readers = READERS.lock().unwrap();
    let reader = readers.active.as_mut().unwrap();
    reader.lot_ids.insert(LOT);
    let state = ObjectFootprint::Loaded(state);
    reader.footprints.insert(object, state);
    object
}

/// A flight has slots, but no table of its own. One of the save without a
/// readable record is named once and does not end the session.
#[test]
fn a_saved_flight_without_a_record_is_named_once() {
    use crate::saved_native_reader::{
        publish_object, routes::slot_portals::refresh, stage_catalog_object, CatalogModel,
        DETACHED_POSITION,
    };
    use oh_world::native_objects::appearance::Appearance;
    with_floor(|_| {
        let model = CatalogModel {
            visual: None,
            slots: Some(None),
            footprint: None,
            has_transform: true,
            appearance: Appearance::from_catalog(true, true),
            steering: None,
            lighting: None,
        };
        let staged = stage_catalog_object(MOVABLE_MODEL, model, Default::default()).unwrap();
        assert!(publish_object(staged));
        let at = [0., 0., 1.];
        let managed = crate::saved_native_reader::add_object_to_managers(
            staged.guid,
            0,
            DETACHED_POSITION,
            at,
        );
        assert_eq!(managed, 1);
        set_object_position(staged.guid, HERE);
        let named = || {
            assert_eq!(refresh(staged.guid, 3), 0);
            let readers = READERS.lock().unwrap();
            let reader = readers.active.as_ref().unwrap();
            assert!(
                reader.unimplemented.is_empty(),
                "{:?}",
                reader.unimplemented
            );
            reader.routing.as_ref().unwrap().refused().len()
        };
        // Being built: the record comes later.
        assert_eq!(named(), 0);
        let mut readers = READERS.lock().unwrap();
        readers
            .active
            .as_mut()
            .unwrap()
            .dynamic
            .remove(&staged.guid);
        drop(readers);
        assert_eq!([named(), named()], [1, 1]);
    });
}

fn settled(object: u64) -> Option<Settled> {
    let readers = READERS.lock().unwrap();
    let routing = readers.active.as_ref().unwrap().routing.as_ref().unwrap();
    let settled = routing.settled().get(&object)?;
    Some(Settled::clone(settled))
}

/// Whether routing shapes leave a small square on this floor free.
fn free_on(package: &Package, floor: i32, at: [f32; 3]) -> Result<bool, Unsupported> {
    free_at(package, LOT, floor, at)
}

/// The same on any lot, in its own coordinates.
fn free_at(
    package: &Package,
    lot: u64,
    floor: i32,
    [x, _, z]: [f32; 3],
) -> Result<bool, Unsupported> {
    let readers = READERS.lock().unwrap();
    let reader = readers.active.as_ref().unwrap();
    let cache = &reader.routes.cache;
    let world = SavedSearchWorld::from_routing(
        reader,
        package,
        cache,
        &|_, _| None,
        Default::default(),
        Default::default(),
        None,
    )
    .ok_or(Unsupported)?;
    let square = [[-0.1, -0.1], [0.1, -0.1], [0.1, 0.1], [-0.1, 0.1]];
    let square = square.map(|[u, v]| [x + u, z + v]);
    world.unshaped(lot, floor, &square)
}

/// Whether routing shapes leave a small square around the point free.
fn free(package: &Package, at: [f32; 3]) -> Result<bool, Unsupported> {
    free_on(package, 0, at)
}

/// What a lot needs to place a moved object: every tile is outside, on both
/// sides of its floor.
pub(super) fn open_ground() -> Vec<(Tgi, Vec<u8>)> {
    let mut rooms = words(&[1, 6, 4, 1]);
    rooms.extend([0; 6 * 4 * 8]);
    let mut water = words(&[1, 7, 5]);
    water.extend([0; 7 * 5 * 4]);
    vec![
        (lot::rooms::upper_scan_key(LOT), rooms),
        (lot::floors::terrain_grid_key(LOT), water),
    ]
}

fn with_floor(run: impl FnOnce(&Package)) {
    with_changed_floor(Vec::new(), run);
}

/// The same scene with other resources of the lot.
fn with_changed_floor(changed: Vec<(Tgi, Vec<u8>)>, run: impl FnOnce(&Package)) {
    let scene = Scene {
        generated: true,
        unshaped: true,
        replaced: open_ground().into_iter().chain(changed).collect(),
        ..Scene::default()
    };
    with_lot_scene([0., 5., 0., 0.], false, &scene, |package| {
        {
            let mut readers = READERS.lock().unwrap();
            let routing = readers.active.as_mut().unwrap().routing.as_mut().unwrap();
            routing.set_footing(LOT, [6, 4], 0);
        }
        run(package);
    });
}

/// The description of the lot with the flag of a lot in the sea.
fn submerged() -> Vec<(Tgi, Vec<u8>)> {
    let (package, _) = package([0., 5., 0., 0.], false, &Scene::default());
    let mut entries = package.entries().iter();
    let entry = entries.find(|e| e.tgi.type_id == types::LDES).unwrap();
    let mut desc = package.read(entry).unwrap().into_owned();
    let tail = lot::parse_description(&desc).unwrap().tail.len();
    let at = desc.len() - tail + 9;
    desc[at] = 1;
    vec![(entry.tgi, desc)]
}

/// World height of the ground floor there.
const LOT_FLOOR: f32 = HERE[1];

/// Widths of the bodies that keep off an object in the sea.
const BODIES: [f32; 5] = [2., 0.9, 1.1, 1.5, 1.3];

/// Puts the sea level so far above the ground floor of the lot at `HERE`.
fn sea_over_floor(by: f32) {
    let mut readers = READERS.lock().unwrap();
    let routing = readers.active.as_mut().unwrap().routing.as_mut().unwrap();
    let bed = routing.terrain.height(HERE[0], HERE[2]).unwrap() as f32;
    // The lot has raised its floor above the bed of the world.
    assert!(bed + 1. < LOT_FLOOR, "bed at {bed}");
    routing.sea_level = Some(LOT_FLOOR + by);
}

/// Boats and swimmers keep their distance from an object in the sea.
#[test]
fn an_object_in_water_has_references_for_boats_and_swimmers() {
    use crate::resources::TEST_WATER_BODIES;
    let references = |deep: bool, bodies| {
        sea_over_floor(if deep { 0.5 } else { -0.5 });
        TEST_WATER_BODIES.set(Some(bodies));
        let object = created(vec![area(6, 0)]);
        set_object_position(object, HERE);
        let shapes = settled(object);
        remove_object_from_manager(object);
        TEST_WATER_BODIES.set(None);
        shapes.map(|shapes| shapes.geometry.proxies(1).unwrap().len())
    };
    with_changed_floor(submerged(), |package| {
        assert_eq!(references(false, Some(Ok(BODIES))), Some(1));
        assert_eq!(references(true, Some(Ok(BODIES))), Some(10));
        // Without Island Paradise, and with definitions that do not tell the
        // widths.
        assert_eq!(references(true, None), Some(1));
        assert_eq!(references(true, Some(Err(()))), None);
        assert_eq!(free(package, HERE), Ok(true));
    });
    with_floor(|_| assert_eq!(references(true, Some(Ok(BODIES))), Some(1)));
}

#[test]
fn an_object_put_down_in_play_closes_its_cells() {
    with_floor(|package| {
        let object = created(vec![area(6, 0)]);
        assert_eq!(free(package, HERE), Ok(true));
        assert_eq!(settled(object), None);

        set_object_position(object, HERE);
        assert_eq!(free(package, HERE), Ok(false));
        assert_eq!(free(package, THERE), Ok(true));

        set_object_position(object, THERE);
        assert_eq!(free(package, HERE), Ok(true));
        assert_eq!(free(package, THERE), Ok(false));

        remove_object_from_manager(object);
        assert_eq!(free(package, THERE), Ok(true));
        assert_eq!(settled(object), None);
    });
}

/// A lot of the library keeps the flags that the areas of an object had. A
/// flight of stairs has more of them there than its resource has areas.
#[test]
fn an_object_of_a_library_lot_with_flags_of_other_areas_closes_its_cells() {
    use crate::footprints::SavedFootprint;
    with_floor(|package| {
        let object = created(vec![area(6, 0)]);
        let stored = ObjectFootprint::Saved(SavedFootprint {
            registered: true,
            angle: None,
            resources: [Some(FOOTPRINT), None],
            states: [vec![6, 6, 14], vec![2]],
        });
        let mut readers = READERS.lock().unwrap();
        let reader = readers.active.as_mut().unwrap();
        reader.footprints.insert(object, stored);
        drop(readers);
        set_object_position(object, HERE);
        // The area of the resource lies beside its object.
        let area = [HERE[0] + 0.5, HERE[1], HERE[2] + 0.45];
        assert_eq!(free(package, area), Ok(false));
        assert_eq!(free(package, THERE), Ok(true));
    });
}

#[test]
fn a_rug_that_cannot_be_placed_does_not_hide_the_next_one() {
    use crate::saved_native_reader::footsteps::{self, Rugs};
    with_floor(|package| {
        // Placement tests take these areas.
        let [lost, rug] = [created(vec![area(5, 0)]), created(vec![area(5, 0)])];
        set_object_position(lost, HERE);
        set_object_position(rug, HERE);
        let mut readers = READERS.lock().unwrap();
        let reader = readers.active.as_mut().unwrap();
        reader.rugs = Rugs::known(vec![lost, rug]);
        let mut rugs = || footsteps::under(reader, package, HERE).unwrap().rugs;
        assert_eq!(rugs(), [lost, rug]);
        reader.footprints.insert(lost, ObjectFootprint::Unavailable);
        let rugs = footsteps::under(reader, package, HERE).unwrap().rugs;
        assert_eq!(rugs, [rug]);
    });
}

/// The load and each step look for rugs too, before the order does.
#[test]
fn a_rug_that_something_else_found_first_is_still_laid_in_order() {
    use crate::saved_native_reader::{footsteps::Rugs, rug_order};
    with_floor(|package| {
        let [lower, upper] = [created(vec![area(5, 0)]), created(vec![area(5, 0)])];
        set_object_position(lower, HERE);
        set_object_position(upper, HERE);
        {
            let mut readers = READERS.lock().unwrap();
            let reader = readers.active.as_mut().unwrap();
            reader.rugs = Rugs::known(vec![lower, upper]);
            rug_order::settle(reader, package);
        }
        let order = || {
            let rugs = rug_order::of_lot(LOT).into_iter();
            rugs.map(|rug| (rug.id, rug.order)).collect::<Vec<_>>()
        };
        assert_eq!(order(), [(lower, 0), (upper, 1)]);
        let [x, y, z] = HERE;
        set_object_position(lower, [x + 0.01, y, z]);
        assert_eq!(order(), [(upper, 0), (lower, 1)]);

        // A frame without a change is no write that stops a route search.
        // Another test may write at the same time, so one quiet look will do.
        let (revision, _) = rug_order::snapshot(0);
        assert!((0..1000).any(|_| {
            let writes = READERS.writes();
            assert_eq!(rug_order::snapshot(revision), (revision, Vec::new()));
            READERS.writes() == writes
        }));
    });
}

#[test]
fn a_hidden_or_disabled_or_destroyed_object_frees_its_cells() {
    with_floor(|package| {
        let object = created(vec![area(6, 0)]);
        set_object_position(object, HERE);
        let register = |shown| {
            let mut readers = READERS.lock().unwrap();
            footprints::set_registered(readers.active.as_mut().unwrap(), object, shown);
        };
        register(false);
        assert_eq!(free(package, HERE), Ok(true));
        // It returns where it stands by then.
        set_object_position(object, THERE);
        assert_eq!(free(package, THERE), Ok(true));
        register(true);
        assert_eq!(free(package, HERE), Ok(true));
        assert_eq!(free(package, THERE), Ok(false));

        assert_eq!(footprints::enable(object, AREA, false), 2);
        assert_eq!(free(package, THERE), Ok(true));
        assert_eq!(footprints::enable(object, AREA, true), 2);
        assert_eq!(free(package, THERE), Ok(false));

        let destroyed = crate::saved_native_reader::destroy_dynamic(object);
        assert_eq!(destroyed, Some(true));
        assert_eq!(free(package, THERE), Ok(true));
        assert_eq!(settled(object), None);
    });
}

#[test]
fn an_object_in_a_slot_stands_where_its_holder_is() {
    with_floor(|package| {
        let object = created(vec![area(6, 0)]);
        set_object_position(object, HERE);
        // Outside every lot the original registers no footprint.
        let holder = options::slot_holder(None);
        assert_eq!(slot_links::attach_to_slot(object, holder, 45, 0, 0), 0);
        assert_eq!(free(package, HERE), Ok(true));
        assert_eq!(settled(object), None);
    });
}

/// The saved shapes of ordinary objects have these very values.
#[test]
fn the_first_shape_has_the_structure_of_the_saved_ones() {
    with_floor(|_| {
        let place = |areas| {
            let object = created(areas);
            set_object_position(object, HERE);
            settled(object).unwrap()
        };
        let plain = place(vec![area(6, 0)]);
        assert_eq!((plain.lot, plain.level), (LOT, 0));
        let shape = plain.shape().unwrap();
        assert_eq!(shape.flags & 0x7fff_ffff, 0x0e00_0100);
        assert_eq!((shape.clearance, shape.level_offset), (0., 0));
        assert_eq!(shape.groups.len(), 3);
        assert_eq!(shape.groups[0].contours.len(), 1);
        let entries = |settled: &Settled| {
            let entries = settled.entries.iter();
            let read = entries.map(|(floor, e)| (*floor, e.geometry_id, e.metadata));
            read.collect::<Vec<_>>()
        };
        assert_eq!(
            entries(&plain),
            [
                (0, 1, 0x200),
                (0, 1, 0x1),
                (0, 1, 0x2),
                (0, 2, 0x600),
                (0, 2, 0x401),
                (0, 2, 0x402)
            ]
        );
        assert_eq!(plain.geometry.proxies(1), Some(&[2][..]));
        assert!(matches!(
            plain.geometry.record(1).unwrap().data,
            GeometryData::Shape { cost, has_proxies: true, .. } if cost == 10.
        ));
        assert_eq!(
            plain.geometry.record(2).unwrap().data,
            GeometryData::Proxy {
                padding: 0.123,
                permissions: u64::MAX,
                inherit: false
            }
        );

        // With an area of the second group the shape has no reference.
        let stepped = place(vec![area(6, 0), area(0xE, 0)]);
        let shape = stepped.shape().unwrap();
        assert_eq!(shape.flags & 0x7fff_ffff, 0x0c00_0100);
        let filled = shape.groups.iter().map(|g| g.contours.len());
        assert_eq!(filled.collect::<Vec<_>>(), [1, 1, 0]);
        assert_eq!(
            entries(&stepped),
            [(0, 1, 0x200), (0, 1, 0x201), (0, 1, 0x2)]
        );
        assert_eq!(stepped.geometry.proxies(1), Some(&[][..]));
    });
}

/// The original builds one shape for each floor with a routing area.
#[test]
fn an_object_over_several_floors_has_a_shape_on_each() {
    with_floor(|_| {
        {
            let mut readers = READERS.lock().unwrap();
            let routing = readers.active.as_mut().unwrap().routing.as_mut().unwrap();
            routing.add_floor(LOT, 1);
        }
        let object = created(vec![area(6, 0), area(6, 1), area(0xE, 1), area(2, 2)]);
        set_object_position(object, HERE);
        let settled = settled(object).unwrap();
        assert_eq!((settled.lot, settled.level), (LOT, 0));
        let shapes = settled.geometry.object_shapes().map(|shape| {
            let contours = shape.groups.iter().map(|g| g.contours.len());
            let on = (shape.flags >> 16) as u8;
            (shape.index, shape.level_offset, on, contours.collect())
        });
        let expected = [(1, 0, 0, vec![1, 0, 0]), (3, 1, 1, vec![1, 1, 0])];
        assert_eq!(shapes.collect::<Vec<_>>(), expected);
        assert_eq!(settled.geometry.proxies(1), Some(&[2][..]));
        assert_eq!(settled.geometry.proxies(3), Some(&[][..]));
        let entries = settled.entries.iter();
        let mut entries = entries
            .map(|(floor, e)| (*floor, e.geometry_id))
            .collect::<Vec<_>>();
        entries.dedup();
        assert_eq!(entries, [(0, 1), (0, 2), (1, 3)]);

        remove_object_from_manager(object);
        assert_eq!(self::settled(object), None);
    });
}

/// The original counts an open slot area among the others, and names it in a
/// group of its own.
#[test]
fn an_open_slot_area_belongs_to_the_shape() {
    with_floor(|_| {
        let object = footprint_request(MOVABLE_MODEL, Some([None; 2])).object;
        let slots = vec![area(6, 0), area(0xE, 0), area(3, 0)];
        with_slot_areas(object, vec![area(6, 0)], slots);
        set_object_position(object, HERE);
        let counts = || {
            let settled = settled(object).unwrap();
            let groups = settled.shape().unwrap().groups.iter();
            groups.map(|g| g.contours.len()).collect::<Vec<_>>()
        };
        // The slot areas of a new object have no flags before a reset.
        assert_eq!(counts(), [1, 0, 0]);
        footprints::reset(object);
        assert_eq!(counts(), [2, 1, 1]);
    });
}

/// Each floor is closed by the shape for that floor, not by the first one.
#[test]
fn a_line_on_an_upper_floor_meets_the_shape_of_that_floor() {
    with_floor(|_| {
        {
            let mut readers = READERS.lock().unwrap();
            let routing = readers.active.as_mut().unwrap().routing.as_mut().unwrap();
            routing.add_floor(LOT, 1);
        }
        // The upper area is two metres further along X.
        let mut upper = area(6, 1);
        for [x, _] in &mut upper.points {
            *x += 2.;
        }
        upper.bounds = [1.7, -0.3, 2.3, 0.3];
        let object = created(vec![area(6, 0), upper]);
        set_object_position(object, HERE);
        let [x, _, z] = HERE;
        let clear = |x: f32, floor: i32| {
            let readers = READERS.lock().unwrap();
            let routing = readers.active.as_ref().unwrap().routing.as_ref().unwrap();
            routing.blocker_clear([[x, z - 1.], [x, z + 1.]], floor, [0; 2])
        };
        assert_eq!([0, 1].map(|floor| clear(x, floor)), [false, true]);
        assert_eq!([0, 1].map(|floor| clear(x + 2., floor)), [true, false]);
        assert_eq!([0, 1].map(|floor| clear(x + 4., floor)), [true, true]);
    });
}

/// The original marks what ends low enough above the floor of its level.
#[test]
fn the_options_tell_how_high_above_the_floor_the_object_ends() {
    with_floor(|_| {
        let object = created(vec![area(6, 0)]);
        for (lift, options) in [(0., 6), (0.7, 4), (1.5, 0), (0., 6)] {
            set_object_position(object, [HERE[0], HERE[1] + lift, HERE[2]]);
            let settled = settled(object).unwrap();
            assert_eq!(settled.shape().unwrap().options, options, "{lift}");
        }
    });
}

#[test]
fn an_object_without_an_enabled_routing_area_has_no_shape() {
    with_floor(|package| {
        for flags in [1, 2, 4, 5, 0xC] {
            let object = created(vec![area(flags, 0)]);
            set_object_position(object, HERE);
            assert_eq!(settled(object), None, "{flags:#x}");
            assert_eq!(free(package, HERE), Ok(true), "{flags:#x}");
        }
    });
}

/// The original makes a floor that the lot has no routing data for.
#[test]
fn an_object_closes_its_cells_on_a_floor_that_the_lot_lacks() {
    with_floor(|package| {
        let object = created([-5, -4, 0, 1, 12, 13].map(|floor| area(6, floor)).to_vec());
        set_object_position(object, HERE);
        let shapes = settled(object).unwrap();
        let on = shapes.geometry.object_shapes().map(|s| s.level_offset);
        // A lot has no other floors than -4 to 12.
        assert_eq!(on.collect::<Vec<_>>(), [-4, 0, 1, 12]);
        let near = |floor| [HERE, THERE].map(|at| free_on(package, floor, at));
        for floor in [0, 1] {
            assert_eq!(near(floor), [Ok(false), Ok(true)], "{floor}");
        }
        assert_eq!(near(2), [Ok(true); 2]);

        set_object_position(object, THERE);
        for floor in [0, 1] {
            assert_eq!(near(floor), [Ok(true), Ok(false)], "{floor}");
        }
        remove_object_from_manager(object);
        for floor in [0, 1] {
            assert_eq!(near(floor), [Ok(true); 2], "{floor}");
        }
    });
}

#[test]
fn a_shape_that_is_not_established_is_unknown_only_around_its_object() {
    with_floor(|package| {
        let object = unreadable(None, vec![area(6, 0), area(6, 1)]);
        set_object_position(object, HERE);
        assert_eq!(settled(object), None);
        assert_eq!(free(package, HERE), Err(Unsupported));
        assert_eq!(free(package, THERE), Ok(true));

        set_object_position(object, THERE);
        assert_eq!(free(package, HERE), Ok(true));
        assert_eq!(free(package, THERE), Err(Unsupported));

        remove_object_from_manager(object);
        assert_eq!(free(package, THERE), Ok(true));
    });
}

/// A door on a floor whose shape is refused gets its lock in `OnStartup`.
#[test]
fn a_lock_on_an_object_without_an_established_shape_is_kept() {
    use crate::saved_native_reader::change_footprint_lock;
    use oh_world::native_objects::FootprintLockChange::{Add, Clear};
    with_floor(|package| {
        let object = unreadable(None, vec![area(6, 0), area(6, 1)]);
        set_object_position(object, HERE);
        let seen = || {
            let readers = READERS.lock().unwrap();
            let reader = readers.active.as_ref().unwrap();
            let refused = reader.unimplemented.keys().copied().collect::<Vec<_>>();
            (reader.world.has_footprint_lock(object), refused)
        };
        change_footprint_lock(object, Add(3, 5));
        assert_eq!(seen(), (true, vec![]));
        assert_eq!(free(package, HERE), Err(Unsupported));
        change_footprint_lock(object, Clear);
        assert_eq!(seen(), (true, vec![]));
    });
}

/// The original registers the footprint of a vehicle that hangs on nothing
/// only when it joins a manager.
#[test]
fn a_created_loose_vehicle_leaves_its_shape_where_it_was_registered() {
    with_floor(|package| {
        for readable in [true, false] {
            let closed = if readable {
                Ok(false)
            } else {
                Err(Unsupported)
            };
            let areas = vec![area(6, 0)];
            let car = if readable {
                vehicle(areas)
            } else {
                unreadable(Some(3), areas)
            };
            set_object_position(car, HERE);
            assert_eq!(free(package, HERE), closed);
            set_object_position(car, THERE);
            assert_eq!(free(package, HERE), closed);
            assert_eq!(free(package, THERE), Ok(true));
            // Leaving the lot takes it out.
            remove_object_from_manager(car);
            assert_eq!(free(package, HERE), Ok(true));
        }
    });
}

/// The floor under a shape that is refused for a floor the lot lacks stays
/// known, unless the object has an area there as well.
#[test]
fn a_refused_shape_is_unknown_only_on_its_own_floors() {
    with_floor(|package| {
        // Floor 0 is the only one with routing data.
        let object = unreadable(None, vec![area(6, 1)]);
        set_object_position(object, HERE);
        assert_eq!(settled(object), None);
        assert_eq!(free_on(package, 0, HERE), Ok(true));
        assert_eq!(free_on(package, 1, HERE), Err(Unsupported));
        assert_eq!(free_on(package, 1, THERE), Ok(true));
        let object = unreadable(None, vec![area(6, 0), area(6, 1)]);
        set_object_position(object, THERE);
        assert_eq!(free_on(package, 0, THERE), Err(Unsupported));
    });
}

#[test]
fn an_object_in_a_slot_on_the_lot_closes_the_cells_around_its_holder() {
    with_floor(|package| {
        let holder = options::slot_holder(None);
        set_object_position(holder, THERE);
        let object = created(vec![area(6, 0)]);
        set_object_position(object, HERE);
        assert_eq!(slot_links::attach_to_slot(object, holder, 45, 0, 0), 0);
        let shape = settled(object).unwrap();
        assert_eq!((shape.lot, shape.level), (LOT, 0));
        assert_eq!(free(package, HERE), Ok(true));
        // On a vehicle it has none, also when the vehicle stands on the lot.
        let car = vehicle(vec![]);
        set_object_position(car, HERE);
        assert_eq!(slot_links::attach_to_slot(object, car, 45, 0, 0), 0);
        assert_eq!(settled(object), None);
        assert_eq!(free(package, THERE), Ok(true));
        assert_eq!(free(package, HERE), Ok(true));
    });
}

fn hang(child: u64, guid: u64, position: [f32; 3]) {
    use crate::saved_native_reader::slot_links::attach_with_offset;
    use oh_world::native_objects::{NativeParent, NativeTransform};
    let local = NativeTransform {
        position,
        rotation: [0., 0., 0., 1.],
        parent: Some(NativeParent {
            guid,
            slot_hash: 45,
            flags: [0; 2],
        }),
    };
    assert_eq!(attach_with_offset(child, local, false), 0);
}

/// A plant that lost its planter and stands beside the lot, `height` above
/// the floor that it had there.
fn plant_beside_the_lot(height: f32) -> u64 {
    let planter = options::slot_holder(None);
    set_object_position(planter, [HERE[0] + 1., HERE[1], HERE[2]]);
    let plant = options::slot_holder(None);
    hang(plant, planter, [-1., height, 0.]);
    let destroyed = crate::saved_native_reader::destroy_dynamic(planter);
    assert_eq!(destroyed, Some(true));
    plant
}

fn is_stale(object: u64) -> bool {
    let readers = READERS.lock().unwrap();
    let routing = readers.active.as_ref().unwrap().routing.as_ref().unwrap();
    routing.stale_shapes().contains(&object)
}

/// A plant that goes on without its planter, as on a bulldozed lot, takes its
/// place in the slot for its place in the world, and its fruit goes along. No
/// lot has a floor there, and the original does not compute their Location
/// again: it keeps the lot and the height above its floor.
#[test]
fn what_hung_on_a_destroyed_object_keeps_the_height_of_its_shape() {
    with_floor(|package| {
        for (lift, options) in [(0., 6), (0.7, 4), (1.5, 0)] {
            let planter = options::slot_holder(None);
            set_object_position(planter, [HERE[0] + 1., HERE[1], HERE[2]]);
            let plant = options::slot_holder(None);
            hang(plant, planter, [-1., 0., 0.]);
            let fruit = created(vec![area(6, 0)]);
            hang(fruit, plant, [0., lift, 0.]);
            let hanging = settled(fruit).unwrap();
            assert_eq!(hanging.shape().unwrap().options, options, "{lift}");

            let destroyed = crate::saved_native_reader::destroy_dynamic(planter);
            assert_eq!(destroyed, Some(true));
            assert!(object_position(fruit)[0] < -0.3);
            let left = settled(fruit).expect("a shape beside the lot");
            assert_eq!((left.lot, left.level), (LOT, 0));
            assert_eq!(left.shape().unwrap().options, options, "{lift}");
            // Nothing is unknown, neither there nor where they were.
            assert_eq!(free(package, HERE), Ok(true));
            assert!(!is_stale(fruit), "{lift}");

            // The height is kept, not the shape: a tall model ends high.
            set_model_box(fruit, [[-0.1, 0., -0.1], [0.1, 3., 0.1]]);
            for shown in [false, true] {
                let mut readers = READERS.lock().unwrap();
                footprints::set_registered(readers.active.as_mut().unwrap(), fruit, shown);
            }
            assert_eq!(settled(fruit).unwrap().shape().unwrap().options, 0);
        }
    });
}

/// Such a plant bears fruit again. Beyond the edge of the world the original
/// gives a new fruit the lot and the height of the plant. Its own place in
/// the slot changes nothing.
#[test]
fn new_fruit_beyond_the_world_takes_the_height_of_its_plant() {
    with_floor(|_| {
        for (height, options) in [(0., 6), (0.7, 4), (1.5, 0)] {
            let plant = plant_beside_the_lot(height);
            let fruit = created(vec![area(6, 0)]);
            hang(fruit, plant, [0., 0.4, 0.]);
            let left = settled(fruit).expect("a shape beside the lot");
            assert_eq!((left.lot, left.level), (LOT, 0));
            assert_eq!(left.shape().unwrap().options, options, "{height}");
            assert!(!is_stale(fruit), "{height}");
        }
    });
}

/// Within the world, but on no lot, the Location of a new fruit names none,
/// and a footprint without a lot is registered nowhere.
#[test]
fn new_fruit_within_the_world_has_no_lot_and_no_shape() {
    use crate::saved_native_reader::object_lot_id;
    with_floor(|_| {
        {
            let mut readers = READERS.lock().unwrap();
            let routing = readers.active.as_mut().unwrap().routing.as_mut().unwrap();
            routing.extents = Some([-4., -4., 16., 16.]);
        }
        let plant = plant_beside_the_lot(0.);
        assert_eq!(object_lot_id(plant), LOT);
        let fruit = created(vec![area(6, 0)]);
        hang(fruit, plant, [0., 0.4, 0.]);
        assert!(!is_stale(fruit));
        assert_eq!(settled(fruit), None);
        assert_eq!(object_lot_id(fruit), 0);

        // With its plant back on the lot it is there too.
        set_object_position(plant, HERE);
        assert_eq!(object_lot_id(fruit), LOT);
        assert_eq!(settled(fruit).unwrap().lot, LOT);
    });
}

/// Nothing tells the height of an object that never stood on that lot.
#[test]
fn an_object_that_first_registers_beside_its_lot_is_refused() {
    use crate::saved_native_reader::SavedPlacedLocation;
    with_floor(|_| {
        let object = created(vec![area(6, 0)]);
        let mut readers = READERS.lock().unwrap();
        let reader = readers.active.as_mut().unwrap();
        let placed = SavedPlacedLocation {
            lot: LOT,
            level: 0,
            room: None,
        };
        reader.locations.insert(object, placed);
        reader.world.set_dynamic_position(
            reader.world.handle_for_guid(object).unwrap(),
            [-50., 5., -50.],
        );
        crate::saved_native_reader::motion::place_created(reader, object);
        let routing = reader.routing.as_ref().unwrap();
        assert!(routing.stale_shapes().contains(&object));
        assert!(!routing.settled().contains_key(&object));
    });
}

/// The original builds the shape at the static place of the object. A joint
/// that shows it elsewhere closes no cells there.
#[test]
fn an_object_on_a_joint_closes_the_cells_of_its_static_place() {
    with_floor(|package| {
        let holder = options::slot_holder(None);
        set_object_position(holder, THERE);
        let object = created(vec![area(6, 0)]);
        let shown = std::array::from_fn(|axis| HERE[axis] - THERE[axis]);
        options::hold(object, holder, false, shown, Some([0.; 3]));
        for shown in [false, true] {
            let mut readers = READERS.lock().unwrap();
            footprints::set_registered(readers.active.as_mut().unwrap(), object, shown);
        }
        assert_eq!(free(package, HERE), Ok(true));
        assert_eq!(free(package, THERE), Ok(false));
    });
}

/// An area that a script enables on an object saved without one makes the
/// object an obstacle, as in the original, which builds the shape anew at
/// every registration.
#[test]
fn a_saved_object_without_a_saved_shape_gets_one_with_its_first_area() {
    with_floor(|package| {
        // Routing, but not enabled.
        let object = with_areas(SAVED, vec![area(2, 0)]);
        set_object_position(object, HERE);
        assert_eq!(free(package, HERE), Ok(true));
        assert_eq!(footprints::enable(object, AREA, true), 2);
        assert_eq!(free(package, HERE), Ok(false));

        set_object_position(object, THERE);
        assert_eq!(free(package, HERE), Ok(true));
        assert_eq!(free(package, THERE), Ok(false));

        assert_eq!(footprints::enable(object, AREA, false), 2);
        assert_eq!(free(package, THERE), Ok(true));
        assert_eq!(footprints::enable(object, AREA, true), 2);
        assert_eq!(free(package, THERE), Ok(false));

        remove_object_from_manager(object);
        assert_eq!(free(package, THERE), Ok(true));
        assert_eq!(settled(object), None);
    });
}

/// A shape that is refused becomes unknown only while one of its areas is on.
#[test]
fn a_saved_object_without_a_saved_shape_is_refused_only_with_its_areas() {
    with_floor(|package| {
        let object = with_areas(SAVED_UNREADABLE, vec![area(2, 0)]);
        set_object_position(object, HERE);
        assert_eq!(free(package, HERE), Ok(true));
        assert_eq!(footprints::enable(object, AREA, true), 2);
        assert_eq!(free(package, HERE), Err(Unsupported));
        assert_eq!(free(package, THERE), Ok(true));
        assert_eq!(footprints::enable(object, AREA, false), 2);
        assert_eq!(free(package, HERE), Ok(true));
    });
}

/// Areas that cannot be read matter only when a saved flag word turns one on.
/// The game generates such areas at run time.
#[test]
fn unreadable_areas_of_a_saved_object_are_refused_only_when_one_is_on() {
    use crate::footprints::SavedFootprint;
    with_floor(|package| {
        let missing = Tgi {
            type_id: oh_formats::footprint::TYPE_ID + 1,
            group: 0,
            instance: 1,
        };
        for (at, flags, expected) in [(HERE, 2, Ok(true)), (THERE, 6, Err(Unsupported))] {
            let mut readers = READERS.lock().unwrap();
            let reader = readers.active.as_mut().unwrap();
            reader.lot_ids.insert(LOT);
            let saved = ObjectFootprint::Saved(SavedFootprint {
                registered: true,
                angle: None,
                resources: [Some(missing), None],
                states: [vec![flags], vec![]],
            });
            reader.footprints.insert(SAVED, saved);
            drop(readers);
            set_object_position(SAVED, at);
            assert_eq!(free(package, at), expected, "{flags}");
        }
    });
}

/// The lock of such an object is found by its owner, with or without areas.
#[test]
fn a_lock_on_a_saved_object_without_a_saved_shape_is_kept() {
    use crate::saved_native_reader::change_footprint_lock;
    use oh_world::native_objects::FootprintLockChange::Add;
    with_floor(|_| {
        let object = with_areas(SAVED, vec![area(2, 0)]);
        change_footprint_lock(object, Add(3, 5));
        let readers = READERS.lock().unwrap();
        let reader = readers.active.as_ref().unwrap();
        assert!(reader.world.has_footprint_lock(object));
        assert!(reader.unimplemented.is_empty());
    });
}

/// A ladder or a door that leaves the world takes its portals along, and only
/// its own.
#[test]
fn an_object_that_leaves_its_manager_takes_its_portals_along() {
    use oh_formats::lot_routing::{PortalCost, PortalEndpoint};
    for saved in [false, true] {
        with_floor(|package| {
            let areas = vec![area(6, 0)];
            let object = if saved {
                with_areas(SAVED, areas)
            } else {
                created(areas)
            };
            set_object_position(object, HERE);
            assert_eq!(free(package, HERE), Ok(false));
            let end = |x| PortalEndpoint {
                x,
                z: 0.5,
                level: 0,
            };
            let other = 7;
            let mut readers = READERS.lock().unwrap();
            let routing = readers.active.as_mut().unwrap().routing.as_mut().unwrap();
            for (owner, to) in [(object, 1.5), (other, 1.5), (object, 2.5)] {
                let portal = PortalCost {
                    owner,
                    start: end(0.5),
                    end: end(to),
                    cost: 1.,
                };
                assert!(routing.add_portal(LOT, portal));
            }
            drop(readers);
            remove_object_from_manager(object);
            assert_eq!(free(package, HERE), Ok(true));
            let readers = READERS.lock().unwrap();
            let reader = readers.active.as_ref().unwrap();
            let refused = reader.unimplemented.keys().collect::<Vec<_>>();
            assert!(refused.is_empty(), "saved: {saved}, {refused:?}");
            let routing = reader.routing.as_ref().unwrap();
            assert!(!routing.has_transition(object), "saved: {saved}");
            assert!(routing.has_transition(other));
        });
    }
}

/// What survives the lot stands nowhere until it is put down again.
#[test]
fn a_deleted_lot_takes_shapes_and_refusals_along() {
    use crate::saved_native_reader::lot_state::lifecycle::retire;
    for areas in [vec![area(6, 0)], vec![area(6, 0), area(6, 1)]] {
        with_floor(|_| {
            let object = created(areas);
            set_object_position(object, HERE);
            let left = || {
                let readers = READERS.lock().unwrap();
                let routing = readers.active.as_ref().unwrap().routing.as_ref().unwrap();
                (routing.settled().len(), routing.misplaced().count())
            };
            retire(READERS.lock().unwrap().active.as_mut().unwrap(), LOT);
            assert_eq!(left(), (0, 0));
            // The next move outside the lots leaves it without a shape, but
            // not hidden for good.
            set_object_position(object, [90., 5., 90.]);
            assert_eq!(left(), (0, 0));
            let hidden = {
                let readers = READERS.lock().unwrap();
                let routing = readers.active.as_ref().unwrap().routing.as_ref().unwrap();
                routing.owner_removed(object)
            };
            assert!(!hidden);
        });
    }
}

/// During a dive the board opens the area where the diver lands. The routes
/// of others under and beside it stay known, on every floor of the board.
#[test]
#[ignore = "requires the P01 Aurora Skies save in OPENHOOD_BOOT_SAVE and OPENHOOD_GAME_DIR"]
fn a_dive_leaves_the_pool_around_the_board_known() {
    const HOME: u64 = 0xAE66_0050_4969_0AF0;
    const BOARD: u64 = 0x880F_00E0_8BE1_EA90;
    const LADDER: u64 = 0x880F_00E0_8BE1_DB00;
    const LANDING: u32 = 0x8445_448E;
    // Where a route into the pool was refused, one floor down.
    const POOL_EXIT: [f32; 3] = [32.5, 0., 57.444];
    options::with_p01(|package| {
        let at_exit = || free_at(package, HOME, -1, POOL_EXIT);
        let usable = |owner: u64| {
            let readers = READERS.lock().unwrap();
            let routing = readers.active.as_ref().unwrap().routing.as_ref().unwrap();
            !routing.stale_shapes().contains(&owner)
        };
        let before = at_exit();
        assert!(before.is_ok());
        let set_shown = |shown: bool| {
            let mut readers = READERS.lock().unwrap();
            footprints::set_registered(readers.active.as_mut().unwrap(), BOARD, shown);
        };
        // The second dive finds the pose of the board recorded.
        for _ in 0..2 {
            footprints::enable(BOARD, LANDING, true);
            assert!(at_exit().is_ok());
            assert!(usable(BOARD));
            set_shown(false);
            set_shown(true);
            assert!(at_exit().is_ok());
            assert!(usable(BOARD));
            footprints::enable(BOARD, LANDING, false);
            assert_eq!(at_exit(), before);
            assert!(usable(BOARD));
            assert_eq!(settled(BOARD), None);
            set_shown(false);
            set_shown(true);
        }

        // Every area of the board and of the ladder may be switched, that of
        // the slot in use together with the landing area.
        for owner in [BOARD, LADDER] {
            footprints::is_enabled(owner, 0);
            let flags = || {
                let readers = READERS.lock().unwrap();
                match readers.active.as_ref().unwrap().footprints.get(&owner) {
                    Some(ObjectFootprint::Loaded(state)) => state.named_flags(),
                    _ => panic!("{owner:016X} has no footprint"),
                }
            };
            let areas = flags();
            // A lane in use is a routing area.
            assert!(!areas[1].is_empty() && areas[1].iter().all(|&(_, on)| on == 0x3));
            let names = || areas.iter().flatten().map(|&(name, _)| name);
            let was = names().map(|name| footprints::is_enabled(owner, name) != 0);
            let was = was.collect::<Vec<_>>();
            for name in names() {
                footprints::enable(owner, name, true);
                assert!(usable(owner), "{owner:016X} {name:08X}");
            }
            assert!(flags()[1].iter().all(|&(_, on)| on == 0x7));
            for (name, was) in names().zip(was) {
                footprints::enable(owner, name, was);
                assert!(usable(owner), "{owner:016X} {name:08X}");
            }
            assert_eq!(settled(owner), None);
            for name in names() {
                let was = footprints::is_enabled(owner, name) != 0;
                footprints::enable(owner, name, !was);
                assert!(usable(owner), "{owner:016X} {name:08X}");
                footprints::enable(owner, name, was);
                assert!(usable(owner), "{owner:016X} {name:08X}");
            }
        }
    });
}

/// Moves every saved object with several shapes or with a second group a
/// little and back, except for stairs, pools and fountains, which the engine
/// builds in place.
#[test]
#[ignore = "requires the P01 Aurora Skies save in OPENHOOD_BOOT_SAVE and OPENHOOD_GAME_DIR"]
fn saved_objects_with_several_groups_or_shapes_can_move() {
    use std::collections::BTreeMap;
    options::with_p01(|_| {
        let owners = {
            let readers = READERS.lock().unwrap();
            let reader = readers.active.as_ref().unwrap();
            let mut owners = BTreeMap::<u64, (usize, bool)>::new();
            for (_, shape) in reader.routing.as_ref().unwrap().saved_shapes() {
                let (count, others) = owners.entry(shape.owner).or_default();
                *count += 1;
                *others |= shape.groups[1..].iter().any(|g| !g.contours.is_empty());
            }
            owners.retain(|&owner, &mut (count, others)| {
                let lot = reader.locations.get(&owner).map(|placed| placed.lot);
                let routing = reader.routing.as_ref().unwrap();
                let stair = lot.and_then(|lot| routing.modular_stair(lot, owner));
                // Only the lists of pools and fountains have lanes.
                let lanes = match reader.footprints.get(&owner) {
                    Some(ObjectFootprint::Saved(saved)) => saved.states[0].contains(&1),
                    _ => false,
                };
                let built_in = stair.is_some() || lanes;
                (count > 1 || others) && !built_in && reader.world.world_pose(owner).is_some()
            });
            owners
        };
        let mut refused = Vec::new();
        for (&owner, &what) in &owners {
            let readers = READERS.lock().unwrap();
            let reader = readers.active.as_ref().unwrap();
            let pose = reader.world.world_pose(owner).unwrap().position;
            drop(readers);
            for x in [pose[0] + 0.25, pose[0]] {
                set_object_position(owner, [x, pose[1], pose[2]]);
                let readers = READERS.lock().unwrap();
                let routing = readers.active.as_ref().unwrap().routing.as_ref().unwrap();
                if routing.stale_shapes().contains(&owner) {
                    refused.push(format!("{owner:016X} {what:?}"));
                }
            }
        }
        eprintln!(
            "MOVED {} REFUSED {} {refused:?}",
            owners.len(),
            refused.len()
        );
        assert_eq!(owners.len(), 19);
        assert!(refused.is_empty());
    });
}

/// Builds the shape of every saved object the way a created one gets its own
/// and compares it with what the original saved, one shape for each floor.
#[test]
#[ignore = "requires the P01 Aurora Skies save in OPENHOOD_BOOT_SAVE and OPENHOOD_GAME_DIR"]
fn the_first_shape_is_the_one_that_the_original_saved() {
    use crate::saved_native_reader::motion::standing_place;
    use std::collections::{BTreeMap, HashMap};
    let near = |a: &[[f32; 2]], b: &[[f32; 2]]| {
        let close = |(a, b): (&[f32; 2], &[f32; 2])| (0..2).all(|i| (a[i] - b[i]).abs() < 0.01);
        a.len() == b.len() && a.iter().zip(b).all(close)
    };
    options::with_p01(|_| {
        let mut readers = READERS.lock().unwrap();
        let reader = readers.active.as_mut().unwrap();
        let mut saved = HashMap::<u64, Vec<_>>::new();
        for (placement, shape) in reader.routing.as_ref().unwrap().saved_shapes() {
            let shapes = saved.entry(shape.owner).or_default();
            shapes.push((*placement, shape.clone()));
        }
        let mut tally = BTreeMap::<&str, Vec<u64>>::new();
        for (guid, shapes) in saved {
            let object = reader.world.handle_for_guid(guid);
            let object = object.and_then(|handle| reader.world.get(handle));
            if !object.is_some_and(|object| !object.spatial.sim) {
                continue;
            }
            // The game generated the areas of stairs and platforms itself.
            let Some(ObjectFootprint::Saved(state)) = reader.footprints.get(&guid) else {
                continue;
            };
            let Ok(Some(state)) = crate::footprints::load(state.clone()) else {
                continue;
            };
            let state = ObjectFootprint::Loaded(state);
            reader.footprints.insert(guid, state);
            let pose = reader.world.world_pose(guid).unwrap();
            let (lot, level) = standing_place(reader, guid);
            let (lot, level) = (lot.unwrap(), level.unwrap());
            let built = match footprints::first_shapes(reader, guid, pose, lot, level, None) {
                Ok(built) if built.is_empty() => {
                    tally.entry("no area").or_default().push(guid);
                    continue;
                }
                Ok(built) => built,
                Err(cause) => {
                    tally.entry(cause).or_default().push(guid);
                    continue;
                }
            };
            let mut floors = shapes
                .iter()
                .map(|(_, s)| s.level_offset)
                .collect::<Vec<_>>();
            floors.sort_unstable();
            if !built.iter().map(|b| b.level_offset).eq(floors) {
                tally.entry("floors").or_default().push(guid);
                continue;
            }
            let mut differs = built.into_iter().filter_map(|first| {
                let on = |(_, s): &&(_, ObjectShape)| s.level_offset == first.level_offset;
                let (placement, shape) = shapes.iter().find(on).unwrap();
                // A plant has each of its contours twice in the save.
                let outlines = first
                    .outlines
                    .iter()
                    .zip(&shape.groups)
                    .all(|(built, saved)| {
                        let local = built.iter().map(|contour| {
                            let local = contour.iter().map(|&[x, z]| {
                                let [x, _, z] = placement.world_to_local([x, 0., z]);
                                [x, z]
                            });
                            local.collect::<Vec<_>>()
                        });
                        let local = local.collect::<Vec<_>>();
                        local
                            .iter()
                            .all(|a| saved.contours.iter().any(|b| near(a, b)))
                            && saved
                                .contours
                                .iter()
                                .all(|b| local.iter().any(|a| near(a, b)))
                    });
                if !outlines {
                    Some("outlines")
                } else if first.options != shape.options {
                    Some("options")
                } else if first.selector != shape.selector() {
                    Some("selector")
                } else if lot != shape.lot {
                    Some("place")
                } else if shape.clearance != 0. {
                    Some("clearance")
                } else {
                    None
                }
            });
            let what = differs.next().unwrap_or("same");
            tally.entry(what).or_default().push(guid);
        }
        for (what, owners) in tally.iter().filter(|(&what, _)| what != "same") {
            println!("{what}: {owners:x?}");
        }
        // Saved history explains the rest: areas that changed after the shape
        // was built, food and ornaments that were put down elsewhere, and a
        // urinal whose box ends 0.1 mm above a limit.
        let found = tally.iter().map(|(&what, owners)| (what, owners.len()));
        assert_eq!(
            found.collect::<Vec<_>>(),
            [
                ("no area", 1),
                ("options", 10),
                ("outlines", 5),
                ("same", 7552),
            ]
        );
    });
}

/// A Sim created in play, with the contours that the scripts put around a
/// horse at rest.
fn sim_with_contours(at: [f32; 3]) -> u64 {
    use crate::saved_native_reader::{
        add_object_to_managers, change_dynamic_footprint, publish_object, stage_object,
        DETACHED_POSITION,
    };
    use oh_world::native_objects::{
        appearance::Appearance,
        DynamicFootprintKind::{Discourage, Private},
        NativeSpatialComponents,
    };
    let appearance = Appearance::from_catalog(true, true);
    let keys = Some([None; 2]);
    let staged = stage_object(MOVABLE_MODEL, None, None, keys, true, appearance).unwrap();
    let sim = staged.guid;
    {
        let mut readers = READERS.lock().unwrap();
        let reader = readers.active.as_mut().unwrap();
        reader.lot_ids.insert(LOT);
        let spatial = NativeSpatialComponents {
            sim: true,
            ..Default::default()
        };
        let handle = reader.world.handle_for_guid(sim).unwrap();
        assert!(reader.world.configure_dynamic_sim(handle, spatial, false));
    }
    assert!(publish_object(staged));
    let managed = add_object_to_managers(sim, 0, DETACHED_POSITION, [0., 0., 1.]);
    assert_eq!(managed, 1);
    set_object_position(sim, at);
    let [x, y, z] = at;
    let around =
        [[-0.2, -0.2], [0.2, -0.2], [0.2, 0.2], [-0.2, 0.2]].map(|[u, v]| [x + u, y, z + v]);
    let discourage = Discourage {
        high_impassable: true,
        placement: false,
    };
    for kind in [discourage, Private] {
        let contour = Some((around.to_vec(), false));
        assert!(change_dynamic_footprint(sim, kind, contour));
    }
    sim
}

#[test]
fn a_destroyed_created_sim_takes_its_contours_along() {
    with_floor(|_| {
        let sim = sim_with_contours(HERE);
        let private = crate::saved_world_routing::private_key(sim);
        let category = |owner| settled(owner).and_then(|s| Some(s.shape()?.selector()));
        assert_eq!((category(sim), category(private)), (Some(20), Some(25)));
        let place = |owner| settled(owner).unwrap().shape().unwrap().groups[0].bounds;
        let before = [sim, private].map(place);
        set_object_position(sim, THERE);
        for (owner, before) in [sim, private].into_iter().zip(before) {
            assert!((place(owner)[0] - before[0] - (THERE[0] - HERE[0])).abs() < 1e-4);
        }

        let destroyed = crate::saved_native_reader::destroy_dynamic(sim);
        assert_eq!(destroyed, Some(true));
        assert_eq!((settled(sim), settled(private)), (None, None));
        let readers = READERS.lock().unwrap();
        let reader = readers.active.as_ref().unwrap();
        assert!(!reader.routing.as_ref().unwrap().has_scripted_contour(sim));
        assert!(reader.unimplemented.is_empty());
    });
}

/// A Sim over the sea keeps boats and swimmers off like an object.
#[test]
fn a_contour_over_the_sea_has_references_for_boats_and_swimmers() {
    use crate::resources::TEST_WATER_BODIES;

    let around = |bodies| {
        TEST_WATER_BODIES.set(Some(bodies));
        let shapes = settled(sim_with_contours(HERE)).unwrap();
        TEST_WATER_BODIES.set(None);
        let references = shapes.geometry.proxies(1).unwrap().len();
        (references, shapes.shape().unwrap().groups.clone())
    };
    with_changed_floor(submerged(), |_| {
        sea_over_floor(-0.5);
        let (references, contour) = around(Some(Ok(BODIES)));
        assert_eq!(references, 1);
        sea_over_floor(0.5);
        assert_eq!(around(Some(Ok(BODIES))), (10, contour.clone()));
        assert_eq!(around(None), (1, contour.clone()));
        // Unknown widths leave the contour itself.
        assert_eq!(around(Some(Err(()))), (1, contour));
        let readers = READERS.lock().unwrap();
        assert!(readers.active.as_ref().unwrap().unimplemented.is_empty());
    });
}

/// Outside every lot the sea begins at the bed of the world.
#[test]
fn a_shape_on_the_open_sea_has_references_for_boats_and_swimmers() {
    use crate::resources::TEST_WATER_BODIES;
    use crate::route_search::planner::world_blockers::WorldBlockers;
    use crate::saved_native_reader::change_dynamic_footprint;
    use oh_world::native_objects::DynamicFootprintKind::Discourage;

    const AT: [f32; 3] = [32., 0., 32.];
    let registered = |sim: bool, sea: f32, bodies| {
        TEST_WATER_BODIES.set(Some(bodies));
        {
            let mut readers = READERS.lock().unwrap();
            let routing = readers.active.as_mut().unwrap().routing.as_mut().unwrap();
            let world = [0., 0., 128., 128.];
            routing.extents = Some(world);
            routing.blockers = WorldBlockers::new(world).unwrap();
            let bed = routing.terrain.height(AT[0], AT[2]).unwrap() as f32;
            routing.sea_level = Some(bed + sea);
        }
        let owner = if sim {
            sim_with_contours(HERE)
        } else {
            created(vec![area(6, 0)])
        };
        set_object_position(owner, AT);
        let high = Discourage {
            high_impassable: true,
            placement: false,
        };
        let points = [[31.5, 31.5], [32.5, 31.5], [32.5, 32.5], [31.5, 32.5]];
        let points = points.map(|[x, z]| [x, 0., z]).to_vec();
        assert!(change_dynamic_footprint(owner, high, Some((points, true))));
        TEST_WATER_BODIES.set(None);
        let readers = READERS.lock().unwrap();
        let blockers = &readers.active.as_ref().unwrap().routing.as_ref().unwrap();
        let outlines = blockers.blockers.outlines_for(Some(owner));
        let mut paths: Vec<_> = outlines.map(|(lot, _, paths, _)| (lot, paths)).collect();
        paths.sort_unstable();
        paths.dedup();
        assert!(paths.iter().all(|&(lot, _)| lot == 0));
        paths.len()
    };
    with_floor(|_| {
        for sim in [true, false] {
            assert_eq!(registered(sim, 0.5, Some(Ok(BODIES))), 10, "{sim}");
            assert_eq!(registered(sim, -0.5, Some(Ok(BODIES))), 1, "{sim}");
            assert_eq!(registered(sim, 0.5, None), 1, "{sim}");
            // Unknown widths leave the shape itself.
            assert_eq!(registered(sim, 0.5, Some(Err(()))), 1, "{sim}");
        }
    });
}

/// What the objects saved without a shape get where they stand, and what
/// they would get with every routing area on.
#[test]
#[ignore = "requires the P01 Aurora Skies save in OPENHOOD_BOOT_SAVE and OPENHOOD_GAME_DIR"]
fn the_objects_saved_without_a_shape_get_none_where_they_stand() {
    use crate::saved_native_reader::motion::{builds_shape, place_created, standing_place};
    use std::collections::BTreeMap;
    options::with_p01(|_| {
        let mut readers = READERS.lock().unwrap();
        let reader = readers.active.as_mut().unwrap();
        let owners: Vec<u64> = reader.world.iter().map(|object| object.guid).collect();
        let mut found = [BTreeMap::<String, Vec<u64>>::new(), BTreeMap::new()];
        for guid in owners {
            if !builds_shape(reader, guid) {
                continue;
            }
            for (pass, found) in found.iter_mut().enumerate() {
                if pass == 1 {
                    let Some(ObjectFootprint::Loaded(state)) = reader.footprints.get_mut(&guid)
                    else {
                        continue;
                    };
                    for name in state.primary_names().unwrap_or_default() {
                        state.enable(name, true);
                    }
                }
                place_created(reader, guid);
                let routing = reader.routing.as_ref().unwrap();
                let what = if routing.settled().contains_key(&guid) {
                    "shape".to_owned()
                } else if routing.stale_shapes().contains(&guid) {
                    let pose = reader.world.world_pose(guid);
                    let cause = match (pose, standing_place(reader, guid)) {
                        (Some(pose), (Some(lot), Some(level))) => {
                            let first =
                                footprints::first_shapes(reader, guid, pose, lot, level, None);
                            first.err().unwrap_or("register")
                        }
                        _ => "no_place",
                    };
                    format!("refused: {cause}")
                } else {
                    "none".to_owned()
                };
                found.entry(what).or_default().push(guid);
            }
        }
        for (pass, found) in found.iter().enumerate() {
            for (what, owners) in found {
                let some = &owners[..owners.len().min(40)];
                println!("UNSHAPED pass {pass} {what}: {} {some:x?}", owners.len());
            }
        }
        assert_eq!(found[0].keys().collect::<Vec<_>>(), ["none"]);
    });
}

/// The original writes shapes and records together, so loading builds almost
/// none anew. The few that it does are objects whose own save does not agree
/// with itself.
#[test]
#[ignore = "requires the P01 Aurora Skies save in OPENHOOD_BOOT_SAVE and OPENHOOD_GAME_DIR"]
fn loading_builds_only_the_shapes_that_do_not_fit() {
    const BOARD: u64 = 0x880F_00E0_8BE1_EA90;
    const LANDING: u32 = 0x8445_448E;
    options::with_p01(|_| {
        let load = || {
            let start = std::time::Instant::now();
            let mut readers = READERS.lock().unwrap();
            let found = footprints::outdated::register(readers.active.as_mut().unwrap());
            eprintln!("MOVED {:?} {} {found:016X?}", start.elapsed(), found.len());
            found
        };
        let usable = |owner: u64| {
            let readers = READERS.lock().unwrap();
            let routing = readers.active.as_ref().unwrap().routing.as_ref().unwrap();
            !routing.stale_shapes().contains(&owner)
        };
        let first = load();
        assert!(first.len() < 10, "{}", first.len());
        assert!(first.iter().all(|&owner| usable(owner)));

        // A save that was made during a dive.
        footprints::is_enabled(BOARD, 0);
        {
            let mut readers = READERS.lock().unwrap();
            let reader = readers.active.as_mut().unwrap();
            let Some(ObjectFootprint::Loaded(state)) = reader.footprints.get_mut(&BOARD) else {
                panic!("no areas");
            };
            assert!(state.enable(LANDING, true));
        }
        assert!(load().contains(&BOARD));
        assert!(usable(BOARD));
        let shapes = settled(BOARD).unwrap();
        let second = |shape: &ObjectShape| shape.groups[1].contours.len();
        assert_eq!(
            shapes.geometry.object_shapes().map(second).sum::<usize>(),
            1
        );
    });
}

/// A saved object with one simple shape on the ground of a lot, and another
/// place for it on the same lot.
#[derive(Clone, Copy)]
struct Sample {
    guid: u64,
    lot: LotPlacement,
    home: [f32; 3],
    other: [f32; 3],
}

/// The registered shapes of the object cover these places. The free-space
/// query of the scene tests does not serve here: a saved lot has shapes that
/// cover all of it.
fn covers<const N: usize>(guid: u64, lot: &LotPlacement, places: [[f32; 3]; N]) -> [bool; N] {
    let readers = READERS.lock().unwrap();
    let routing = readers.active.as_ref().unwrap().routing.as_ref().unwrap();
    let mut contours = Vec::new();
    let known = !routing.owner_removed(guid) && !routing.stale_shapes().contains(&guid);
    if let (true, Some(settled)) = (known, routing.settled().get(&guid)) {
        assert_eq!(settled.lot, lot.id());
        for shape in settled.geometry.object_shapes() {
            contours.extend(shape.groups.iter().flat_map(|group| group.contours.clone()));
        }
    } else if known {
        for (at, shape) in routing.saved_shapes().filter(|(_, s)| s.owner == guid) {
            assert_eq!(at.id(), lot.id());
            match routing.outlines().get(&(at.id(), shape.index)) {
                Some(outline) => contours.extend(outline.iter().cloned()),
                None => contours.extend(shape.groups.iter().flat_map(|g| g.contours.clone())),
            }
        }
    }
    places.map(|[x, _, z]| {
        let [x, _, z] = lot.world_to_local([x, 0., z]);
        contours.iter().any(|contour| {
            [(0, x), (1, z)].into_iter().all(|(axis, at)| {
                contour.iter().any(|p| p[axis] < at) && contour.iter().any(|p| p[axis] > at)
            })
        })
    })
}

/// The objects or `sims` whose shape lies around their own position, in order.
fn samples(sims: bool) -> Vec<Sample> {
    let readers = READERS.lock().unwrap();
    let reader = readers.active.as_ref().unwrap();
    let routing = reader.routing.as_ref().unwrap();
    let mut found = Vec::new();
    for (lot, shape) in routing.saved_shapes() {
        let guid = shape.owner;
        let handle = reader.world.handle_for_guid(guid);
        let Some(object) = handle.and_then(|handle| reader.world.get(handle)) else {
            continue;
        };
        let contours = shape.groups.iter().map(|group| group.contours.len());
        let plain = contours.eq([1, 0, 0]) && routing.shape_levels(guid) == [0];
        let loose = object.transform.is_some_and(|t| t.parent.is_none())
            && reader.world.children(guid).next().is_none();
        let ground = reader.locations.get(&guid).is_some_and(|at| at.level == 0);
        let components = reader.components.get(&guid);
        let grows = components.is_some_and(|c| c.tree.is_some());
        let spatial = &object.spatial;
        let moves = !sims && spatial.steering || routing.has_transition(guid);
        if spatial.sim != sims || !plain || !loose || !ground || grows || moves {
            continue;
        }
        let home = reader.world.world_pose(guid).unwrap().position;
        let at = lot.world_to_local([home[0], 0., home[2]]);
        let contour = &shape.groups[0].contours[0];
        let around = [(0, at[0]), (1, at[2])].into_iter().all(|(axis, own)| {
            let reach = |p: &[f32; 2]| p[axis] - own;
            contour.iter().any(|p| reach(p) < -0.1)
                && contour.iter().any(|p| reach(p) > 0.1)
                && contour.iter().all(|p| reach(p).abs() < 2.)
        });
        let (global, spaces) = (reader.global_object_group, reader.routing.as_ref());
        let steps = [[5., 0.], [-5., 0.], [0., 5.], [0., -5.]].map(|[x, z]| {
            let [x, _, z] = lot.local_to_world([at[0] + x, 0., at[2] + z]);
            [x, home[1], z]
        });
        let inside = |&spot: &[f32; 3]| {
            manager_for_position(global, &reader.lot_ids, spaces, 0, spot) == Some(lot.id())
        };
        if let (true, Some(other)) = (around, steps.into_iter().find(inside)) {
            let lot = *lot;
            found.push(Sample {
                guid,
                lot,
                home,
                other,
            });
        }
    }
    found.sort_unstable_by_key(|sample| sample.guid);
    found
}

/// The owners whose shapes are unknown.
fn refused() -> Vec<u64> {
    let readers = READERS.lock().unwrap();
    let routing = readers.active.as_ref().unwrap().routing.as_ref().unwrap();
    let stale = routing.stale_shapes().iter().copied();
    let mut refused: Vec<_> = stale.filter(|&g| !routing.owner_removed(g)).collect();
    refused.sort_unstable();
    refused
}

/// Loose Sims or objects that stand on the ground of a lot, with the lot.
pub(super) fn loose(sims: bool) -> Vec<(u64, u64)> {
    let found = samples(sims).into_iter();
    found.map(|sample| (sample.guid, sample.lot.id())).collect()
}

/// An empty save folder in the scratch directory.
pub(super) fn scratch_slot(name: &str) -> std::path::PathBuf {
    let scratch = std::env::var_os("OPENHOOD_BOOT_SCRATCH").unwrap();
    let slot = std::path::PathBuf::from(scratch)
        .join(name)
        .with_extension("sims3");
    let _ = std::fs::remove_dir_all(&slot);
    std::fs::create_dir_all(&slot).unwrap();
    slot
}

/// Saves the mounted world of `OPENHOOD_BOOT_SAVE` to a folder of its own.
pub(super) fn write_to(slot: &std::path::Path) {
    use crate::save_handles::is_own_world;
    use oh_dbpf::Package;
    let source = std::path::PathBuf::from(std::env::var_os("OPENHOOD_BOOT_SAVE").unwrap());
    let world = crate::native_writer::placements::replay::save(&source).unwrap();
    for file in std::fs::read_dir(&source).unwrap() {
        let file = file.unwrap();
        let target = slot.join(file.file_name());
        if file.path().extension().is_some_and(|e| e == "nhd") {
            let original = std::fs::read(file.path()).unwrap();
            assert!(!is_own_world(&Package::from_bytes(original).unwrap()));
            assert!(is_own_world(&Package::from_bytes(world.clone()).unwrap()));
            std::fs::write(target, &world).unwrap();
        } else {
            std::fs::copy(file.path(), target).unwrap();
        }
    }
}

/// Our own saves hold the routing data of the first one, so the shapes of
/// moved and of bought objects have to come from their records.
#[test]
#[ignore = "requires the P01 Aurora Skies save in OPENHOOD_BOOT_SAVE and OPENHOOD_BOOT_SCRATCH"]
fn a_moved_and_a_bought_object_stand_where_they_were_saved() {
    use crate::saved_native_reader::{add_object_to_managers, publish_object, stage_object};
    use oh_world::native_objects::appearance::Appearance;

    let slot = scratch_slot("moved-and-bought");
    let mut saved = None;
    options::with_p01(|_| {
        let all = samples(false);
        // Every lot takes part, and the bought object is a copy of the last.
        let moved: Vec<_> = all.iter().copied().step_by(all.len() / 100 + 1).collect();
        assert!(moved.len() > 10, "{}", all.len());
        for sample in &moved {
            let Sample {
                guid, home, other, ..
            } = *sample;
            assert_eq!(covers(guid, &sample.lot, [home, other]), [true, false]);
            set_object_position(guid, other);
            assert_eq!(covers(guid, &sample.lot, [home, other]), [false, true]);
        }
        let model = *moved.last().unwrap();
        let sims = samples(true);
        let (walker, waiter) = (sims[0], sims[1]);
        set_object_position(walker.guid, walker.other);

        let (catalog, visual, footprint) = {
            let readers = READERS.lock().unwrap();
            let reader = readers.active.as_ref().unwrap();
            let handle = reader.world.handle_for_guid(model.guid).unwrap();
            let object = reader.world.get(handle).unwrap();
            let footprint = match reader.footprints.get(&model.guid) {
                Some(ObjectFootprint::Saved(saved)) => saved.resources,
                Some(ObjectFootprint::Loaded(state)) => state.resources,
                _ => panic!("{:016X} has no saved footprint", model.guid),
            };
            (object.catalog.unwrap(), object.visual, footprint)
        };
        let appearance = Appearance::from_catalog(true, true);
        let bought = stage_object(catalog, visual, None, Some(footprint), true, appearance);
        let bought = bought.unwrap();
        let id = bought.guid;
        assert!(publish_object(bought));
        assert_eq!(add_object_to_managers(id, 0, model.home, [0., 0., 1.]), 1);
        set_object_position(id, model.home);
        assert_eq!(
            covers(id, &model.lot, [model.home, model.other]),
            [true, false]
        );
        assert_eq!(refused(), [0; 0]);

        write_to(&slot);
        saved = Some((moved, model, id, [walker, waiter]));
    });
    let (moved, model, bought, [walker, waiter]) = saved.unwrap();
    options::with_save(&slot, |_| {
        let stand = || {
            moved.iter().all(|sample| {
                covers(sample.guid, &sample.lot, [sample.home, sample.other]) == [false, true]
            })
        };
        // This is what the routing data of the first save says.
        assert!(!stand());
        assert_eq!(covers(bought, &model.lot, [model.home]), [false]);
        let around = |sim: &Sample| covers(sim.guid, &sim.lot, [sim.home, sim.other]);
        assert_eq!(around(&walker), [true, false]);
        let start = std::time::Instant::now();
        let built = {
            let mut readers = READERS.lock().unwrap();
            footprints::outdated::register(readers.active.as_mut().unwrap())
        };
        let took = start.elapsed();
        let refused = refused();
        eprintln!(
            "MOVED {took:?} {} of {} built, refused {refused:016X?}",
            moved.len(),
            built.len()
        );
        assert!(stand());
        assert_eq!(
            covers(bought, &model.lot, [model.home, model.other]),
            [true, false]
        );
        assert_eq!(refused, [0; 0]);
        assert_eq!(around(&walker), [false, false]);
        assert_eq!(around(&waiter), [true, false]);
        assert!(built.contains(&bought));
        assert!(built.len() < moved.len() + 10);
    });
    std::fs::remove_dir_all(&slot).unwrap();
}
