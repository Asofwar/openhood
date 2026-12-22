//! Start a follower with optional companions on a completed route, or queue a stop on its
//! Steering component. The component owns the path it is currently using.

use oh_world::native_objects::vehicle::{RouteGroup, RouteMember, VehicleRouteUpdate};
use std::{io::Write, sync::Arc};

use super::super::{route_animation, Reader, SavedPayload, READERS};
use crate::{
    route_plan::{RouteEnd, StopRequest, Unsupported},
    route_search::planner::path::{segments, RoutingPath},
};

const BEGIN: &str = "Route_BeginFollowingRouteAnimationSpec";
const EPSILON: f32 = 1.0 / 65536.0;

mod advance;
mod companions;
// One export for the managed bridge.
#[allow(unsafe_code)]
mod hourly;
pub(crate) mod lists;
mod motion;
pub(crate) use motion::obstacles::{find_route_obstacles, native_route_obstacles};
mod placement;
pub(in crate::saved_native_reader) mod stairs;
#[cfg(all(test, native_stubs))]
pub(crate) mod walk;

pub(in crate::saved_native_reader) use advance::TravelClock;
pub(crate) use advance::{advance_routes, routing_motion, set_travel_interval};
#[cfg(all(test, native_stubs))]
pub(in crate::saved_native_reader) use hourly::oh_sim_hour_v1;

#[cfg(test)]
pub(super) mod tests;

#[cfg(test)]
pub(in crate::saved_native_reader) use advance::tests::check_mounted_motion;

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
    slot: usize,
    run: u64,
    motion: motion::Motion,
    segments: advance::Segments,
    paths: Arc<[RoutingPath]>,
    index: usize,
    body: Body,
    animation: route_animation::Animation,
    flags: u32,
    options: u64,
    stop: StopRequest,
}

impl Follower {
    #[cfg(test)]
    pub(super) fn without_paths() -> Self {
        Self {
            slot: 0,
            run: 1,
            motion: motion::Motion::synthetic(3),
            segments: advance::Segments::new(false, None),
            paths: Arc::new([]),
            index: 0,
            body: Body::Simple,
            animation: route_animation::Timeline::test_animation(3),
            flags: 3,
            options: 0,
            stop: StopRequest::default(),
        }
    }

