//! Apply a route pose and refresh the mounted world's spatial queries.

use super::{Reader, Unsupported};
use crate::saved_native_reader::{
    camera, clear_lot_place, manager_for_position, SavedPlacedLocation,
};
use std::io::Write;

/// A lost camera target must be reported after releasing the reader lock.
pub(super) fn apply(
    reader: &mut Reader,
    guid: u64,
    position: [f32; 3],
    rotation: [f32; 4],
) -> Result<bool, Unsupported> {
    let mut updates = Vec::new();
    let mut placement = None;
    let mut reason = "pose";
    let mut failure = None;
    let global = reader.global_object_group;
    let extents = reader.routing.as_ref().and_then(|routing| routing.extents);
    // A lot layout change drops the lot views; read them again before the
    // next search needs them.
    if let Some(routing) = reader.routing.as_ref() {
        reader.routes.cache.fill(routing, || {
            crate::save_resource_scope::active_package().ok().flatten()
        });
    }
    let tracing = reader.routes.trace.is_some();
    // A Sim or an active route follower reports the lot under it but keeps
    // its object manager, together with the objects it carries.
    // `motion::set_position` can move a routed car to another manager.
    let follows = reader.routes.followers.contains_key(&guid)
        || reader
            .world
            .handle_for_guid(guid)
            .and_then(|handle| reader.world.get(handle))
            .is_some_and(|object| object.spatial.sim);
    let bases = crate::saved_native_reader::motion::lag_bases(reader, guid);
    crate::saved_native_reader::motion::remember_shape_poses(reader, guid);
    let changed = reader
        .world
        .set_route_pose(guid, position, rotation, |object, _| {
            // A passenger's reported lot, room and level follow the root object.
            let (group, lot, place, room) = match placement {
                Some(entry) => entry,
                None => {
                    reason = "manager";
                    let group = manager_for_position(
                        global,
                        &reader.lot_ids,
                        reader.routing.as_ref(),
                        0,
                        position,
                    )?;
                    reason = "movement_location";
                    let location = reader
                        .routes
                        .cache
                        .movement_location(extents, position)
                        .inspect_err(|error| failure = Some(*error))
                        .ok()?;
                    let entry = match location {
                        Some(location) => (
                            group,
                            location.lot,
                            Some((location.point, location.level)),
                            location.room,
                        ),
                        None => (group, 0, None, Some(-1)),
                    };
                    let manager_lot = if group == global { 0 } else { group };
                    if tracing && manager_lot != entry.1 {
                        let _ = writeln!(
                            std::io::stderr(),
                            "ROUTE_NOTE follower={guid:016X} stage=placement manager={manager_lot:016X} lot={:016X} position={position:?}",
                            entry.1
                        );
                    }
                    *placement.insert(entry)
                }
            };
            reason = "location";
            let mut location = object.location?;
            reason = "pose";
            if let Some((point, level)) = place {
                [location.x, location.z] = point;
                location.level = level;
            } else if reader
                .locations
                .get(&object.guid)
                .map_or(true, |placed| placed.lot != 0)
            {
                clear_lot_place(&mut location);
            }
            let level = location.level;
            updates.push((object.guid, group, SavedPlacedLocation { lot, level, room }));
            Some((
                if follows { object.group } else { group },
                location,
            ))
        })
        .ok_or(Unsupported)
        .inspect_err(|_| {
            if tracing {
                let _ = writeln!(
                    std::io::stderr(),
                    "ROUTE_FAIL follower={guid:016X} stage=placement reason={reason} position={position:?}{}",
                    failure.map_or_else(String::new, |failure| format!(" {failure}"))
                );
            }
        })?;
    if !changed {
        return Ok(false);
    }
    for (id, group, location) in updates {
        reader.locations.insert(id, location);
        if follows {
            continue;
        }
        if let Some(dynamic) = reader.dynamic.get_mut(&id) {
            if dynamic.manager != Some(group) {
                reader.manager_adds += 1;
                dynamic.manager = Some(group);
                dynamic.manager_order = reader.manager_adds;
            }
        }
    }
    crate::saved_native_reader::motion::trace_footprint_lag(reader, bases, "route");
    crate::saved_native_reader::motion::carry_stale_subtree(reader, guid);
    reader.touch(guid);
    Ok(camera::update_follow(reader))
}

