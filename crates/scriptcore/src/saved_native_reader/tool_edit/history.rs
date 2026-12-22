//! Undoable objects remain in the world's handle table until no command can
//! restore them. They leave scene, audio, routing and spatial queries together.

use super::{apply_pose, events, manager_of_object, user_tools, NativeTransform, Reader, READERS};
use crate::design::swap::FinishChange;
use crate::saved_native_reader::lot_terrain::tools::{Stroke, TerrainChange};
use crate::saved_native_reader::{footprints, lot_state, resume_object_sounds, rooms, slot_links};
use oh_world::native_objects::NativeParent;
use std::collections::{BTreeSet, VecDeque};

const CAPACITY: usize = 512;

#[derive(Default)]
pub(in crate::saved_native_reader) struct History {
    undo: VecDeque<Command>,
    redo: Vec<Command>,
    // The source lot still holds the original positions. These sets describe
    // the live scene and deliberately survive flushing either command queue.
    pub(in crate::saved_native_reader) relocated: BTreeSet<u64>,
    pub(in crate::saved_native_reader) removed: BTreeSet<u64>,
}

enum Command {
    Objects {
        lot: u64,
        objects: Vec<Member>,
        creation: bool,
        blueprint: bool,
    },
    Move {
        lot: u64,
        id: u64,
        from: NativeTransform,
        to: NativeTransform,
    },
    Finish(Box<FinishChange>),
    Terrain(Box<TerrainChange>),
    Structure(Box<super::structure::Change>),
    Batch(Vec<Command>),
}

pub(in crate::saved_native_reader) struct Member {
    id: u64,
    suspended: Option<Suspended>,
}

/// Suspends one object as a deletion would, without recording a command.
#[cfg(test)]
pub(in crate::saved_native_reader) fn suspend(id: u64) -> Member {
    let mut member = Member::new(id);
    let mut readers = READERS.lock().unwrap();
    member.leave(readers.active.as_mut().unwrap(), &mut Effects::default());
    member
}

/// Returns a suspended object as an undo would.
#[cfg(test)]
pub(in crate::saved_native_reader) fn restore_suspended(mut member: Member) {
    let mut readers = READERS.lock().unwrap();
    member.enter(readers.active.as_mut().unwrap(), &mut Effects::default());
}

struct Suspended {
    attachment: Option<NativeTransform>,
    position_in_index: Option<usize>,
    visible: bool,
    registered: bool,
    in_routing: bool,
    active_audio: bool,
}

impl Member {
    fn new(id: u64) -> Self {
        Self {
            id,
            suspended: None,
        }
    }

    fn leave(&mut self, reader: &mut Reader, effects: &mut Effects) {
        let id = self.id;
        rooms::changes::close(reader, id);
        let attachment = super::edit_pose(reader, id)
            .filter(|pose| pose.parent.is_some() && slot_links::detach(reader, id) == Some(true));
        if let Some(parent) = attachment.and_then(|pose| pose.parent) {
            effects.slots.push((id, parent, false));
        }
        let position_in_index = reader.spatial_guids.iter().position(|&guid| guid == id);
        if let Some(index) = position_in_index {
            reader.spatial_guids.remove(index);
        }
        let visible = !reader.world.object_hidden(id);
        let registered = reader.footprints.contains_key(&id)
            && footprints::registered(reader, id, "UserToolUtils_UserToolGenericImpl")
                == Some(true);
        let in_routing = reader
            .routing
            .as_ref()
            .is_some_and(|r| (r.has_owner(id) && !r.owner_removed(id)) || r.waits_for_place(id));
        if registered {
            footprints::set_registered(reader, id, false);
        } else if let Some(routing) = reader.routing.as_mut().filter(|_| in_routing) {
            routing.set_footprint_registration(id, false);
        }
        let active_audio = reader
            .dynamic
            .get_mut(&id)
            .map(|d| std::mem::take(&mut d.audio_active))
            .unwrap_or(true);
        reader.sounds.deactivate(id);
        reader.world.queue_model_scene_exit(id);
        reader.world.set_object_visible(id, false);
        if !reader.dynamic.contains_key(&id) {
            reader.tool_history.removed.insert(id);
        }
        reader.unmanaged.insert(id, true);
        reader.locations.moved(id);
        reader.touch(id);
        self.suspended = Some(Suspended {
            attachment,
            position_in_index,
            visible,
            registered,
            in_routing,
            active_audio,
        });
    }

