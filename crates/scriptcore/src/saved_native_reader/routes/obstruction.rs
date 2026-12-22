//! Point checks and route obstruction queries.
//! See docs/scriptcore/RouteCandidateWorld.md and RouteObstruction.md.

use super::{
    ground_height, Reader, RouteFilter, SavedPayload, SavedRoute, SavedSearchWorld, Unsupported,
};
use crate::route_search::planner::{path::RoutingPath, portal_state::PlanParams};
use crate::route_search::SearchWorld;
use crate::saved_native_reader::{record_unimplemented_in, READERS};

mod waiting;
pub(crate) use waiting::idle_at_current_location;

#[cfg(test)]
pub(super) mod tests;

enum Query {
    Routable([f32; 3]),
    Sim([f32; 3]),
    WorldOrLot([f32; 3]),
    Point([f32; 3]),
    Destination,
}

fn destination(paths: &[RoutingPath], distance: f32, threshold: f32) -> Option<[f32; 3]> {
    let mut remaining = paths.first()?.length - distance;
    for pair in paths.windows(2) {
        if !pair[0].continues_to(&pair[1]) {
            break;
        }
        remaining += pair[1].length;
    }
    // A transition can stop the sum, but the object check is always at
    // the end of the entire chain owned by the controller.
    let last = paths.last()?;
    (remaining <= threshold).then(|| last.end_point().unwrap_or_default())
}

/// Check the destination before a single follower dispatches segment events.
pub(super) fn near_end(
    reader: &Reader,
    guid: u64,
    position: [f32; 3],
    paths: &[RoutingPath],
    distance: f32,
    route: &SavedRoute,
    spec_flags: u32,
) -> Result<bool, Unsupported> {
    let object = reader
        .world
        .handle_for_guid(guid)
        .and_then(|handle| reader.world.get(handle))
        .ok_or(Unsupported)?;
    let threshold = match object.spatial.steering_kind {
        1 => {
            let stop = reader
                .routes
                .followers
                .get(&guid)
                .and_then(|f| f.stop_distance())
                .unwrap_or(1.);
            (2. * stop).max(1.5)
        }
        4 => 15., // Paddleboat, no multiplier component.
        _ => return Ok(false),
    };
    let Some(point) = destination(paths, distance, threshold) else {
        return Ok(false);
    };
    let owner = obstruction(
        reader,
        route.filter_copy(),
        point,
        &[guid],
        Some((guid, position)),
        spec_flags,
    )?;
    Ok(owner != 0)
}

fn resolve(reader: &Reader, handle: u32, query: Query) -> Result<u64, Unsupported> {
    let Some(SavedPayload::Route(route)) = reader
        .object_handles
        .get(&handle)
        .and_then(|&slot| reader.payloads.get(slot)?.as_ref())
    else {
        return Ok(0);
    };
    let route = route.try_borrow().map_err(|_| Unsupported)?;
    let plan = route.plan_state();
    let position = match query {
        Query::Routable(position) => {
            if reader.routing.is_none() {
                return Ok(0);
            }
            let params = PlanParams {
                path_type: plan.path_type,
                router: route.follower(),
            };
            return query_world(reader, route.filter_copy(), |world| {
                world.routable_origin(position, Some(params)).map(u64::from)
            });
        }
        Query::Sim(position) => {
            return query_world(reader, route.filter_copy(), |world| {
                world.sim_obstruction(position, route.follower(), plan.path_type)
            });
        }
        Query::WorldOrLot(position) => {
            if reader.routing.is_none() {
                return Ok(0);
            }
            return query_world(reader, route.filter_copy(), |world| {
                world.world_or_lot_obstruction(position, route.follower(), plan.path_type)
            });
        }
        Query::Point(position) => position,
        Query::Destination => {
            let Some(path) = plan.subpaths.last() else {
                return Ok(0);
            };
            path.end_point().unwrap_or_default()
        }
    };
    // Only an available path supplies the two ignore lists.
    let filter = if plan.subpaths.is_empty() {
        RouteFilter::default()
    } else {
        route.filter_copy()
    };
    obstruction(
        reader,
        filter,
        position,
        &route.obstruction_exclusions(),
        None,
        0x100,
    )
}

