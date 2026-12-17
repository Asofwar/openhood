//! Road placement shares slope, follower and lot tests with object placement.
//! A request for multiple places instead tests each point for route access.

use super::{ground_height, placement_pqi, record_unimplemented, READERS};
use crate::road_network::RoadPlace;
use crate::route_search::{
    world::{RouteFilter, SavedSearchWorld},
    SearchWorld,
};
use std::ffi::c_void;

#[allow(unsafe_code)]
pub(crate) mod automation;

const ENTRY: &str = "World_FindPlacesOnRoad";

pub(super) fn find(
    object: u64,
    position: [f32; 3],
    kind: u32,
    count: u32,
    spacing: f32,
) -> Option<(Vec<RoadPlace>, bool)> {
    let package = crate::save_resource_scope::active_package().ok()??;
    let readers = READERS.lock().ok()?;
    let reader = readers.active.as_ref()?;
    let Some(roads) = reader.routing.as_ref()?.roads.as_ref() else {
        return Some((Vec::new(), false));
    };
    let ground = |x, z| ground_height(reader, &package, x, z);
    if count == 1 {
        let subject = reader
            .world
            .handle_for_guid(object)
            .and_then(|handle| reader.world.get(handle));
        let place = roads
            .place_on_road(position, kind, ground, |pose| match subject {
                Some(state) => {
                    placement_pqi::place(reader, &package, state, 0, &[], pose).map_err(|_| ())
                }
                None => Ok(true),
            })
            .ok()?;
        return Some((place.into_iter().collect(), place.is_some()));
    }
    if count == 0 {
        return Some((Vec::new(), true));
    }
    let world = SavedSearchWorld::from_routing(
        reader,
        &package,
        &reader.routes.cache,
        &ground,
        Default::default(),
        RouteFilter::default(),
        None,
    )?;
    world.world_failure().ok()?;
    let places = roads
        .places_on_road(
            position,
            kind,
            count,
            spacing,
            |point, deck| {
                world
                    .ground_sample(point, 0, true, deck, false)
                    .map_err(|_| ())
            },
            |point| world.routable_origin(point, None).map_err(|_| ()),
        )
        .ok()?;
    world.world_failure().ok()?;
    Some(places)
}

/// The handoff is atomic. An unsuccessful search preserves both caller arrays.
///
/// # Safety
/// The input is one packed Vector3, and the last two parameters point at
/// distinct native pointer slots owned by the managed wrapper.
#[allow(unsafe_code)]
pub(crate) unsafe fn arrays(
    object: u64,
    position: *const c_void,
    kind: u32,
    count: u32,
    spacing: f32,
    positions: *mut c_void,
    rotations: *mut c_void,
) -> i8 {
    if positions.is_null() || rotations.is_null() || positions == rotations {
        return 0;
    }
    unsafe {
        emit(object, position, kind, count, spacing, |places| {
            write_arrays(ENTRY, places, positions, rotations)
        })
    }
}

#[allow(unsafe_code)]
unsafe fn emit(
    object: u64,
    position: *const c_void,
    kind: u32,
    count: u32,
    spacing: f32,
    publish: impl FnOnce(&[RoadPlace]) -> i8,
) -> i8 {
    let Some(start) = (unsafe { placement_pqi::vector::<3>(position) }) else {
        return 0;
    };
    let Some((places, enough)) = find(object, start, kind, count, spacing) else {
        record_unimplemented(ENTRY);
        return 0;
    };
    if !enough {
        return 0;
    }
    publish(&places)
}

#[allow(unsafe_code)]
pub(super) unsafe fn write_arrays(
    entry: &'static str,
    places: &[RoadPlace],
    positions: *mut c_void,
    rotations: *mut c_void,
) -> i8 {
    if positions.is_null() || rotations.is_null() || positions == rotations {
        return 0;
    }
    let xyz: Vec<_> = places
        .iter()
        .flat_map(|p| p.position.map(f32::to_bits))
        .collect();
    let xyzw: Vec<_> = places
        .iter()
        .flat_map(|p| p.rotation.map(f32::to_bits))
        .collect();
    let Ok((a, b)) = crate::slots::allocate_word_pair(&xyz, &xyzw) else {
        record_unimplemented(entry);
        return 0;
    };
    unsafe {
        positions.cast::<*mut c_void>().write_unaligned(a);
        rotations.cast::<*mut c_void>().write_unaligned(b);
    }
    1
}

/// Bridge for the managed `World_FindPlacesOnRoad` wrapper: a buffer of
/// words holding the answer (0 or 1), the place count, then x, y, z of
/// each place and x, y, z, w of each rotation; null when unsupported.
#[allow(unsafe_code)]
#[no_mangle]
pub extern "system" fn oh_world_find_places_on_road(
    object: u64,
    x: f32,
    y: f32,
    z: f32,
    kind: u32,
    count: u32,
    spacing: f32,
) -> *mut c_void {
    let Some((places, enough)) = find(object, [x, y, z], kind, count, spacing) else {
        record_unimplemented(ENTRY);
        return std::ptr::null_mut();
    };
    let mut words = vec![u32::from(enough), places.len() as u32];
    words.extend(
        places
            .iter()
            .flat_map(|place| place.position)
            .map(f32::to_bits),
    );
    words.extend(
        places
            .iter()
            .flat_map(|place| place.rotation)
            .map(f32::to_bits),
    );
    crate::slots::allocate_words(&words).unwrap_or_else(|_| {
        record_unimplemented(ENTRY);
        std::ptr::null_mut()
    })
}
