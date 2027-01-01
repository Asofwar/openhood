//! Native state shared by the hand, eyedropper, demolition and blueprint tools.
//! The reader lock is always released before consulting the script handlers.

use super::{
    lot_roster, manager_for_position, manager_of_object, motion, routes::door_portals, slot_links,
    Reader, READERS,
};
use crate::{
    catalog_products, display_levels, game_locale,
    user_tools::{self, events, funds},
};
use oh_dbpf::Tgi;
use oh_world::native_objects::NativeTransform;
use std::{ffi::c_void, ptr};

mod blueprint;
mod gesture;
mod grid;
pub(crate) mod ground;
mod history;
#[cfg(test)]
pub(crate) mod mouse_tests;
mod on_wall;
mod parcel;
pub(crate) mod preview;
pub(super) mod scene;
pub(super) mod structure;
pub(crate) use super::lot_terrain::tools::{brush, brush_ready, on_ground, Painted, Stroke};
#[cfg(test)]
pub(super) use gesture::try_build;
pub(crate) use gesture::{build, finish_area, roof_selection, Gesture};
#[cfg(test)]
pub(super) use grid::on_floor;
pub(crate) use history::terrain;
pub(super) use history::History;
pub(crate) use history::{change_history, flush, replace, report, submit_finish};
#[cfg(test)]
pub(super) use history::{
    delete as record_delete, placed as record_placed, record_realized, restore_suspended, suspend,
};
#[cfg(test)]
pub(super) use on_wall::middle;
pub(crate) use on_wall::{aim, Aim, Pointer};
pub(crate) use parcel::parcel;
#[cfg(test)]
pub(super) use structure::{build_parts, wall_in, Part};
pub(crate) use structure::{
    price::{RETURNED, SECTOR},
    settle_busy_owners, submit_roof,
};

pub(crate) fn play_mode() -> Option<user_tools::PlayMode> {
    Some(READERS.lock().ok()?.active.as_ref()?.play_mode)
}

pub(crate) fn lot() -> Option<u64> {
    let id = display_levels::active()?;
    let readers = READERS.lock().ok()?;
    let reader = readers.active.as_ref()?;
    (id != 0 && reader.lot_ids.contains(&id)).then_some(id)
}

pub(crate) fn local(lot: u64, position: [f32; 3]) -> Option<[f32; 3]> {
    let readers = READERS.lock().ok()?;
    let reader = readers.active.as_ref()?;
    let plot = reader
        .routing
        .as_ref()?
        .lots
        .iter()
        .find(|plot| plot.id() == lot)?;
    plot.contains_world_xz(position)
        .then(|| plot.world_to_local(position))
}

#[derive(Clone, Copy)]
pub(crate) struct Subject {
    pub(crate) id: u64,
    pub(crate) key: Option<Tgi>,
    pub(crate) preset: Option<Tgi>,
    pub(crate) script: bool,
    sim: bool,
    occupied: bool,
    owner: Option<u64>,
}

fn subject_in(reader: &Reader, id: u64) -> Option<Subject> {
    let object = reader.world.get(reader.world.handle_for_guid(id)?)?;
    let script = !reader.disabled_scripts.contains(&id)
        && (reader.dynamic.get(&id).is_some_and(|d| d.script.is_some())
            || reader
                .components
                .get(&id)
                .is_some_and(|c| c.script_class.is_some()));
    let occupied = object.has_slots()
        && reader.world.children(id).any(|child| {
            child.transform.and_then(|t| t.parent).is_some_and(|link| {
                reader.world.slot_occupant(id, link.slot_hash) == Some(child.guid)
            })
        });
    Some(Subject {
        id,
        key: object.catalog,
        preset: object.preset,
        script,
        sim: object.spatial.sim,
        occupied,
        owner: manager_of_object(reader, id),
    })
}

