//! Script object motion and the independent Location and Physics updates.

#[cfg(native_stubs)]
use oh_world::native_objects::NativeWorldPose;
#[cfg(native_stubs)]
use std::collections::HashMap;

#[cfg(native_stubs)]
use super::{
    manager_at, manager_for_position, placement::wall_fit, NativeLocation, Reader,
    SavedPlacedLocation, READERS,
};

#[cfg(native_stubs)]
mod edit;
#[cfg(native_stubs)]
pub(crate) use edit::set_object_transform;
#[cfg(native_stubs)]
pub(super) use edit::{carry, level_pose, matrix, place_pose, relative_change, set_height};

fn facing([x, y, z]: [f32; 3]) -> Option<[f32; 4]> {
    use crate::route_search::radial::normalize;
    use oh_world::native_objects::slot_rotation;

    fn cross([x, y, z]: [f32; 3], [a, b, c]: [f32; 3]) -> [f32; 3] {
        [y * c - z * b, z * a - x * c, x * b - y * a]
    }

    let [x, y, z, _] = normalize([x, y, z, x]);
    let forward = [x, y, z];
    let [x, y, z] = cross([0., 1., 0.], forward);
    let [x, y, z, _] = normalize([x, y, z, x]);
    let right = [x, y, z];
    let up = cross(forward, right);
    let rotation = slot_rotation(right, up, forward);
    rotation.into_iter().all(f32::is_finite).then_some(rotation)
}

/// Spatial queries traverse each node from the newest insertion to the oldest.
#[cfg(native_stubs)]
pub(super) fn reindex(reader: &mut Reader, guid: u64) {
    if let Some(index) = reader.spatial_guids.iter().position(|&id| id == guid) {
        reader.spatial_guids.remove(index);
        reader.spatial_guids.push(guid);
    }
}

/// Body insertions of `guid` and its attached descendants, the object first
/// and then each child before its own children, in slot order.
#[cfg(native_stubs)]
pub(super) fn subtree_insertions(
    reader: &Reader,
    guid: u64,
) -> Vec<(u64, Option<oh_world::native_objects::NativeTransform>)> {
    let world = &reader.world;
    let mut pending = vec![guid];
    let mut found = Vec::new();
    while let Some(next) = pending.pop() {
        if found.iter().any(|&(seen, _)| seen == next) {
            continue;
        }
        found.push((next, world.body_insertion(next)));
        let start = pending.len();
        pending.extend(world.children(next).map(|child| child.guid));
        pending[start..].reverse();
    }
    found
}

/// A Transform update re-inserts the body of the object and then of each
/// attached descendant; every body that actually moved goes to the front
/// of its node, in that order.
#[cfg(native_stubs)]
pub(super) fn reindex_moved(
    reader: &mut Reader,
    before: Vec<(u64, Option<oh_world::native_objects::NativeTransform>)>,
) {
    for (guid, insertion) in before {
        if reader.world.body_insertion(guid) != insertion {
            reindex(reader, guid);
        }
    }
}

/// The object moved from the world pose `before`. Its routing shapes
/// follow it as the original registers its footprint again at the new pose.
///
/// The original leaves the footprint of a vehicle that hangs on nothing
/// where it is, unless the vehicle has `joined` another manager.
#[cfg(native_stubs)]
fn pose_changed(reader: &mut Reader, guid: u64, before: Option<NativeWorldPose>, joined: bool) {
    move_shapes(reader, guid, before, joined);
    super::routes::door_portals::follow(reader, guid, false);
    reader.locations.rugs.touch(guid);
}

#[cfg(native_stubs)]
fn move_shapes(reader: &mut Reader, guid: u64, before: Option<NativeWorldPose>, joined: bool) {
    reader.touch(guid);
    let left = !joined && is_loose_vehicle(reader, guid);
    if builds_shape(reader, guid) {
        if !left {
            place_created(reader, guid);
        }
        return;
    }
    if !reader
        .routing
        .as_ref()
        .is_some_and(|r| r.has_owner(guid) || r.owner_removed(guid))
    {
        return;
    }
    match before {
        Some(before) => {
            reader
                .shape_poses
                .entry(guid)
                .or_insert(ShapePose::at(before));
            if !left {
                carry_shapes(reader, guid);
            }
        }
        None => {
            if let Some(routing) = reader.routing.as_mut() {
                routing.mark_shapes_stale(guid);
            }
            carry_shapes(reader, guid);
        }
    }
}

/// An object with Steering that is no Sim and is attached to nothing.
#[cfg(native_stubs)]
pub(super) fn is_loose_vehicle(reader: &Reader, guid: u64) -> bool {
    let object = reader.world.handle_for_guid(guid);
    object
        .and_then(|handle| reader.world.get(handle))
        .is_some_and(|object| {
            let spatial = &object.spatial;
            let loose = object.transform.is_some_and(|t| t.parent.is_none());
            spatial.steering && !spatial.sim && loose
        })
}

/// Where the saved shapes of a moved routing owner were built, and where
/// its registered shapes currently stand.
#[cfg(native_stubs)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct ShapePose {
    pub(super) saved: NativeWorldPose,
    pub(super) registered: NativeWorldPose,
    /// Where the base outline that a move projects anew was built.
    pub(super) base: NativeWorldPose,
}

#[cfg(native_stubs)]
impl ShapePose {
    pub(super) fn at(pose: NativeWorldPose) -> Self {
        Self {
            saved: pose,
            registered: pose,
            base: pose,
        }
    }
}

/// World poses of the object and everything attached to it whose footprint
/// takes part in routing, for [`register_again`].
#[cfg(native_stubs)]
pub(super) fn shape_bases(reader: &Reader, guid: u64) -> Vec<(u64, NativeWorldPose)> {
    let Some(routing) = reader.routing.as_ref() else {
        return Vec::new();
    };
    subtree_insertions(reader, guid)
        .into_iter()
        .filter(|&(id, _)| {
            routing.has_owner(id) || routing.owner_removed(id) || builds_shape(reader, id)
        })
        .filter_map(|(id, _)| Some((id, reader.world.transform_pose(id)?)))
        .collect()
}

/// Remembers where the shapes of the object and of everything attached to it
/// were built, before a move that leaves them there. A later carry projects
/// them from that pose.
#[cfg(native_stubs)]
pub(super) fn remember_shape_poses(reader: &mut Reader, guid: u64) {
    let Some(routing) = reader.routing.as_ref() else {
        return;
    };
    for (id, _) in subtree_insertions(reader, guid) {
        if !reader.shape_poses.contains_key(&id)
            && (routing.has_lot_shape(id) || routing.blockers.exterior_info(id).is_some())
        {
            if let Some(pose) = reader.world.transform_pose(id) {
                reader.shape_poses.insert(id, ShapePose::at(pose));
            }
        }
    }
}

/// [`shape_bases`] of what is attached to the object, without itself.
#[cfg(native_stubs)]
fn child_bases(reader: &Reader, guid: u64) -> Vec<(u64, NativeWorldPose)> {
    let mut bases = shape_bases(reader, guid);
    bases.retain(|&(id, _)| id != guid);
    bases
}

/// The original registers the footprints of an object and of everything
/// attached to it again when its parent changes, and those of the attached
/// objects also when the object itself moves.
#[cfg(native_stubs)]
pub(super) fn register_again(reader: &mut Reader, bases: Vec<(u64, NativeWorldPose)>) {
    for (id, before) in bases {
        reader
            .shape_poses
            .entry(id)
            .or_insert(ShapePose::at(before));
        carry_shapes(reader, id);
    }
}

/// Moves the owner's registered shapes to its current pose. A hidden
/// footprint keeps its registered pose; showing it again projects its base
/// outline once to where the object stands.
#[cfg(native_stubs)]
pub(super) fn carry_shapes(reader: &mut Reader, guid: u64) {
    place_shapes(reader, guid, false);
}

/// Registers the contour that the running scripts put around a Sim where the
/// Sim stands now, as [`place_shapes`] does for a footprint. Without a
/// contour, or while it takes no place, the Sim is no obstacle at all.
#[cfg(native_stubs)]
pub(super) fn place_contour(reader: &mut Reader, guid: u64, anywhere: bool) {
    let (lot, level) = standing_place(reader, guid);
    let lot = lot.map(|lot| {
        if lot == reader.global_object_group {
            0
        } else {
            lot
        }
    });
    let takes_place = !reader.unmanaged.contains_key(&guid)
        && !super::footprints::is_hidden(reader, guid)
        && !super::footprints::on_carrier(reader, guid)
        && (lot != Some(0) || anywhere);
    let contour = reader.world.dynamic_footprint(guid, false);
    let contour = contour.filter(|_| takes_place).map(|contour| {
        let pose = reader.world.transform_pose(guid);
        let points = pose.map(|pose| {
            let (x, z) = (pose.x_axis(), pose.z_axis());
            let [left, _, near] = pose.position;
            let place =
                |&[u, v]: &[f32; 2]| [left + x[0] * u + z[0] * v, near + x[2] * u + z[2] * v];
            contour.points.iter().map(place).collect::<Vec<_>>()
        });
        let high = super::footprints::is_high(contour);
        (points, contour.level_offset, high)
    });
    // The original registers a footprint without a level on level 0.
    let level = level.map(|level| if level == i32::MAX { 0 } else { level });
    let after = reader.world.transform_pose(guid);
    let water = match (&contour, after, lot, level) {
        (Some(_), Some(after), Some(0), _) => super::footprints::water_bodies(reader, after, None),
        (Some(_), Some(after), Some(lot), Some(level)) => {
            super::footprints::water_bodies(reader, after, Some((lot, level)))
        }
        _ => Ok(None),
    };
    let Some(routing) = reader.routing.as_mut() else {
        return;
    };
    let placed = match (contour, lot, level) {
        (None, ..) => routing.clear_sim_contour(guid),
        (Some((None, ..)), ..) => Err("no_pose"),
        (Some((Some(points), _, high)), Some(0), _) => {
            routing.register_sim_contour_in_world(guid, points, high, water.ok().flatten())
        }
        (Some((Some(points), Some(offset), high)), Some(lot), Some(level)) => {
            let water = water.ok().flatten();
            routing.register_sim_contour(guid, (lot, level), offset, points, high, water)
        }
        _ => Err("no_place"),
    };
    if placed.is_err() {
        // An unknown place must not leave the contour at the former one.
        let _ = routing.clear_sim_contour(guid);
    }
    // Without the references for swimmers and boats the contour still stands.
    if let Some(cause) = placed.err().or(water.err()) {
        trace_contour(reader, guid, cause);
    }
}