    pub(super) fn stop_distance(&self) -> Option<f32> {
        match self.body {
            Body::Animated => self.animation.stop_distance(),
            _ => None,
        }
    }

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

/// Build the controller of a new run without touching the reader.
fn build(
    reader: &Reader,
    guid: u64,
    spec: [u8; 16],
    flags: u32,
    body: Body,
    options: u64,
    group: &RouteGroup,
) -> Result<(route_animation::Animation, motion::Motion), Unsupported> {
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
    animation.attach(reader, guid, group, options)?;
    let mut motion = motion::Motion::new(body, &animation, options)?;
    motion.setup(reader, guid)?;
    Ok((animation, motion))
}

#[cfg(test)]
fn start(
    reader: &mut Reader,
    handle: u32,
    spec: [u8; 16],
    flags: u32,
) -> Result<bool, Unsupported> {
    launch(reader, handle, spec, flags).map(|started| started.is_ok())
}

/// Start a follower, or name the precondition that refused the route.
fn launch(
    reader: &mut Reader,
    handle: u32,
    spec: [u8; 16],
    flags: u32,
) -> Result<Result<(), &'static str>, Unsupported> {
    let Some(&slot) = reader.object_handles.get(&handle) else {
        return Ok(Err("handle"));
    };
    let Some(SavedPayload::Route(route)) = reader.payloads.get(slot).and_then(Option::as_ref)
    else {
        return Ok(Err("payload"));
    };
    let mut route = route.try_borrow_mut().map_err(|_| Unsupported)?;
    let guid = route.follower();
    let group = route.group.clone();
    let (plan, options) = route.prepare_start(spec);
    let Some(object) = reader
        .world
        .handle_for_guid(guid)
        .and_then(|h| reader.world.get(h))
    else {
        return Ok(Err("follower"));
    };
    let Some(end) = plan.end else {
        return Ok(Err("end"));
    };
    let Some(index) = plan.current_index() else {
        return Ok(Err("index"));
    };
    if !object.spatial.steering {
        return Ok(Err("steering"));
    }
    if !plan
        .subpaths
        .get(index)
        .is_some_and(|p| !p.nodes.is_empty())
    {
        return Ok(Err("path"));
    }
    if !plan.subpaths.last().is_some_and(|p| !p.nodes.is_empty()) {
        return Ok(Err("last_path"));
    }
    let kind = object.spatial.steering_kind;
    let mut fallback: Option<&'static str> = None;
    // Only Sim bodies switch with visibility. Vehicles do not depend on the camera.
    let animated = kind == 1
        && (reader
            .components
            .get(&guid)
            .is_some_and(|c| c.forced_animation())
            || super::super::camera::steering_visible(reader, guid).unwrap_or_else(|_| {
                advance::fallback(reader, guid, "begin-camera", "fallback=Simple");
                fallback = Some("begin-camera");
                false
            }));
    let mut body = Body::select(kind, animated);
    if reader.routes.trace.is_some() {
        let [style, age, gender, species] = route_animation::decode_spec(spec);
        let path = &plan.subpaths[index];
        let _ = writeln!(
            std::io::stderr(),
            "ROUTE_BODY slot={slot} follower={guid:016X} kind={kind} body={body:?} visible={animated} flags={flags:08X} options={options:016X} style={style:08X} age={age:08X} gender={gender:08X} species={species:08X} index={index} length={} nodes={} rotation={:?}",
            path.length, path.nodes.len(), path.rotation
        );
    }
    if body == Body::Paddleboat {
        // This controller follows a separate predicted trajectory.
        return Err(Unsupported);
    }
    let built = match build(reader, guid, spec, flags, body, options, &group) {
        Err(Unsupported) if body == Body::Animated => {
            advance::fallback(reader, guid, "begin-animated", "fallback=Simple");
            fallback = Some("begin-animated");
            body = Body::Simple;
            build(reader, guid, spec, flags, body, options, &group)
        }
        built => built,
    };
    if let Some(stage) = fallback.filter(|_| advance::fail_traced(reader)) {
        let _ = writeln!(
            std::io::stderr(),
            "ROUTE_FALLBACK follower={guid:016X} stage={stage} retry={}",
            if built.is_ok() { "ok" } else { "failed" }
        );
    }
    let (animation, mut motion) = built?;
    let progress = plan.progress.get(index).copied().unwrap_or_default();
    motion.resume_at(progress.distance);
    motion.cursor = progress.cursor;
    let terminal = Arc::make_mut(&mut plan.subpaths)
        .last_mut()
        .ok_or(Unsupported)?;
    align_end(terminal, end, |at| ground_height(reader, at))?;
    plan.following = Some(index);
    plan.active = true;
    reader.routes.run_id = reader.routes.run_id.wrapping_add(1);
    let follower = Follower {
        run: reader.routes.run_id,
        slot,
        motion,
        segments: advance::Segments::new(progress.announced, progress.completed_segment),
        paths: Arc::clone(&plan.subpaths),
        index,
        body,
        animation,
        flags,
        options,
        stop: StopRequest::default(),
    };
    drop(route);
    super::avoidance::animation(reader, guid, &follower.animation);
    route_animation::set_body(reader, guid, body == Body::Simple);
    detach(reader, guid);
    companions::publish(reader, guid, group, body == Body::Animated);
    reader.routes.followers.insert(guid, follower);
    Ok(Ok(()))
}

/// The standalone update targets the route's current owner and leaves the
/// path, pending stops, travelled distance and notification state untouched.
fn update_spec(reader: &mut Reader, handle: u32, spec: [u8; 16]) -> Result<(), Unsupported> {
    update_members(reader, handle, spec, Vec::new())
}