#[cfg(test)]
mod tests {
    use crate::{
        save_resource_scope::mount_saved_world,
        saved_native_reader::{
            location_events, manager_of_object, SavedLotBinding, SavedNativeReader,
            SavedPlacedLocation, READERS, TEST_WORLD,
        },
    };
    use oh_world::native_objects::{
        NativeGroupFrame, NativeLocation, NativeObjectState, NativeObjects, NativeParent,
        NativeSpatialComponents, NativeTransform,
    };
    use std::collections::HashMap;

    const GLOBAL: u64 = 57;
    const LOT: u64 = 99;

    fn walker(guid: u64) -> NativeObjectState {
        NativeObjectState {
            guid,
            group: LOT,
            group_origin: [0.; 3],
            group_heading: 0.,
            destination_frame: Some(NativeGroupFrame::default()),
            spatial: NativeSpatialComponents {
                sim: true,
                steering: true,
                physics_visible_for_los: Some(true),
                query_visible: true,
                ..Default::default()
            },
            lighting_dimmer: None,
            sacs: false,
            audio: false,
            catalog: None,
            preset: None,
            visual: None,
            slot_resource: None,
            managed_record: Some(1),
            transform: Some(NativeTransform {
                position: [3., 0., 3.],
                rotation: [0., 0., 0., 1.],
                parent: None,
            }),
            location: Some(NativeLocation {
                flags: 0x80,
                x: 3.,
                z: 3.,
                level: 0,
            }),
        }
    }

    /// A walking Sim reports the lot under it but stays in its manager.
    #[test]
    fn a_walking_sim_keeps_its_manager_and_reports_the_lot_under_it() -> anyhow::Result<()> {
        let _guard = TEST_WORLD
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mounted = SavedNativeReader::mount(
            NativeObjects::from_saved([walker(1)])?,
            [],
            Vec::new(),
            GLOBAL,
            vec![SavedLotBinding {
                id: LOT,
                editable: 1,
                reserved: 0,
            }],
            HashMap::from([(
                1,
                SavedPlacedLocation {
                    lot: LOT,
                    level: 0,
                    room: Some(0),
                },
            )]),
            Some(crate::saved_world_routing::routing_fixture(0, false)),
        )?;
        let mut readers = READERS.lock().unwrap();
        let reader = readers.active.as_mut().unwrap();
        let adds = reader.manager_adds;
        assert_eq!(
            super::apply(reader, 1, [20., 0., 20.], [0., 0., 0., 1.]),
            Ok(false)
        );
        assert_eq!(manager_of_object(reader, 1), Some(LOT));
        let object = reader
            .world
            .get(reader.world.handle_for_guid(1).unwrap())
            .unwrap();
        assert_eq!(object.group, LOT);
        // Off every lot the Location is empty, in the world and in a save.
        let empty = NativeLocation {
            flags: 0,
            x: 0.,
            z: 0.,
            level: i32::MAX,
        };
        assert_eq!(object.location, Some(empty));
        let placed = &reader.locations[&1];
        assert_eq!((placed.lot, placed.level), (0, i32::MAX));
        assert_eq!(placed.room, Some(-1));
        // The next step on the street changes nothing in it.
        assert!(super::apply(reader, 1, [21., 0., 20.], [0., 0., 0., 1.]).is_ok());
        let handle = reader.world.handle_for_guid(1).unwrap();
        assert_eq!(reader.world.get(handle).unwrap().location, Some(empty));
        assert_eq!(reader.manager_adds, adds);
        drop(readers);
        assert!(mounted.unsupported_calls()?.is_empty());
        Ok(())
    }