/// Names what the routing tables lack of an owner's contour.
#[cfg(native_stubs)]
pub(super) fn trace_contour(reader: &Reader, guid: u64, cause: &str) {
    let (lot, level) = standing_place(reader, guid);
    let after = reader.world.transform_pose(guid);
    trace_carry_refused(guid, cause, None, after, lot, level);
}

/// Registers the private contour of an object where the object stands now.
/// Unlike a footprint it takes its place while hidden or on a carrier. Outside
/// every lot it does so only when asked for (`anywhere`), as for boats.
#[cfg(native_stubs)]
pub(super) fn place_private(reader: &mut Reader, guid: u64, anywhere: bool) {
    /// The price of a cell for boats, and for everyone else.
    const COSTS: [f32; 2] = [200.0, 35.0];
    let Some(contour) = reader.world.dynamic_footprint(guid, true) else {
        return;
    };
    let (lot, level) = standing_place(reader, guid);
    let outside = matches!(lot, Some(lot) if lot == 0 || lot == reader.global_object_group);
    if outside && !anywhere {
        return;
    }
    let place = if outside {
        Ok(None)
    } else {
        let level = level.map(|level| if level == i32::MAX { 0 } else { level });
        lot.zip(level).map(Some).ok_or("no_place")
    };
    let points = reader.world.transform_pose(guid).map(|pose| {
        let to_world = |&[u, v]: &[f32; 2]| {
            let [x, _, z] = pose.transform_point([u, 0.0, v]);
            [x, z]
        };
        contour.points.iter().map(to_world).collect::<Vec<_>>()
    });
    let species = super::steering_flags(guid).map_err(|_| "no_species");
    let Some(routing) = reader.routing.as_mut() else {
        return;
    };
    let placed = place.and_then(|place| {
        let boat = crate::route_search::candidate::is_water_path(species? & 0xcf00);
        let points = points.ok_or("no_pose")?;
        routing.register_private(guid, place, points, COSTS[usize::from(!boat)])
    });
    if let Err(cause) = placed {
        routing.remove_private(guid);
        trace_contour(reader, guid, cause);
    }
}

/// A script has set or removed the contour around an object that is no Sim.
/// The original adds it to the footprint of the object, or takes it out, and
/// registers the footprint again where the object stands.
#[cfg(native_stubs)]
pub(super) fn contour_changed(reader: &mut Reader, guid: u64, anywhere: bool, had: bool) {
    use super::footprints::{self, ObjectFootprint};
    // Either change shows a hidden footprint again.
    if footprints::is_hidden(reader, guid) {
        footprints::set_registered(reader, guid, true);
    }
    reader.touch(guid);
    footprints::load_saved(reader, guid);
    footprints::load_created(reader, guid);
    let loaded = matches!(
        reader.footprints.get(&guid),
        Some(ObjectFootprint::Loaded(_))
    );
    let contoured = footprints::object_contour(reader, guid).is_some();
    if contoured && !loaded {
        // Such as the areas that the engine itself gives a platform.
        trace_contour(reader, guid, "contour_without_areas");
    }
    if !contoured {
        let after = reader.world.transform_pose(guid);
        let Some(routing) = reader.routing.as_mut() else {
            return;
        };
        if routing.blockers.exterior_info(guid).is_some() {
            // The world registration was asked for together with the contour.
            routing.wait_for_place(guid);
        }
        if had && loaded && routing.has_saved_shape(guid) && !routing.owner_removed(guid) {
            // The saved shapes come back, and move from where they were built.
            routing.mark_shapes_stale(guid);
            if let Some(after) = after {
                let poses = ShapePose::at(after);
                reader.shape_poses.entry(guid).or_insert(poses);
            }
        }
    }
    place_shapes(reader, guid, anywhere);
    // A saved shape can be the contour itself, as that of a boat on Isla
    // Paradiso. The areas do not make it up, so it must not come back.
    let unknown = reader.routing.as_ref().is_some_and(|routing| {
        routing.stale_shapes().contains(&guid) && !routing.owner_removed(guid)
    });
    if had && !contoured && unknown && footprints::forget_saved_shapes(reader, guid) {
        place_shapes(reader, guid, anywhere);
    }
}

/// Registers the footprint of an object together with the contour of a
/// script. False leaves the footprint to the rules without a contour.
#[cfg(native_stubs)]
fn place_with_contour(reader: &mut Reader, guid: u64, anywhere: bool) -> bool {
    use super::footprints::{self, ObjectFootprint};
    if footprints::object_contour(reader, guid).is_none()
        || !matches!(
            reader.footprints.get(&guid),
            Some(ObjectFootprint::Loaded(_))
        )
        || footprints::is_hidden(reader, guid)
        || footprints::on_carrier(reader, guid)
        || super::manager_of_object(reader, guid) == Some(0)
    {
        return false;
    }
    let (lot, level) = standing_place(reader, guid);
    let outside = matches!(lot, Some(lot) if lot == 0 || lot == reader.global_object_group);
    let Some(routing) = reader.routing.as_mut() else {
        return false;
    };
    if routing.owner_removed(guid) && !routing.waits_for_place(guid) {
        return false;
    }
    let exterior = routing.blockers.exterior_info(guid).is_some();
    if exterior && !(outside && anywhere) {
        // Only a script that asks for the world keeps it there.
        routing.wait_for_place(guid);
    }
    if outside && !anywhere {
        return exterior;
    }
    if routing.waits_for_place(guid) {
        routing.set_footprint_registration(guid, true);
    }
    let placed = if outside {
        footprints::register_exterior_contour(reader, guid)
    } else if routing.has_saved_shape(guid) {
        register_with_contour(reader, guid, lot, level)
    } else {
        // An object without a saved shape builds each of them anew.
        return false;
    };
    if let Err(cause) = placed {
        trace_contour(reader, guid, cause);
        return false;
    }
    if let Some(after) = reader.world.transform_pose(guid) {
        let poses = ShapePose::at(after);
        reader.shape_poses.entry(guid).or_insert(poses).registered = after;
    }
    reader.footprint_lag.remove(&guid);
    true
}

/// Builds the shapes of a saved object from its footprint and the contour of a
/// script. An error leaves the registered ones as they are.
#[cfg(native_stubs)]
fn register_with_contour(
    reader: &mut Reader,
    guid: u64,
    lot: Option<u64>,
    level: Option<i32>,
) -> Result<(), &'static str> {
    let pose = reader.world.transform_pose(guid).ok_or("no_pose")?;
    let (lot, level) = lot.zip(level).ok_or("no_place")?;
    // The original registers a footprint without a level on level 0.
    let level = if level == i32::MAX { 0 } else { level };
    let contour = super::footprints::object_contour(reader, guid);
    let shapes = super::footprints::first_shapes(reader, guid, pose, lot, level, contour)?;
    let door = super::routes::door_portals::owns(reader, guid);
    let routing = reader.routing.as_mut().ok_or("no_routing")?;
    if !door && routing.leaves_transition(guid, lot, level) {
        return Err("transition");
    }
    routing.register_created(guid, (lot, level), shapes)
}