    fn enter(&mut self, reader: &mut Reader, effects: &mut Effects) {
        let id = self.id;
        let Some(state) = self.suspended.take() else {
            return;
        };
        reader.unmanaged.remove(&id);
        reader.locations.moved(id);
        rooms::changes::follow(reader, id);
        reader.tool_history.removed.remove(&id);
        if let Some(parent) = state.attachment.and_then(|pose| pose.parent) {
            effects.slots.push((id, parent, true));
        }
        if let Some(index) = state.position_in_index {
            if !reader.spatial_guids.contains(&id) {
                let index = index.min(reader.spatial_guids.len());
                reader.spatial_guids.insert(index, id);
            }
        }
        if state.registered {
            footprints::set_registered(reader, id, true);
        } else if let Some(routing) = reader.routing.as_mut().filter(|_| state.in_routing) {
            routing.set_footprint_registration(id, true);
            // Shapes stay in place while suspended; follow any move made since.
            crate::saved_native_reader::motion::carry_shapes(reader, id);
        }
        reader.world.set_object_visible(id, state.visible);
        reader.world.queue_model_scene_entry(id);
        if state.active_audio {
            if let Some(dynamic) = reader.dynamic.get_mut(&id) {
                dynamic.audio_active = true;
            }
            reader.sounds.reactivate(id);
            let pending = reader
                .sounds
                .pending(id)
                .map(|(event, name)| (event, name.to_owned()))
                .collect();
            effects.sounds.push((id, pending));
        }
        reader.touch(id);
    }
}

impl Command {
    fn blueprint(&self) -> bool {
        matches!(
            self,
            Self::Objects {
                blueprint: true,
                ..
            }
        )
    }

    fn replace_object(&mut self, old: u64, new: u64) {
        let replace_parent = |pose: &mut NativeTransform| {
            if let Some(parent) = pose.parent.as_mut().filter(|link| link.guid == old) {
                parent.guid = new;
            }
        };
        match self {
            Self::Objects { objects, .. } => {
                for item in objects {
                    if item.id == old {
                        item.id = new;
                    }
                    if let Some(pose) = item.suspended.as_mut().and_then(|s| s.attachment.as_mut())
                    {
                        replace_parent(pose);
                    }
                }
            }
            Self::Move { id, from, to, .. } => {
                if *id == old {
                    *id = new;
                }
                replace_parent(from);
                replace_parent(to);
            }
            Self::Finish(change) => change.replace_object(old, new),
            Self::Terrain(_) | Self::Structure(_) => {}
            Self::Batch(commands) => {
                for command in commands {
                    command.replace_object(old, new);
                }
            }
        }
    }

    fn discard(self, effects: &mut Effects) {
        match self {
            Self::Objects { objects, .. } => {
                effects.retire.extend(
                    objects
                        .into_iter()
                        .filter(|s| s.suspended.is_some())
                        .map(|s| s.id),
                );
            }
            Self::Batch(commands) => {
                for command in commands {
                    command.discard(effects);
                }
            }
            _ => {}
        }
    }