    /// A car that drives off its lot takes the place of its passenger along.
    #[test]
    fn a_passenger_loses_the_lot_place_with_the_car() -> anyhow::Result<()> {
        let _guard = TEST_WORLD
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut car = walker(1);
        car.spatial.sim = false;
        car.spatial.slots = true;
        let mut passenger = walker(2);
        passenger.transform = Some(NativeTransform {
            position: [0.; 3],
            rotation: [0., 0., 0., 1.],
            parent: Some(NativeParent {
                guid: 1,
                slot_hash: 7,
                flags: [1, 0],
            }),
        });
        let seat = [[1., 0., 0., 0.], [0., 1., 0., 0.], [0., 0., 1., 0.]];
        let place = || SavedPlacedLocation {
            lot: LOT,
            level: 0,
            room: Some(0),
        };
        let mounted = SavedNativeReader::mount(
            NativeObjects::from_saved_with_slots([car, passenger], [((1, 7), seat)])?,
            [],
            Vec::new(),
            GLOBAL,
            vec![SavedLotBinding {
                id: LOT,
                editable: 1,
                reserved: 0,
            }],
            HashMap::from([(1, place()), (2, place())]),
            Some(crate::saved_world_routing::routing_fixture(0, false)),
        )?;
        let mut readers = READERS.lock().unwrap();
        let reader = readers.active.as_mut().unwrap();
        assert!(super::apply(reader, 1, [20., 0., 20.], [0., 0., 0., 1.]).is_ok());
        for guid in [1, 2] {
            let handle = reader.world.handle_for_guid(guid).unwrap();
            let location = reader.world.get(handle).unwrap().location.unwrap();
            assert_eq!(
                (location.flags, location.x, location.z, location.level),
                (0, 0., 0., i32::MAX),
                "{guid}"
            );
            assert_eq!(reader.locations[&guid].lot, 0, "{guid}");
        }
        drop(readers);
        assert!(mounted.unsupported_calls()?.is_empty());
        Ok(())
    }

    /// The shape stays behind while its owner walks. The next registration
    /// projects it from where it was built, not from where the walk ended.
    #[test]
    fn a_walk_does_not_displace_the_shape_that_is_registered_after_it() -> anyhow::Result<()> {
        let _guard = TEST_WORLD
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let package = crate::route_search::world_lot::tests::lot_package_at(
            5,
            [30., 0., 40.],
            0.,
            [0; 2],
            &[0, 1, 2],
        );
        let _resources = mount_saved_world(package.into(), None, None)?;
        let mut sim = walker(17);
        sim.group = GLOBAL;
        sim.transform = Some(NativeTransform {
            position: [30., 0., 40.5],
            rotation: [0., 0., 0., 1.],
            parent: None,
        });
        let mut routing = crate::saved_world_routing::SavedWorldRouting::shoreline_fixture()?;
        routing.restore_saved_shapes(17);
        let room = Some(0);
        let mounted = SavedNativeReader::mount(
            NativeObjects::from_saved([sim])?,
            [],
            Vec::new(),
            GLOBAL,
            vec![SavedLotBinding {
                id: 5,
                editable: 1,
                reserved: 0,
            }],
            HashMap::from([(
                17,
                SavedPlacedLocation {
                    lot: 5,
                    level: 0,
                    room,
                },
            )]),
            Some(routing),
        )?;
        let outline = {
            let mut readers = READERS.lock().unwrap();
            let reader = readers.active.as_mut().unwrap();
            for x in [40., 50., 31.] {
                assert!(super::apply(reader, 17, [x, 0., 40.5], [0., 0., 0., 1.]).is_ok());
            }
            let handle = reader.world.handle_for_guid(17).unwrap();
            let place = [30.5, 0., 40.5];
            crate::saved_native_reader::motion::set_position(reader, 17, handle, place).unwrap();
            let routing = reader.routing.as_ref().unwrap();
            assert!(!routing.stale_shapes().contains(&17));
            routing.outlines()[&(5, 1)].clone()
        };
        let expected = [[0.7, 0.3], [1.7, 0.3], [1.7, 1.3], [0.7, 1.3]];
        for (point, expected) in outline[0].iter().zip(expected) {
            assert!((point[0] - expected[0]).abs() < 1e-3, "{outline:?}");
            assert!((point[1] - expected[1]).abs() < 1e-3, "{outline:?}");
        }
        assert!(mounted.unsupported_calls()?.is_empty());
        Ok(())
    }