/// Registers the shapes of a shown footprint at the object's current pose.
/// On a Sim or a vehicle the original registers none, and outside every lot
/// only when asked for a world footprint (`anywhere`).
#[cfg(native_stubs)]
pub(super) fn place_shapes(reader: &mut Reader, guid: u64, anywhere: bool) {
    // A footprint that takes no place leaves the private contour where it is.
    if reader.world.dynamic_footprint(guid, true).is_some()
        && !super::footprints::is_hidden(reader, guid)
        && !super::footprints::on_carrier(reader, guid)
    {
        place_private(reader, guid, anywhere);
    }
    if reader
        .routing
        .as_ref()
        .is_some_and(|routing| routing.has_scripted_contour(guid))
    {
        place_contour(reader, guid, anywhere);
        return;
    }
    if place_with_contour(reader, guid, anywhere) {
        return;
    }
    if builds_shape(reader, guid) {
        place_created(reader, guid);
        return;
    }
    let routing = reader.routing.as_ref();
    let outgrown = routing.is_some_and(|routing| routing.outgrows_carry(guid));
    if outgrown {
        super::footprints::load_saved(reader, guid);
    }
    let on_carrier = super::footprints::on_carrier(reader, guid);
    let after = reader.world.transform_pose(guid);
    let (lot, level) = standing_place(reader, guid);
    let routing = reader.routing.as_ref();
    let water = routing
        .is_some_and(|routing| routing.blockers.exterior_info(guid).is_some())
        .then(|| super::footprints::world_water(reader, guid))
        .flatten();
    let Some(routing) = reader
        .routing
        .as_mut()
        .filter(|r| !r.owner_removed(guid) || r.waits_for_place(guid))
    else {
        return;
    };
    let exterior = routing.blockers.exterior_info(guid);
    if on_carrier || (lot == Some(0) && !anywhere && exterior.is_none()) {
        routing.wait_for_place(guid);
        return;
    }
    let waited = routing.waits_for_place(guid);
    if waited {
        routing.set_footprint_registration(guid, true);
    }
    let footprint = match reader.footprints.get(&guid) {
        Some(super::footprints::ObjectFootprint::Loaded(state)) => Some(state),
        _ => None,
    };
    if exterior.is_none() && !routing.has_lot_shape(guid) {
        if waited {
            routing.forget_shapeless(guid);
            // Building a lot shape for a Sim is not supported, so it is no
            // obstacle there. A world footprint ended on the carrier.
            if footprint.is_some_and(|state| state.routing_areas(false).next().is_some()) {
                let before = reader.shape_poses.get(&guid).map(|p| p.registered);
                trace_carry_refused(guid, "no_shape", before, after, lot, level);
            }
        }
        return;
    }
    let copies = reader
        .components
        .get(&guid)
        .and_then(|c| c.tree.as_ref()?.footprint.as_deref())
        .unwrap_or_default();
    // The original registers a footprint without a level on level 0.
    let level = level.map(|level| if level == i32::MAX { 0 } else { level });
    let changed_space = exterior.is_none()
        && matches!((lot, level), (Some(lot), Some(level))
            if lot != 0 && !routing.registered_at(guid, lot, level));
    let was_stale = routing.stale_shapes().contains(&guid);
    // The trace already has the cause of a refusal that covers a place.
    let mut misplaced = routing.misplaced();
    let refused = misplaced.any(|(owner, reach)| owner == guid && reach.is_some());
    drop(misplaced);
    let anew = exterior.is_none()
        && footprint.is_some_and(|state| {
            outgrown || super::footprints::needs_new_shapes(state, &routing.shape_levels(guid))
        });
    if anew {
        let poses = reader.shape_poses.get(&guid);
        let moved = poses.is_some_and(|poses| after != Some(poses.registered));
        if was_stale || changed_space || moved || routing.is_uncarried(guid) {
            build_anew(reader, guid, lot, level);
        }
        return;
    }
    let Some(poses) = reader.shape_poses.get_mut(&guid) else {
        if was_stale {
            let reach =
                after.and_then(|after| shape_reach(routing, guid, None, footprint, copies, after));
            if !refused && reach.is_some() {
                trace_carry_refused(guid, "no_outline", None, after, lot, level);
            }
            routing.suspend_shapes(guid, lot, reach);
        }
        return;
    };
    if was_stale && !routing.is_uncarried(guid) {
        // Changed flags could not be read at an earlier pose; try them here.
        // A plant's outline also depends on its group, which they do not name.
        let plant = reader
            .components
            .get(&guid)
            .is_some_and(|c| c.tree.is_some());
        if let (Some(state), false, None) = (footprint, plant, exterior) {
            let context = super::footprints::ShapeContext {
                routing: Some(&mut *routing),
                pose: after,
                shape_pose: Some(&mut *poses),
                created: reader.dynamic.contains_key(&guid),
                revision: &mut reader.query_revision,
                changes: &mut reader.query_changes,
                exterior: None,
                water: None,
                contour: None,
                copies: &[],
            };
            super::footprints::mark_shapes(guid, state, context);
        }
    } else if after == Some(poses.registered) && !routing.is_uncarried(guid) && !changed_space {
        return;
    }
    let before = poses.registered;
    let carried = if let Some(exterior) = exterior {
        match (footprint, after) {
            (Some(state), Some(pose)) => super::footprints::register_moved_exterior(
                routing, guid, exterior, state, pose, copies, water,
            )
            .then_some(())
            .ok_or("exterior_register"),
            (None, _) => Err("exterior_unloaded"),
            (_, None) => Err("no_pose"),
        }
    } else {
        match (after, lot, level) {
            (None, ..) => Err("no_pose"),
            (_, None, _) => Err("no_lot"),
            (_, _, None) => Err("no_level"),
            // The original projects the footprint through the whole
            // transform, so a tilted pose needs no special case.
            (Some(after), Some(lot), Some(level)) => rigid_step(poses.base, after)
                .ok_or("singular")
                .and_then(|step| routing.move_owner_outline(guid, (lot, level), step)),
        }
    };
    match (after, carried) {
        (Some(after), Ok(())) => {
            poses.registered = after;
            // A later uncarried move starts a new lag episode.
            reader.footprint_lag.remove(&guid);
        }
        (_, carried) => {
            let base = (exterior.is_none() && (!was_stale || routing.is_uncarried(guid)))
                .then_some(poses.base);
            let reach =
                after.and_then(|after| shape_reach(routing, guid, base, footprint, copies, after));
            // Later moves only take the refusal along.
            let fresh = !was_stale || (!refused && reach.is_some());
            if let (Err(cause), true) = (carried, fresh) {
                trace_carry_refused(guid, cause, Some(before), after, lot, level);
            }
            routing.suspend_shapes(guid, lot, reach);
        }
    }
}

/// Builds the shapes of a saved object from its footprint, as the original
/// does after every change of it, where its saved shapes do not tell them.
#[cfg(native_stubs)]
fn build_anew(reader: &mut Reader, guid: u64, lot: Option<u64>, level: Option<i32>) {
    let after = reader.world.transform_pose(guid);
    // Outside every lot the caller registers a world footprint.
    if let (Some(0), Some(routing)) = (lot, reader.routing.as_mut()) {
        if routing.clear_lot_shapes(guid).is_ok() {
            if let (Some(poses), Some(after)) = (reader.shape_poses.get_mut(&guid), after) {
                poses.registered = after;
            }
            return;
        }
    }
    let door = super::routes::door_portals::owns(reader, guid);
    let built = match (after, lot, level) {
        (None, ..) => Err("no_pose"),
        (_, None | Some(0), _) => Err("no_lot"),
        (_, _, None) => Err("no_level"),
        (Some(pose), Some(lot), Some(level)) => {
            super::footprints::first_shapes(reader, guid, pose, lot, level, None)
                .map(|shapes| ((lot, level), shapes))
        }
    };
    let Some(routing) = reader.routing.as_mut() else {
        return;
    };
    let registered = built.and_then(|((lot, level), shapes)| {
        // Its portals would stay behind, except those of a door.
        if !door && routing.leaves_transition(guid, lot, level) {
            return Err("transition");
        }
        routing.register_created(guid, (lot, level), shapes)
    });
    let poses = reader.shape_poses.get_mut(&guid);
    let before = poses.as_ref().map(|poses| poses.registered);
    let cause = match registered {
        Ok(()) => {
            if let (Some(poses), Some(after)) = (poses, after) {
                poses.registered = after;
            }
            reader.footprint_lag.remove(&guid);
            return;
        }
        Err(cause) => cause,
    };
    trace_carry_refused(guid, cause, before, after, lot, level);
    let footprint = match reader.footprints.get(&guid) {
        Some(super::footprints::ObjectFootprint::Loaded(state)) => Some(state),
        _ => None,
    };
    let copies = reader
        .components
        .get(&guid)
        .and_then(|c| c.tree.as_ref()?.footprint.as_deref())
        .unwrap_or_default();
    let reach = after.and_then(|after| shape_reach(routing, guid, None, footprint, copies, after));
    routing.suspend_shapes(guid, lot, reach);
}

/// The lot and the level that the footprint of the object belongs to.
#[cfg(native_stubs)]
pub(super) fn standing_place(reader: &Reader, guid: u64) -> (Option<u64>, Option<i32>) {
    use super::slot_links::beside::{self, Beside};
    let place = root_place(reader, guid);
    match place.0.and_then(|lot| beside::entry(reader, guid, lot)) {
        Some(Beside::NoLot) => (Some(0), Some(i32::MAX)),
        _ => place,
    }
}

#[cfg(native_stubs)]
fn root_place(reader: &Reader, guid: u64) -> (Option<u64>, Option<i32>) {
    // An attached object is on the lot and level of its topmost parent, and
    // a move of that parent leaves its own cached placement behind.
    let root = reader
        .world
        .handle_for_guid(guid)
        .and_then(|handle| super::location_root(reader, reader.world.get(handle)?))
        .filter(|root| root.location.is_some())
        .map_or(guid, |root| root.guid);
    // The footprint is registered where the object stands. A cached placement
    // names both lot and level. Without a cached
    // placement (as after detaching an object the global manager holds) the
    // lot under its position decides, by the rule route placement uses; lot 0
    // is outside every lot.
    let global = reader.global_object_group;
    match reader.locations.get(&root) {
        Some(placed) => (Some(placed.lot), Some(placed.level)),
        None => {
            let position = reader.world.transform_pose(root).map(|pose| pose.position);
            let group = position.and_then(|position| {
                manager_for_position(
                    global,
                    &reader.lot_ids,
                    reader.routing.as_ref(),
                    0,
                    position,
                )
            });
            let own = reader
                .world
                .handle_for_guid(root)
                .and_then(|handle| reader.world.get(handle)?.location);
            let level = match (own, group, position) {
                (Some(own), Some(lot), Some(position))
                    if own.level == i32::MAX && lot != global =>
                {
                    location_at(own, lot, global, position, false).map(|(found, _)| found.level)
                }
                _ => own.map(|own| own.level),
            };
            (group.map(|id| if id == global { 0 } else { id }), level)
        }
    }
}

/// An object with a footprint but no saved shape has none to carry, so its
/// shape is built from the footprint. It was created in play, or it was saved
/// with every routing area off, on a carrier, or outside every lot. A Sim's
/// and a footprint in the world are registered elsewhere.
#[cfg(native_stubs)]
pub(super) fn builds_shape(reader: &Reader, guid: u64) -> bool {
    let world = &reader.world;
    reader.footprints.contains_key(&guid)
        && world
            .handle_for_guid(guid)
            .and_then(|handle| world.get(handle))
            .is_some_and(|object| !object.spatial.sim)
        && reader.routing.as_ref().is_some_and(|routing| {
            routing.blockers.exterior_info(guid).is_none()
                && (reader.dynamic.contains_key(&guid) || !routing.has_saved_shape(guid))
        })
}