    fn apply(&mut self, reader: &mut Reader, redo: bool, effects: &mut Effects) -> bool {
        let edit = if redo { 4 } else { 3 };
        match self {
            Self::Objects {
                lot,
                objects,
                creation,
                ..
            } => {
                let restore = redo == *creation;
                // Validate the complete group before moving the first member.
                if (reader.global_object_group != *lot && !reader.lot_ids.contains(lot))
                    || objects.iter().any(|s| {
                        reader.world.handle_for_guid(s.id).is_none()
                            || s.suspended.is_some() != restore
                            || if restore {
                                !reader.unmanaged.contains_key(&s.id)
                            } else {
                                manager_of_object(reader, s.id) != Some(*lot)
                            }
                    })
                {
                    return false;
                }
                if restore {
                    // Reconnect from the parent outward before making any
                    // member visible. Reject an occupied slot as one group.
                    let mut attached = Vec::new();
                    for item in objects.iter().rev() {
                        if let Some(pose) = item.suspended.as_ref().and_then(|s| s.attachment) {
                            if slot_links::restore_attachment(reader, item.id, pose).ok() != Some(0)
                            {
                                for id in attached.into_iter().rev() {
                                    slot_links::detach(reader, id);
                                }
                                return false;
                            }
                            attached.push(item.id);
                        }
                    }
                    // Removal shifts following indices down. Reverse insertion
                    // recovers their exact order even for adjacent members.
                    for item in objects.iter_mut().rev() {
                        item.enter(reader, effects);
                        if *lot != reader.global_object_group {
                            effects.events.push((18, item.id, *lot));
                            effects.events.push((35, item.id, edit));
                        }
                    }
                } else {
                    for item in objects {
                        item.leave(reader, effects);
                        if *lot != reader.global_object_group {
                            effects.events.push((35, item.id, edit));
                        }
                    }
                }
                if *lot != reader.global_object_group {
                    effects.dirty.push(*lot);
                }
                true
            }
            Self::Move { lot, id, from, to } => {
                if manager_of_object(reader, *id) != Some(*lot)
                    || apply_pose(reader, *id, if redo { *to } else { *from }).is_none()
                {
                    return false;
                }
                rooms::changes::follow(reader, *id);
                if *lot != reader.global_object_group {
                    let (previous, next) = if redo { (*from, *to) } else { (*to, *from) };
                    effects.transition(*id, previous, next);
                    effects.dirty.push(*lot);
                    effects.events.push((35, *id, edit));
                }
                true
            }
            Self::Finish(change) => change.apply(reader, redo),
            Self::Structure(change) => {
                if change.apply(reader, redo).is_err() {
                    return false;
                }
                effects.structure(change);
                true
            }
            Self::Batch(commands) => {
                // Apply in transaction order on redo and in reverse on undo.
                // Do not publish notifications for a partially applied room.
                let mut pending = Effects::default();
                let len = commands.len();
                let index = |n| if redo { n } else { len - 1 - n };
                for n in 0..len {
                    if !commands[index(n)].apply(reader, redo, &mut pending) {
                        for done in (0..n).rev() {
                            commands[index(done)].apply(reader, !redo, &mut pending);
                        }
                        return false;
                    }
                }
                effects.sounds.extend(pending.sounds);
                effects.events.extend(pending.events);
                effects.slots.extend(pending.slots);
                effects.dirty.extend(pending.dirty);
                effects.rebuild.extend(pending.rebuild);
                effects.retire.extend(pending.retire);
                true
            }
            Self::Terrain(change) => {
                if change.apply(reader, redo).is_err() {
                    return false;
                }
                effects.dirty.push(change.lot);
                effects.rebuild.insert(change.lot);
                true
            }
        }
    }
}

impl History {
    fn can_redo(&self, mode: user_tools::PlayMode) -> bool {
        !self.redo.is_empty()
            && (mode == user_tools::PlayMode::Blueprint
                || self.redo.iter().any(|entry| !entry.blueprint()))
    }

    fn visible_counts(&self, mode: user_tools::PlayMode, busy: bool) -> (u64, u64) {
        let (undo, redo) = self.counts();
        (
            undo,
            if !busy && self.can_redo(mode) {
                redo
            } else {
                0
            },
        )
    }