pub(crate) fn subject(id: u64) -> Option<Subject> {
    let readers = READERS.lock().ok()?;
    subject_in(readers.active.as_ref()?, id)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Denied {
    Generic,
    Contents,
}

fn movable(s: Subject, flags: u32, movement: u32, held: bool) -> bool {
    held || (!s.sim
        && flags & 0x0400_0000 == 0
        && movement & 4 == 0
        && (!s.script || events::world(25, s.id, 0)))
}

pub(crate) fn can_pick_up(s: Subject) -> bool {
    s.key
        .and_then(catalog_products::object_entry)
        .is_some_and(|p| movable(s, p.object_flags, p.movement_flags, false))
}

fn denied(s: Subject, held: bool, sell: bool) -> Option<Denied> {
    if s.occupied {
        return Some(Denied::Contents);
    }
    let Some(product) = s.key.and_then(catalog_products::object_entry) else {
        return Some(Denied::Generic);
    };
    (product.movement_flags & 8 != 0
        || !movable(s, product.object_flags, product.movement_flags, held)
        || (sell && s.script && !events::world(28, s.id, 0)))
    .then_some(Denied::Generic)
}

pub(crate) fn check_delete(id: u64) -> *mut c_void {
    let Some(object) = subject(id) else {
        return ptr::null_mut();
    };
    let held = super::lot_state::hand::hand_object() == id;
    let key = match denied(object, held, true) {
        None => return ptr::null_mut(),
        Some(Denied::Contents) => "Ui/Caption/Build/Delete:NoSellContainsItems",
        Some(Denied::Generic) => "Ui/Caption/Build/Delete:GenericNoSell",
    };
    game_locale::localized_string_by_name(&key.encode_utf16().collect::<Vec<_>>())
}

fn blueprint_candidates(lot: u64) -> Vec<Subject> {
    let Ok(readers) = READERS.lock() else {
        return Vec::new();
    };
    let Some(reader) = readers.active.as_ref().filter(|r| r.lot_ids.contains(&lot)) else {
        return Vec::new();
    };
    lot_roster::contents(reader, lot)
        .into_iter()
        .filter_map(|id| subject_in(reader, id))
        .collect()
}

fn is_blueprint(object: &Subject) -> bool {
    object
        .key
        .and_then(catalog_products::object_entry)
        .is_some_and(|product| product.build_categories & (1 << 28) != 0)
}

/// What a held object costs when it is put down. `None` refuses it. A room
/// plan itself is free, and its furniture is paid when the room is built.
fn cost(object: &Subject, created: bool) -> Option<f32> {
    if !created || is_blueprint(object) {
        return Some(0.);
    }
    funds::purchase(object.key)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Placing {
    Done,
    /// Nothing changed, for this reason.
    Invalid(&'static str),
    CannotAfford,
}

pub(crate) fn has_blueprint() -> bool {
    lot().is_some_and(|id| blueprint_candidates(id).iter().any(is_blueprint))
}

pub(crate) fn realize(lot: u64) -> bool {
    match blueprint::realize(lot) {
        Ok(changed) => changed,
        Err(error) => {
            eprintln!("Could not realize room plan on lot {lot:016X}. {error:#}");
            false
        }
    }
}

pub(crate) fn delete_blueprints() {
    let Some(id) = lot() else {
        return;
    };
    let held = super::lot_state::hand::hand_object();
    let objects = blueprint_candidates(id)
        .into_iter()
        .filter(is_blueprint)
        .filter(|&s| denied(s, s.id == held, false).is_none())
        .map(|s| s.id)
        .collect::<Vec<_>>();
    if objects.is_empty() {
        return;
    }
    if history::delete(id, objects, true, user_tools::running(), || 0., false)
        && held != 0
        && super::object_manager_id(held) == 0
    {
        super::lot_state::hand::release();
    }
}

pub(crate) fn world_target(target: [f32; 3]) -> Option<u64> {
    let readers = READERS.lock().ok()?;
    let reader = readers.active.as_ref()?;
    let routing = reader.routing.as_ref()?;
    let [min_x, min_z, max_x, max_z] = routing.extents?;
    let [x, _, z] = target;
    if !(min_x..=max_x).contains(&x)
        || !(min_z..=max_z).contains(&z)
        || routing
            .roads
            .as_ref()
            .is_some_and(|roads| roads.on_road([x, z]))
    {
        return None;
    }
    let manager = manager_for_position(
        reader.global_object_group,
        &reader.lot_ids,
        Some(routing),
        0,
        target,
    )?;
    (manager == reader.global_object_group).then_some(manager)
}

pub(crate) fn world_subject(item: Subject) -> Option<u64> {
    if item.sim
        || item.occupied
        || !item
            .key
            .and_then(catalog_products::object_entry)
            .is_some_and(|p| p.visible_in_world_builder)
    {
        return None;
    }
    let readers = READERS.lock().ok()?;
    let reader = readers.active.as_ref()?;
    item.owner
        .filter(|&m| m != 0 && m == reader.global_object_group)
}

/// Deletes one object of a lot as the tool does.
#[cfg(test)]
pub(super) fn remove(lot: u64, id: u64) -> bool {
    history::delete(lot, vec![id], false, true, || 0., false)
}

pub(crate) fn delete_world(id: u64) -> bool {
    let Some(manager) = subject(id).and_then(world_subject) else {
        return false;
    };
    history::delete(manager, vec![id], false, true, || 0., false)
}

/// A `stowed` object goes to the family inventory and is not sold.
pub(crate) fn delete(id: u64, held: bool, stowed: bool) -> bool {
    let Some(s) = subject(id) else {
        return false;
    };
    let Some(lot) = lot() else {
        return false;
    };
    if s.owner != Some(lot) || denied(s, held, true).is_some() {
        return false;
    }
    // The scripts name the value after they heard that the hand took it.
    let paid = || {
        if stowed || is_blueprint(&s) {
            0.
        } else {
            funds::sale(id, s.key, s.script)
        }
    };
    history::delete(lot, vec![id], false, true, paid, stowed)
}

/// The slot of `owner` that the held object takes: the nearest one, or the
/// next one after a slot that it has.
pub(crate) fn find_slot(
    id: u64,
    owner: u64,
    point: [f32; 3],
    after: Option<u32>,
) -> Option<NativeTransform> {
    let lot = lot()?;
    let (handle, slots) = {
        let readers = READERS.lock().ok()?;
        let reader = readers.active.as_ref()?;
        if manager_of_object(reader, owner) != Some(lot) {
            return None;
        }
        (
            reader.handle,
            slot_links::tool_slots(reader, owner, id, point, after)?,
        )
    };
    for candidate in slots {
        let parent = candidate.parent?;
        let allowed = slot_links::can_attach(id, owner, parent.slot_hash, None) == 0;
        let readers = READERS.lock().ok()?;
        let reader = readers.active.as_ref().filter(|r| r.handle == handle)?;
        if allowed && manager_of_object(reader, owner) == Some(lot) {
            return Some(candidate);
        }
    }
    None
}

pub(crate) fn place_in_slot(id: u64, target: NativeTransform, created: bool) -> Placing {
    let Some(parent) = target.parent else {
        return Placing::Invalid("the pose names no slot");
    };
    let Some(lot) = lot() else {
        return Placing::Invalid("no lot is edited");
    };
    let Some(item) = subject(id) else {
        return Placing::Invalid("the object is gone");
    };
    if item.sim {
        return Placing::Invalid("a Sim is not placed by a tool");
    }
    if slot_links::can_attach(id, parent.guid, parent.slot_hash, None) != 0 {
        return Placing::Invalid("the slot does not take the object");
    }
    if item.script && !events::world(26, id, 0) {
        return Placing::Invalid("the object's script refused its place");
    }
    let Some(paid) = cost(&item, created) else {
        return Placing::CannotAfford;
    };
    let Ok(mut readers) = READERS.lock() else {
        return Placing::Invalid("the saved world is locked");
    };
    let Some(reader) = readers.active.as_mut() else {
        return Placing::Invalid("no saved world");
    };
    if manager_of_object(reader, parent.guid) != Some(lot) {
        return Placing::Invalid("the slot belongs to another lot");
    }
    let Some(handle) = reader.world.handle_for_guid(id) else {
        return Placing::Invalid("the object is gone");
    };
    let join = created && manager_of_object(reader, id) == Some(0);
    let from = if join {
        let pose = NativeTransform {
            parent: None,
            ..target
        };
        if super::register_created_object(reader, handle, id, lot, Some(pose)).is_none() {
            return Placing::Invalid("the object did not join the lot");
        }
        pose
    } else {
        if manager_of_object(reader, id) != Some(lot) {
            return Placing::Invalid("the object belongs to another lot");
        }
        let Some(pose) = edit_pose(reader, id) else {
            return Placing::Invalid("the object has no pose");
        };
        pose
    };
    let to = NativeTransform {
        position: [0.; 3],
        rotation: [0., 0., 0., 1.],
        parent: Some(parent),
    };
    if apply_pose(reader, id, to).is_none() {
        if join && reader.world.place_dynamic(handle, 0, None) {
            if let Some(object) = reader.dynamic.get_mut(&id) {
                object.manager = None;
            }
            reader.spatial_guids.retain(|&guid| guid != id);
        }
        return Placing::Invalid("the object cannot be attached to the slot");
    }
    let sounds = join.then(|| {
        super::scene_entry::enter(reader, id, "UserToolUtils_ForwardUserToolMouseEventImpl")
    });
    let handle = reader.handle;
    drop(readers);
    if let Some(sounds) = sounds {
        super::resume_object_sounds(handle, id, sounds);
    }
    let mode = super::wall_placement::has_mode(id).then_some(1);
    history::placed(lot, id, from, to, created, mode, paid);
    Placing::Done
}

pub(crate) fn can_place(id: u64, target: [f32; 3], created: bool, turn: i32, world: bool) -> bool {
    fits(id, target, created, turn, world).is_ok()
}

/// The turn of a new object is one of the lot, that of another one adds to
/// what it had.
fn angle_of(lot: u64, turn: i32, created: bool, world: bool) -> f32 {
    let angle = turn as f32 * std::f32::consts::FRAC_PI_4;
    if world || !created {
        return angle;
    }
    let package = crate::save_resource_scope::active_package().ok().flatten();
    let frame = package.and_then(|p| crate::save_handles::lot_frame(&p, lot).ok());
    angle + frame.map_or(0., |(frame, _)| frame.heading)
}

/// The error names what keeps the object from its place.
fn fits(
    id: u64,
    target: [f32; 3],
    created: bool,
    turn: i32,
    world: bool,
) -> Result<(), &'static str> {
    const TAKEN: &str = "the place is not free";
    let lot = if world { world_target(target) } else { lot() };
    let lot = lot.ok_or("the place belongs to no edited lot")?;
    let angle = angle_of(lot, turn, created, world);
    let Some(pose) = READERS.lock().ok().and_then(|r| {
        let reader = r.active.as_ref()?;
        let owner = manager_of_object(reader, id)?;
        if owner != lot && !(created && owner == 0) {
            return None;
        }
        placement_pose(reader, id, target, angle, created)
    }) else {
        return Err("the object belongs to another lot");
    };
    if world {
        let Some(package) = crate::save_resource_scope::active_package().ok().flatten() else {
            return Err(TAKEN);
        };
        let free = READERS.lock().is_ok_and(|r| {
            r.active.as_ref().is_some_and(|r| {
                let Some(object) = r.world.handle_for_guid(id).and_then(|h| r.world.get(h)) else {
                    return false;
                };
                let road = crate::road_network::RoadPlace {
                    position: target,
                    rotation: pose.rotation,
                };
                super::placement_pqi::place(r, &package, object, 0, &[id], road).unwrap_or(false)
            })
        });
        return free.then_some(()).ok_or(TAKEN);
    }
    match super::footprints::pair::clear_at(lot, id, pose) {
        Ok(true) => Ok(()),
        Ok(false) => Err(TAKEN),
        Err(why) => Err(why),
    }
}

/// `wall` is whether the pointer is on a wall.
pub(crate) fn place(
    id: u64,
    target: [f32; 3],
    created: bool,
    turn: i32,
    world: bool,
    wall: bool,
) -> Placing {
    let Some(lot) = (if world { world_target(target) } else { lot() }) else {
        return Placing::Invalid("the place belongs to no edited lot");
    };
    let Some(s) = subject(id) else {
        return Placing::Invalid("the object is gone");
    };
    if s.sim || (!world && local(lot, target).is_none()) {
        return Placing::Invalid("the place is outside the lot");
    }
    if world && !created && world_subject(s).is_none() {
        return Placing::Invalid("the object does not belong to the open world");
    }
    if let Err(why) = fits(id, target, created, turn, world) {
        return Placing::Invalid(why);
    }
    if !world && s.script && !events::world(26, id, 0) {
        return Placing::Invalid("the object's script refused its place");
    }
    let Some(paid) = cost(&s, created) else {
        return Placing::CannotAfford;
    };
    let angle = angle_of(lot, turn, created, world);
    let Some((from, to)) = (if s.owner == Some(0) && created {
        let forward = [angle.sin(), 0., angle.cos()];
        if super::add_object_to_managers(id, lot, target, forward) == 0 {
            return Placing::Invalid("the object did not join the lot");
        }
        let pose = NativeTransform {
            position: target,
            rotation: super::y_rotation(angle),
            parent: None,
        };
        Some((pose, pose))
    } else if s.owner == Some(lot) {
        move_to(lot, id, target, angle)
    } else {
        None
    }) else {
        return Placing::Invalid("the object cannot move there");
    };
    let mode = super::wall_placement::has_mode(id).then_some(u32::from(!wall));
    history::placed(lot, id, from, to, created, mode, paid);
    Placing::Done
}

/// The move of [`place`] without the questions to the scripts.
#[cfg(test)]
pub(super) fn move_by_hand(lot: u64, id: u64, target: [f32; 3]) -> bool {
    let Some((from, to)) = move_to(lot, id, target, 0.) else {
        return false;
    };
    history::placed(lot, id, from, to, false, None, 0.);
    true
}

/// A new object moves with the pointer before a lot takes it, on a valid place
/// or not. Its script learns the lot this way and refuses every place while it
/// still believes that the object is outside.
pub(crate) fn carry(id: u64, position: [f32; 3], turn: i32) {
    let angle = lot().map_or(0., |lot| angle_of(lot, turn, true, false));
    let Ok(mut readers) = READERS.lock() else {
        return;
    };
    let Some(reader) = readers.active.as_mut() else {
        return;
    };
    if manager_of_object(reader, id) != Some(0) {
        return;
    }
    if let Some(pose) = placement_pose(reader, id, position, angle, true) {
        // A point off the map leaves the object where it was.
        let _ = apply_pose(reader, id, pose);
    }
}

pub(crate) fn preview_pose(
    id: u64,
    position: [f32; 3],
    turn: i32,
    created: bool,
    world: bool,
) -> Option<NativeTransform> {
    let angle = lot().map_or(0., |lot| angle_of(lot, turn, created, world));
    let readers = READERS.lock().ok()?;
    placement_pose(readers.active.as_ref()?, id, position, angle, created)
}

fn placement_pose(
    reader: &Reader,
    id: u64,
    position: [f32; 3],
    angle: f32,
    created: bool,
) -> Option<NativeTransform> {
    let pose = NativeTransform {
        position,
        rotation: super::y_rotation(angle),
        parent: None,
    };
    if created {
        return Some(pose);
    }
    let before = reader.world.current_rigid_transform(id)?;
    let rotation = if angle == 0. {
        before.rotation
    } else {
        pose.compose_child(before).rotation
    };
    Some(NativeTransform { rotation, ..pose })
}

fn move_to(
    lot: u64,
    id: u64,
    target: [f32; 3],
    angle: f32,
) -> Option<(NativeTransform, NativeTransform)> {
    let mut readers = READERS.lock().ok()?;
    let reader = readers.active.as_mut()?;
    if manager_for_position(
        reader.global_object_group,
        &reader.lot_ids,
        reader.routing.as_ref(),
        0,
        target,
    )? != lot
    {
        return None;
    }
    let handle = reader.world.handle_for_guid(id)?;
    let object = reader.world.get(handle)?;
    if object.spatial.sim {
        return None;
    }
    let before = edit_pose(reader, id)?;
    let after = placement_pose(reader, id, target, angle, false)?;
    apply_pose(reader, id, after)?;
    let after = reader.world.get(handle)?.world_transform()?;
    Some((before, after))
}

// A containing slot saves a local offset. Free objects save their world pose.
fn edit_pose(reader: &Reader, id: u64) -> Option<NativeTransform> {
    let local = reader
        .world
        .get(reader.world.handle_for_guid(id)?)?
        .transform?;
    if let Some(parent) = local.parent {
        return (parent.flags[1] == 0).then_some(local);
    }
    reader.world.current_rigid_transform(id)
}

fn apply_pose(reader: &mut Reader, id: u64, pose: NativeTransform) -> Option<()> {
    let from = edit_pose(reader, id)?;
    if let Some(parent) = pose.parent {
        if from.parent == Some(parent) {
            return Some(());
        }
        let outcome = slot_links::restore_attachment(reader, id, pose).ok()?;
        return (outcome == 0).then_some(());
    }
    if from.parent.is_some() && !slot_links::detach(reader, id)? {
        return None;
    }
    let result = set_detached_pose(reader, id, pose);
    if result.is_none() && from.parent.is_some() {
        slot_links::restore_attachment(reader, id, from).ok()?;
    }
    result
}

fn set_detached_pose(reader: &mut Reader, id: u64, pose: NativeTransform) -> Option<()> {
    let handle = reader.world.handle_for_guid(id)?;
    let old = reader.world.current_rigid_transform(id)?;
    if old.parent.is_some() {
        return None;
    }
    if old.rotation == pose.rotation {
        return motion::set_position(reader, id, handle, pose.position);
    }
    door_portals::follow_once(reader, id, |reader| {
        motion::set_position(reader, id, handle, pose.position)?;
        if motion::place_pose(reader, id, pose).is_none() {
            motion::set_position(reader, id, handle, old.position)?;
            return None;
        }
        Some(())
    })
}
