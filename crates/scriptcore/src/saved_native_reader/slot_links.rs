//! Slot membership and updates derived from a change of Transform parent.

#[cfg(native_stubs)]
use super::{NativeObjects, READERS};
use super::{Reader, SavedPlacedLocation};

#[cfg(native_stubs)]
mod attach;
#[cfg(native_stubs)]
pub(super) mod beside;
#[cfg(native_stubs)]
mod clearance;
#[cfg(native_stubs)]
pub(super) use clearance::tool_slots;
#[cfg(native_stubs)]
mod placement;
#[cfg(all(test, native_stubs))]
pub(super) use attach::show_frame;
#[cfg(native_stubs)]
pub(super) use attach::{
    advance, attach, attach_bone_in, attach_to_joint, follow_holder, follow_saved_bones,
    refresh_owner, restore_attachment, Joint, NO_BONE,
};
#[cfg(native_stubs)]
pub(crate) use attach::{attach_bone, attach_to_slot, attach_with_offset, set_rig};
#[cfg(native_stubs)]
pub(crate) use placement::can_attach;

#[cfg(native_stubs)]
fn child_words(world: &NativeObjects, owner: u64, name: u32) -> Vec<u32> {
    world
        .slot_children(owner, name)
        .flat_map(|id| [id as u32, (id >> 32) as u32])
        .collect()
}

/// The Mono result marshaler consumes a word count and pairs of little-endian words.
#[cfg(native_stubs)]
pub(crate) fn children(owner: u64, name: u32) -> *mut core::ffi::c_void {
    with_children(|world| crate::slots::allocate_words(&child_words(world, owner, name)))
}

/// The original engine ABI counts GUIDs, not individual 32-bit words.
#[cfg(native_stubs)]
pub(crate) fn native_children(owner: u64, name: u32) -> *mut core::ffi::c_void {
    with_children(|world| {
        let ids = world.slot_children(owner, name).collect::<Vec<_>>();
        crate::native::safearray::allocate(&ids)
    })
}

#[cfg(native_stubs)]
fn with_children(
    encode: impl FnOnce(&NativeObjects) -> anyhow::Result<*mut core::ffi::c_void>,
) -> *mut core::ffi::c_void {
    let Ok(mut readers) = READERS.lock() else {
        return core::ptr::null_mut();
    };
    let Some(reader) = readers.active.as_mut() else {
        return core::ptr::null_mut();
    };
    encode(&reader.world).unwrap_or_else(|_| {
        super::record_unimplemented_in(reader, "Slots_GetChildrenImpl");
        core::ptr::null_mut()
    })
}

/// The room of the chosen definition at an object's own Location. A location
/// with a recomputed local position uses the current lot placement.
#[cfg(native_stubs)]
pub(super) fn own_room(
    reader: &Reader,
    object: &super::NativeObjectState,
    lot: u64,
    location: super::NativeLocation,
    definition: i32,
) -> Option<i16> {
    use oh_formats::lot::rooms;
    let local = if location.flags & 0x80 == 0 {
        [location.x, location.z]
    } else {
        let placement = reader
            .routing
            .as_ref()?
            .lots
            .iter()
            .find(|p| p.id() == lot)?;
        let [x, _, z] = placement.world_to_local(object.world_position()?);
        [x, z]
    };
    let lowest = crate::save_handles::lot_lowest_level(lot)?;
    // A point outside the room grid is in room 0.
    let Ok(layer) = u32::try_from(location.level.checked_sub(lowest)?) else {
        return Some(0);
    };
    crate::save_resource_scope::with_resource(&rooms::definition_key(lot, definition), |bytes| {
        Ok(rooms::parse(bytes)?.room(local, layer).unwrap_or(0))
    })
    .ok()?
}

/// Returns to the object's own Location without moving it to another manager.
fn own_location(reader: &Reader, guid: u64) -> Option<SavedPlacedLocation> {
    let object = reader.world.get(reader.world.handle_for_guid(guid)?)?;
    let location = object.location?;
    if location.level == i32::MAX {
        return None;
    }
    let lot = object.group;
    // A Sim managed globally may have its own on-lot Location.
    #[cfg(native_stubs)]
    let lot = if lot == reader.global_object_group && object.spatial.sim {
        super::manager_for_position(
            lot,
            &reader.lot_ids,
            reader.routing.as_ref(),
            0,
            object.world_position()?,
        )?
    } else {
        lot
    };
    if !reader.lot_ids.contains(&lot) {
        return None;
    }
    let level = location.level;
    #[cfg(native_stubs)]
    use oh_formats::lot::rooms::LOCATION;
    #[cfg(native_stubs)]
    let room = own_room(reader, object, lot, location, LOCATION);
    #[cfg(not(native_stubs))]
    let room = None;
    Some(SavedPlacedLocation { lot, level, room })
}

