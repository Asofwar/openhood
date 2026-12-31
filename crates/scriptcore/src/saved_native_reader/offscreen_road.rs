//! Project a search radius onto connected streets and prefer places outside the camera.

mod actors;
#[cfg(native_stubs)]
pub(super) use actors::{blocking_follower, unbounded_follower};
pub(super) mod slope;

#[cfg(test)]
mod tests;

#[cfg(native_stubs)]
use crate::route_search::world_callbacks::{PortalCalls, PortalQuery};
use crate::{
    road_network::{quick_sort, Curve, RoadPlace, Roads},
    route_plan::Unsupported,
};

type Point = [f32; 2];

#[derive(Clone, Copy)]
struct Candidate<'a> {
    road: &'a Curve,
    target: Point,
    t: f32,
}

/// The centerline, before applying a lane offset, determines the rank.
/// Both gates use relative errors in squared horizontal distance.
fn candidates(
    roads: &Roads,
    origin: Point,
    kind: u32,
    radius: f32,
) -> Result<Vec<Candidate<'_>>, Unsupported> {
    // Kind 3 accepts independent footpaths only. The street list contains none.
    if kind == 3 {
        return Ok(Vec::new());
    }
    if !radius.is_finite() || !origin.into_iter().all(f32::is_finite) {
        return Err(Unsupported);
    }
    let radius = radius.max(1.);
    let squared = radius * radius;
    let inverse = 1. / squared;
    let error = |d: f32| ((d - squared) * inverse).abs();
    let delta = |point: Point| [point[0] - origin[0], point[1] - origin[1]];
    let length2 = |[x, z]: Point| z * z + x * x;
    let mut choices = Vec::new();
    let mut keys = Vec::new();
    for road in roads.connected_roads() {
        let offset = delta(road.polynomial(0.5));
        let distance = length2(offset);
        if error(distance) > 4. || distance.sqrt() < f32::EPSILON {
            continue;
        }
        let scale = 1. / distance.sqrt();
        let target = [0, 1].map(|i| (offset[i] * scale) * radius + origin[i]);
        let t = road.nearest(target).clamp(0., 1.);
        let key = error(length2(delta(road.polynomial(t))));
        if !key.is_finite() {
            return Err(Unsupported);
        }
        if key <= 2. {
            choices.push(Candidate { road, target, t });
            keys.push(key);
        }
    }
    let mut order: Vec<usize> = (0..choices.len()).collect();
    quick_sort(&mut order, &keys);
    Ok(order.into_iter().map(|i| choices[i]).collect())
}