#[cfg(native_stubs)]
pub(super) fn is_sim(reader: &Reader, guid: u64) -> bool {
    let object = reader.world.handle_for_guid(guid);
    object
        .and_then(|handle| reader.world.get(handle))
        .is_some_and(|object| object.spatial.sim)
}

/// Registers the footprint of a saved object that a manager took back.
#[cfg(native_stubs)]
pub(super) fn register_returned(reader: &mut Reader, guid: u64) {
    use super::footprints::ObjectFootprint;
    let Some(routing) = reader.routing.as_ref() else {
        return;
    };
    if builds_shape(reader, guid) || !routing.owner_removed(guid) {
        return;
    }
    if routing.waits_for_place(guid) {
        place_shapes(reader, guid, false);
        return;
    }
    let built = !is_sim(reader, guid) && super::footprints::forget_saved_shapes(reader, guid);
    // Without a known footprint it stays out, as before it came back.
    let shown = match reader.footprints.get(&guid) {
        Some(ObjectFootprint::Loaded(state)) => state.registered,
        Some(ObjectFootprint::Saved(state)) => state.registered,
        _ => false,
    };
    let Some(routing) = reader.routing.as_mut() else {
        return;
    };
    if built {
        routing.mark_shapes_stale(guid);
    } else if let Some(poses) = reader.shape_poses.get_mut(&guid) {
        // Its saved shapes return first, and move from there.
        *poses = ShapePose::at(poses.saved);
    }
    if shown {
        routing.set_footprint_registration(guid, true);
        place_shapes(reader, guid, false);
    }
}

/// Builds the shape of such an object where it stands now, or takes it out
/// where the original registers none: without a manager, on a Sim or a
/// vehicle, outside every lot, and without an enabled routing area.
#[cfg(native_stubs)]
pub(super) fn place_created(reader: &mut Reader, guid: u64) {
    use super::footprints::{self, ObjectFootprint};
    if !builds_shape(reader, guid) {
        return;
    }
    if let Some(routing) = reader.routing.as_mut() {
        // Its lot was deleted while it stood there.
        if routing.waits_for_place(guid) {
            routing.set_footprint_registration(guid, true);
        }
        if routing.owner_removed(guid) {
            return;
        }
    }
    footprints::load_saved(reader, guid);
    footprints::load_created(reader, guid);
    let after = reader.world.transform_pose(guid);
    let (lot, level) = standing_place(reader, guid);
    // The original registers a footprint without a level on level 0.
    let level = level.map(|level| if level == i32::MAX { 0 } else { level });
    let held = super::manager_of_object(reader, guid).is_some_and(|manager| manager != 0);
    let shown = match reader.footprints.get(&guid) {
        Some(ObjectFootprint::Loaded(state)) => state.registered,
        // Its areas could not be read. That matters only when one is on, and
        // then `first_shapes` refuses.
        Some(ObjectFootprint::Saved(state)) => state.registered && state.routes(),
        _ => false,
    };
    let absent = !held || !shown || lot == Some(0) || footprints::on_carrier(reader, guid);
    let first = match (after, lot, level) {
        _ if absent => Ok(None),
        (None, ..) => Err("no_pose"),
        (_, None, _) => Err("no_lot"),
        (_, _, None) => Err("no_level"),
        (Some(pose), Some(lot), Some(level)) => {
            let build = |contour| footprints::first_shapes(reader, guid, pose, lot, level, contour);
            let built = match footprints::object_contour(reader, guid) {
                None => build(None),
                // The footprint itself does not have to go with its contour.
                contour => build(contour).or_else(|cause| {
                    trace_contour(reader, guid, cause);
                    build(None)
                }),
            };
            built.map(|shapes| (!shapes.is_empty()).then_some(((lot, level), shapes)))
        }
    };
    let Some(routing) = reader.routing.as_mut() else {
        return;
    };
    let refused = match first {
        Ok(None) => return routing.withdraw_created(guid),
        Ok(Some((place, shapes))) => routing.register_created(guid, place, shapes).err(),
        Err(cause) => Some(cause),
    };
    if let Some(cause) = refused {
        trace_carry_refused(guid, cause, None, after, lot, level);
        let footprint = match reader.footprints.get(&guid) {
            Some(ObjectFootprint::Loaded(state)) => Some(state),
            _ => None,
        };
        let copies = reader
            .components
            .get(&guid)
            .and_then(|c| c.tree.as_ref()?.footprint.as_deref())
            .unwrap_or_default();
        let reach =
            after.and_then(|after| shape_reach(routing, guid, None, footprint, copies, after));
        let floors = level.zip(footprint).and_then(|(level, state)| {
            let offsets = state.shape_levels();
            let on = |offset: &i8| level.checked_add(i32::from(*offset));
            Some([on(offsets.first()?)?, on(offsets.last()?)?])
        });
        let reach = reach.map(|reach| crate::saved_world_routing::Reach { floors, ..reach });
        routing.suspend_created(guid, lot, reach);
    }
}

/// Circles around the object at `after` that hold its footprint, however it
/// is turned or tilted: from the outline built at `base`, or from all areas
/// of its footprint, whichever of them are enabled.
#[cfg(native_stubs)]
fn shape_reach(
    routing: &crate::saved_world_routing::SavedWorldRouting,
    guid: u64,
    base: Option<NativeWorldPose>,
    footprint: Option<&crate::footprints::FootprintState>,
    copies: &[super::footprints::PlantFrame],
    after: NativeWorldPose,
) -> Option<crate::saved_world_routing::Reach> {
    let farthest = |most: f32, [u, v]: [f32; 2]| most.max(u.hypot(v));
    let based = base.and_then(|base| {
        let local = footprint_point(base)?;
        let points = routing.base_points(guid)?;
        Some(points.into_iter().map(local).fold(0.0, farthest))
    });
    let radius = match (based, footprint) {
        (Some(radius), _) => radius,
        (None, Some(state)) => state
            .area_points()
            .flat_map(|points| super::footprints::with_frames(copies, points))
            .flat_map(std::borrow::Cow::into_owned)
            .fold(0.0, farthest),
        (None, None) => return None,
    };
    let mut padding = routing.largest_padding(guid)?;
    // The shape that is missing may have references for boats.
    let [x, _, z] = after.position;
    let sea = routing.sea_level.map(f64::from);
    if crate::resources::water_bodies().is_some()
        && sea.is_some_and(|sea| !routing.terrain.height(x, z).is_ok_and(|bed| bed >= sea))
    {
        padding = padding.max(crate::saved_world_routing::WIDEST_WATER_PADDING);
    }
    // A lot widens a shape by whole squares, so by a diagonal at most.
    let lot = radius + padding * std::f32::consts::SQRT_2;
    let world = radius + crate::route_search::planner::world_blockers::widest_contour(padding);
    (x.is_finite() && z.is_finite() && world.is_finite()).then_some(
        crate::saved_world_routing::Reach {
            center: [x, z],
            floors: None,
            lot,
            world,
        },
    )
}

/// Tries again to register an owner whose last carry was refused.
#[cfg(native_stubs)]
pub(super) fn recarry(guid: u64) {
    let Ok(mut readers) = READERS.lock() else {
        return;
    };
    if let Some(reader) = readers.active.as_mut() {
        place_created(reader, guid);
        carry_stale(reader, [guid]);
    }
}

/// Moves that leave registered shapes behind still have to move the refusal
/// of an owner whose shapes are not registered.
#[cfg(native_stubs)]
pub(super) fn carry_stale(reader: &mut Reader, owners: impl IntoIterator<Item = u64>) {
    for id in owners {
        if reader
            .routing
            .as_ref()
            .is_some_and(|r| r.stale_shapes().contains(&id))
        {
            carry_shapes(reader, id);
        }
    }
}

/// [`carry_stale`] for the object and everything attached to it.
#[cfg(native_stubs)]
pub(super) fn carry_stale_subtree(reader: &mut Reader, guid: u64) {
    if reader
        .routing
        .as_ref()
        .is_some_and(|r| !r.stale_shapes().is_empty())
    {
        // A vehicle on the road leaves its footprint behind, and so the
        // place that is refused for it.
        let left = is_loose_vehicle(reader, guid);
        let owners = subtree_insertions(reader, guid).into_iter();
        let owners = owners.map(|(id, _)| id);
        carry_stale(reader, owners.filter(|&id| !left || id != guid));
    }
}

