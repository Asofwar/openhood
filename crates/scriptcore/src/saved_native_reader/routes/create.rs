//! Script-created routes share the handle table and planner of restored routes.

use std::sync::Arc;

use oh_formats::save_native::route::{Destination, DestinationShape, RouteGoal};
use oh_world::native_objects::{rotate_vector, NativeObjects, NativeTransform};

use super::super::{
    record_unimplemented, Reader, Readers, SavedPayload, SavedRoute, READERS, READER_SLOT_MASK,
};

#[cfg(test)]
mod tests;

pub(crate) fn create(follower: u64, path_type: u32) -> u32 {
    if follower == 0 {
        return 0;
    }
    register(|_, _| Some((SavedRoute::create(follower, path_type), None)))
}

pub(crate) fn copy(handle: u32, include_paths: bool) -> u32 {
    register(|reader, slot| {
        let &source = reader.object_handles.get(&handle)?;
        let SavedPayload::Route(route) = reader.payloads.get(source)?.as_ref()? else {
            return None;
        };
        let route = route.try_borrow().ok()?;
        let location = route
            .goal_ordinal()
            .and_then(|key| reader.routes.goal_locations.borrow().get(&key).cloned());
        Some((route.duplicate(slot, include_paths), location))
    })
}

type Registration = (
    SavedRoute,
    Option<crate::route_search::goal_adjustment::GoalLocation>,
);

fn register(build: impl FnOnce(&Reader, usize) -> Option<Registration>) -> u32 {
    let Ok(mut readers) = READERS.lock() else {
        return 0;
    };
    let Readers {
        active,
        last_object_slot,
        ..
    } = &mut *readers;
    let Some(reader) = active.as_mut() else {
        return 0;
    };
    let Some(id) = last_object_slot
        .checked_add(1)
        .filter(|id| *id <= READER_SLOT_MASK)
    else {
        // Handle ids are never reused; a zero handle would silently disable routing.
        super::super::record_unimplemented_in(reader, "Route_CreateRoute");
        return 0;
    };
    let slot = reader
        .routes
        .free_route_slots
        .last()
        .copied()
        .unwrap_or(reader.payloads.len());
    let Some((route, location)) = build(reader, slot) else {
        return 0;
    };
    let payload = SavedPayload::Route(Box::new(route).into());
    let handle = (payload
        .handle_tag()
        .expect("a route has a public handle tag")
        << 24)
        | id;
    if reader.routes.free_route_slots.pop().is_some() {
        reader.payloads[slot] = Some(payload);
    } else {
        reader.payloads.push(Some(payload));
    }
    if let Some(location) = location {
        reader
            .routes
            .goal_locations
            .get_mut()
            .insert(slot, location);
    }
    reader.object_handles.insert(handle, slot);
    *last_object_slot = id;
    handle
}

pub(in crate::saved_native_reader) fn recycle(reader: &mut Reader, slot: usize) {
    reader.routes.goal_locations.get_mut().remove(&slot);
    reader.routes.free_route_slots.push(slot);
}

/// Restored routes can point to a single goal ordinal. Reattach every owner
/// after copy-on-write, leaving the common single-owner case constant time.
fn edit(
    handle: u32,
    reset_rooms: bool,
    action: impl FnOnce(&mut RouteGoal, &NativeObjects, u64),
) -> bool {
    let Ok(mut readers) = READERS.lock() else {
        return false;
    };
    let Some(reader) = readers.active.as_mut() else {
        return false;
    };
    let Some(&slot) = reader.object_handles.get(&handle) else {
        return false;
    };
    let Some(SavedPayload::Route(route)) = &mut reader.payloads[slot] else {
        return false;
    };
    let route = route.get_mut();
    let key = route.goal_ordinal().unwrap_or(slot);
    let follower = route.follower();
    let goal = route.goal_for_edit(slot);
    let shared = Arc::strong_count(goal) > 1;
    action(Arc::make_mut(goal), &reader.world, follower);
    if shared {
        let edited = Arc::clone(goal);
        for payload in reader.payloads.iter_mut().flatten() {
            if let SavedPayload::Route(owner) = payload {
                if owner.get_mut().goal_ordinal() == Some(key) {
                    owner.get_mut().share_goal(&edited);
                }
            }
        }
    }
    if reset_rooms {
        reader.routes.goal_locations.get_mut().remove(&key);
    }
    true
}

pub(crate) fn clear(handle: u32) {
    edit(handle, false, |goal, _, _| goal.destinations.clear());
}

pub(crate) fn set_rooms(handle: u32, lot: u64, rooms: Option<Option<Vec<i32>>>, definition: i32) {
    let Some(rooms) = rooms else {
        return;
    };
    edit(handle, true, |goal, _, _| {
        let rooms = rooms.unwrap_or_default();
        goal.trailing_objects[0] = lot;
        if !rooms.is_empty() {
            goal.trailing_word = definition as u32;
        }
        // The saved representation stores the raw room words in a float array.
        goal.trailing_values = rooms
            .into_iter()
            .map(|room| f32::from_bits(room as u32))
            .collect();
    });
}