    fn counts(&self) -> (u64, u64) {
        (self.undo.len() as u64, self.redo.len() as u64)
    }

    fn clear(&mut self, redo_only: bool, effects: &mut Effects) {
        if !redo_only {
            for command in self.undo.drain(..) {
                command.discard(effects);
            }
        }
        for command in self.redo.drain(..) {
            command.discard(effects);
        }
    }

    fn push(&mut self, command: Command, effects: &mut Effects) {
        self.clear(true, effects);
        if self.undo.len() == CAPACITY {
            if let Some(oldest) = self.undo.pop_front() {
                oldest.discard(effects);
            }
        }
        self.undo.push_back(command);
    }
}

#[derive(Default)]
struct Effects {
    slots: Vec<(u64, NativeParent, bool)>,
    rebuild: std::collections::BTreeSet<u64>,
    sounds: Vec<(u64, Vec<(u32, String)>)>,
    retire: Vec<u64>,
    events: Vec<(u32, u64, u64)>,
    dirty: Vec<u64>,
}

fn active_world(handle: u32) -> bool {
    READERS
        .lock()
        .is_ok_and(|r| r.active.as_ref().is_some_and(|a| a.handle == handle))
}

impl Effects {
    fn transition(&mut self, id: u64, from: NativeTransform, to: NativeTransform) {
        if from.parent == to.parent {
            return;
        }
        if let Some(link) = from.parent {
            self.slots.push((id, link, false));
        }
        if let Some(link) = to.parent {
            self.slots.push((id, link, true));
        }
    }

    fn structure(&mut self, change: &super::structure::Change) {
        use oh_formats::types;
        self.dirty.push(change.lot);
        self.rebuild.insert(change.lot);
        if change.touches(types::LOT_WALL) {
            self.events.push((47, change.lot, 0));
        }
        if change.touches(types::LOT_ROOF) {
            self.events.push((71, 0, 0));
        }
        if change.touches(types::LDES) || change.touches(types::LOT_ROOF) {
            self.events.push((68, change.lot, 0));
        }
    }

    // Destruction, managed callbacks and sound submissions can all reenter the
    // reader. No references into the borrowed world survive this boundary.
    fn publish(self, world: u32) {
        for id in self.rebuild {
            if !active_world(world) {
                return;
            }
            crate::saved_native_reader::scene_media::rebuild(id);
        }
        for id in self.dirty {
            if !active_world(world) {
                return;
            }
            lot_state::mark_worth_dirty(id);
        }
        for (id, sounds) in self.sounds {
            resume_object_sounds(world, id, sounds);
        }
        for (id, link, placed) in self.slots {
            if !active_world(world) {
                return;
            }
            events::slot(id, link, placed.then_some(true));
        }
        for (event, id, value) in self.events {
            if !active_world(world) {
                return;
            }
            events::world(event, id, value);
        }
        for id in self.retire {
            let pending = READERS.lock().is_ok_and(|r| {
                r.active
                    .as_ref()
                    .is_some_and(|a| a.handle == world && a.unmanaged.contains_key(&id))
            });
            if pending {
                crate::object_factory::destroy(id);
            }
        }
    }
}

fn update(f: impl FnOnce(&mut Reader, &mut Effects) -> bool) -> bool {
    let mut effects = Effects::default();
    let busy = user_tools::input::busy();
    let (world, before, result) = {
        let Ok(mut readers) = READERS.lock() else {
            return false;
        };
        let Some(reader) = readers.active.as_mut() else {
            return false;
        };
        let before = reader.tool_history.visible_counts(reader.play_mode, busy);
        (reader.handle, before, f(reader, &mut effects))
    };
    effects.publish(world);
    if active_world(world) {
        notify_counts(Some(before));
    }
    result
}