fn update_members(
    reader: &mut Reader,
    handle: u32,
    spec: [u8; 16],
    members: Vec<RouteMember>,
) -> Result<(), Unsupported> {
    let Some(&slot) = reader.object_handles.get(&handle) else {
        return Ok(());
    };
    let Some(SavedPayload::Route(route)) = reader.payloads.get_mut(slot).and_then(Option::as_mut)
    else {
        return Ok(());
    };
    let route = route.get_mut();
    route.set_animation_spec(spec);
    route.group.members = members;
    let group = route.group.clone();
    let guid = route.follower();
    if reader.world.vehicle_route_settings(guid).is_none() {
        return Ok(());
    }
    let actor = reader.routes.followers.get(&guid);
    let mut animation = actor.map(|a| a.animation.clone()).unwrap_or_default();
    route_animation::apply(
        reader,
        guid,
        &mut animation,
        spec,
        actor.map_or(0, |a| a.flags),
        actor.map_or(true, |a| {
            a.body == Body::Simple && !a.motion.has_retained_body()
        }),
        actor.map(|a| a.options),
    )?;
    let animated = actor.is_some_and(|a| a.body == Body::Animated || a.motion.has_retained_body());
    animation.attach(reader, guid, &group, actor.map_or(0, |a| a.options))?;
    if let Some(actor) = reader.routes.followers.get_mut(&guid) {
        actor.motion.update_animation(&animation)?;
        for old in &actor.animation.members {
            if !animation.members.iter().any(|m| m.guid == old.guid) {
                if let Some(tracks) = reader
                    .components
                    .get_mut(&old.guid)
                    .and_then(|c| c.animation_mut())
                {
                    tracks.release_route(actor.run);
                }
            }
        }
        actor.animation = animation.clone();
    }
    companions::publish(reader, guid, group, animated);
    super::avoidance::animation(reader, guid, &animation);
    Ok(())
}

pub(crate) fn update_route_spec(handle: u32, spec: [u8; 16]) {
    let Ok(mut readers) = READERS.lock() else {
        return;
    };
    let Some(reader) = readers.active.as_mut() else {
        return;
    };
    if update_spec(reader, handle, spec).is_err() {
        super::super::record_unimplemented_in(reader, "Route_UpdateRouteAnimationSpec");
    }
}

pub(crate) fn update_route_group(handle: u32, spec: [u8; 16], members: Option<Vec<RouteMember>>) {
    let Ok(mut readers) = READERS.lock() else {
        return;
    };
    let Some(reader) = readers.active.as_mut() else {
        return;
    };
    if members
        .ok_or(Unsupported)
        .and_then(|members| update_members(reader, handle, spec, members))
        .is_err()
    {
        super::super::record_unimplemented_in(reader, "Route_UpdateRouteAnimationSpecMult");
    }
}

pub(crate) fn start_route(handle: u32, spec: [u8; 16], flags: u32) -> bool {
    begin(handle, spec, flags, None)
}

pub(crate) fn start_route_group(
    handle: u32,
    spec: [u8; 16],
    members: Option<Vec<RouteMember>>,
    route_members: bool,
    flags: u32,
) -> bool {
    let Some(members) = members else {
        super::super::record_unimplemented("Route_BeginFollowingRouteAnimationSpecMult");
        return false;
    };
    begin(
        handle,
        spec,
        flags,
        Some(RouteGroup {
            members,
            route_members,
        }),
    )
}

