//! Undoable objects remain in the world's handle table until no command can
//! restore them. They leave scene, audio, routing and spatial queries together.

use super::{apply_pose, events, manager_of_object, user_tools, NativeTransform, Reader, READERS};
use crate::design::swap::FinishChange;
use crate::save_resource_scope;
use crate::saved_native_reader::lot_terrain::tools::{Painted, Stroke, TerrainChange};
use crate::saved_native_reader::{
    footprints, lot_state, resume_object_sounds, rooms, slot_links, wall_placement,
};
use anyhow::Context;
use oh_dbpf::Tgi;
use oh_world::native_objects::NativeParent;
use std::collections::{BTreeMap, BTreeSet, VecDeque};

const CAPACITY: usize = 512;

/// Edit types of World event 35. Object scripts ignore `UNDONE` and `REDONE`.
const PLACED: u64 = 0;
const DELETED: u64 = 2;
const UNDONE: u64 = 3;
const REDONE: u64 = 4;
const HIDDEN: u64 = 5;
const UNDO_PLACED: u64 = 7;
/// World event 42: 0 on a wall, 1 on the ground.
const MODE: u32 = 42;

#[derive(Default)]
pub(in crate::saved_native_reader) struct History {
    undo: VecDeque<Command>,
    redo: Vec<Command>,
    /// Paid by the commands, but not yet a whole unit of money.
    change: f64,
    // The source lot still holds the removed objects. This set describes the
    // live scene and deliberately survives flushing either command queue.
    pub(in crate::saved_native_reader) removed: BTreeSet<u64>,
}

enum Command {
    Objects {
        lot: u64,
        objects: Vec<Member>,
        creation: bool,
        blueprint: bool,
        /// Placed or sold with the hand tool, which tells the scripts.
        hand: bool,
        /// Charged by the command and its redo, returned by an undo. It is
        /// zero when the family could not be charged at that time.
        paid: f32,
        /// The deleted objects are in the family inventory, which owns them.
        stowed: bool,
    },
    Move {
        lot: u64,
        id: u64,
        from: NativeTransform,
        to: NativeTransform,
        /// The placement mode before and after, for a product that has one.
        modes: Option<[u32; 2]>,
        /// Its height on the wall before and after.
        raised: [f32; 2],
    },
    Finish(Box<FinishChange>),
    Terrain(Box<TerrainChange>),
    Structure(Box<super::structure::Change>),
    /// One command of the player and what it costs beside the objects in it.
    /// The price is charged and returned as that of `Objects` is.
    Batch(Vec<Command>, f32),
}