fn notify_counts(previous: Option<(u64, u64)>) {
    let busy = user_tools::input::busy();
    let counts = READERS
        .lock()
        .ok()
        .and_then(|r| {
            r.active
                .as_ref()
                .map(|a| a.tool_history.visible_counts(a.play_mode, busy))
        })
        .unwrap_or_default();
    if previous != Some(counts) {
        events::world(66, counts.0, counts.1);
    }
}

pub(crate) fn report() {
    notify_counts(None);
}

pub(crate) fn flush(redo_only: bool) {
    update(|reader, effects| {
        reader.tool_history.clear(redo_only, effects);
        true
    });
}

pub(crate) fn replace(old: u64, new: u64) {
    if old == new || old == 0 || new == 0 {
        return;
    }
    let Ok(mut readers) = READERS.lock() else {
        return;
    };
    let Some(reader) = readers.active.as_mut() else {
        return;
    };
    let history = &mut reader.tool_history;
    if history.relocated.remove(&old) {
        history.relocated.insert(new);
        history.removed.insert(old);
    }
    if history.removed.contains(&old) && reader.unmanaged.contains_key(&new) {
        history.removed.insert(new);
    }
    for command in history.undo.iter_mut().chain(&mut history.redo) {
        command.replace_object(old, new);
    }
}

pub(crate) fn submit_finish(change: FinishChange) -> bool {
    user_tools::running()
        && update(|reader, effects| {
            reader
                .tool_history
                .push(Command::Finish(Box::new(change)), effects);
            true
        })
}

pub(crate) fn terrain(lot: u64, stroke: Stroke<'_>) -> bool {
    update(|reader, effects| {
        let Ok(Some(change)) = TerrainChange::prepare(reader, lot, stroke) else {
            return false;
        };
        let mut command = Command::Terrain(Box::new(change));
        if !command.apply(reader, true, effects) {
            return false;
        }
        reader.tool_history.push(command, effects);
        true
    })
}

pub(super) fn structure(change: super::structure::Change) -> bool {
    update(|reader, effects| {
        let mut command = Command::Structure(Box::new(change));
        if !command.apply(reader, true, effects) {
            return false;
        }
        reader.tool_history.push(command, effects);
        true
    })
}

/// A modular flight and its scene helper must be restored together. The
/// helper remains owned by the history while its geometry is absent.
pub(super) fn flight(
    lot: u64,
    owner: u64,
    created: bool,
    change: &mut Option<super::structure::Change>,
    finish: &mut Option<FinishChange>,
) -> bool {
    update(|reader, effects| {
        if manager_of_object(reader, owner) != Some(lot) {
            return false;
        }
        let Some(change) = change.take() else {
            return false;
        };
        effects.structure(&change);
        let mut member = Member::new(owner);
        if !created {
            member.leave(reader, effects);
        }
        if created {
            effects.events.push((18, owner, lot));
        }
        let mut commands = vec![Command::Structure(Box::new(change))];
        if let Some(change) = finish.take() {
            commands.push(Command::Finish(Box::new(change)));
        }
        commands.push(Command::Objects {
            lot,
            objects: vec![member],
            creation: created,
            blueprint: false,
        });
        reader.tool_history.push(Command::Batch(commands), effects);
        true
    })
}

pub(super) fn surfaces(
    geometry: Option<super::structure::Change>,
    materials: FinishChange,
) -> bool {
    update(|reader, effects| {
        let finish = Command::Finish(Box::new(materials));
        let command = if let Some(change) = geometry {
            effects.structure(&change);
            Command::Batch(vec![Command::Structure(Box::new(change)), finish])
        } else {
            finish
        };
        reader.tool_history.push(command, effects);
        true
    })
}