pub(crate) fn add(
    handle: u32,
    tag: u32,
    weight: f32,
    scores: Option<Option<Vec<f32>>>,
    mut shape: DestinationShape,
) -> bool {
    if matches!(shape, DestinationShape::Radial { target_id, .. } if is_pose_unreadable(target_id))
    {
        record_unimplemented(ADD_RADIAL);
        return false;
    }
    append(handle, tag, weight, scores, |world, _| {
        if let DestinationShape::Radial {
            target_id,
            center_point,
            cone_vector,
            ..
        } = &mut shape
        {
            if let Some(target) = target_pose(world, *target_id) {
                (*center_point, *cone_vector) = local_radial(target, *center_point, *cone_vector);
            }
        }
        shape
    })
}

pub(crate) struct SlotArray {
    pub(crate) slot_type: u32,
    pub(crate) snap: bool,
    pub(crate) target: u64,
    pub(crate) hashes: Option<Vec<u32>>,
    pub(crate) weights: Option<Option<Vec<f32>>>,
}

pub(crate) fn add_slots(
    handle: u32,
    tag: u32,
    weight: f32,
    scores: Option<Option<Vec<f32>>>,
    input: SlotArray,
) -> bool {
    // Reject missing names before the first edit creates a destination list.
    let (Some(hashes), Some(weights)) = (input.hashes, input.weights) else {
        return false;
    };
    if hashes.is_empty() {
        return false;
    }
    append(handle, tag, weight, scores, |_, follower| {
        let slots = match weights {
            Some(weights) if weights.len() == hashes.len() => {
                hashes.into_iter().zip(weights).collect()
            }
            _ => hashes.into_iter().map(|hash| (hash, 1.)).collect(),
        };
        DestinationShape::SlotArray {
            object_fields: [follower, input.target],
            slot_type: input.slot_type,
            flag: input.snap,
            slots,
        }
    })
}

fn append(
    handle: u32,
    tag: u32,
    weight: f32,
    scores: Option<Option<Vec<f32>>>,
    shape: impl FnOnce(&NativeObjects, u64) -> DestinationShape,
) -> bool {
    let Some(scores) = scores else {
        return false;
    };
    edit(handle, false, |goal, world, follower| {
        let mut score_function_weights = scores.unwrap_or_default();
        score_function_weights.resize(7, 0.0);
        goal.destinations.push(Destination {
            tag,
            weight,
            score_function_weights,
            shape: shape(world, follower),
        });
    })
}

const ADD_RADIAL: &str = "Route_AddRadialRangeDestination";

fn target_pose(world: &NativeObjects, guid: u64) -> Option<NativeTransform> {
    if guid == 0 {
        return None;
    }
    world.current_rigid_transform(guid)
}

/// The object has a Transform, but its place in the world is not known. A
/// goal around it would keep world coordinates that a search reads as local.
fn is_pose_unreadable(guid: u64) -> bool {
    let Ok(readers) = READERS.lock() else {
        return false;
    };
    readers.active.as_ref().is_some_and(|reader| {
        let object = reader.world.handle_for_guid(guid);
        let object = object.and_then(|handle| reader.world.get(handle));
        object.is_some_and(|object| object.transform.is_some())
            && target_pose(&reader.world, guid).is_none()
    })
}

fn local_radial(target: NativeTransform, center: [f32; 3], cone: [f32; 3]) -> ([f32; 3], [f32; 3]) {
    let [x, y, z, w] = target.rotation;
    let squared = (x * x + z * z) + (y * y + w * w);
    let mut inverse = reciprocal::estimate(squared);
    for _ in 0..2 {
        inverse *= 2.0 - inverse * squared;
    }
    let rotation = [-x, -y, -z, w].map(|value| value * inverse);
    // Rotate both points separately. Subtracting the translation first changes
    // the rounding of points near a candidate boundary.
    let translation = rotate_vector(rotation, target.position);
    let point = rotate_vector(rotation, center);
    let center = std::array::from_fn(|i| (0.0 - translation[i]) + point[i]);
    (center, rotate_vector(rotation, cone))
}

/// Match the reciprocal seed for the inverse orientation. Two refinements
/// can still leave a different low bit from division.
#[allow(unsafe_code)]
mod reciprocal {
    #[cfg(all(
        any(target_arch = "x86", target_arch = "x86_64"),
        target_feature = "sse"
    ))]
    pub(super) fn estimate(value: f32) -> f32 {
        #[cfg(target_arch = "x86")]
        use std::arch::x86::{_mm_cvtss_f32, _mm_rcp_ps, _mm_set1_ps};
        #[cfg(target_arch = "x86_64")]
        use std::arch::x86_64::{_mm_cvtss_f32, _mm_rcp_ps, _mm_set1_ps};
        // SAFETY: This target has SSE and all inputs are register values.
        unsafe { _mm_cvtss_f32(_mm_rcp_ps(_mm_set1_ps(value))) }
    }

    // APPROXIMATE: no hardware SSE reciprocal seed is available on this target.
    #[cfg(not(all(
        any(target_arch = "x86", target_arch = "x86_64"),
        target_feature = "sse"
    )))]
    pub(super) fn estimate(value: f32) -> f32 {
        value.recip()
    }
}
