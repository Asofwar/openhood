//! Start a single follower on a completed route, or queue a stop on its
//! Steering component. The component owns the path it is currently using.

use std::sync::Arc;

use super::super::{route_animation, Reader, SavedPayload, READERS};
use crate::{
    route_plan::{RouteEnd, StopRequest, Unsupported},
    route_search::planner::path::{segments, RoutingPath},
};

const BEGIN: &str = "Route_BeginFollowingRouteAnimationSpec";
const EPSILON: f32 = 1.0 / 65536.0;

#[cfg(test)]
pub(super) mod tests;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Body {
    Simple,
    Animated,
    Car,
    Bicycle,
    Paddleboat,
    Rail,
}

impl Body {
    fn select(kind: u32, animated: bool) -> Self {
        match kind {
            1 if animated => Self::Animated,
            2 => Self::Car,
            3 => Self::Bicycle,
            4 => Self::Paddleboat,
            5 => Self::Rail,
            _ => Self::Simple,
        }
    }
}

pub(in crate::saved_native_reader) struct Follower {
    paths: Arc<[RoutingPath]>,
    index: usize,
    body: Body,
    animation: route_animation::Animation,
    flags: u32,
    options: u64,
    stop: StopRequest,
}

impl Follower {
    fn request(&mut self) -> Option<&mut StopRequest> {
        let path = self.paths.get(self.index)?;
        (!path.nodes.is_empty()).then_some(&mut self.stop)
    }
}

fn close(a: [f32; 3], b: [f32; 3]) -> bool {
    a.into_iter().zip(b).all(|(a, b)| (a - b).abs() <= EPSILON)
}

/// Correct only a non-coincident endpoint. A zero length at the old
/// endpoint may still be the start of the final segment to the true goal.
fn align_end(
    path: &mut RoutingPath,
    end: RouteEnd,
    ground: impl FnOnce([f32; 2]) -> Result<f32, Unsupported>,
) -> Result<(), Unsupported> {
    let mut target = end.position;
    let rotation = end
        .forward
        .and_then(|[x, y, z]| segments::orientation([x, y, z, 0.0]))
        .unwrap_or([0.0; 4]);
    let endpoint = path.end_point().ok_or(Unsupported)?;
    let last = path.nodes.last().ok_or(Unsupported)?;
    let [x, y, z, _] = last.point;
    if close(endpoint, target) || close([x, y, z], target) {
        path.rotation = rotation;
        return Ok(());
    }
    let surface = path.hash == 0xE99B_65D5;
    if surface {
        target[1] = ground([target[0], target[2]])?;
    }
    path.rotation = rotation;
    let mut length = 0.0;
    let count = path.nodes.len();
    for i in 0..count {
        let last = i + 1 == count;
        let destination = if last {
            [target[0], target[1], target[2], target[0]]
        } else {
            path.nodes[i + 1].point
        };
        let node = &mut path.nodes[i];
        let delta = std::array::from_fn(|j| destination[j] - node.point[j]);
        let [x, y, z, _] = delta;
        let distance = (z * z + y * y + x * x).sqrt();
        let (direction, normalized_length) = segments::normalize(delta);
        node.start_distance = length;
        node.length = if last && !surface {
            normalized_length
        } else {
            distance
        };
        node.direction = if (!last || surface) && distance <= f32::EPSILON {
            [0.0; 4]
        } else {
            direction
        };
        length += node.length;
    }
    path.length = length;
    Ok(())
}

fn ground_height(reader: &Reader, [x, z]: [f32; 2]) -> Result<f32, Unsupported> {
    use crate::route_search::world::SavedSearchWorld;
    let package = crate::save_resource_scope::active_package()
        .ok()
        .flatten()
        .ok_or(Unsupported)?;
    let ground = |x, z| super::ground_height(reader, &package, x, z);
    let world = SavedSearchWorld::from_routing(
        reader,
        &package,
        &reader.routes.cache,
        &ground,
        Default::default(),
        Default::default(),
        None,
    )
    .ok_or(Unsupported)?;
    world.floor_height_at(x, z, 0, false)
}