/// Construction resources and material overrides have already been
/// published. The caller keeps them for rollback until all managers agree.
pub(super) fn realized(
    lot: u64,
    sources: &[u64],
    created: &[u64],
    geometry: &mut Option<super::structure::Change>,
    materials: &mut Option<FinishChange>,
) -> bool {
    update(|reader, effects| {
        if sources.is_empty()
            || sources
                .iter()
                .chain(created)
                .any(|&id| manager_of_object(reader, id) != Some(lot))
        {
            return false;
        }
        let mut originals = Vec::with_capacity(sources.len());
        for &id in sources {
            let mut member = Member::new(id);
            member.leave(reader, effects);
            originals.push(member);
        }
        let mut batch = vec![Command::Objects {
            lot,
            objects: originals,
            creation: false,
            blueprint: false,
        }];
        if let Some(change) = geometry.take() {
            effects.structure(&change);
            batch.push(Command::Structure(Box::new(change)));
        }
        if let Some(change) = materials.take() {
            batch.push(Command::Finish(Box::new(change)));
        }
        if !created.is_empty() {
            let objects = created.iter().rev().map(|&id| Member::new(id)).collect();
            batch.push(Command::Objects {
                lot,
                objects,
                creation: true,
                blueprint: false,
            });
            for &id in created {
                rooms::changes::follow(reader, id);
                effects.events.push((18, id, lot));
            }
        }
        effects.dirty.push(lot);
        reader.tool_history.push(Command::Batch(batch), effects);
        true
    })
}

pub(in crate::saved_native_reader) fn delete(
    lot: u64,
    ids: Vec<u64>,
    blueprint: bool,
    record: bool,
) -> bool {
    update(|reader, effects| {
        let mut objects = ids
            .into_iter()
            .filter(|&id| manager_of_object(reader, id) == Some(lot))
            .map(Member::new)
            .collect::<Vec<_>>();
        if objects.is_empty() {
            return false;
        }
        for object in &mut objects {
            object.leave(reader, effects);
            if lot == reader.global_object_group {
                continue;
            }
            if !blueprint {
                effects.events.push((35, object.id, 2));
                effects.events.push((40, object.id, 0));
            }
        }
        if lot != reader.global_object_group {
            effects.dirty.push(lot);
        }
        let command = Command::Objects {
            lot,
            objects,
            creation: false,
            blueprint,
        };
        if record {
            reader.tool_history.push(command, effects);
        } else {
            command.discard(effects);
        }
        true
    })
}

pub(in crate::saved_native_reader) fn placed(
    lot: u64,
    id: u64,
    from: NativeTransform,
    to: NativeTransform,
    created: bool,
) {
    update(|reader, effects| {
        if manager_of_object(reader, id) != Some(lot) {
            return false;
        }
        if created || from != to {
            rooms::changes::follow(reader, id);
            effects.transition(id, from, to);
            let command = if created {
                Command::Objects {
                    lot,
                    objects: vec![Member::new(id)],
                    creation: true,
                    blueprint: lot != reader.global_object_group
                        && reader.play_mode == user_tools::PlayMode::Blueprint,
                }
            } else {
                let mut stack = vec![id];
                let mut seen = BTreeSet::new();
                while let Some(owner) = stack.pop() {
                    if seen.insert(owner) {
                        if !reader.dynamic.contains_key(&owner) {
                            reader.tool_history.relocated.insert(owner);
                        }
                        stack.extend(reader.world.children(owner).map(|c| c.guid));
                    }
                }
                Command::Move { lot, id, from, to }
            };
            reader.tool_history.push(command, effects);
            if lot != reader.global_object_group {
                effects.dirty.push(lot);
            }
        }
        if lot != reader.global_object_group {
            effects.events.push((18, id, lot));
            effects.events.push((35, id, 0));
        }
        true
    });
}

