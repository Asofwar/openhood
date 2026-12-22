//! Path list operations under a single reader guard. Handles may be aliases.
use super::{
    advance, detach, motion::Motion, route_animation, Follower, Reader, SavedPayload, StopRequest,
    Unsupported, READERS,
};
use crate::{
    route_plan::PlanState,
    route_search::planner::path::RoutingPath,
    saved_native_reader::record_unimplemented_in,
    saved_routes::{lists::Incoming, SavedRoute},
};
use std::sync::Arc;

fn at(reader: &mut Reader, slot: usize) -> Option<&mut SavedRoute> {
    match reader.payloads.get_mut(slot)?.as_mut()? {
        SavedPayload::Route(route) => Some(route.get_mut()),
        _ => None,
    }
}

/// Only a route with shared paths pays for visiting other live owners.
pub(super) fn share_edits(reader: &mut Reader, changed: &PlanState, old: &[RoutingPath]) {
    for (slot, payload) in reader.payloads.iter_mut().enumerate() {
        let Some(SavedPayload::Route(route)) = payload else {
            continue;
        };
        let route = route.get_mut();
        if route.plan_state().shared_paths.is_empty() {
            continue;
        }
        let paths = Arc::clone(&route.plan_state().subpaths);
        if !route.apply_shared_edits(changed, old) {
            continue;
        }
        if let Some(actor) = reader
            .routes
            .followers
            .get_mut(&route.follower())
            .filter(|a| a.slot == slot && Arc::ptr_eq(&a.paths, &paths))
        {
            actor.paths = Arc::clone(&route.plan_state().subpaths);
        }
    }
}

fn splice(
    reader: &mut Reader,
    slot: usize,
    index: usize,
    source: Incoming,
) -> Result<(), Unsupported> {
    let Some(route) = at(reader, slot) else {
        return Ok(());
    };
    let guid = route.follower();
    let previous = Arc::clone(&route.plan_state().subpaths);
    let position = reader.world.transform_pose(guid).map(|p| p.position);
    let route = at(reader, slot).ok_or(Unsupported)?;
    route.insert_paths(index, source, position)?;
    let paths = Arc::clone(&route.plan_state().subpaths);
    if let Some(actor) = reader
        .routes
        .followers
        .get_mut(&guid)
        .filter(|a| a.slot == slot && Arc::ptr_eq(&a.paths, &previous))
    {
        if actor.index >= index {
            actor.index += paths.len() - previous.len();
        }
        actor.paths = paths;
    }
    Ok(())
}

pub(crate) fn replace(handle: u32, group: u32, other: u32) {
    let Ok(mut readers) = READERS.lock() else {
        return;
    };
    let Some(reader) = readers.active.as_mut() else {
        return;
    };
    let Some(&slot) = reader.object_handles.get(&handle) else {
        return;
    };
    let Some(route) = at(reader, slot) else {
        return;
    };
    let plan = route.plan_state();
    let Some(index) = plan.current_index() else {
        return;
    };
    let path = plan.subpaths[index].clone();
    let old_end = path.end_point().unwrap_or_default();
    let Some((mut path, goal)) =
        super::update_path(reader, other, |src| src.replacement(group, path)).flatten()
    else {
        return;
    };
    if !path.nodes.is_empty() {
        let rotation = path.rotation;
        let previous = crate::route_plan::RouteEnd {
            position: old_end,
            forward: None,
        };
        if super::align_end(&mut path, previous, |at| super::ground_height(reader, at)).is_err() {
            record_unimplemented_in(reader, "Route_Replace");
            return;
        }
        path.rotation = rotation;
        if let Some(goal) = goal {
            if super::align_end(&mut path, goal, |at| super::ground_height(reader, at)).is_err() {
                record_unimplemented_in(reader, "Route_Replace");
                return;
            }
            if goal.forward.is_none() {
                path.rotation = rotation;
            }
        }
    }
    super::update_path(reader, handle, |dst| dst.install_current(path));
}

pub(crate) fn append(handle: u32, other: u32, preserve: bool) -> bool {
    let Ok(mut readers) = READERS.lock() else {
        return false;
    };
    let Some(reader) = readers.active.as_mut() else {
        return false;
    };
    let Some(&slot) = reader.object_handles.get(&handle) else {
        return false;
    };
    let Some(route) = at(reader, slot) else {
        return false;
    };
    let guid = route.follower();
    let plan = route.plan_state();
    let Some(index) = plan.current_index() else {
        return false;
    };
    let join = plan.subpaths[index].end_point();
    let Some(source) = super::update_path(reader, other, |r| r.continuation(join)).flatten() else {
        return false;
    };
    let position = reader.world.transform_pose(guid).map(|p| p.position);
    super::update_path(reader, handle, |r| {
        r.append_path(&source, preserve, position)
    })
    .unwrap_or_default()
}