    /// The routing frame of lot `0x77` sits 2 mm further along Z than its
    /// LDES frame, so a point just past the LDES edge still falls inside the
    /// routing bounds. The Location takes the lot from the LDES frame.
    #[test]
    fn a_point_past_the_lot_edge_in_its_own_frame_reports_no_lot() -> anyhow::Result<()> {
        use crate::route_search::{geometry::tests::Fixture, world_lot::tests::lot_package};
        const EDGE_LOT: u64 = 0x77;
        let _guard = TEST_WORLD
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        // The Location reads its room from the grid of its own definition.
        let package = lot_package(0., [0; 2]);
        let rooms = package
            .entries()
            .iter()
            .find(|e| e.tgi == oh_formats::lot::rooms::resource_key(EDGE_LOT))
            .map(|e| package.read(e).map(|bytes| bytes.into_owned()))
            .transpose()?;
        let package =
            package.with_overlay([(oh_formats::lot::rooms::location_key(EDGE_LOT), rooms)])?;
        let _resources = mount_saved_world(std::sync::Arc::new(package), None, None)?;
        let mut bytes = Fixture::on_floor(0).bytes();
        let mut put = |at: usize, word: [u8; 4]| bytes[at..at + 4].copy_from_slice(&word);
        put(20, (EDGE_LOT as u32).to_le_bytes());
        put(115, (-0.002_f32).to_le_bytes());
        for (index, value) in [-0.5_f32, -0.5, 2.5, 2.5].into_iter().enumerate() {
            put(223 + index * 4, value.to_le_bytes());
        }
        let mut routing = crate::saved_world_routing::routing_fixture(0, false);
        routing
            .lots
            .push(oh_formats::lot_routing::parse(&bytes)?.placement());
        let mut sim = walker(1);
        sim.group = GLOBAL;
        let mounted = SavedNativeReader::mount(
            NativeObjects::from_saved([sim])?,
            [],
            Vec::new(),
            GLOBAL,
            vec![SavedLotBinding {
                id: EDGE_LOT,
                editable: 1,
                reserved: 0,
            }],
            HashMap::new(),
            Some(routing),
        )?;
        let mut readers = READERS.lock().unwrap();
        let reader = readers.active.as_mut().unwrap();
        // The premise: the routing frame still puts the point on the lot.
        let routing = reader.routing.as_ref();
        let place = routing.unwrap().lots.last().unwrap();
        assert!(place.world_to_local([1., 5., 2.001])[2] <= 2.);
        let manager = |z| {
            super::manager_for_position(GLOBAL, &reader.lot_ids, routing, 0, [1., 5., z]).unwrap()
        };
        assert_eq!([2.001, 1.999].map(manager), [GLOBAL, EDGE_LOT]);
        let rotation = [0., 0., 0., 1.];
        assert!(super::apply(reader, 1, [1., 5., 1.4], rotation).is_ok());
        location_events::start(reader);
        let mut updates = |z| {
            assert!(super::apply(reader, 1, [1., 5., z], rotation).is_ok());
            std::iter::from_fn(|| location_events::next(reader))
                .map(|update| (update.object, update.lot))
                .collect::<Vec<_>>()
        };
        // A step within the lot tells the scripts nothing; crossing its edge
        // does, in the same step, although the route goes on.
        assert_eq!(updates(1.5), []);
        assert_eq!(updates(2.001), [(1, 0)]);
        assert_eq!(updates(2.1), []);
        assert_eq!(updates(1.5), [(1, EDGE_LOT)]);
        assert!(super::apply(reader, 1, [1., 5., 2.001], rotation).is_ok());
        assert_eq!(
            reader.locations[&1],
            SavedPlacedLocation {
                lot: 0,
                level: i32::MAX,
                room: Some(-1),
            }
        );
        assert!(super::apply(reader, 1, [1., 5., 1.5], rotation).is_ok());
        assert_eq!(reader.locations[&1].lot, EDGE_LOT);
        assert_eq!(reader.locations[&1].level, 0);
        drop(readers);
        assert!(mounted.unsupported_calls()?.is_empty());
        Ok(())
    }
}