fn begin(handle: u32, spec: [u8; 16], flags: u32, group: Option<RouteGroup>) -> bool {
    let Ok(mut readers) = READERS.lock() else {
        return false;
    };
    let Some(reader) = readers.active.as_mut() else {
        return false;
    };
    let name = if group.is_some() {
        "Route_BeginFollowingRouteAnimationSpecMult"
    } else {
        BEGIN
    };
    if let Some(group) = group.filter(|g| !g.members.is_empty()) {
        if let Some(SavedPayload::Route(route)) = reader
            .object_handles
            .get(&handle)
            .and_then(|slot| reader.payloads.get_mut(*slot))
            .and_then(Option::as_mut)
        {
            route.get_mut().group = group;
        }
    }
    let result = launch(reader, handle, spec, flags);
    if reader.routes.trace.is_some() {
        trace_begin(reader, handle, &result);
    }
    match result {
        Ok(started) => started.is_ok(),
        Err(Unsupported) => {
            super::super::record_unimplemented_in(reader, name);
            false
        }
    }
}

/// `ROUTE_BEGIN` names the follower, its Steering type, the movement type of
/// the selected subpath and, for a refused start, the failed precondition.
fn trace_begin(reader: &Reader, handle: u32, result: &Result<Result<(), &str>, Unsupported>) {
    let slot = reader.object_handles.get(&handle).copied();
    let route = slot
        .and_then(|slot| reader.payloads.get(slot)?.as_ref())
        .and_then(|payload| match payload {
            SavedPayload::Route(route) => route.try_borrow().ok(),
            _ => None,
        });
    let (follower, path, meta) = route.map_or((0, 0, 0), |route| {
        let plan = route.plan_state();
        let path = plan
            .current_index()
            .and_then(|i| plan.subpaths.get(i))
            .map_or(0, |p| p.hash);
        (route.follower(), path, route.meta_type())
    });
    let steering = reader
        .world
        .handle_for_guid(follower)
        .and_then(|h| reader.world.get(h))
        .map(|object| (object.spatial.steering, object.spatial.steering_kind));
    let steering = match steering {
        Some((true, kind)) => kind.to_string(),
        Some((false, _)) => "none".to_owned(),
        None => "missing".to_owned(),
    };
    let refused = match result {
        Ok(Err(reason)) => format!(" refused={reason}"),
        _ => String::new(),
    };
    let _ = writeln!(
        std::io::stderr(),
        "ROUTE_BEGIN handle={handle:08X} slot={} started={} unsupported={} followers={} follower={follower:016X} steering={steering} path={path:08X} meta={meta}{refused}",
        slot.map_or_else(|| "unknown".to_owned(), |s| s.to_string()),
        matches!(result, Ok(Ok(()))),
        result.is_err(),
        reader.routes.followers.len()
    );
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
    let stopped = route.stop_following(None, mode);
    detach(reader, guid);
    stopped
}

/// Drop this run's controller, path and avoidance state without sending an event.
fn detach(reader: &mut Reader, guid: u64) {
    stairs::detach(reader, guid);
    let Some(previous) = reader.routes.followers.remove(&guid) else {
        return;
    };
    for id in std::iter::once(guid).chain(previous.animation.members.iter().map(|m| m.guid)) {
        if let Some(tracks) = reader
            .components
            .get_mut(&id)
            .and_then(|c| c.animation_mut())
        {
            tracks.release_route(previous.run);
        }
    }
}

/// A destroyed script route stops driving its followers at once, without an
/// event, because its slot may be reused by the next created route.
pub(in crate::saved_native_reader) fn release_slot(reader: &mut Reader, slot: usize) {
    let owners: Vec<u64> = reader
        .routes
        .followers
        .iter()
        .filter(|(_, actor)| actor.slot == slot)
        .map(|(&guid, _)| guid)
        .collect();
    for guid in owners {
        detach(reader, guid);
    }
}

/// Resetting Steering leaves the Route payload and travelling clock intact.
pub(crate) fn reset_steering(guid: u64) {
    if guid == 0 {
        return;
    }
    let Ok(mut readers) = READERS.lock() else {
        return;
    };
    let Some(reader) = readers.active.as_mut() else {
        return;
    };
    if reader
        .world
        .handle_for_guid(guid)
        .and_then(|h| reader.world.get(h))
        .is_some_and(|object| object.spatial.steering)
    {
        detach(reader, guid);
    }
}