#[cfg(all(native_stubs, test))]
thread_local! {
    /// The owners and causes of the refusal lines so far.
    pub(super) static CARRY_REFUSED: std::cell::RefCell<Vec<(u64, String)>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

/// `OPENHOOD_ROUTE_TRACE` names why a moved owner's shapes were not carried.
#[cfg(native_stubs)]
fn trace_carry_refused(
    guid: u64,
    cause: &str,
    before: Option<NativeWorldPose>,
    after: Option<NativeWorldPose>,
    lot: Option<u64>,
    level: Option<i32>,
) {
    #[cfg(test)]
    CARRY_REFUSED.with(|refused| refused.borrow_mut().push((guid, cause.to_owned())));
    if std::env::var_os("OPENHOOD_ROUTE_TRACE").is_some() {
        eprintln!(
            "{}",
            carry_refused_line(guid, cause, before, after, lot, level)
        );
    }
}

#[cfg(native_stubs)]
pub(super) fn carry_refused_line(
    guid: u64,
    cause: &str,
    before: Option<NativeWorldPose>,
    after: Option<NativeWorldPose>,
    lot: Option<u64>,
    level: Option<i32>,
) -> String {
    let pose = |pose: Option<NativeWorldPose>| {
        pose.map_or("none".to_owned(), |p| {
            let [x, y, z] = p.position;
            let [ux, uy, uz] = p.up;
            format!("{x},{y},{z}/up:{ux},{uy},{uz}")
        })
    };
    format!(
        "ROUTE_NOTE stage=carry carry_refused={guid:016X} cause={cause} before={} after={} lot={} level={}",
        pose(before),
        pose(after),
        lot.map_or("none".to_owned(), |lot| format!("{lot:016X}")),
        level.map_or("none".to_owned(), |level| level.to_string()),
    )
}

/// How far an owner may stand from its registered shapes before a move that
/// does not carry them is reported.
#[cfg(native_stubs)]
const FOOTPRINT_LAG_DISTANCE: f32 = 0.5;

/// Trace state of an owner moved without carrying its shapes.
#[cfg(native_stubs)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum FootprintLag {
    /// Where the shapes of an owner never carried stand.
    Base([f32; 3]),
    /// The lag was reported once.
    Noted,
}

/// Returns the `footprint_lag` note the first time the owner stands farther
/// than the threshold (in XZ) from its registered shapes: `registered` for
/// a carried owner, otherwise the pose before its first uncarried move.
#[cfg(native_stubs)]
pub(super) fn note_footprint_lag(
    lag: &mut HashMap<u64, FootprintLag>,
    owner: u64,
    via: &str,
    registered: Option<[f32; 3]>,
    before: [f32; 3],
    pose: [f32; 3],
) -> Option<String> {
    let entry = lag.entry(owner).or_insert(FootprintLag::Base(before));
    let FootprintLag::Base(base) = *entry else {
        return None;
    };
    let from = registered.unwrap_or(base);
    let distance = (pose[0] - from[0]).hypot(pose[2] - from[2]);
    if distance <= FOOTPRINT_LAG_DISTANCE {
        return None;
    }
    *entry = FootprintLag::Noted;
    let [x, y, z] = from;
    let [a, b, c] = pose;
    Some(format!(
        "ROUTE_NOTE stage=footprint_lag owner={owner:016X} via={via} \
         registered={x},{y},{z} pose={a},{b},{c} distance={distance}"
    ))
}

/// World poses of the subtree before a move that does not carry routing
/// shapes, read only while the route trace is on.
#[cfg(native_stubs)]
pub(super) fn lag_bases(reader: &Reader, guid: u64) -> Vec<(u64, [f32; 3])> {
    if !reader.routes.tracing() {
        return Vec::new();
    }
    subtree_insertions(reader, guid)
        .into_iter()
        .filter_map(|(id, _)| Some((id, reader.world.transform_pose(id)?.position)))
        .collect()
}

/// Reports once per owner a route pose or slot attachment that left its
/// registered routing shapes behind. Behaviour is unchanged.
#[cfg(native_stubs)]
pub(super) fn trace_footprint_lag(reader: &mut Reader, bases: Vec<(u64, [f32; 3])>, via: &str) {
    for (id, before) in bases {
        if !reader
            .routing
            .as_ref()
            .is_some_and(|r| r.has_owner(id) && !r.owner_removed(id))
        {
            continue;
        }
        let Some(pose) = reader.world.transform_pose(id) else {
            continue;
        };
        let registered = reader.shape_poses.get(&id).map(|p| p.registered.position);
        if let Some(line) = note_footprint_lag(
            &mut reader.footprint_lag,
            id,
            via,
            registered,
            before,
            pose.position,
        ) {
            eprintln!("{line}");
        }
    }
}

/// The pose keeps its local Y axis vertical.
#[cfg(native_stubs)]
pub(super) fn upright(pose: &NativeWorldPose) -> bool {
    let [x, y, z] = pose.up;
    x.abs() < 1e-4 && (y - 1.0).abs() < 1e-4 && z.abs() < 1e-4
}

/// Maps a world XZ point of a footprint at `before` to the same footprint
/// point at `after`. A footprint point (x, 0, z) is registered at the X and
/// Z of its image through the whole transform, so the XZ parts of the X and
/// Z axes are inverted at `before`; `None` when they are (nearly) singular.
#[cfg(native_stubs)]
fn rigid_step(
    before: NativeWorldPose,
    after: NativeWorldPose,
) -> Option<impl Fn([f32; 2]) -> [f32; 2]> {
    let local = footprint_point(before)?;
    Some(move |point: [f32; 2]| {
        let [u, v] = local(point);
        let [x, _, z] = after.transform_point([u, 0., v]);
        [x, z]
    })
}

/// Maps a world XZ point of a footprint at `before` back to the point
/// (x, 0, z) of the object it was projected from.
#[cfg(native_stubs)]
fn footprint_point(before: NativeWorldPose) -> Option<impl Fn([f32; 2]) -> [f32; 2]> {
    let [a, _, b] = before.x_axis();
    let [c, _, d] = before.z_axis();
    let determinant = a * d - b * c;
    // A nearly edge-on projection would magnify the outline's rounding. For
    // unit axes the determinant is the vertical part of the up axis, so it
    // is compared with the squared length of the longer projected axis;
    // the angle between the projected axes alone misses foreshortening.
    let scale = (a * a + b * b).max(c * c + d * d);
    if !determinant.is_finite() || determinant.abs() < 1e-3 * scale || scale == 0. {
        return None;
    }
    let [ox, _, oz] = before.position;
    Some(move |[x, z]: [f32; 2]| {
        let [dx, dz] = [x - ox, z - oz];
        // Solve dx = a*u + c*v, dz = b*u + d*v for the local (u, v).
        let u = (d * dx - c * dz) / determinant;
        let v = (a * dz - b * dx) / determinant;
        [u, v]
    })
}

#[cfg(native_stubs)]
pub(crate) fn set_object_forward(guid: u64, direction: [f32; 3]) {
    edit::rotate(guid, facing(direction), "Objects_SetForward")
}

#[cfg(native_stubs)]
pub(crate) fn set_object_rotation(guid: u64, angle: f32) {
    edit::rotate(guid, Some(super::y_rotation(angle)), "Objects_SetRotation")
}

/// Whether SetPosition leaves the object in its manager: a Sim, a boat, a
/// train, and a stroller unless it goes out into the world. `None` when the
/// product that tells a stroller from a car cannot be read.
#[cfg(native_stubs)]
fn keeps_manager(object: &super::NativeObjectState, into_world: bool) -> Option<bool> {
    const CAR: u32 = 2;
    let spatial = &object.spatial;
    let stroller = || {
        let Some(key) = object
            .catalog
            .filter(|key| key.type_id == oh_formats::types::OBJD)
        else {
            return Ok(false);
        };
        match crate::object_factory::saved_or_catalog(key)? {
            Some(product) => Ok(oh_formats::objd::catalog_is_stroller(&product)?),
            None => Ok(false),
        }
    };
    if spatial.sim || !spatial.steering {
        return Some(spatial.sim);
    }
    match spatial.steering_kind {
        1 | 4 | 5 => Some(true),
        CAR if !into_world => stroller()
            .or_else(|error: anyhow::Error| {
                super::placement::refuse("set_position", || {
                    format!("object={:016X} reason=product {error:#}", object.guid)
                })
            })
            .ok(),
        _ => Some(false),
    }
}

/// An object that was hung on a holder goes over to the manager of the holder
/// and takes along what hangs on it, also when no manager held it. A holder in
/// no manager leaves the choice to the place of the object. The Location has
/// followed the holder already. This does not bring the object into the scene.
#[cfg(native_stubs)]
pub(super) fn join_holder(reader: &mut Reader, guid: u64, holder: u64) {
    let destination = |reader: &Reader| {
        let state = reader.world.get(reader.world.handle_for_guid(guid)?)?;
        if state.spatial.sim || state.location.is_none() {
            return None;
        }
        let global = reader.global_object_group;
        let mut manager = super::manager_of_object(reader, holder)?;
        if manager == 0 {
            let routing = reader.routing.as_ref();
            let position = reader.world.transform_pose(guid)?.position;
            manager = manager_for_position(global, &reader.lot_ids, routing, 0, position)?;
        }
        if state.spatial.steering {
            manager = match state.spatial.steering_kind {
                1 | 4 | 5 => global,
                _ if keeps_manager(state, manager == global)? => return None,
                _ => manager,
            };
        }
        (manager != 0).then_some(manager)
    };
    let Some(manager) = destination(reader) else {
        return;
    };
    let Some(children) = joining_children(reader, guid, manager) else {
        return;
    };
    let own = (super::manager_of_object(reader, guid) != Some(manager)).then_some(guid);
    reader.unmanaged.remove(&guid);
    for id in own.into_iter().chain(children) {
        let object = (reader.world.handle_for_guid(id)).and_then(|handle| reader.world.get(handle));
        let Some(location) = object.and_then(|object| object.location) else {
            continue;
        };
        if !reader.dynamic.contains_key(&id) {
            if reader.world.set_placement(id, manager, location).is_some() {
                super::lot_roster::transfer_saved(reader, id, manager);
            }
        } else if !super::lot_roster::transfer_created(reader, id, manager) {
            super::record_unimplemented_in(reader, "Slots_AttachToSlotImpl");
        }
    }
}