fn obstruction(
    reader: &Reader,
    filter: RouteFilter,
    position: [f32; 3],
    excluded: &[u64],
    source: Option<(u64, [f32; 3])>,
    path_type: u32,
) -> Result<u64, Unsupported> {
    query_world(reader, filter, |world| {
        let owner = world.destination_object(position, excluded, path_type)?;
        if owner != 0 {
            return Ok(owner);
        }
        world.idle_agent(
            position,
            excluded,
            source,
            |guid| reader.routes.followers.contains_key(&guid),
            crate::resources::every_steering_sides,
        )
    })
}

/// Ask about the floors of the lots. The portal tables stay as saved, so no
/// edit is replayed.
pub(super) fn query_lots<T>(
    reader: &Reader,
    check: impl FnOnce(&SavedSearchWorld<'_>) -> Result<T, Unsupported>,
) -> Result<T, Unsupported> {
    let package = crate::save_resource_scope::active_package()
        .ok()
        .flatten()
        .ok_or(Unsupported)?;
    let ground = |x, z| ground_height(reader, &package, x, z);
    let cache = &reader.routes.cache;
    let world = SavedSearchWorld::for_lot_queries(reader, &package, cache, &ground);
    check(&world.ok_or(Unsupported)?)
}

pub(in crate::saved_native_reader) fn query_world<T>(
    reader: &Reader,
    filter: RouteFilter,
    check: impl FnOnce(&SavedSearchWorld<'_>) -> Result<T, Unsupported>,
) -> Result<T, Unsupported> {
    let package = crate::save_resource_scope::active_package()
        .ok()
        .flatten()
        .ok_or(Unsupported)?;
    let ground = |x, z| ground_height(reader, &package, x, z);
    let world = SavedSearchWorld::from_routing(
        reader,
        &package,
        &reader.routes.cache,
        &ground,
        Default::default(),
        filter,
        None,
    )
    .ok_or(Unsupported)?;
    check(&world)
}

fn run(handle: u32, query: Query, name: &'static str) -> u64 {
    let Ok(mut readers) = READERS.lock() else {
        return 0;
    };
    let Some(reader) = readers.active.as_mut() else {
        return 0;
    };
    resolve(reader, handle, query).unwrap_or_else(|Unsupported| {
        record_unimplemented_in(reader, name);
        0
    })
}

pub(crate) fn object_obstruction(
    object: u64,
    point: [f32; 3],
    options: [u64; 2],
    ignored: u64,
    path_type: u32,
) -> i32 {
    let Ok(mut readers) = READERS.lock() else {
        return 8;
    };
    let Some(reader) = readers.active.as_mut() else {
        return 8;
    };
    if !point.into_iter().all(f32::is_finite) {
        return 8;
    }
    let filter = RouteFilter {
        options,
        ..Default::default()
    };
    query_world(reader, filter, |world| {
        let reason = world.direct_point(object, point, ignored, path_type)?;
        world.world_failure()?;
        Ok(reason)
    })
    .unwrap_or_else(|Unsupported| {
        record_unimplemented_in(reader, "RouteManager_IsRouteToObjectUnobstructed");
        8
    })
}

/// Test the segment between two world points on the level of the first one.
/// The level of the end has no effect.
pub(crate) fn routing_blocker_check_2d(
    points: [[u8; 8]; 2],
    level: i32,
    options: [u64; 2],
    ignored: [u64; 2],
    path_type: u32,
) -> i32 {
    let Ok(mut readers) = READERS.lock() else {
        return 8;
    };
    let Some(reader) = readers.active.as_mut() else {
        return 8;
    };
    let segment = points.map(|[a, b, c, d, e, f, g, h]| {
        [
            f32::from_le_bytes([a, b, c, d]),
            f32::from_le_bytes([e, f, g, h]),
        ]
    });
    let filter = RouteFilter {
        options,
        ..Default::default()
    };
    let answer = if segment.iter().flatten().all(|value| value.is_finite()) {
        query_world(reader, filter, |world| {
            let code = world.segment_blocker(segment, level, ignored, path_type)?;
            world.world_failure()?;
            Ok(code)
        })
    } else {
        Err(Unsupported)
    };
    answer.unwrap_or_else(|Unsupported| {
        record_unimplemented_in(reader, "RouteManager_RoutingBlockerCheck2d");
        8
    })
}

/// Test one routing slot without creating or reusing a route. The ignored
/// object is a separate reference, never the follower of the temporary filter.
pub(crate) fn slot_obstruction(
    object: u64,
    name: u32,
    check_for_sims: bool,
    options: [u64; 2],
    ignored: u64,
    path_type: u32,
    is_exit: bool,
) -> i32 {
    let Ok(mut readers) = READERS.lock() else {
        return 8;
    };
    let Some(reader) = readers.active.as_mut() else {
        return 8;
    };
    if !reader.world.slot_enabled(object, name) {
        return 8;
    }
    let filter = RouteFilter {
        options,
        ..Default::default()
    };
    query_world(reader, filter, |world| {
        let code = world.direct_slot(object, name, check_for_sims, ignored, path_type, is_exit)?;
        world.world_failure()?;
        Ok(code)
    })
    .unwrap_or_else(|Unsupported| {
        record_unimplemented_in(reader, "RouteManager_IsSlotUnobstructed");
        8
    })
}

pub(crate) fn set_route_profile(handle: u32, profile: u32) {
    use super::follow::update_path;
    let Ok(mut readers) = READERS.lock() else {
        return;
    };
    let Some(reader) = readers.active.as_mut() else {
        return;
    };
    let Some(paths) = update_path(reader, handle, |r| r.set_profile(profile)) else {
        return;
    };
    if paths.iter().all(|p| p.nodes.is_empty()) || reader.routing.is_none() {
        return;
    }
    let owners = query_world(reader, RouteFilter::default(), |world| {
        paths
            .iter()
            .map(|p| world.profile_obstacles(p, profile))
            .collect::<Result<Vec<_>, _>>()
    });
    match owners {
        Ok(owners) => {
            if paths
                .iter()
                .zip(&owners)
                .any(|(p, next)| &p.profile_obstacles != next)
            {
                drop(paths);
                update_path(reader, handle, |r| r.set_profile_obstacles(owners));
            }
        }
        Err(Unsupported) => record_unimplemented_in(reader, "Route_SetAGS"),
    }
}

pub(crate) fn route_point_routable(handle: u32, position: [f32; 3]) -> bool {
    run(handle, Query::Routable(position), "Route_IsPointRoutable") != 0
}

pub(crate) fn route_sim_obstruction(handle: u32, position: [f32; 3]) -> u64 {
    run(handle, Query::Sim(position), "Route_IsPointObstructedBySim")
}

pub(crate) fn obstruction_at_world_or_lot_point(handle: u32, position: [f32; 3]) -> u64 {
    run(
        handle,
        Query::WorldOrLot(position),
        "Route_GetObstructionAtWorldOrLotPoint",
    )
}

pub(crate) fn route_point_obstruction(handle: u32, position: [f32; 3]) -> u64 {
    run(
        handle,
        Query::Point(position),
        "Route_GetObstructionAtPoint",
    )
}

pub(crate) fn route_destination_obstruction(handle: u32) -> u64 {
    run(
        handle,
        Query::Destination,
        "Route_GetDestinationObstruction",
    )
}
