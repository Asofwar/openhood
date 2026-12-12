//! RouteManager's idle check. See docs/scriptcore/RouteManager.md.

use super::{query_world, record_unimplemented_in, Reader, RouteFilter, Unsupported, READERS};

pub(crate) fn idle_at_current_location(
    guid: u64,
    ignore_ids: impl FnOnce() -> Option<Option<Vec<u64>>>,
    radius: f32,
    flags: u32,
) -> u32 {
    let Ok(mut readers) = READERS.lock() else {
        return 0;
    };
    let Some(reader) = readers.active.as_mut() else {
        return 0;
    };
    check(reader, guid, ignore_ids, radius, flags).unwrap_or_else(|Unsupported| {
        record_unimplemented_in(reader, "RouteManager_IsOkToIdleAtCurrentLocation");
        0
    })
}

pub(super) fn check(
    reader: &Reader,
    guid: u64,
    ignore_ids: impl FnOnce() -> Option<Option<Vec<u64>>>,
    radius: f32,
    flags: u32,
) -> Result<u32, Unsupported> {
    if guid == 0 {
        return Ok(0);
    }
    let Some(object) = reader
        .world
        .handle_for_guid(guid)
        .and_then(|h| reader.world.get(h))
        .filter(|o| o.spatial.steering)
    else {
        return Ok(0);
    };
    if reader.routes.followers.contains_key(&guid) {
        return Ok(2);
    }
    let ignored = ignore_ids().ok_or(Unsupported)?.unwrap_or_default();
    if object.transform.is_none() || reader.dynamic.get(&guid).is_some_and(|v| !v.has_transform) {
        return Ok(0);
    }
    // A saved slot chain composes rigid transforms. Its affine basis can
    // round the child translation differently at an obstruction boundary.
    let position = reader
        .world
        .saved_world_transform(guid)
        .map(|transform| transform.position)
        .or_else(|| reader.world.world_pose(guid).map(|pose| pose.position))
        .ok_or(Unsupported)?;
    let [x, _, z] = position;
    if let Some(roads) = reader
        .routing
        .as_ref()
        .and_then(|routing| routing.roads.as_ref())
    {
        if roads.on_road([x, z]) || roads.on_sidewalk([x, z], true) {
            return Ok(128);
        }
    }
    if reader
        .route_person_except(position, radius, &ignored, None)?
        .is_some()
    {
        return Ok(4);
    }
    if reader.routing.is_none() {
        return Ok(0);
    }
    // The current room may differ from the cached one. Only lot and level
    // belong to the placement; the door query reads the room under the Sim.
    let location = object.location.map(|loc| {
        if let Some(placed) = reader.locations.get(&guid) {
            return (placed.lot, placed.level);
        }
        let lot = reader
            .resolved_location(guid, loc)
            .map(|(lot, _, _)| lot)
            .or_else(|| reader.lot_ids.get(&object.group).copied())
            .unwrap_or(0);
        (lot, loc.level)
    });
    query_world(reader, RouteFilter::default(), |world| {
        world.idle_rejection(position, location, &ignored, radius, flags)
    })
}