fn choose(
    ranked: &[Candidate<'_>],
    kind: u32,
    mut ground: impl FnMut(Point, bool) -> Result<f32, Unsupported>,
    mut visible: impl FnMut([f32; 3]) -> Result<bool, Unsupported>,
    mut allowed: impl FnMut(RoadPlace) -> Result<bool, Unsupported>,
) -> Result<Option<RoadPlace>, Unsupported> {
    let mut on_screen = Vec::new();
    for candidate in ranked {
        let place =
            candidate
                .road
                .radial_place(candidate.t, candidate.target, kind, &mut ground)?;
        if visible(place.position)? {
            on_screen.push(place);
        } else if allowed(place)? {
            return Ok(Some(place));
        }
    }
    for place in on_screen {
        if allowed(place)? {
            return Ok(Some(place));
        }
    }
    Ok(None)
}

/// The way back from the road is an ordinary route job of the original, so
/// scripts are asked about its doors. `None` is a refusal, which is recorded.
#[cfg(native_stubs)]
fn search(
    object: u64,
    position: [f32; 3],
    kind: u32,
    distance: f32,
    invoke: impl FnMut(PortalQuery) -> Result<u32, Unsupported>,
) -> Option<Option<RoadPlace>> {
    let package = crate::save_resource_scope::active_package().ok().flatten();
    super::routes::query_portals(
        "World_FindPlaceOnRoadOffScreen",
        |reader, calls| {
            let (package, calls) = (package.as_deref(), Some(calls));
            mounted(reader, package, calls, object, position, kind, distance)
        },
        invoke,
    )
}

/// The script call without an object for a place on a driving lane, whose
/// portal questions get `answer`. Returns the owners asked about.
#[cfg(all(native_stubs, test))]
pub(crate) fn lane_place(
    position: [f32; 3],
    distance: f32,
    answer: u32,
) -> (Option<Option<RoadPlace>>, Vec<u64>) {
    let mut asked = Vec::new();
    let found = search(0, position, 0, distance, |query| {
        asked.push(query.owner);
        Ok(answer)
    });
    (found, asked)
}

/// The search of an object for a place of `kind`. Every door is open.
#[cfg(all(native_stubs, test))]
pub(crate) fn object_place(
    object: u64,
    position: [f32; 3],
    kind: u32,
    distance: f32,
) -> Option<Option<RoadPlace>> {
    search(object, position, kind, distance, |_| Ok(2))
}

#[cfg(all(native_stubs, test))]
pub(crate) fn inside_a_lot(place: RoadPlace) -> bool {
    let readers = super::READERS.lock().unwrap();
    let routing = readers.active.as_ref().unwrap().routing.as_ref().unwrap();
    routing.lots.iter().any(|lot| {
        let [x, _, z] = lot.world_to_local(place.position);
        let [min_x, min_z, max_x, max_z] = lot.local_bounds();
        x > min_x && x < max_x && z > min_z && z < max_z
    })
}

/// Both ends and the middle of every connected street.
#[cfg(all(native_stubs, test))]
pub(crate) fn street_points() -> Vec<[f32; 3]> {
    let package = crate::save_resource_scope::active_package();
    let package = package.unwrap().unwrap();
    let readers = super::READERS.lock().unwrap();
    let reader = readers.active.as_ref().unwrap();
    let roads = &reader.routing.as_ref().unwrap().roads;
    let roads = roads.iter().flat_map(Roads::connected_roads);
    let points = roads.flat_map(|road| [0., 0.5, 1.].map(|t| road.polynomial(t)));
    points
        .map(|[x, z]| [x, super::ground_height(reader, &package, x, z).unwrap(), z])
        .collect()
}

#[cfg(native_stubs)]
fn mounted(
    reader: &super::Reader,
    package: Option<&oh_dbpf::Package>,
    calls: Option<&PortalCalls>,
    object: u64,
    position: [f32; 3],
    kind: u32,
    distance: f32,
) -> Result<Option<RoadPlace>, Unsupported> {
    use super::{camera, ground_height, placement_pqi, terrain_type_at};
    use crate::route_search::{
        planner::{self, RoutingJob},
        point::RoutePoint,
        world::{RouteFilter, SavedSearchWorld},
        world_candidate::WorldSources,
        SearchWorld,
    };

    let Some(roads) = &reader.routing.as_ref().ok_or(Unsupported)?.roads else {
        return Ok(None);
    };
    let [x, _, z] = position;
    let ranked = candidates(roads, [x, z], kind, distance)?;
    if ranked.is_empty() {
        return Ok(None);
    }
    let package = package.ok_or(Unsupported)?;
    let ground = |x, z| ground_height(reader, package, x, z);
    let surface = |x, z| terrain_type_at(reader, Some(package), x, z, 0).map(|v| v as u32);
    let options = [0xf0, 0];
    let world = SavedSearchWorld::from_routing(
        reader,
        package,
        &reader.routes.cache,
        &ground,
        WorldSources {
            surface: Some(&surface),
            ..WorldSources::default()
        },
        RouteFilter {
            options,
            ..RouteFilter::default()
        },
        calls,
    )
    .ok_or(Unsupported)?;
    world.world_failure()?;
    // Only the driving-lane variant requests a route back to the origin.
    if kind == 0 && !world.routable_origin(position, None)? {
        return Ok(None);
    }
    let actor = actors::Actor::read(reader, &world, object)?;
    let radius = actor.as_ref().map_or(1., |actor| actor.radius);
    let point = |xyz| RoutePoint {
        weight: 1.,
        ..RoutePoint::at(xyz, 0)
    };
    let result = choose(
        &ranked,
        kind,
        |xz, bridges| world.ground_sample(xz, 0, true, bridges, false),
        |xyz| camera::sphere_on_screen(reader, xyz, radius),
        |place| {
            if let Some(actor) = &actor {
                let [x, _, z] = place.position;
                if !actor.allowed(
                    place,
                    || {
                        // A street can run through a lot, as in Lunar Lakes.
                        if world.lot_containing(x, z)?.is_none() {
                            return Ok(None);
                        }
                        let handle = reader.world.handle_for_guid(object);
                        let subject = handle.and_then(|handle| reader.world.get(handle));
                        let subject = subject.ok_or(Unsupported)?;
                        placement_pqi::place(reader, package, subject, 0, &[], place).map(Some)
                    },
                    |xz| world.ground_sample(xz, 0, true, false, false),
                )? {
                    return Ok(false);
                }
            }
            if kind != 0 {
                return Ok(true);
            }
            let job = RoutingJob {
                starts: &[point(place.position)],
                goals: &[point(position)],
                path_type: 0,
                options,
                follower: 0,
            };
            Ok(planner::plan(&world, &job, true)?.planned)
        },
    )?;
    world.world_failure()?;
    Ok(result)
}

/// Mono supplies a Vector3 and the addresses of two pinned array pointers.
/// SimIFace allocates exactly three and four floats. Failed
/// searches leave both arrays untouched.
#[cfg(native_stubs)]
#[allow(unsafe_code)]
pub(crate) unsafe fn find(
    object: u64,
    position: *mut std::ffi::c_void,
    kind: u32,
    distance: f32,
    positions: *mut std::ffi::c_void,
    rotations: *mut std::ffi::c_void,
) -> i8 {
    if position.is_null() || positions.is_null() || rotations.is_null() {
        return 0;
    }
    let xyz = unsafe { positions.cast::<*mut [f32; 3]>().read_unaligned() };
    let xyzw = unsafe { rotations.cast::<*mut [f32; 4]>().read_unaligned() };
    if xyz.is_null() || xyzw.is_null() {
        return 0;
    }
    let origin = unsafe { position.cast::<[f32; 3]>().read_unaligned() };
    let ask = crate::route_lock_bridge::portal_locked;
    match search(object, origin, kind, distance, ask) {
        Some(Some(place)) => {
            unsafe {
                xyz.write_unaligned(place.position);
                xyzw.write_unaligned(place.rotation);
            }
            1
        }
        Some(None) | None => 0,
    }
}
