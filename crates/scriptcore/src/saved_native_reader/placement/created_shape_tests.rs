//! Routing shapes of objects that were created in play.

use super::*;
use crate::{
    footprints::FootprintState,
    route_search::world::SavedSearchWorld,
    saved_native_reader::{
        footprints::{self, ObjectFootprint},
        remove_object_from_manager, set_object_position, slot_links,
    },
    saved_world_routing::Settled,
};
use oh_formats::{
    footprint::{Area, Footprint},
    lot_routing::{GeometryData, ObjectShape},
};

const AREA: u32 = 0xB2;
/// The saved object of the scene that has no saved shape.
const SAVED: u64 = 11;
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
    use crate::saved_native_reader::{
        add_object_to_managers, publish_object, stage_catalog_object, CatalogModel,
        DETACHED_POSITION,
    };
    use oh_world::native_objects::appearance::Appearance;
    let model = CatalogModel {
        visual: None,
        slots: Some(Some(SLOTS)),
        footprint: Some([None; 2]),
        has_transform: true,
        appearance: Appearance::from_catalog(true, true),
        steering: Some(3),
        lighting: None,
    };
    let staged = stage_catalog_object(MOVABLE_MODEL, model, Default::default()).unwrap();
    assert!(publish_object(staged));
    let managed = add_object_to_managers(staged.guid, 0, DETACHED_POSITION, [0., 0., 1.]);
    assert_eq!(managed, 1);
    with_areas(staged.guid, areas)
}

fn with_areas(object: u64, areas: Vec<Area>) -> u64 {
    let resource = Footprint {
        version: 6,
        areas,
        slots: vec![],
    };
    let mut state = FootprintState::created([None; 2], [Some(&resource), None]).unwrap();
    state.registered = true;
    let mut readers = READERS.lock().unwrap();
    let reader = readers.active.as_mut().unwrap();
    reader.lot_ids.insert(LOT);
    let state = ObjectFootprint::Loaded(state);
    reader.footprints.insert(object, state);
    object
}

fn settled(object: u64) -> Option<Settled> {
    let readers = READERS.lock().unwrap();
    let routing = readers.active.as_ref().unwrap().routing.as_ref().unwrap();
    routing.settled().get(&object).cloned()
}

/// Whether routing shapes leave a small square on this floor free.
fn free_on(package: &Package, floor: i32, [x, _, z]: [f32; 3]) -> Result<bool, Unsupported> {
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
    world.unshaped(LOT, floor, &square)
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
    let scene = Scene {
        generated: true,
        unshaped: true,
        replaced: open_ground(),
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

/// Lets the shapes of floor 1, for which the lot has no routing data, reach
/// into the world, so that the shapes of an object there are refused.
fn refuse_floor_one() {
    let mut readers = READERS.lock().unwrap();
    let routing = readers.active.as_mut().unwrap().routing.as_mut().unwrap();
    routing.set_footing(LOT, [6, 4], 1);
}

/// The original registers the shapes one by one.
#[test]
fn a_floor_that_the_lot_lacks_leaves_the_other_shapes_in_place() {
    with_floor(|package| {
        let object = created(vec![area(6, 0), area(6, 1)]);
        set_object_position(object, HERE);
        let shapes = settled(object).unwrap();
        let on: Vec<_> = shapes.geometry.object_shapes().collect();
        assert_eq!(on.iter().map(|s| s.level_offset).collect::<Vec<_>>(), [0]);
        assert_eq!(free(package, HERE), Ok(false));
        assert_eq!(free(package, THERE), Ok(true));

        set_object_position(object, THERE);
        assert_eq!(free(package, HERE), Ok(true));
        assert_eq!(free(package, THERE), Ok(false));
        remove_object_from_manager(object);
        assert_eq!(free(package, THERE), Ok(true));
    });
}

#[test]
fn a_shape_that_is_not_established_is_unknown_only_around_its_object() {
    with_floor(|package| {
        refuse_floor_one();
        let object = created(vec![area(6, 0), area(6, 1)]);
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
        refuse_floor_one();
        let object = created(vec![area(6, 0), area(6, 1)]);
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
        refuse_floor_one();
        for areas in [vec![area(6, 0)], vec![area(6, 0), area(6, 1)]] {
            let closed = if areas.len() == 1 {
                Ok(false)
            } else {
                Err(Unsupported)
            };
            let car = vehicle(areas);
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
        refuse_floor_one();
        // Floor 0 is the only one with routing data.
        let object = created(vec![area(6, 1)]);
        set_object_position(object, HERE);
        assert_eq!(settled(object), None);
        assert_eq!(free_on(package, 0, HERE), Ok(true));
        let object = created(vec![area(6, 0), area(6, 1)]);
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

/// What survives the lot stands nowhere until it is put down again.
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
        refuse_floor_one();
        let object = with_areas(SAVED, vec![area(2, 0), area(2, 1)]);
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
            let built = match footprints::first_shapes(reader, guid, pose, lot, level) {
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
                            let first = footprints::first_shapes(reader, guid, pose, lot, level);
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
