//! Apply a route pose and refresh the mounted world's spatial queries.

use super::{Reader, Unsupported};
use crate::saved_native_reader::{camera, manager_for_position, SavedPlacedLocation};
use oh_world::native_objects::NativeLocation;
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
    let global = reader.global_object_group;
    // A Sim or an active route follower reports the lot under it but keeps
    // its object manager, together with the objects it carries. This is the
    // `follows` rule of `motion::set_position` (`sim || steering && follower`):
    // `set_route_pose` accepts only a Steering root, so it needs no test here.
    let follows = reader.routes.followers.contains_key(&guid)
        || reader
            .world
            .handle_for_guid(guid)
            .and_then(|handle| reader.world.get(handle))
            .is_some_and(|object| object.spatial.sim);
    let bases = crate::saved_native_reader::motion::lag_bases(reader, guid);
    let changed = reader
        .world
        .set_route_pose(guid, position, rotation, |object, _| {
            // A passenger's reported lot, room and level follow the root object.
            let (group, point, level, room) = match placement {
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
                    let (point, level, room) = if group == global {
                        ([position[0], position[2]], 0, Some(-1))
                    } else {
                        reader
                            .routes
                            .cache
                            .movement_location(group, position)
                            .ok()?
                    };
                    *placement.insert((group, point, level, room))
                }
            };
            let lot = if group == global { 0 } else { group };
            reason = "location";
            let mut flags = object.location?.flags;
            reason = "pose";
            if lot == 0 {
                flags &= !0x80;
            }
            updates.push((object.guid, group, SavedPlacedLocation { lot, level, room }));
            Some((
                if follows { object.group } else { group },
                NativeLocation {
                    flags,
                    x: point[0],
                    z: point[1],
                    level,
                },
            ))
        })
        .ok_or(Unsupported)
        .inspect_err(|_| {
            if reader.routes.trace.is_some() {
                let _ = writeln!(
                    std::io::stderr(),
                    "ROUTE_FAIL follower={guid:016X} stage=placement reason={reason} position={position:?}"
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
    reader.query_revision = reader.query_revision.wrapping_add(1);
    Ok(camera::update_follow(reader))
}

#[cfg(test)]
mod tests {
    use crate::saved_native_reader::{
        manager_of_object, SavedLotBinding, SavedNativeReader, SavedPlacedLocation, READERS,
        TEST_WORLD,
    };
    use oh_world::native_objects::{
        NativeGroupFrame, NativeLocation, NativeObjectState, NativeObjects,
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
        assert_eq!(object.location.map(|l| l.flags), Some(0));
        assert_eq!(reader.locations[&1].lot, 0);
        assert_eq!(reader.locations[&1].room, Some(-1));
        assert_eq!(reader.manager_adds, adds);
        drop(readers);
        assert!(mounted.unsupported_calls()?.is_empty());
        Ok(())
    }
}