pub(crate) fn change_history(redo: bool) {
    update(|reader, effects| {
        if redo && !reader.tool_history.can_redo(reader.play_mode) {
            return false;
        }
        let mut moved = false;
        loop {
            let history = &mut reader.tool_history;
            let next = if redo {
                history.redo.pop()
            } else {
                history.undo.pop_back()
            };
            let Some(mut command) = next else {
                break;
            };
            let grouped =
                command.blueprint() && reader.play_mode != user_tools::PlayMode::Blueprint;
            if !command.apply(reader, redo, effects) {
                command.discard(effects);
                let history = &mut reader.tool_history;
                if redo {
                    for invalid in history.redo.drain(..) {
                        invalid.discard(effects);
                    }
                } else {
                    for invalid in history.undo.drain(..) {
                        invalid.discard(effects);
                    }
                }
                break;
            }
            moved = true;
            let history = &mut reader.tool_history;
            let following = if redo {
                history.undo.push_back(command);
                history.redo.last()
            } else {
                history.redo.push(command);
                history.undo.back()
            };
            if !grouped || !following.is_some_and(Command::blueprint) {
                break;
            }
        }
        moved
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn object(id: u64, suspended: bool) -> Command {
        let suspended = suspended.then_some(Suspended {
            attachment: None,
            position_in_index: None,
            visible: true,
            registered: false,
            in_routing: false,
            active_audio: false,
        });
        Command::Objects {
            lot: 1,
            objects: vec![Member { id, suspended }],
            creation: false,
            blueprint: false,
        }
    }

    #[test]
    fn reassigning_a_holder_retargets_undo_and_redo_without_changing_the_child() {
        let mut pose = NativeTransform {
            position: [1., 2., 3.],
            rotation: [0., 0., 0., 1.],
            parent: Some(NativeParent {
                guid: 4,
                slot_hash: 55,
                flags: [1, 0],
            }),
        };
        let mut command = Command::Move {
            lot: 1,
            id: 3,
            from: pose,
            to: NativeTransform {
                parent: None,
                ..pose
            },
        };
        command.replace_object(4, 77);
        let Command::Move { id, from, to, .. } = command else {
            unreachable!()
        };
        pose.parent.as_mut().unwrap().guid = 77;
        assert_eq!(id, 3);
        assert_eq!(from, pose);
        assert_eq!(to.parent, None);
        let mut effects = Effects::default();
        effects.transition(id, from, to);
        effects.transition(id, to, from);
        let parent = pose.parent.unwrap();
        assert_eq!(effects.slots, vec![(id, parent, false), (id, parent, true)]);
    }

    #[test]
    fn blueprint_redo_is_hidden_until_a_room_is_in_the_queue() {
        use user_tools::PlayMode::*;
        let mut history = History::default();
        let mut pending = object(1, false);
        if let Command::Objects { blueprint, .. } = &mut pending {
            *blueprint = true;
        }
        history.redo.push(pending);
        assert_eq!(history.visible_counts(Build, false), (0, 0));
        assert_eq!(history.visible_counts(Blueprint, false), (0, 1));
        history.redo.push(Command::Batch(vec![object(2, false)]));
        assert_eq!(history.visible_counts(Build, false), (0, 2));
        assert_eq!(history.visible_counts(Build, true), (0, 0));
    }

    #[test]
    fn eviction_only_retires_objects_still_outside_the_scene() {
        let mut history = History::default();
        let mut effects = Effects::default();
        history.push(object(1, true), &mut effects);
        for id in 2..=CAPACITY as u64 {
            history.push(object(id, false), &mut effects);
        }
        history.push(object(9999, false), &mut effects);
        assert_eq!(effects.retire, [1]);
        assert_eq!(history.counts(), (CAPACITY as u64, 0));
        history.clear(false, &mut effects);
        assert_eq!(effects.retire, [1]);
    }

    #[test]
    fn edits_invalidate_redo_and_replacement_follows_the_live_identity() {
        let mut history = History::default();
        let mut effects = Effects::default();
        let mut previous = object(42, true);
        previous.replace_object(42, 7);
        history.redo.push(previous);
        history.push(object(8, false), &mut effects);
        assert_eq!(history.counts(), (1, 0));
        assert_eq!(effects.retire, [7]);
    }
}