#[cfg(native_stubs)]
pub(super) fn set_position(
    reader: &mut Reader,
    guid: u64,
    handle: u32,
    requested: [f32; 3],
) -> Option<()> {
    let state = reader.world.get(handle)?;
    if state.transform.is_none() {
        return Some(());
    }
    if !requested.into_iter().all(f32::is_finite) {
        return None;
    }
    if state.transform?.parent.is_some() {
        return edit::position(reader, guid, requested);
    }
    let current = state.world_transform()?;
    let position = current.translated_position(requested);
    let moved = current.position != position;
    let changed = current.position != requested;
    let dynamic = reader.dynamic.contains_key(&guid);
    let before = subtree_insertions(reader, guid);
    let pose = reader.world.transform_pose(guid);
    let bases = child_bases(reader, guid);
    let mut updates = Vec::new();

    // Resolve the destination and validate the entire attachment chain before
    // committing a transform. A failed lot read leaves the old pose intact.
    if let Some(mut location) = state.location.filter(|_| moved || !state.spatial.sim) {
        let global = reader.global_object_group;
        let destination = manager_for_position(
            global,
            &reader.lot_ids,
            reader.routing.as_ref(),
            0,
            position,
        )?;
        let held = super::manager_of_object(reader, guid)?;
        let follows = keeps_manager(state, destination == global)?;
        let manager = if follows || held == 0 {
            held
        } else {
            destination
        };
        let resolved = reader.locations.get(&guid);
        let on_lot = resolved.is_some_and(|p| p.lot != 0);
        let refresh = moved
            || held != manager
            || if destination == global {
                on_lot
            } else {
                !resolved.is_some_and(|p| p.lot == destination && p.room.is_some())
            };
        if changed {
            location.flags &= !0x80;
        }
        if refresh {
            let (location, placed) =
                place_at(reader, guid, location, destination, position, follows)?;
            // The world rejects a non-finite Location. Refuse before any commit.
            if !location.x.is_finite() || !location.z.is_finite() {
                super::placement::trace("set_position", || {
                    format!("object={guid:016X} location={location:?} position={position:?}")
                });
                return None;
            }
            updates.push(Placement {
                guid,
                handle,
                pose,
                location,
                placed,
                group: if held == manager {
                    state.group
                } else {
                    manager
                },
                join: held != manager,
            });
        }
        if !follows && manager != 0 {
            collect_children(reader, guid, manager, &mut updates)?;
        }
    }
    if dynamic {
        reader
            .world
            .set_dynamic_position(handle, requested)
            .then_some(())?;
    } else {
        reader.world.set_saved_position(guid, requested)?;
    }
    reader.list_again(guid);
    if moved {
        reindex_moved(reader, before);
    }
    let root_changed = updates.first().is_some_and(|p| p.guid == guid);
    let placed = !updates.is_empty();
    for update in updates {
        update.apply(reader);
    }
    if moved || placed {
        place_children(reader, guid);
    }
    if moved && !root_changed {
        pose_changed(reader, guid, pose, false);
    }
    if moved || root_changed {
        register_again(reader, bases);
    }
    if moved {
        reader
            .sounds
            .place_owner(guid, crate::object_audio::audio_position(position));
    }
    Some(())
}

#[cfg(native_stubs)]
struct Placement {
    guid: u64,
    handle: u32,
    /// The world pose before the move.
    pose: Option<NativeWorldPose>,
    group: u64,
    location: NativeLocation,
    placed: Option<SavedPlacedLocation>,
    join: bool,
}

#[cfg(native_stubs)]
impl Placement {
    fn apply(self, reader: &mut Reader) {
        let guid = self.guid;
        reader
            .world
            .set_placement(guid, self.group, self.location)
            .expect("validated object with Location");
        if let Some(placed) = self.placed {
            reader.locations.insert(guid, placed);
        } else {
            reader.locations.remove(&guid);
        }
        if self.join {
            if let Some(dynamic) = reader.dynamic.get_mut(&guid) {
                reader.manager_adds += 1;
                dynamic.manager = Some(self.group);
                dynamic.manager_order = reader.manager_adds;
            } else {
                super::lot_roster::transfer_saved(reader, guid, self.group);
            }
            super::index_managed_body(reader, self.handle, guid);
            reindex(reader, guid);
        }
        pose_changed(reader, guid, self.pose, self.join);
    }
}

/// Why a created object has no place on the lot of its manager.
#[cfg(native_stubs)]
fn created_place_error(lot: u64, position: [f32; 3], location: NativeLocation) -> String {
    use anyhow::Context;
    let placed = crate::save_resource_scope::active_package().and_then(|package| {
        let package = package.context("no active save")?;
        crate::save_handles::object_location_on_lot(&package, lot, position, location)
    });
    let error = placed.err().map(|error| format!("{error:#}"));
    format!("created lot={lot:016X} error={error:?}")
}

/// A manager accepted a created object at `position`: its Location takes the
/// lot, floor and room there. Beside the lot it takes the lot alone and stays
/// on no floor and in no room. Without a readable lot it stays unplaced.
#[cfg(native_stubs)]
pub(super) fn locate_added(reader: &mut Reader, guid: u64, manager: u64, position: [f32; 3]) {
    let global = reader.global_object_group;
    if manager == global {
        return;
    }
    let Some(object) = reader
        .world
        .handle_for_guid(guid)
        .and_then(|handle| reader.world.get(handle))
    else {
        return;
    };
    let Some(location) = object.location else {
        return;
    };
    let group = object.group;
    let beside = crate::save_resource_scope::active_package()
        .ok()
        .flatten()
        .and_then(|package| crate::save_handles::lot_frame_holds(&package, manager, position).ok())
        == Some(false);
    if beside {
        let placed = SavedPlacedLocation {
            lot: manager,
            level: location.level,
            room: Some(-1),
        };
        reader.locations.insert(guid, placed);
        return;
    }
    let Some((mut location, Some(placed))) = location_at(
        location,
        manager,
        global,
        wall_fit::foot(reader, guid, position),
        false,
    ) else {
        let check = created_place_error(manager, position, location);
        super::refuse_place_in(reader, "OnObjectLotUpdate", guid, &check);
        return;
    };
    wall_fit::locate(reader, guid, manager, position, &mut location);
    if reader.world.set_placement(guid, group, location).is_some() {
        reader.locations.insert(guid, placed);
    }
}

/// The Location of an object that hangs on nothing, once its pose is at
/// `position` on `lot` or, for the global manager, outside every lot. There it
/// loses the floor that it had on a lot.
#[cfg(native_stubs)]
fn place_at(
    reader: &Reader,
    guid: u64,
    mut location: NativeLocation,
    lot: u64,
    position: [f32; 3],
    follows: bool,
) -> Option<(NativeLocation, Option<SavedPlacedLocation>)> {
    let resolved = reader.locations.get(&guid);
    let on_lot = match resolved {
        Some(placed) => placed.lot != 0,
        None => {
            let group = reader.world.get(reader.world.handle_for_guid(guid)?)?.group;
            location.level != i32::MAX && reader.lot_ids.contains(&group)
        }
    };
    if let Some(placed) = resolved.filter(|_| !on_lot) {
        location.level = placed.level;
    }
    let global = reader.global_object_group;
    let point = wall_fit::foot(reader, guid, position);
    let (mut location, placed) = location_at(location, lot, global, point, on_lot)?;
    if lot != global {
        wall_fit::locate(reader, guid, lot, position, &mut location);
    }
    // A location that left a lot must explicitly report the outside room. An
    // inventory object with no known lot stays unplaced.
    let placed = placed.or_else(|| {
        (on_lot || resolved.is_some() || follows)
            .then(|| SavedPlacedLocation::outside(location.level))
    });
    Some((location, placed))
}

/// Takes the Location from the world point of an object that hangs on nothing,
/// as TS3W does whenever its pose is set. Its manager stays: a book from an
/// inventory that a Sim puts down still belongs to the global one. Only
/// `Objects_SetPosition` changes that. The error names the check that could
/// not decide the place, which then stays the old one: the name it is counted
/// under and the detail for the trace.
#[cfg(native_stubs)]
pub(super) fn relocate(
    reader: &mut Reader,
    guid: u64,
) -> Result<Option<SavedPlacedLocation>, (&'static str, String)> {
    let failed = |entry, check: &str| (entry, check.to_owned());
    let handle = reader.world.handle_for_guid(guid);
    let Some(object) = handle.and_then(|handle| reader.world.get(handle)) else {
        return Ok(None);
    };
    let Some(location) = object.location else {
        return Ok(None);
    };
    let (group, sim) = (object.group, object.spatial.sim);
    let position = object.world_position();
    let position = position.ok_or_else(|| failed("OnObjectLotUpdate_Pose", "no_pose"))?;
    let global = reader.global_object_group;
    let lot = manager_at(global, reader.routing.as_ref(), position)
        .map_err(|check| ("OnObjectLotUpdate_Lot", check))?;
    let (location, placed) =
        place_at(reader, guid, location, lot, position, sim).ok_or_else(|| {
            let check = format!("floor lot={lot:016X}");
            ("OnObjectLotUpdate_Floor", check)
        })?;
    let set = reader.world.set_placement(guid, group, location);
    set.ok_or_else(|| failed("OnObjectLotUpdate_Location", "location"))?;
    Ok(placed)
}

/// Everything attached to a moved object copies its lot, level and room, a
/// parent before its children, and takes the point from its own pose.
#[cfg(native_stubs)]
pub(super) fn place_children(reader: &mut Reader, root: u64) {
    let direct = reader.world.children(root);
    let direct: Vec<_> = direct.map(|child| child.guid).collect();
    let mut pending = vec![root];
    while let Some(owner) = pending.pop() {
        let children = reader.world.children(owner);
        let children: Vec<_> = children.map(|child| child.guid).collect();
        for guid in children {
            let placed = {
                let handle = reader.world.handle_for_guid(guid);
                let object = handle.and_then(|handle| reader.world.get(handle));
                object.and_then(|object| reader.location_fields(object, object.location?))
            };
            if let Some(placed) = placed {
                let left = reader.locations.get(&guid);
                if left.is_some_and(|left| left.lot != 0 && left.lot != placed.lot) {
                    leave_lot(reader, guid);
                }
                reader.locations.insert(guid, placed);
            }
            pending.push(guid);
        }
    }
    for child in direct {
        super::slot_links::follow_holder(reader, child);
    }
}