fn refine_connections(reader: &Reader, guid: u64, plan: &mut PlanState) -> Result<(), Unsupported> {
    use crate::route_search::{
        planner::{job::PlanParams, postprocess::smooth_connections},
        world::SavedSearchWorld,
    };
    let package = crate::save_resource_scope::active_package()
        .ok()
        .flatten()
        .ok_or(Unsupported)?;
    let ground = |x, z| super::super::ground_height(reader, &package, x, z);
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
    let params = PlanParams {
        path_type: plan.path_type,
        follower: guid,
        pedestrian: true,
        ..PlanParams::default()
    };
    smooth_connections(&world, Arc::make_mut(&mut plan.subpaths), &params)
}

pub(crate) fn smooth(handle: u32) {
    let Ok(mut readers) = READERS.lock() else {
        return;
    };
    let Some(reader) = readers.active.as_mut() else {
        return;
    };
    let Some(&slot) = reader.object_handles.get(&handle) else {
        return;
    };
    let Some(route) = at(reader, slot) else {
        return;
    };
    if route.plan_state().subpaths.is_empty() {
        return;
    }
    let guid = route.follower();
    let previous = Arc::clone(&route.plan_state().subpaths);
    let (mut plan, indices) = route.join_connections();
    if refine_connections(reader, guid, &mut plan).is_err() {
        record_unimplemented_in(reader, "Route_SmoothenSubPathConnections");
        return;
    }
    let paths = Arc::clone(&plan.subpaths);
    let Some(route) = at(reader, slot) else {
        return;
    };
    // Report surviving legs against the old positions. Owners of a
    // detached second leg retain their own unmodified geometry.
    let shared = if plan.shared_paths.is_empty() {
        None
    } else {
        let mut changed = route.plan_state().clone();
        let edits = Arc::make_mut(&mut changed.subpaths);
        for (i, &target) in indices.iter().enumerate() {
            if i == 0 || indices[i - 1] != target {
                edits[i].clone_from(&paths[target]);
            }
        }
        Some(changed)
    };
    route.install_connections(plan);
    if let Some(actor) = reader
        .routes
        .followers
        .get_mut(&guid)
        .filter(|a| a.slot == slot && Arc::ptr_eq(&a.paths, &previous))
    {
        if let Some(&index) = indices.get(actor.index) {
            actor.index = index;
            actor.paths = paths;
        }
    }
    if let Some(changed) = shared {
        share_edits(reader, &changed, &previous);
    }
}

pub(crate) fn subdivide(handle: u32) {
    let Ok(mut readers) = READERS.lock() else {
        return;
    };
    let Some(reader) = readers.active.as_mut() else {
        return;
    };
    let Some(&slot) = reader.object_handles.get(&handle) else {
        return;
    };
    let Some(route) = at(reader, slot) else {
        return;
    };
    let guid = route.follower();
    let previous = Arc::clone(&route.plan_state().subpaths);
    let Some(split) = route.subdivide_crossings() else {
        return;
    };
    let paths = Arc::clone(&route.plan_state().subpaths);
    if let Some(actor) = reader
        .routes
        .followers
        .get_mut(&guid)
        .filter(|a| a.slot == slot && Arc::ptr_eq(&a.paths, &previous))
    {
        if let Some(&tail) = split.indices.get(actor.index) {
            actor.index = tail;
            actor.paths = paths;
        }
    }
    if !split.tails.shared_paths.is_empty() {
        share_edits(reader, &split.tails, &previous);
    }
}

pub(crate) fn insert(handle: u32, index: u32, other: u32) {
    let Ok(mut readers) = READERS.lock() else {
        return;
    };
    let Some(reader) = readers.active.as_mut() else {
        return;
    };
    let (Some(&slot), Some(&src)) = (
        reader.object_handles.get(&handle),
        reader.object_handles.get(&other),
    ) else {
        return;
    };
    if at(reader, slot).is_none() {
        return;
    }
    let Some(source) = at(reader, src).map(SavedRoute::incoming) else {
        return;
    };
    if splice(reader, slot, index as usize, source).is_err() {
        record_unimplemented_in(reader, "Route_InsertRouteSubPathsAtIndex");
    }
}

pub(crate) fn custom(
    handle: u32,
    index: u32,
    points: Option<Vec<f32>>,
    cyclic: bool,
    update: bool,
    hash: u32,
) -> bool {
    let Some(source) = points
        .as_deref()
        .and_then(|v| Incoming::custom(v, hash, cyclic, update))
    else {
        return false;
    };
    let Ok(mut readers) = READERS.lock() else {
        return false;
    };
    let Some(reader) = readers.active.as_mut() else {
        return false;
    };
    let Some(&slot) = reader.object_handles.get(&handle) else {
        return false;
    };
    if at(reader, slot).is_none() {
        return false;
    }
    if splice(reader, slot, index as usize, source).is_err() {
        record_unimplemented_in(reader, "Route_InsertCustomPathAtIndex");
        return false;
    }
    true
}