pub(super) fn update_path<T>(
    reader: &mut Reader,
    handle: u32,
    query: impl FnOnce(&mut crate::saved_routes::SavedRoute) -> T,
) -> Option<T> {
    let &slot = reader.object_handles.get(&handle)?;
    let SavedPayload::Route(route) = reader.payloads.get_mut(slot)?.as_mut()? else {
        return None;
    };
    let route = route.get_mut();
    // Queries share the controller's preferred edge at a turn. A controller
    // holding a previous plan must retain its own list and cursor.
    let current = route.plan_state();
    let before = (!current.shared_paths.is_empty()).then(|| Arc::clone(&current.subpaths));
    let active = reader
        .routes
        .followers
        .get_mut(&route.follower())
        .filter(|actor| actor.slot == slot && Arc::ptr_eq(&actor.paths, &current.subpaths));
    let result = query(route);
    if let Some(actor) = active {
        let plan = route.plan_state();
        actor.paths = Arc::clone(&plan.subpaths);
        actor.motion.cursor = plan
            .progress
            .get(actor.index)
            .copied()
            .unwrap_or_default()
            .cursor;
    }
    if let Some(previous) = before.filter(|old| !Arc::ptr_eq(old, &route.plan_state().subpaths)) {
        let changed = route.plan_state().clone();
        lists::share_edits(reader, &changed, &previous);
    }
    Some(result)
}

fn segment_before(
    reader: &mut Reader,
    handle: u32,
    begin: Option<u32>,
    distance: f32,
    create: bool,
) -> u32 {
    update_path(reader, handle, |route| {
        route.segment_before(begin, distance, create)
    })
    .unwrap_or(0)
}

fn edit_paths(handle: u32, action: impl FnOnce(&mut crate::saved_routes::SavedRoute)) {
    let Ok(mut readers) = READERS.lock() else {
        return;
    };
    if let Some(reader) = readers.active.as_mut() {
        update_path(reader, handle, action);
    }
}

pub(crate) fn edit_route_segment(handle: u32, edit: crate::saved_routes::paths::Edit) -> u32 {
    let Ok(mut readers) = READERS.lock() else {
        return 0;
    };
    let Some(reader) = readers.active.as_mut() else {
        return 0;
    };
    update_path(reader, handle, |route| route.edit_segment(edit)).unwrap_or(0)
}

pub(crate) fn set_path_data(handle: u32, hash: u32, owner: [u32; 2], point: [f32; 3]) {
    edit_paths(handle, |route| route.set_path_data(hash, owner, point));
}

pub(crate) fn set_path_end_orientation(handle: u32, index: u32, matrix: [u8; 64]) {
    edit_paths(handle, |route| {
        route.set_path_end_orientation(index, super::super::motion::matrix(matrix).rotation)
    });
}

pub(crate) fn create_segment_before_route_end(handle: u32, distance: f32) {
    edit_paths(handle, |route| {
        route.create_segment_before_route_end(distance)
    });
}

pub(crate) fn route_sample(
    handle: u32,
    distance: f32,
    whole: bool,
) -> Option<crate::route_search::planner::path::advance::Pose> {
    let mut readers = READERS.lock().ok()?;
    let reader = readers.active.as_mut()?;
    match update_path(reader, handle, |route| route.sample_at(distance, whole))? {
        Ok(sample) => sample,
        Err(Unsupported) => {
            let name = if whole {
                "Route_GetPointAtDistanceOnRoute"
            } else {
                "Route_GetPointAtDistanceOnPathway"
            };
            super::super::record_unimplemented_in(reader, name);
            None
        }
    }
}

pub(crate) fn route_segment_before(
    handle: u32,
    begin: Option<u32>,
    distance: f32,
    create: bool,
) -> u32 {
    let Ok(mut readers) = READERS.lock() else {
        return 0;
    };
    readers.active.as_mut().map_or(0, |reader| {
        segment_before(reader, handle, begin, distance, create)
    })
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