#[cfg(native_stubs)]
pub(super) fn leave_lot(reader: &mut Reader, guid: u64) {
    let world = &mut reader.world;
    let object = world.handle_for_guid(guid).and_then(|h| world.get(h));
    let place = object.and_then(|object| Some((object.group, object.location?)));
    if let Some((group, mut location)) = place {
        super::clear_lot_place(&mut location);
        let _ = world.set_placement(guid, group, location);
    }
}

/// Walls or floors of a lot changed under its objects. None of them moved, but
/// one that now stands on another level or in another room takes its Location
/// again. An attached object follows its root, and a route locates its
/// follower with every step.
#[cfg(native_stubs)]
pub(super) fn refresh_rooms(reader: &mut Reader, lot: u64) -> anyhow::Result<()> {
    use anyhow::Context;
    let package = crate::save_resource_scope::active_package()?.context("missing lot package")?;
    let rooms = crate::save_handles::RoomLocator::read(&package, lot)?;
    let mut updates = Vec::new();
    for (&guid, placed) in reader.locations.iter().filter(|(_, p)| p.lot == lot) {
        if reader.routes.followers.contains_key(&guid) {
            continue;
        }
        let Some(handle) = reader.world.handle_for_guid(guid) else {
            continue;
        };
        let Some(object) = reader.world.get(handle) else {
            continue;
        };
        let (Some(location), Some(pose)) = (object.location, object.world_transform()) else {
            continue;
        };
        if object.transform.is_some_and(|t| t.parent.is_some()) {
            continue;
        }
        // The slot child of an object that went with the building keeps its
        // local position, far from the lot, until something places it.
        if !crate::save_handles::lot_frame_holds(&package, lot, pose.position)? {
            continue;
        }
        let (location, room) = rooms.locate(pose.position, location).with_context(|| {
            format!(
                "object {guid:016X} catalog {:?} at {:?} level {}",
                object.catalog, pose.position, placed.level
            )
        })?;
        if (placed.level, placed.room) == (location.level, Some(room)) {
            continue;
        }
        updates.push(Placement {
            guid,
            handle,
            pose: reader.world.transform_pose(guid),
            group: object.group,
            location,
            placed: Some(SavedPlacedLocation {
                lot,
                level: location.level,
                room: Some(room),
            }),
            join: false,
        });
    }
    updates.sort_unstable_by_key(|update| update.guid);
    for update in updates {
        let (bases, guid) = (child_bases(reader, update.guid), update.guid);
        update.apply(reader);
        place_children(reader, guid);
        register_again(reader, bases);
    }
    // The original registers every object that stands on a rebuilt lot again,
    // also the vehicles that have left their footprints behind.
    let on_lot = reader.locations.iter().filter(|(_, p)| p.lot == lot);
    let mut vehicles: Vec<_> = on_lot
        .map(|(&guid, _)| guid)
        .filter(|&guid| is_loose_vehicle(reader, guid))
        .collect();
    vehicles.sort_unstable();
    for guid in vehicles {
        carry_shapes(reader, guid);
    }
    Ok(())
}

/// The slot children of `root` that a change to `manager` takes along.
#[cfg(native_stubs)]
pub(super) fn joining_children(reader: &Reader, root: u64, manager: u64) -> Option<Vec<u64>> {
    let children = |id, out: &mut Vec<u64>| {
        out.extend(
            reader
                .world
                .children(id)
                .filter(|c| {
                    c.location.is_some()
                        && !c.spatial.sim
                        && !reader.routes.followers.contains_key(&c.guid)
                })
                .map(|c| c.guid),
        );
    };
    let joins = |guid| {
        Some(
            !reader.unmanaged.contains_key(&guid)
                && super::manager_of_object(reader, guid)? != manager,
        )
    };
    super::manager_joiners(root, children, joins)
}

/// A manager visits attached children with Location in slot insertion order.
/// Their room is inherited from the root. A child leaving the lot must also
/// lose its own stored level, which becomes visible after detachment.
#[cfg(native_stubs)]
fn collect_children(
    reader: &Reader,
    root: u64,
    manager: u64,
    updates: &mut Vec<Placement>,
) -> Option<()> {
    for guid in joining_children(reader, root, manager)? {
        let handle = reader.world.handle_for_guid(guid)?;
        let mut location = reader.world.get(handle)?.location?;
        let lot = reader.locations.get(&guid).map_or(0, |p| p.lot);
        let on_lot = lot != 0;
        let (location, placed) = if manager == reader.global_object_group {
            let (location, _) = location_at(location, manager, manager, [0.; 3], on_lot)?;
            (location, Some(SavedPlacedLocation::outside(location.level)))
        } else {
            if on_lot && lot != manager {
                super::clear_lot_place(&mut location);
            }
            (location, None)
        };
        if !location.x.is_finite() || !location.z.is_finite() {
            return None;
        }
        updates.push(Placement {
            guid,
            handle,
            pose: reader.world.transform_pose(guid),
            group: manager,
            location,
            placed,
            join: true,
        });
    }
    Some(())
}

#[cfg(native_stubs)]
fn location_at(
    mut location: NativeLocation,
    destination: u64,
    global: u64,
    position: [f32; 3],
    on_lot: bool,
) -> Option<(NativeLocation, Option<SavedPlacedLocation>)> {
    if destination == global {
        if on_lot {
            super::clear_lot_place(&mut location);
        }
        return Some((location, None));
    }
    let package = crate::save_resource_scope::active_package().ok()??;
    let (location, room) =
        crate::save_handles::object_location_on_lot(&package, destination, position, location)
            .ok()?;
    Some((
        location,
        Some(SavedPlacedLocation {
            lot: destination,
            level: location.level,
            room: Some(room),
        }),
    ))
}

#[cfg(test)]
mod tests {
    use super::facing;

    #[cfg(native_stubs)]
    #[test]
    fn a_footprint_lag_is_noted_once_past_the_threshold() {
        use super::{note_footprint_lag, FootprintLag};
        let mut lag = std::collections::HashMap::new();
        // Within 0.5 m nothing is noted; the first base stays.
        let near = note_footprint_lag(&mut lag, 7, "route", None, [1., 0., 1.], [1.3, 5., 1.3]);
        assert_eq!(near, None);
        assert_eq!(lag[&7], FootprintLag::Base([1., 0., 1.]));
        let far = note_footprint_lag(&mut lag, 7, "route", None, [1.3, 5., 1.3], [4., 0., 5.]);
        assert_eq!(
            far.as_deref(),
            Some(
                "ROUTE_NOTE stage=footprint_lag owner=0000000000000007 via=route \
                 registered=1,0,1 pose=4,0,5 distance=5"
            )
        );
        assert_eq!(
            note_footprint_lag(&mut lag, 7, "slot", None, [4., 0., 5.], [9., 0., 9.]),
            None
        );
        // A carried owner compares with its registered pose.
        let carried = note_footprint_lag(
            &mut lag,
            8,
            "slot",
            Some([0., 0., 0.]),
            [5., 0., 5.],
            [0., 0., 0.4],
        );
        assert_eq!(carried, None);
        let carried = note_footprint_lag(
            &mut lag,
            8,
            "slot",
            Some([0., 0., 0.]),
            [5., 0., 5.],
            [0., 0., 0.6],
        );
        assert!(carried.is_some_and(|line| line.contains("via=slot registered=0,0,0 pose=0,0,0.6")));
    }
    use oh_world::native_objects::rotate_vector;

    #[test]
    fn facing_uses_world_up_and_preserves_pitch() {
        for input in [
            [0., 0., 5.],
            [1., 0., 0.],
            [0., 0., -2.],
            [-3., 4., 0.],
            [4., -3., -5.],
        ] {
            let q = facing(input).unwrap();
            let axis = rotate_vector(q, [0., 0., 1.]);
            let length = input.into_iter().map(|v| v * v).sum::<f32>().sqrt();
            for (actual, source) in axis.into_iter().zip(input) {
                assert!((actual - source / length).abs() < 1.0e-6);
            }
            assert!(rotate_vector(q, [1., 0., 0.])[1].abs() < 1.0e-6);
        }
        assert!(facing([0.; 3]).is_none());
        assert!(facing([0., 1., 0.]).is_none());
        assert!(facing([f32::NAN, 0., 1.]).is_none());
    }

    #[cfg(native_stubs)]
    #[test]
    fn a_nearly_edge_on_base_pose_is_singular() -> anyhow::Result<()> {
        use super::super::*;
        use super::rigid_step;
        // Turned by `angle` about the local X axis.
        let tilted = |guid, angle: f32| {
            let mut object = body(guid, [3., 0., 4.]);
            let (s, c) = (angle / 2.).sin_cos();
            object.transform.as_mut().unwrap().rotation = [s, 0., 0., c];
            object
        };
        let world = NativeObjects::from_saved([
            tilted(1, 1.5701),
            tilted(2, std::f32::consts::FRAC_PI_2),
            tilted(3, 1.5),
            tilted(4, 0.),
        ])?;
        let at = |guid| world.world_pose(guid).unwrap();
        assert!(rigid_step(at(1), at(4)).is_none());
        assert!(rigid_step(at(2), at(4)).is_none());
        assert!(rigid_step(at(3), at(4)).is_some());
        // An edge-on new pose only collapses the projection.
        assert!(rigid_step(at(4), at(2)).is_some());
        Ok(())
    }