pub(crate) fn portal(handle: u32, index: u32, id: u64) -> bool {
    let Ok(mut readers) = READERS.lock() else {
        return false;
    };
    let Some(reader) = readers.active.as_mut() else {
        return false;
    };
    let Some(&slot) = reader.object_handles.get(&handle) else {
        return false;
    };
    let Some(route) = at(reader, slot) else {
        return false;
    };
    let guid = route.follower();
    // The index names the predecessor. Storage appends the portal record
    // even when the previous path is in the middle of the list.
    let paths = &route.plan_state().subpaths;
    let count = paths.len();
    let anchor = index
        .checked_sub(1)
        .and_then(|i| paths.get(i as usize))
        .map(|p| (p.end_point().unwrap_or_default(), p.rotation));
    let (position, rotation) = match anchor {
        Some(pose) => pose,
        None => {
            let Ok(pose) = advance::transform(reader, guid) else {
                return false;
            };
            (pose.position, pose.rotation)
        }
    };
    if splice(
        reader,
        slot,
        count,
        Incoming::portal(id, position, rotation),
    )
    .is_err()
    {
        record_unimplemented_in(reader, "Route_InsertPortalSubPathAtIndex");
        return false;
    }
    true
}

fn reassign(reader: &mut Reader, slot: usize, guid: u64) -> Result<bool, Unsupported> {
    let Some(previous) = reader.routes.followers.get(&guid) else {
        return Ok(false);
    };
    let (body, flags, options) = (previous.body, previous.flags, previous.options);
    let animation = previous.animation.clone();
    if reader.world.vehicle_route_settings(guid).is_none() {
        return Ok(false);
    }
    let Some(position) = reader.world.transform_pose(guid).map(|p| p.position) else {
        return Ok(false);
    };
    let route = at(reader, slot).ok_or(Unsupported)?;
    let Some((index, progress)) = route.reattach(position)? else {
        return Ok(false);
    };
    let paths = Arc::clone(&route.plan_state().subpaths);
    let mut motion = Motion::new(body, &animation, options)?;
    motion.setup(reader, guid)?;
    motion.resume_at(progress.distance);
    motion.cursor = progress.cursor;
    detach(reader, guid);
    reader.routes.run_id = reader.routes.run_id.wrapping_add(1);
    reader.routes.followers.insert(
        guid,
        Follower {
            slot,
            run: reader.routes.run_id,
            motion,
            paths,
            body,
            animation,
            index,
            flags,
            options,
            stop: StopRequest::default(),
            segments: advance::Segments::new(false, None),
        },
    );
    route_animation::set_body(reader, guid, body == super::Body::Simple);
    Ok(true)
}

fn substitute_lists(reader: &mut Reader, slot: usize, src: usize) -> Result<bool, Unsupported> {
    let Some(target) = at(reader, slot) else {
        return Ok(false);
    };
    if slot == src {
        return Ok(true);
    }
    if !target.can_substitute() {
        return Ok(false);
    }
    let guid = target.follower();
    let active = target.is_active();
    let key = target.goal_ordinal().unwrap_or(slot);
    let Some(source) = at(reader, src) else {
        return Ok(false);
    };
    let plan = source.plan_state().clone();
    let location_key = source.goal_ordinal();
    let goal = source.script_goal().cloned();
    let target = at(reader, slot).ok_or(Unsupported)?;
    target.replace_paths(&plan);
    if let Some(goal) = goal {
        let shared = target.goal_for_edit(slot);
        let multiple = Arc::strong_count(shared) > 1;
        *shared = Arc::new(goal);
        if multiple {
            let copy = Arc::clone(shared);
            for payload in reader.payloads.iter_mut().flatten() {
                if let SavedPayload::Route(owner) = payload {
                    if owner.get_mut().goal_ordinal() == Some(key) {
                        owner.get_mut().share_goal(&copy);
                    }
                }
            }
        }
        let locations = reader.routes.goal_locations.get_mut();
        let previous = location_key.and_then(|i| locations.get(&i).cloned());
        if let Some(location) = previous {
            locations.insert(key, location);
        } else {
            locations.remove(&key);
        }
    }
    if !active {
        return Ok(true);
    }
    let result = reassign(reader, slot, guid);
    if !matches!(result, Ok(true)) {
        at(reader, slot).ok_or(Unsupported)?.deactivate();
        if reader
            .routes
            .followers
            .get(&guid)
            .is_some_and(|a| a.slot == slot)
        {
            detach(reader, guid);
        }
    }
    result
}

pub(crate) fn substitute(handle: u32, other: u32) -> bool {
    let Ok(mut readers) = READERS.lock() else {
        return false;
    };
    let Some(reader) = readers.active.as_mut() else {
        return false;
    };
    let (Some(&slot), Some(&src)) = (
        reader.object_handles.get(&handle),
        reader.object_handles.get(&other),
    ) else {
        return false;
    };
    substitute_lists(reader, slot, src).unwrap_or_else(|_| {
        record_unimplemented_in(reader, "Route_SubstitutePathsFromRoute");
        false
    })
}