#[cfg(native_stubs)]
pub(super) fn release_children(reader: &mut Reader, owner: u64) -> anyhow::Result<()> {
    use anyhow::Context;

    let bases = super::motion::shape_bases(reader, owner);
    let former = beside::before_release(reader, owner);
    // The children get no new pose here, so each keeps the Location that it
    // had with its parent.
    let mut places: std::collections::HashMap<_, _> = reader
        .world
        .children(owner)
        .filter_map(|child| {
            let placed = reader.locations.get(&child.guid)?;
            Some((child.guid, SavedPlacedLocation { ..*placed }))
        })
        .collect();
    let children = reader
        .world
        .release_children(owner)
        .context("cannot release the destroyed object's slot links")?;
    for guid in children {
        propagate(reader, guid, places.remove(&guid), false);
    }
    beside::after_release(reader, former);
    let below = bases.into_iter().filter(|&(id, _)| id != owner).collect();
    super::motion::register_again(reader, below);
    Ok(())
}

/// Names a release after which the original writes no world pose back: the
/// local pose becomes the world pose until something places the object.
/// OpenHood leaves the object at its static place.
#[cfg(native_stubs)]
pub(super) fn trace_unplaced(reader: &Reader, guid: u64, via: &str) {
    if super::sacs::query_trace() {
        if let Some(line) = unplaced_line(reader, guid, via) {
            eprintln!("{line}");
        }
    }
}

#[cfg(native_stubs)]
pub(super) fn unplaced_line(reader: &Reader, guid: u64, via: &str) -> Option<String> {
    let world = &reader.world;
    let local = world.get(world.handle_for_guid(guid)?)?.transform?;
    let link = local.parent?;
    Some(format!(
        "SLOTS_UNPLACED via={via} object={guid:016X} parent={:016X} slot={:08X} local={:?} static={:?}",
        link.guid,
        link.slot_hash,
        local.position,
        world.transform_pose(guid).map(|pose| pose.position)
    ))
}

pub(super) fn detach(reader: &mut Reader, guid: u64) -> Option<bool> {
    #[cfg(native_stubs)]
    let bases = super::motion::shape_bases(reader, guid);
    if !reader.world.detach_from_parent(guid)? {
        return Some(false);
    }
    after_detach(reader, guid);
    #[cfg(native_stubs)]
    super::motion::register_again(reader, bases);
    Some(true)
}

fn after_detach(reader: &mut Reader, guid: u64) {
    #[cfg(native_stubs)]
    let placed = if reader.routing.is_some() {
        super::motion::relocate(reader, guid).unwrap_or_else(|(entry, check)| {
            super::refuse_place_in(reader, entry, guid, &check);
            // It has not moved, so the place it had with its parent is nearest.
            let held = reader.locations.get(&guid);
            let held = held.map(|placed| SavedPlacedLocation { ..*placed });
            held.or_else(|| own_location(reader, guid))
        })
    } else {
        own_location(reader, guid)
    };
    #[cfg(not(native_stubs))]
    let placed = own_location(reader, guid);
    propagate(reader, guid, placed, false);
}

fn propagate(reader: &mut Reader, guid: u64, placed: Option<SavedPlacedLocation>, blocked: bool) {
    // The new root can move the object even when it holds no entry of its own.
    reader.locations.moved(guid);
    reader.touch(guid);
    #[cfg(native_stubs)]
    {
        reader.particle_scene.forget_attachment(guid);
        reader.slot_joints.remove(&guid);
    }
    #[cfg(native_stubs)]
    let seasons = crate::resources::installed_product_flags() & 0x8000 != 0;
    #[cfg(not(native_stubs))]
    let seasons = false;
    let mut pending = vec![(guid, true, Some(blocked))];
    while let Some((id, location_changed, parent_snow)) = pending.pop() {
        #[cfg(native_stubs)]
        if location_changed {
            reader.beside.remove(&id);
        }
        let has_location = location_changed
            && reader
                .world
                .handle_for_guid(id)
                .and_then(|handle| reader.world.get(handle))
                .is_some_and(|object| object.location.is_some());
        if has_location {
            if let Some(location) = &placed {
                reader
                    .locations
                    .insert(id, SavedPlacedLocation { ..*location });
            } else {
                reader.locations.remove(&id);
            }
        }
        let snow = parent_snow.and_then(|blocked| {
            if reader.world.has_visual_state(id)
                && reader.world.inherit_parent_snow(id, None, blocked, seasons) == Some(true)
            {
                reader.world.snow_blocked(id)
            } else {
                None
            }
        });
        if has_location || snow.is_some() {
            pending.extend(
                reader
                    .world
                    .children(id)
                    .map(|child| (child.guid, has_location, snow)),
            );
        }
    }
}

#[cfg(test)]
pub(super) mod tests;