    #[cfg(native_stubs)]
    #[test]
    fn matrix_edits_are_atomic_and_keep_the_existing_slot() -> anyhow::Result<()> {
        use super::super::*;
        use oh_world::native_objects::NativeParent;
        let _guard = TEST_WORLD
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let link = NativeParent {
            guid: 1,
            slot_hash: 4,
            flags: [1, 0],
        };
        let mut root = body(1, [5., 1., 9.]);
        root.spatial.slots = true;
        let mut child = body(2, [0.; 3]);
        child.transform.as_mut().unwrap().parent = Some(link);
        let frame = [[1., 0., 0., 0.], [0., 1., 0., 2.], [0., 0., 1., 0.]];
        let world = NativeObjects::from_saved_with_slots([root, child], [((1, 4), frame)])?;
        let mounted =
            SavedNativeReader::mount(world, [], Vec::new(), 23, Vec::new(), HashMap::new(), None)?;
        let pack = |x: f32, y: f32, z: f32| {
            let rows = [
                [-1., 0., 0., 0.],
                [0., 1., 0., 0.],
                [0., 0., -1., 0.],
                [x, y, z, 1.],
            ];
            let bytes = rows
                .into_iter()
                .flatten()
                .flat_map(f32::to_le_bytes)
                .collect::<Vec<_>>();
            <[u8; 64]>::try_from(bytes).unwrap()
        };
        let close = |a: [f32; 3], b: [f32; 3]| {
            for (x, y) in a.into_iter().zip(b) {
                assert!((x - y).abs() < 1.0e-5, "{a:?} != {b:?}")
            }
        };
        set_object_transform(2, pack(9., 6., 12.));
        close(object_position(2), [9., 6., 12.]);
        close(object_forward(2), [0., 0., -1.]);
        assert_eq!(parent_id(2), 1);
        assert_eq!(with_object(2, |o| o.location.unwrap().flags), Some(0));
        set_object_transform(1, pack(10., 1., 9.));
        close(object_position(2), [6., 6., 6.]);
        set_object_rotation(2, 0.);
        close(object_forward(2), [0., 0., 1.]);
        close(object_position(2), [6., 6., 6.]);
        set_object_position(2, [3., 4., 5.]);
        close(object_position(2), [3., 4., 5.]);
        close(object_forward(2), [0., 0., 1.]);
        assert_eq!(
            with_object(2, |o| o.transform.unwrap().parent),
            Some(Some(link))
        );
        assert_eq!(with_object(2, |o| o.location.unwrap().flags), Some(0x10));
        assert!(mounted.unsupported_calls()?.is_empty());
        Ok(())
    }

    #[cfg(native_stubs)]
    #[test]
    fn leaving_a_lot_clears_local_state_and_preserves_other_flags() {
        use super::NativeLocation;
        let old = NativeLocation {
            flags: 0x3090,
            x: 1.,
            z: 2.,
            level: 3,
        };
        let (location, placed) = super::location_at(old, 23, 23, [3., 2., 1.], true).unwrap();
        assert_eq!(
            location,
            NativeLocation {
                flags: 0x10,
                x: 0.,
                z: 0.,
                level: i32::MAX
            }
        );
        assert_eq!(placed, None);
    }

    #[cfg(native_stubs)]
    fn body(guid: u64, position: [f32; 3]) -> super::super::NativeObjectState {
        use super::super::*;
        use oh_world::native_objects::NativeSpatialComponents;
        NativeObjectState {
            guid,
            group: 23,
            group_origin: [0.; 3],
            group_heading: 0.,
            destination_frame: Some(Default::default()),
            spatial: NativeSpatialComponents {
                sim: true,
                physics_visible_for_los: Some(true),
                query_visible: true,
                ..Default::default()
            },
            lighting_dimmer: None,
            sacs: false,
            audio: false,
            catalog: None,
            preset: None,
            visual: None,
            slot_resource: None,
            managed_record: Some(guid as u32),
            transform: Some(NativeTransform {
                position,
                rotation: [0., 0., 0., 1.],
                parent: None,
            }),
            location: Some(NativeLocation {
                flags: 0x80,
                x: 0.,
                z: 0.,
                level: i32::MAX,
            }),
        }
    }

    #[cfg(native_stubs)]
    #[test]
    fn leaving_a_saved_lot_changes_manager_once_and_invalid_input_preserves_the_move(
    ) -> anyhow::Result<()> {
        use super::super::*;
        let _guard = TEST_WORLD
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut object = body(4, [3., 1., 3.]);
        object.group = 99;
        object.spatial.sim = false;
        object.location = Some(NativeLocation {
            flags: 0x3090,
            x: 1.,
            z: 2.,
            level: 3,
        });
        let mounted = SavedNativeReader::mount(
            NativeObjects::from_saved([object])?,
            [],
            Vec::new(),
            23,
            Vec::new(),
            HashMap::from([(
                4,
                SavedPlacedLocation {
                    lot: 99,
                    level: 3,
                    room: Some(8),
                },
            )]),
            Some(crate::saved_world_routing::routing_fixture(0, false)),
        )?;
        {
            let mut readers = READERS.lock().unwrap();
            readers.active.as_mut().unwrap().lot_ids.insert(99);
        }
        assert_eq!(object_manager_id(4), 99);
        set_object_position(4, DETACHED_POSITION);
        assert_eq!(object_position(4), DETACHED_POSITION);
        assert_eq!(object_manager_id(4), 23);
        assert_eq!(object_location(4), Some((0, i32::MAX, -1)));
        assert_eq!(
            with_object(4, |s| (s.group, s.location.unwrap().flags)),
            Some((23, 0x10))
        );
        let revisions = || {
            let readers = READERS.lock().unwrap();
            let r = readers.active.as_ref().unwrap();
            (r.manager_adds, r.query_revision, r.world.revision())
        };
        let first = revisions();
        assert_eq!(first.0, 1);
        set_object_position(4, DETACHED_POSITION);
        assert_eq!(first, revisions());
        assert!(mounted.unsupported_calls()?.is_empty());
        set_object_position(4, [f32::NAN, 1., 0.]);
        assert_eq!(first, revisions());
        assert_eq!(object_position(4), DETACHED_POSITION);
        assert!(mounted
            .unsupported_calls()?
            .contains_key("Objects_SetPosition"));
        Ok(())
    }

    #[cfg(native_stubs)]
    #[test]
    fn a_root_without_a_finite_location_is_refused_before_moving() -> anyhow::Result<()> {
        use super::super::*;
        let _guard = TEST_WORLD
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut object = body(5, [3., 1., 3.]);
        object.spatial.sim = false;
        object.location = Some(NativeLocation {
            flags: 0,
            x: f32::NAN,
            z: 0.,
            level: i32::MAX,
        });
        let mounted = SavedNativeReader::mount(
            NativeObjects::from_saved([object])?,
            [],
            Vec::new(),
            23,
            Vec::new(),
            HashMap::new(),
            Some(crate::saved_world_routing::routing_fixture(0, false)),
        )?;
        set_object_position(5, [4., 1., 3.]);
        assert_eq!(object_position(5), [3., 1., 3.]);
        assert!(mounted
            .unsupported_calls()?
            .contains_key("Objects_SetPosition"));
        Ok(())
    }

    #[cfg(native_stubs)]
    #[test]
    fn saved_motion_updates_location_spatial_order_and_cached_queries() -> anyhow::Result<()> {
        use super::super::*;
        let _guard = TEST_WORLD
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let old = [3., 2., 3.];
        let new = [9., 2., 9.];
        let world = NativeObjects::from_saved([body(1, old), body(2, new)])?;
        let mounted = SavedNativeReader::mount(
            world,
            [],
            Vec::new(),
            23,
            Vec::new(),
            HashMap::new(),
            Some(crate::saved_world_routing::routing_fixture(0, false)),
        )?;
        assert!(begin_initialization(mounted.handle));
        assert!(begin_pending_adds(mounted.handle));
        assert_eq!(set_human_spatial(1), 1);
        assert_eq!(set_human_spatial(2), 1);
        let nearby = |point| {
            QueryCandidates::from_reader(|reader, candidates| {
                range_candidates_cached(reader, point, 0.25, candidates);
            })
            .unwrap()
            .confirmed
        };
        assert_eq!(nearby(old), [1]);
        assert_eq!(nearby(new), [2]);
        assert_eq!(object_display_position(1), old);
        set_object_position(1, new);
        assert_eq!(object_position(1), new);
        assert_eq!(object_display_position(1), new);
        assert!(nearby(old).is_empty());
        assert_eq!(nearby(new), [1, 2]);
        set_object_forward(2, [10., 0., 0.]);
        assert_eq!(nearby(new), [2, 1]);
        set_object_forward(1, [0., 0., 1.]);
        assert_eq!(nearby(new), [2, 1]);
        assert_eq!(object_manager_id(1), 23);
        assert_eq!(object_location(1), Some((0, i32::MAX, -1)));
        assert_eq!(with_object(1, |s| s.location.unwrap().flags), Some(0x10));
        assert!((object_forward(2)[0] - 1.).abs() < 1.0e-6);
        remove_object_from_manager(1);
        // The files of the lot list both objects for as long as it is open.
        let undrawn = || super::super::scene_entry::suppressed_models(&[1, 2]);
        assert_eq!(undrawn(), Some(vec![]));
        assert_eq!(destroy_saved(1)?, Some(true));
        assert_eq!(destroy_saved(1)?, None);
        assert_eq!(undrawn(), Some(vec![1]));
        assert_eq!(object_display_position(1), [0.; 3]);
        assert_eq!(nearby(new), [2]);
        assert!(mounted.unsupported_calls()?.is_empty());
        Ok(())
    }
}
