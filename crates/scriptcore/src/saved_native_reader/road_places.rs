//! `World_FindPlacesOnRoad` over the mounted save.
//!
//! Without an object to place, one place is the side of the nearest
//! connected road; more than one are spaced along the nearest roads and
//! kept where the world allows a route. Places on lots and on bridges need
//! the lot routing test and the bridge deck height, which OpenHood does not
//! model, so such calls stay unsupported.

use std::ffi::c_void;

use oh_dbpf::Package;

use super::{ground_height, manager_for_position, record_unimplemented, Reader, READERS};
use crate::pond_water;
use crate::road_network::RoadPlace;
use crate::routing_obstacles::Obstacles;

const ENTRY: &str = "World_FindPlacesOnRoad";
/// Weight of the restriction map from which a world point is closed.
const CLOSED_WEIGHT: f32 = 0.5;

/// Whether a route may use a world point, as the road place search asks:
/// `Err(())` where OpenHood cannot tell.
fn valid(
    reader: &Reader,
    package: &Package,
    obstacles: &Obstacles<'_>,
    [x, _, z]: [f32; 3],
) -> Result<bool, ()> {
    let routing = reader.routing.as_ref().ok_or(())?;
    let lot = manager_for_position(
        reader.global_object_group,
        &reader.lot_ids,
        Some(routing),
        0,
        [x, 0., z],
    )
    .ok_or(())?;
    if lot != reader.global_object_group {
        return Err(());
    }
    let [min_x, min_z, max_x, max_z] = routing.extents.ok_or(())?;
    // The far Z edge of the terrain has a band whose depth OpenHood lacks.
    if min_x <= x && x < max_x && z >= max_z {
        return Err(());
    }
    if routing
        .roads
        .as_ref()
        .is_some_and(|roads| roads.near_bridge([x, z]))
    {
        return Err(());
    }
    if x < min_x || x >= max_x || z < min_z {
        return Ok(false);
    }
    // The restriction map is read at the point's whole metres.
    if min_x != 0. || min_z != 0. {
        return Err(());
    }
    let weight = routing
        .bounds
        .value([x.floor() as usize, z.floor() as usize])
        .ok_or(())?;
    if f32::from(weight) / 255. >= CLOSED_WEIGHT {
        return Ok(false);
    }
    let ground = routing.heightmap.sample_height(x, z).ok_or(())?;
    if routing.sea_level.unwrap_or(pond_water::NO_WATER) >= ground {
        return Ok(false);
    }
    let water = super::ponds::SavedWater {
        global: reader.global_object_group,
        lots: &reader.lot_ids,
        routing,
        package: Some(package),
        objects: &reader.world,
        footprints: &reader.footprints,
    };
    if pond_water::pond_at(&water, [x, z], false).is_some() {
        return Ok(false);
    }
    Ok(!obstacles.blocks([x, z]).ok_or(())?)
}

/// The places found and whether there were enough; `None` when OpenHood
/// cannot reproduce the answer.
fn find(
    object: u64,
    position: [f32; 3],
    kind: u32,
    count: u32,
    spacing: f32,
) -> Option<(Vec<RoadPlace>, bool)> {
    if object != 0 {
        return None;
    }
    let package = crate::save_resource_scope::active_package().ok()??;
    let readers = READERS.lock().ok()?;
    let reader = readers.active.as_ref()?;
    let routing = reader.routing.as_ref()?;
    let roads = routing.roads.as_ref()?;
    let ground = |x, z| ground_height(reader, &package, x, z);
    if count == 1 {
        let place = roads.place_on_road(position, kind, ground).ok()?;
        return Some((place.into_iter().collect(), place.is_some()));
    }
    let [min_x, min_z, ..] = routing.extents?;
    let obstacles = Obstacles::new(&routing.graph, [min_x, min_z])?;
    roads
        .places_on_road(position, kind, count, spacing, ground, |point| {
            valid(reader, &package, &obstacles, point)
        })
        .ok()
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
