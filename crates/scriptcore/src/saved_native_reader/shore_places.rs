//! Land and water placement share the same array ownership convention.
use super::{ground_height, placement_pqi, record_unimplemented, road_places, READERS};
use crate::{
    road_network::RoadPlace,
    route_plan::Unsupported,
    route_search::{
        world::{RouteFilter, SavedSearchWorld},
        SearchWorld,
    },
};
use std::ffi::c_void;

fn gather(id: u64, start: [f32; 3], count: u32) -> Result<Vec<RoadPlace>, Unsupported> {
    let package = crate::save_resource_scope::active_package().map_err(|_| Unsupported)?;
    let readers = READERS.lock().map_err(|_| Unsupported)?;
    let Some(reader) = readers.active.as_ref() else {
        return Ok(vec![]);
    };
    let Some(subject) = reader
        .world
        .handle_for_guid(id)
        .and_then(|h| reader.world.get(h))
    else {
        return Ok(vec![]);
    };
    let package = package.as_deref().ok_or(Unsupported)?;
    let ground = |x, z| ground_height(reader, package, x, z);
    let world = SavedSearchWorld::from_routing(
        reader,
        package,
        &reader.routes.cache,
        &ground,
        Default::default(),
        RouteFilter::default(),
        None,
    )
    .ok_or(Unsupported)?;
    world.world_failure()?;
    let results = world.disembark(start, count, |pose| {
        placement_pqi::place(reader, package, subject, 0, &[], pose)
    })?;
    world.world_failure()?;
    Ok(results)
}

#[allow(unsafe_code)]
pub(crate) unsafe fn arrays(
    id: u64,
    start: *const c_void,
    count: u32,
    positions: *mut c_void,
    rotations: *mut c_void,
) -> i8 {
    let entry = "World_FindPlacesToDisembarkOnShoreline";
    let Some(start) = (unsafe { placement_pqi::vector::<3>(start) }) else {
        return 0;
    };
    let places = match gather(id, start, count) {
        Ok(p) if p.is_empty() => return 0,
        Ok(p) => p,
        Err(_) => {
            record_unimplemented(entry);
            return 0;
        }
    };
    // SAFETY: The wrapper keeps the two distinct output slots alive until adoption.
    unsafe { road_places::write_arrays(entry, &places, positions, rotations) }
}
