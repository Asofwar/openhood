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
                group,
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
        if let Some(dynamic) = reader.dynamic.get_mut(&id) {
            if dynamic.manager != Some(group) {
                reader.manager_adds += 1;
                dynamic.manager = Some(group);
                dynamic.manager_order = reader.manager_adds;
            }
        }
    }
    reader.query_revision = reader.query_revision.wrapping_add(1);
    Ok(camera::update_follow(reader))
}