fn start(
    reader: &mut Reader,
    handle: u32,
    spec: [u8; 16],
    flags: u32,
) -> Result<bool, Unsupported> {
    let Some(SavedPayload::Route(route)) = reader
        .object_handles
        .get(&handle)
        .and_then(|&slot| reader.payloads.get(slot)?.as_ref())
    else {
        return Ok(false);
    };
    let mut route = route.try_borrow_mut().map_err(|_| Unsupported)?;
    let guid = route.follower();
    let (plan, options) = route.prepare_start(spec);
    let Some(object) = reader
        .world
        .handle_for_guid(guid)
        .and_then(|h| reader.world.get(h))
    else {
        return Ok(false);
    };
    let Some(end) = plan.end else {
        return Ok(false);
    };
    let index = plan.following.unwrap_or(0);
    if !object.spatial.steering
        || !plan
            .subpaths
            .get(index)
            .is_some_and(|p| !p.nodes.is_empty())
        || !plan.subpaths.last().is_some_and(|p| !p.nodes.is_empty())
    {
        return Ok(false);
    }
    let kind = object.spatial.steering_kind;
    // A placed camera requires a visibility query only for a Sim. Vehicle
    // bodies are selected solely by the kind stored on Steering.
    let animated = if kind == 1 && reader.applied_camera.is_some() {
        return Err(Unsupported);
    } else {
        false
    };
    let body = Body::select(kind, animated);
    let previous = reader.routes.followers.get(&guid);
    let mut animation = previous.map(|f| f.animation.clone()).unwrap_or_default();
    // Apply the argument once to the prior body, then to the new one with
    // its own path options and start flags.
    route_animation::apply(
        reader,
        guid,
        &mut animation,
        spec,
        previous.map_or(0, |f| f.flags),
        previous.map_or(true, |f| f.body == Body::Simple),
        previous.map(|f| f.options),
    )?;
    route_animation::apply(
        reader,
        guid,
        &mut animation,
        spec,
        flags,
        body == Body::Simple,
        Some(options),
    )?;
    let terminal = Arc::make_mut(&mut plan.subpaths)
        .last_mut()
        .ok_or(Unsupported)?;
    align_end(terminal, end, |at| ground_height(reader, at))?;
    plan.following = Some(index);
    plan.active = true;
    let follower = Follower {
        paths: Arc::clone(&plan.subpaths),
        index,
        body,
        animation,
        flags,
        options,
        stop: StopRequest::default(),
    };
    drop(route);
    route_animation::set_body(reader, guid, body == Body::Simple);
    reader.routes.followers.insert(guid, follower);
    Ok(true)
}

pub(crate) fn start_route(handle: u32, spec: [u8; 16], flags: u32) -> bool {
    let Ok(mut readers) = READERS.lock() else {
        return false;
    };
    let Some(reader) = readers.active.as_mut() else {
        return false;
    };
    match start(reader, handle, spec, flags) {
        Ok(started) => started,
        Err(Unsupported) => {
            super::super::record_unimplemented_in(reader, BEGIN);
            false
        }
    }
}

fn stop(reader: &mut Reader, handle: u32, mode: i32) -> bool {
    let Some(SavedPayload::Route(route)) = reader
        .object_handles
        .get(&handle)
        .and_then(|&slot| reader.payloads.get_mut(slot)?.as_mut())
    else {
        return false;
    };
    let route = route.get_mut();
    let guid = route.follower();
    let steering = reader
        .world
        .handle_for_guid(guid)
        .and_then(|h| reader.world.get(h))
        .is_some_and(|object| object.spatial.steering);
    let request = if steering {
        reader
            .routes
            .followers
            .get_mut(&guid)
            .and_then(Follower::request)
    } else {
        None
    };
    if request.is_some() {
        return route.stop_following(request, mode);
    }
    reader.routes.followers.remove(&guid);
    route.stop_following(None, mode)
}

pub(crate) fn stop_route(handle: u32, mode: i32) -> bool {
    let Ok(mut readers) = READERS.lock() else {
        return false;
    };
    readers
        .active
        .as_mut()
        .is_some_and(|reader| stop(reader, handle, mode))
}
