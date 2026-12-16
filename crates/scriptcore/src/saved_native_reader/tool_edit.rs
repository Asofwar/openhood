//! Native state shared by the hand, eyedropper, demolition and blueprint tools.
//! The reader lock is always released before consulting the script handlers.

use super::{lot_roster, manager_for_position, manager_of_object, motion, Reader, READERS};
use crate::{
    catalog_products, display_levels, game_locale,
    user_tools::{self, events},
};
use oh_dbpf::Tgi;
use oh_world::native_objects::NativeTransform;
use std::{ffi::c_void, ptr};

mod blueprint;
mod gesture;
mod history;
mod parcel;
mod scene;
mod structure;
pub(crate) use super::lot_terrain::tools::{brush_ready, Stroke};
pub(crate) use gesture::{build, finish_area, roof_selection, Gesture};
pub(crate) use history::terrain;
pub(super) use history::History;
pub(crate) use history::{change_history, flush, replace, report, submit_finish};
pub(crate) use parcel::parcel;
pub(crate) use structure::submit_roof;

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
    if history::delete(id, objects, true, user_tools::running())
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

pub(crate) fn delete_world(id: u64) -> bool {
    let Some(manager) = subject(id).and_then(world_subject) else {
        return false;
    };
    history::delete(manager, vec![id], false, true)
}

pub(crate) fn delete(id: u64, held: bool) -> bool {
    let Some(s) = subject(id) else {
        return false;
    };
    let Some(lot) = lot() else {
        return false;
    };
    if s.owner != Some(lot) || denied(s, held, true).is_some() {
        return false;
    }
    history::delete(lot, vec![id], false, true)
}

pub(crate) fn place(id: u64, target: [f32; 3], created: bool, turn: i32, world: bool) -> bool {
    let Some(lot) = (if world { world_target(target) } else { lot() }) else {
        return false;
    };
    let Some(s) = subject(id) else {
        return false;
    };
    if s.sim || (!world && local(lot, target).is_none()) {
        return false;
    }
    if world && !created && world_subject(s).is_none() {
        return false;
    }
    if !world && s.script && !events::world(26, id, 0) {
        return false;
    }
    let angle = turn as f32 * std::f32::consts::FRAC_PI_4;
    let Some((from, to)) = (if s.owner == Some(0) && created {
        let forward = [angle.sin(), 0., angle.cos()];
        if super::add_object_to_managers(id, lot, target, forward) == 0 {
            return false;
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
        return false;
    };
    history::placed(lot, id, from, to, created);
    true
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
    if object.spatial.sim || object.transform?.parent.is_some() {
        return None;
    }
    let before = object.world_transform()?;
    let turn = NativeTransform {
        position: [0.; 3],
        rotation: super::y_rotation(angle),
        parent: None,
    };
    let rotation = if angle == 0. {
        before.rotation
    } else {
        turn.compose_child(before).rotation
    };
    apply_pose(
        reader,
        id,
        NativeTransform {
            position: target,
            rotation,
            parent: None,
        },
    )?;
    let after = reader.world.get(handle)?.world_transform()?;
    Some((before, after))
}

fn apply_pose(reader: &mut Reader, id: u64, pose: NativeTransform) -> Option<()> {
    let handle = reader.world.handle_for_guid(id)?;
    let old = reader.world.get(handle)?.world_transform()?;
    if old.parent.is_some() {
        return None;
    }
    motion::set_position(reader, id, handle, pose.position)?;
    if old.rotation != pose.rotation && motion::place_pose(reader, id, pose).is_none() {
        motion::set_position(reader, id, handle, old.position)?;
        return None;
    }
    Some(())
}