pub(in crate::saved_native_reader) struct Member {
    id: u64,
    /// The product stands on the ground or hangs on a wall.
    has_mode: bool,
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

/// Records a room without walls, floors and materials.
#[cfg(test)]
pub(in crate::saved_native_reader) fn record_realized(
    lot: u64,
    sources: &[u64],
    created: &[u64],
    paid: f32,
) -> bool {
    realized(lot, sources, created, &mut None, &mut None, paid)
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
            has_mode: false,
            suspended: None,
        }
    }

    fn leave(&mut self, reader: &mut Reader, effects: &mut Effects) {
        let id = self.id;
        rooms::changes::close(reader, id);
        let attachment = if let Some(pose) = effects.lifted.remove(&id) {
            // The scripts know that it left its slot. A handler can have put
            // it into another one since.
            slot_links::detach(reader, id);
            pose
        } else {
            let pose =
                attached_pose(reader, id).filter(|_| slot_links::detach(reader, id) == Some(true));
            if let Some(parent) = pose.and_then(|pose| pose.parent) {
                effects.steps.push(Step::Slot(id, parent, None));
            }
            pose
        };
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
        crate::saved_native_reader::routes::door_portals::leave(reader, id);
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
        reader.list_again(id);
        reader.locations.moved(id);
        rooms::changes::follow(reader, id);
        reader.tool_history.removed.remove(&id);
        if let Some(pose) = state.attachment {
            effects.steps.push(Step::Return(id, pose));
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
        // Nothing else brings the passages back after an undo.
        crate::saved_native_reader::routes::door_portals::enter(reader, id);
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
            Self::Batch(commands, _) => {
                for command in commands {
                    command.replace_object(old, new);
                }
            }
        }
    }

    fn discard(self, effects: &mut Effects) {
        match self {
            Self::Objects { stowed: true, .. } => {}
            Self::Objects { objects, .. } => {
                effects.retire.extend(
                    objects
                        .into_iter()
                        .filter(|s| s.suspended.is_some())
                        .map(|s| s.id),
                );
            }
            Self::Batch(commands, _) => {
                for command in commands {
                    command.discard(effects);
                }
            }
            _ => {}
        }
    }

    fn apply(&mut self, reader: &mut Reader, redo: bool, effects: &mut Effects) -> bool {
        let edit = if redo { REDONE } else { UNDONE };
        match self {
            Self::Objects {
                lot,
                objects,
                creation,
                hand,
                paid,
                ..
            } => {
                let hand = *hand && *lot != reader.global_object_group;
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
                        if hand {
                            let link = item.suspended.as_ref().and_then(|s| s.attachment?.parent);
                            let key = product(reader, item.id);
                            effects.steps.push(Step::Created(item.id, key));
                            let mode = wall_placement::stored(reader, item.id);
                            if item.has_mode {
                                effects.event(MODE, item.id, mode.into());
                            }
                            effects.hover(item.id, link);
                            if item.has_mode && mode != 0 {
                                effects.event(MODE, item.id, mode.into());
                            }
                        }
                        item.enter(reader, effects);
                        if *lot != reader.global_object_group {
                            effects.event(18, item.id, *lot);
                            if hand {
                                effects.event(35, item.id, PLACED);
                            }
                            effects.event(35, item.id, edit);
                        }
                    }
                } else {
                    for item in objects {
                        item.leave(reader, effects);
                        if hand {
                            effects.event(35, item.id, HIDDEN);
                        }
                        if *lot != reader.global_object_group {
                            effects.event(35, item.id, edit);
                        }
                    }
                }
                if *lot != reader.global_object_group {
                    effects.dirty.push(*lot);
                }
                effects.pay(if redo { *paid } else { -*paid });
                true
            }
            Self::Move {
                lot,
                id,
                from,
                to,
                modes,
                raised,
            } => {
                if manager_of_object(reader, *id) != Some(*lot) {
                    return false;
                }
                if raised[0] != raised[1] {
                    let elevation = raised[usize::from(redo)];
                    reader.components.entry(*id).or_default().elevation = elevation;
                }
                let local = *lot != reader.global_object_group;
                if apply_pose(reader, *id, if redo { *to } else { *from }).is_none() {
                    // `put_back` tells the scripts that it stays in place.
                    return false;
                }
                effects.lifted.remove(id);
                let modes = modes.map(|[a, b]| if redo { [a, b] } else { [b, a] });
                if let Some([_, mode]) = modes {
                    wall_placement::store(reader, *id, mode);
                }
                rooms::changes::follow(reader, *id);
                if local {
                    let (previous, next) = if redo { (*from, *to) } else { (*to, *from) };
                    effects.transition(*id, previous, next, true, modes);
                    effects.dirty.push(*lot);
                    effects.event(35, *id, UNDO_PLACED);
                    effects.event(35, *id, edit);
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
            Self::Batch(commands, paid) => {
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
                effects.steps.extend(pending.steps);
                effects.dirty.extend(pending.dirty);
                effects.rebuild.extend(pending.rebuild);
                effects.retire.extend(pending.retire);
                effects.paid += pending.paid;
                effects.pay(if redo { *paid } else { -*paid });
                true
            }
            Self::Terrain(change) => {
                if change.apply(reader, redo).is_err() {
                    return false;
                }
                effects.terrain(change.lot);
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

    pub(in crate::saved_native_reader) fn visible_counts(
        &self,
        mode: user_tools::PlayMode,
        busy: bool,
    ) -> (u64, u64) {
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

    #[cfg(test)]
    pub(in crate::saved_native_reader) fn test_counts(&self) -> (u64, u64) {
        self.counts()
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

/// What the scripts are told, in the order of the original.
#[derive(Debug, PartialEq)]
enum Step {
    World(u32, u64, u64),
    /// `None` leaves the slot, `Some(false)` hovers over it, `Some(true)` is placed.
    Slot(u64, NativeParent, Option<bool>),
    /// Stands in its slot again. The pickup handler of a broom lets go of the
    /// stand even when the pickup only announces the returning object.
    Return(u64, NativeTransform),
    Created(u64, Tgi),
}

#[derive(Default)]
pub(super) struct Effects {
    steps: Vec<Step>,
    /// Objects that the hand took before the command, with their slot pose.
    lifted: Lifted,
    rebuild: std::collections::BTreeSet<u64>,
    sounds: Vec<(u64, Vec<(u32, String)>)>,
    retire: Vec<u64>,
    dirty: Vec<u64>,
    paid: f64,
    /// Whole units for the scripts, negative when the family pays.
    funds: i32,
}

fn active_world(handle: u32) -> bool {
    READERS
        .lock()
        .is_ok_and(|r| r.active.as_ref().is_some_and(|a| a.handle == handle))
}

type Lifted = BTreeMap<u64, Option<NativeTransform>>;

fn attached_pose(reader: &Reader, id: u64) -> Option<NativeTransform> {
    super::edit_pose(reader, id).filter(|pose| pose.parent.is_some())
}

/// Puts an object back into the slot of `pose`, unless it is still there.
fn attach_again(reader: &mut Reader, id: u64, pose: NativeTransform) -> bool {
    attached_pose(reader, id).is_some_and(|now| now.parent == pose.parent)
        || slot_links::restore_attachment(reader, id, pose).is_ok_and(|code| code == 0)
}

impl Effects {
    fn pay(&mut self, amount: f32) {
        self.paid += f64::from(amount);
    }

    /// Fractions add up over all commands. The money and the part that stays
    /// aside together return to what they were, though a step can round by one.
    fn settle(&mut self, history: &mut History) {
        history.change += std::mem::take(&mut self.paid);
        let whole = history.change.round_ties_even();
        history.change -= whole;
        self.funds = -(whole as i32);
    }

    fn event(&mut self, event: u32, id: u64, value: u64) {
        self.steps.push(Step::World(event, id, value));
    }

    /// Tells the scripts that what the hand took stays, as no command used it.
    fn put_back(&mut self, reader: &mut Reader) {
        for (id, pose) in std::mem::take(&mut self.lifted) {
            let lot = manager_of_object(reader, id);
            if !lot.is_some_and(|lot| reader.lot_ids.contains(&lot)) {
                continue;
            }
            if let Some(pose) = pose {
                let attached = attach_again(reader, id, pose);
                if let Some(parent) = pose.parent.filter(|_| attached) {
                    self.steps.push(Step::Slot(id, parent, Some(true)));
                }
            }
            let mode = wall_placement::stored(reader, id);
            if mode != 0 {
                self.event(MODE, id, mode.into());
            }
            self.event(35, id, UNDO_PLACED);
        }
    }

    /// The hand holds a returning object over its place before it lets go.
    fn hover(&mut self, id: u64, link: Option<NativeParent>) {
        if let Some(link) = link {
            self.steps.push(Step::Slot(id, link, Some(false)));
        } else {
            self.event(39, id, 0);
            self.event(37, id, 0);
        }
    }

    fn transition(
        &mut self,
        id: u64,
        from: NativeTransform,
        to: NativeTransform,
        hover: bool,
        modes: Option<[u32; 2]>,
    ) {
        let changed = from.parent != to.parent;
        if let Some(link) = from.parent.filter(|_| changed) {
            self.steps.push(Step::Slot(id, link, None));
        }
        if hover {
            if let Some([_, mode]) = modes {
                self.event(MODE, id, mode.into());
            }
            self.hover(id, to.parent);
            if let Some([_, mode]) = modes.filter(|[before, after]| before != after) {
                self.event(MODE, id, mode.into());
            }
        }
        if let Some(link) = to.parent.filter(|_| changed) {
            self.steps.push(Step::Slot(id, link, Some(true)));
        }
    }

    fn terrain(&mut self, lot: u64) {
        self.dirty.push(lot);
        self.rebuild.insert(lot);
    }

    fn structure(&mut self, change: &super::structure::Change) {
        use oh_formats::types;
        self.dirty.push(change.lot);
        self.rebuild.insert(change.lot);
        if change.touches(types::LOT_WALL) {
            self.event(47, change.lot, 0);
        }
        if change.touches(types::LOT_ROOF) {
            self.event(71, 0, 0);
        }
        if change.touches(types::LDES) || change.touches(types::LOT_ROOF) {
            self.event(68, change.lot, 0);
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
            super::structure::settle_owners(id, |owner| events::world(25, owner, 0));
        }
        for id in self.dirty {
            if !active_world(world) {
                return;
            }
            lot_state::mark_worth_dirty(id);
            crate::save_resource_scope::mark_lot(id);
        }
        for (id, sounds) in self.sounds {
            resume_object_sounds(world, id, sounds);
        }
        for step in self.steps {
            if !active_world(world) {
                return;
            }
            match step {
                Step::World(event, id, value) => {
                    events::world(event, id, value);
                }
                Step::Slot(id, link, placed) => events::slot(id, link, placed),
                Step::Return(id, pose) => {
                    let attached = READERS.lock().is_ok_and(|mut readers| {
                        let reader = readers.active.as_mut();
                        reader.is_some_and(|reader| attach_again(reader, id, pose))
                    });
                    if let Some(link) = pose.parent.filter(|_| attached) {
                        events::slot(id, link, Some(true));
                    }
                }
                Step::Created(id, key) => events::pickup(id, events::Pickup::Created, key),
            }
        }
        if self.funds != 0 {
            if !active_world(world) {
                return;
            }
            user_tools::funds::make_change(self.funds);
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

pub(super) fn update(f: impl FnOnce(&mut Reader, &mut Effects) -> bool) -> bool {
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
        let result = f(reader, &mut effects);
        effects.settle(&mut reader.tool_history);
        (reader.handle, before, result)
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
    if reader.world.is_displaced(old) {
        history.removed.insert(old);
    }
    if history.removed.contains(&old) && reader.unmanaged.contains_key(&new) {
        history.removed.insert(new);
    }
    for command in history.undo.iter_mut().chain(&mut history.redo) {
        command.replace_object(old, new);
    }
}

/// Records paint that is already in place, which cost the family `paid`.
pub(crate) fn submit_finish(change: FinishChange, paid: f32) -> bool {
    user_tools::running() && surfaces(None, change, paid)
}

pub(crate) fn terrain(lot: u64, stroke: Stroke<'_>) -> bool {
    update(|reader, effects| {
        let change = save_resource_scope::active_package()
            .and_then(|package| package.context("no active lot package"))
            .and_then(|package| {
                TerrainChange::prepare(reader, &package, lot, stroke, &mut Painted::default())
            });
        let change = match change {
            Ok(Some(change)) => change,
            Ok(None) => return false,
            Err(error) => {
                if super::super::sacs::query_trace() {
                    eprintln!("TERRAIN_FAIL lot={lot:016X} error=\"{error:#}\"");
                }
                return false;
            }
        };
        push_terrain(reader, effects, change).is_ok()
    })
}

/// Makes the edit and records it. Gives it back when the lot refuses it.
pub(super) fn push_terrain(
    reader: &mut Reader,
    effects: &mut Effects,
    change: TerrainChange,
) -> Result<(), TerrainChange> {
    if change.apply(reader, true).is_err() {
        return Err(change);
    }
    effects.terrain(change.lot);
    let command = Command::Terrain(Box::new(change));
    reader.tool_history.push(command, effects);
    Ok(())
}

pub(super) fn structure(change: super::structure::Change, paid: f32) -> bool {
    update(|reader, effects| {
        let mut command = Command::Batch(vec![Command::Structure(Box::new(change))], paid);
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
    paid: f32,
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
            effects.event(18, owner, lot);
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
            hand: false,
            paid: 0.,
            stowed: false,
        });
        effects.pay(paid);
        reader
            .tool_history
            .push(Command::Batch(commands, paid), effects);
        true
    })
}

pub(super) fn surfaces(
    geometry: Option<super::structure::Change>,
    materials: FinishChange,
    paid: f32,
) -> bool {
    update(|reader, effects| {
        let mut commands = Vec::with_capacity(2);
        if let Some(change) = geometry {
            effects.structure(&change);
            commands.push(Command::Structure(Box::new(change)));
        }
        commands.push(Command::Finish(Box::new(materials)));
        effects.pay(paid);
        reader
            .tool_history
            .push(Command::Batch(commands, paid), effects);
        true
    })
}

/// Construction resources and material overrides have already been
/// published. The caller keeps them for rollback until all managers agree.
///
/// `paid` is the price of the whole room. The command keeps it, so an undo
/// returns exactly that.
pub(super) fn realized(
    lot: u64,
    sources: &[u64],
    created: &[u64],
    geometry: &mut Option<super::structure::Change>,
    materials: &mut Option<FinishChange>,
    paid: f32,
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
            hand: false,
            paid: 0.,
            stowed: false,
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
                hand: false,
                paid: 0.,
                stowed: false,
            });
            for &id in created {
                rooms::changes::follow(reader, id);
                effects.event(18, id, lot);
            }
        }
        effects.dirty.push(lot);
        effects.pay(paid);
        reader
            .tool_history
            .push(Command::Batch(batch, paid), effects);
        true
    })
}

/// `stowed` tells a move into the family inventory from a sale. `paid` is
/// asked once the scripts know that the hand took the objects.
pub(in crate::saved_native_reader) fn delete(
    lot: u64,
    ids: Vec<u64>,
    blueprint: bool,
    record: bool,
    paid: impl FnOnce() -> f32,
    stowed: bool,
) -> bool {
    // The original grabs an object even when a click sells it. A return after
    // that is not a new purchase for the scripts.
    let sold = !blueprint
        && READERS.lock().is_ok_and(|readers| {
            let reader = readers.active.as_ref();
            reader.is_some_and(|reader| lot != reader.global_object_group)
        });
    let lifted = if sold {
        lift(lot, &ids, events::Pickup::Grabbed, false)
    } else {
        Lifted::new()
    };
    let paid = paid();
    update(|reader, effects| {
        effects.lifted = lifted;
        let mut objects = ids
            .into_iter()
            .filter(|&id| manager_of_object(reader, id) == Some(lot))
            .map(Member::new)
            .collect::<Vec<_>>();
        if objects.is_empty() {
            return false;
        }
        for object in &mut objects {
            object.has_mode = sold && wall_placement::has_mode_in(reader, object.id);
            object.leave(reader, effects);
            if lot == reader.global_object_group {
                continue;
            }
            if !blueprint {
                effects.event(35, object.id, DELETED);
                effects.event(40, object.id, 0);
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
            hand: !blueprint,
            paid,
            stowed,
        };
        effects.pay(paid);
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
    mode: Option<u32>,
    paid: f32,
) {
    update(|reader, effects| {
        if manager_of_object(reader, id) != Some(lot) {
            return false;
        }
        let modes = mode.map(|mode| [wall_placement::stored(reader, id), mode]);
        if let Some(mode) = mode {
            wall_placement::store(reader, id, mode);
        }
        let elevation = reader.components.get(&id).map_or(0., |c| c.elevation);
        let raised = [reader.hand.settled(id).unwrap_or(elevation), elevation];
        if created || from != to || modes.is_some_and(|[before, after]| before != after) {
            rooms::changes::follow(reader, id);
            effects.pay(paid);
            effects.transition(id, from, to, false, None);
            let command = if created {
                Command::Objects {
                    lot,
                    objects: vec![Member {
                        has_mode: mode.is_some(),
                        ..Member::new(id)
                    }],
                    creation: true,
                    blueprint: lot != reader.global_object_group
                        && reader.play_mode == user_tools::PlayMode::Blueprint,
                    hand: true,
                    paid,
                    stowed: false,
                }
            } else {
                Command::Move {
                    lot,
                    id,
                    from,
                    to,
                    modes,
                    raised,
                }
            };
            reader.tool_history.push(command, effects);
            if lot != reader.global_object_group {
                effects.dirty.push(lot);
            }
        }
        if lot != reader.global_object_group {
            effects.event(18, id, lot);
            effects.event(35, id, PLACED);
        }
        true
    });
}

fn product(reader: &Reader, id: u64) -> Tgi {
    let object = reader.world.handle_for_guid(id);
    object
        .and_then(|handle| reader.world.get(handle)?.catalog)
        .unwrap_or(user_tools::input::EMPTY)
}

/// Tells the scripts that the hand takes these objects of a lot, while they
/// are still there, and takes them out of their slots. The slot pose is read
/// first, because the handler of a broom lets go of its stand.
fn lift(lot: u64, ids: &[u64], kind: events::Pickup, on_ground: bool) -> Lifted {
    let objects: Vec<_> = {
        let Ok(readers) = READERS.lock() else {
            return Lifted::new();
        };
        let Some(reader) = readers.active.as_ref() else {
            return Lifted::new();
        };
        ids.iter()
            .filter(|&&id| manager_of_object(reader, id) == Some(lot))
            .map(|&id| (id, product(reader, id), attached_pose(reader, id)))
            .collect()
    };
    let mut lifted = Lifted::new();
    for (id, key, pose) in objects {
        events::pickup(id, kind, key);
        if on_ground {
            events::world(MODE, id, 0);
        }
        if let Some(parent) = pose.and_then(|pose| pose.parent) {
            if let Ok(mut readers) = READERS.lock() {
                if let Some(reader) = readers.active.as_mut() {
                    slot_links::detach(reader, id);
                }
            }
            events::slot(id, parent, None);
        }
        lifted.insert(id, pose);
    }
    lifted
}

/// What the next undo or redo takes from its place by hand: the objects that
/// go away with their placement mode, and the ones that only move.
#[derive(Default)]
struct Grabbed {
    leaving: Vec<(u64, u64, bool)>,
    moving: Vec<(u64, Tgi, Option<NativeTransform>)>,
}

fn grabbed(reader: &Reader, redo: bool) -> Grabbed {
    let history = &reader.tool_history;
    if redo && !history.can_redo(reader.play_mode) {
        return Grabbed::default();
    }
    let commands: Vec<&Command> = if redo {
        history.redo.iter().rev().collect()
    } else {
        history.undo.iter().rev().collect()
    };
    let grouped = reader.play_mode != user_tools::PlayMode::Blueprint
        && commands.first().is_some_and(|command| command.blueprint());
    let count = if grouped {
        commands.iter().take_while(|c| c.blueprint()).count()
    } else {
        1
    };
    let mut found = Grabbed::default();
    let here =
        |lot, id| lot != reader.global_object_group && manager_of_object(reader, id) == Some(lot);
    for command in commands.into_iter().take(count) {
        match command {
            Command::Objects {
                lot,
                objects,
                creation,
                hand: true,
                ..
            } if redo != *creation => {
                found
                    .leaving
                    .extend(
                        objects
                            .iter()
                            .filter(|item| here(*lot, item.id))
                            .map(|item| {
                                let on_ground =
                                    item.has_mode && wall_placement::stored(reader, item.id) != 0;
                                (*lot, item.id, on_ground)
                            }),
                    )
            }
            Command::Move { lot, id, .. } if here(*lot, *id) => {
                let slot = attached_pose(reader, *id);
                found.moving.push((*id, product(reader, *id), slot));
            }
            _ => {}
        }
    }
    found
}

pub(crate) fn change_history(redo: bool) {
    // The scripts take the portals and room marks of an object away when the
    // hand picks it up. They must hear it while the object is on its lot.
    let grabbed = READERS
        .lock()
        .ok()
        .and_then(|readers| Some(grabbed(readers.active.as_ref()?, redo)))
        .unwrap_or_default();
    let mut lifted = Lifted::new();
    for (id, key, slot) in grabbed.moving {
        events::pickup(id, events::Pickup::UndoGrab, key);
        lifted.insert(id, slot);
    }
    for (lot, id, on_ground) in grabbed.leaving {
        let one = lift(lot, &[id], events::Pickup::UndoGrab, on_ground);
        if one.is_empty() {
            continue;
        }
        lifted.extend(one);
        // The handler of a door looks for its room on the lot of the door.
        events::world(35, id, DELETED);
    }
    update(|reader, effects| {
        effects.lifted = lifted;
        if redo && !reader.tool_history.can_redo(reader.play_mode) {
            effects.put_back(reader);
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
        effects.put_back(reader);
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
            objects: vec![Member {
                has_mode: false,
                id,
                suspended,
            }],
            creation: false,
            blueprint: false,
            hand: false,
            paid: 0.,
            stowed: false,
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
            modes: None,
            raised: [0.; 2],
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
        effects.transition(id, from, to, false, None);
        effects.transition(id, to, from, false, None);
        let parent = pose.parent.unwrap();
        assert_eq!(
            effects.steps,
            [
                Step::Slot(id, parent, None),
                Step::Slot(id, parent, Some(true))
            ]
        );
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
        history
            .redo
            .push(Command::Batch(vec![object(2, false)], 0.));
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
