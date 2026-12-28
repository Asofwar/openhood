//! Named Transform parenting through the active save and installed catalog.

use std::io::{self, Write};

use anyhow::{ensure, Context, Result};
use oh_formats::lot::{parse_slot_table, StaticSlot};
use oh_world::native_objects::{NativeParent, NativeTransform, SlotAttachment};

use super::super::swarm::graph::compose;
use super::super::{
    is_new_clip_failure, look_target, record_unimplemented_in, Reader, SavedPlacedLocation, READERS,
};

pub(super) const BAD_CHILD: i32 = 1001;
pub(super) const BAD_PARENT: i32 = 1002;
pub(super) const NO_COMPONENT: i32 = 3;
pub(super) const MISSING_SLOT: i32 = 4;
pub(in crate::saved_native_reader) const NO_BONE: i32 = 8;

/// An animated attachment follows the joint even while the owner stands still.
pub(in crate::saved_native_reader) struct Joint {
    parent: NativeParent,
    bone: u32,
    /// What the row of the slot adds in the frame of the bone.
    adjustment: Option<[[f32; 4]; 3]>,
    rig: oh_dbpf::Tgi,
    samples: Vec<crate::sim_frame::SimSampleV1>,
    /// The child stands at the resting bone or at an old pose, because the
    /// Sim has no model yet. Set before the first wait is traced.
    waiting: bool,
    traced: bool,
    /// The save made this link, not a script call that could be refused.
    saved: bool,
    /// An unreadable bone of a saved link is logged once.
    logged: bool,
    /// An event of a clip made this link, so no script waits for it.
    of_clip: bool,
}

/// A Sim is posed by its model, which needs the outfit's bone adjustments.
fn lacks_model(reader: &Reader, owner: u64) -> bool {
    let world = &reader.world;
    world
        .handle_for_guid(owner)
        .and_then(|handle| world.get(handle))
        .is_some_and(|owner| owner.spatial.sim)
        && crate::sim_models::built_model(reader.handle, owner).is_none()
}

impl Joint {
    pub(in crate::saved_native_reader) fn new(
        reader: &Reader,
        parent: NativeParent,
        bone: u32,
    ) -> Option<Self> {
        let &(rig, _) = reader.animation_rigs.get(&parent.guid)?;
        let samples = reader
            .components
            .get(&parent.guid)
            .and_then(|item| item.samples())
            .map_or_else(Vec::new, |data| data.to_vec());
        Some(Self {
            parent,
            bone,
            adjustment: None,
            rig,
            samples,
            waiting: lacks_model(reader, parent.guid),
            traced: false,
            saved: false,
            logged: false,
            of_clip: false,
        })
    }

    /// The joint of a link that names the slot `row`.
    fn of_slot(reader: &Reader, parent: NativeParent, row: &StaticSlot) -> Option<Self> {
        Some(Self {
            adjustment: row.adjustment(),
            ..Self::new(reader, parent, row.bone_hash)?
        })
    }

    /// Whether the Sim's pose is still to come.
    #[cfg(test)]
    pub(in crate::saved_native_reader) fn waits(&self) -> bool {
        self.waiting
    }

    pub(in crate::saved_native_reader) fn frame(&self, reader: &Reader) -> Result<[[f32; 4]; 3]> {
        self.resolve(reader)?.context("unresolved slot bone")
    }

    fn resolve(&self, reader: &Reader) -> Result<Option<[[f32; 4]; 3]>> {
        let parent = self.parent.guid;
        let owner = reader
            .world
            .handle_for_guid(parent)
            .and_then(|h| reader.world.get(h))
            .context("missing joint owner")?;
        let bone = if owner.spatial.sim {
            match look_target::sim_joint(reader, parent, self.bone)? {
                Some(frame) => frame,
                // The original takes the bone of the rig, posed or not.
                None => look_target::resting_joint(self.rig, self.bone)?,
            }
        } else {
            look_target::object_joint(reader, parent, self.rig, self.bone)?
        };
        Ok(bone.map(|bone| match self.adjustment {
            Some(adjustment) => compose(bone, adjustment),
            None => bone,
        }))
    }

    fn update(&mut self, reader: &mut Reader, child: u64) -> Result<bool> {
        let parent = self.parent.guid;
        let current = reader
            .world
            .handle_for_guid(child)
            .and_then(|h| reader.world.get(h)?.transform?.parent);
        if current != Some(self.parent) {
            return Ok(false);
        }
        let samples = reader
            .components
            .get(&parent)
            .and_then(|item| item.samples());
        let samples = samples.as_deref().unwrap_or_default();
        let &(rig, _) = reader
            .animation_rigs
            .get(&parent)
            .context("missing slot rig")?;
        if !self.waiting
            && rig == self.rig
            && self.samples == samples
            && !reader.time_controllers.contains_key(&parent)
        {
            return Ok(true);
        }
        // Until the model is assembled the child keeps its last frame and
        // the joint retries.
        if lacks_model(reader, parent) {
            if !self.traced && std::env::var_os("OPENHOOD_QUERY_TRACE").is_some() {
                eprintln!(
                    "SLOTS_FAIL wait=model child={child:016X} parent={parent:016X} bone={:08X}",
                    self.bone
                );
            }
            (self.waiting, self.traced) = (true, true);
            return Ok(true);
        }
        self.waiting = false;
        self.rig = rig;
        let frame = self.frame(reader)?;
        show_frame(reader, child, self.parent, frame).context("invalid animated slot frame")?;
        self.samples.clear();
        self.samples.extend_from_slice(samples);
        Ok(true)
    }
}

/// Shows the child at the bone's present frame. The Transform poses stay, so
/// nothing that a query or a footprint remembers changes.
pub(in crate::saved_native_reader) fn show_frame(
    reader: &mut Reader,
    child: u64,
    parent: NativeParent,
    frame: [[f32; 4]; 3],
) -> Option<()> {
    reader.world.update_slot_frame(child, parent, frame)?;
    Some(())
}

/// The joint of the bone a saved link names, itself or through the row of its
/// slot. A slot table that no package has gives none, an unreadable one is an
/// error.
fn linked_joint(reader: &Reader, link: NativeParent) -> Result<Option<Joint>> {
    if link.flags[1] != 0 {
        return Ok(Joint::new(reader, link, link.slot_hash));
    }
    if !reader.animation_rigs.contains_key(&link.guid) {
        return Ok(None);
    }
    let world = &reader.world;
    let owner = world.handle_for_guid(link.guid);
    let owner = owner.and_then(|handle| world.get(handle));
    let Some(key) = owner.and_then(|owner| owner.slot_resource) else {
        return Ok(None);
    };
    let table = crate::slots::find_slot_resource(key, |bytes| Ok(parse_slot_table(bytes)?));
    let Some(table) = table.with_context(|| format!("unreadable slot table {key}"))? else {
        return Ok(None);
    };
    let name = link.slot_hash;
    if table.routing.iter().any(|row| row.name_hash == name) {
        return Ok(None);
    }
    let row = table.attachment_slot(name)?;
    let row = row.filter(|row| row.bone_hash != 0);
    Ok(row.and_then(|row| Joint::of_slot(reader, link, row)))
}

/// The original links a loaded object to its bone in the scene as an attachment
/// at play time does, so it follows the animation from the first frame on. A
/// joint that cannot be read leaves the object on its saved frame.
pub(in crate::saved_native_reader) fn follow_saved_bones(reader: &mut Reader) {
    let links: Vec<_> = reader
        .world
        .iter()
        .filter_map(|object| Some((object.guid, object.transform?.parent?)))
        .filter(|(child, _)| reader.world.world_pose(*child).is_some())
        .collect();
    for (child, link) in links {
        let joint = linked_joint(reader, link).unwrap_or_else(|error| {
            eprintln!("Saved object {child:016X} keeps its frame: {error:#}");
            None
        });
        let Some(mut joint) = joint else {
            continue;
        };
        match joint.frame(reader) {
            Ok(_) => {
                // The object still stands on the static frame.
                joint.waiting = true;
                joint.saved = true;
                reader.slot_joints.insert(child, joint);
            }
            Err(error) => eprintln!("Saved object {child:016X} keeps its frame: {error:#}"),
        }
    }
}

/// The animated joint of a slot that names a bone and its present frame, or
/// `None` when the parent has no rig or its rig lacks the bone: a newborn Sim
/// keeps the slot table of a grown one. The row's static record frame is then the whole pose.
/// A Sim or an object with an Animation component is expected to have the bone,
/// so that fallback is traced once per parent and slot under
/// `OPENHOOD_QUERY_TRACE`.
fn joint_or_record(
    reader: &Reader,
    link: NativeParent,
    slot: &StaticSlot,
) -> Result<Option<(Joint, [[f32; 4]; 3])>> {
    let bone = slot.bone_hash;
    let joint = match Joint::of_slot(reader, link, slot) {
        Some(joint) => {
            let frame = joint
                .resolve(reader)
                .with_context(|| format!("bone {bone:08X} of rig {}", joint.rig))?;
            frame.map(|frame| (joint, frame))
        }
        None => None,
    };
    if joint.is_none() && std::env::var_os("OPENHOOD_QUERY_TRACE").is_some() {
        let parent = link.guid;
        let sim = reader
            .world
            .handle_for_guid(parent)
            .and_then(|h| reader.world.get(h))
            .is_some_and(|owner| owner.spatial.sim);
        let animation = reader
            .components
            .get(&parent)
            .is_some_and(|c| c.has_animation_component());
        // Once per parent and slot, like the joint's wait trace.
        static TRACED: std::sync::OnceLock<
            std::sync::Mutex<std::collections::HashSet<(u64, u32)>>,
        > = std::sync::OnceLock::new();
        let first = || {
            TRACED
                .get_or_init(Default::default)
                .lock()
                .is_ok_and(|mut seen| seen.insert((parent, link.slot_hash)))
        };
        if (sim || animation) && first() {
            eprintln!(
                "SLOTS_STATIC parent={parent:016X} slot={:08X} bone={bone:08X} sim={sim} animation={animation}",
                link.slot_hash
            );
        }
    }
    Ok(joint)
}

pub(in crate::saved_native_reader) fn advance(reader: &mut Reader) {
    refresh(reader, None)
}

pub(in crate::saved_native_reader) fn refresh_owner(reader: &mut Reader, owner: u64) {
    refresh(reader, Some(owner))
}

fn refresh(reader: &mut Reader, owner: Option<u64>) {
    if reader.slot_joints.is_empty() {
        return;
    }
    let mut joints = std::mem::take(&mut reader.slot_joints);
    joints.retain(|&child, binding| {
        if owner.is_some_and(|id| id != binding.parent.guid) {
            return true;
        }
        match binding.update(reader, child) {
            Ok(active) => active,
            // The object keeps its last frame until the bone is back.
            Err(error) if binding.saved => {
                if !std::mem::replace(&mut binding.logged, true) {
                    eprintln!("Saved object {child:016X} keeps its last frame: {error:#}");
                }
                true
            }
            Err(error) if binding.of_clip => {
                let name = format!("follow {child:016X}");
                if is_new_clip_failure(reader, &format!("{error:#}"), &name) {
                    eprintln!("Cannot {name} after a clip event: {error:#}");
                }
                true
            }
            Err(error) => {
                let entry = if binding.parent.flags[1] != 0 {
                    "Slots_AttachToBoneWithOffsetImpl"
                } else {
                    "Slots_AttachToSlotImpl"
                };
                record_unimplemented_in(reader, entry);
                let _ = writeln!(
                    io::stderr().lock(),
                    "Cannot update slot of {child:016X} on {:016X} bone {:08X}: {error:#}",
                    binding.parent.guid,
                    binding.bone
                );
                true
            }
        }
    });
    reader.slot_joints = joints;
}

fn refuse_rig(reader: &mut Reader, owner: u64, check: &str, child: u64) {
    if crate::saved_native_reader::sacs::query_trace() {
        eprintln!(
            "ANIMATION_FAIL entry=SACS_SetRigImpl object={owner:016X} check={check} \
             child={child:016X}"
        );
    }
    record_unimplemented_in(reader, "SACS_SetRigImpl");
}

/// The object may have an Animation component without a Slots component.
/// Releasing the old rig is unconditional, even for a missing replacement.
pub(crate) fn set_rig(owner: u64, key: oh_dbpf::Tgi) -> i32 {
    let Ok(mut readers) = READERS.lock() else {
        return -9;
    };
    let Some(reader) = readers.active.as_mut() else {
        return -9;
    };
    let Some(object) = reader
        .world
        .handle_for_guid(owner)
        .and_then(|h| reader.world.get(h))
    else {
        return -9;
    };
    let has_slots = object.has_slots();
    let Some(c) = reader
        .components
        .get_mut(&owner)
        .filter(|c| c.has_animation_component())
    else {
        return -8;
    };

    let mut records = Vec::new();
    if has_slots {
        for child in reader.world.children(owner) {
            let Some(mut local) = child.transform else {
                continue;
            };
            let Some(parent) = local.parent.as_mut() else {
                continue;
            };
            // Linked objects can outlive a later occupant of the same slot.
            parent.flags[0] = u8::from(
                parent.flags[1] == 0
                    && reader.world.slot_occupant(owner, parent.slot_hash) == Some(child.guid),
            );
            let saved = reader
                .slot_joints
                .get(&child.guid)
                .is_some_and(|joint| joint.saved);
            records.push((child.guid, local, saved));
        }
    }
    c.rig_request = Some(key);
    if !records.is_empty() && super::release_children(reader, owner).is_err() {
        refuse_rig(reader, owner, "release_children", owner);
    }
    let controllers = reader
        .animation_rigs
        .remove(&owner)
        .is_some_and(|(_, active)| active);
    let bones = (key.type_id == oh_formats::types::RIG)
        .then(|| {
            let data = crate::object_factory::saved_or_catalog(key).ok()??;
            let rig = oh_formats::rig::parse(&data).ok()?;
            Some(rig.bones.iter().map(|bone| bone.hash).collect::<Vec<_>>())
        })
        .flatten();
    if bones.is_some() {
        reader.animation_rigs.insert(owner, (key, controllers));
    }
    if let Some(clock) = reader.time_controllers.get_mut(&owner) {
        clock.rebind(key, bones);
    }
    reader.look_bindings.get_mut().remove(&owner);
    reader.world.invalidate_resting_attachment_bones(owner);
    reader.touch(owner);
    for (child, local, saved) in records {
        let result = if local.parent.is_some_and(|p| p.flags[1] != 0) {
            attach_bone_in(reader, child, local, false)
        } else {
            restore_attachment(reader, child, local)
        };
        // A bone absent on the new rig leaves just that child detached.
        if result.is_err() {
            refuse_rig(reader, owner, "restore_child", child);
        }
        if let Some(joint) = reader.slot_joints.get_mut(&child) {
            joint.saved = saved;
        }
    }
    0
}

pub(crate) fn attach_bone(child: u64, local: NativeTransform, force: bool) -> i32 {
    let Ok(mut readers) = READERS.lock() else {
        return BAD_CHILD;
    };
    let Some(reader) = readers.active.as_mut() else {
        return BAD_CHILD;
    };
    match attach_bone_in(reader, child, local, force) {
        Ok(code) => linked_by_script(reader, child, code),
        Err(error) => {
            record_unimplemented_in(reader, "Slots_AttachToBoneWithOffsetImpl");
            let _ = writeln!(
                io::stderr().lock(),
                "Cannot resolve bone on behalf of {child:016X}: {error:#}"
            );
            2
        }
    }
}

pub(in crate::saved_native_reader) fn attach_bone_in(
    reader: &mut Reader,
    child: u64,
    local: NativeTransform,
    force: bool,
) -> Result<i32> {
    let link = local.parent.context("missing bone owner")?;
    let world = &reader.world;
    if world
        .handle_for_guid(child)
        .and_then(|h| world.get(h)?.transform)
        .is_none()
    {
        return Ok(BAD_CHILD);
    }
    let Some(owner) = world.handle_for_guid(link.guid).and_then(|h| world.get(h)) else {
        return Ok(BAD_PARENT);
    };
    if force {
        if let Some(actor) = reader.components.get_mut(&child) {
            actor.reset_bind_pose();
        }
    }
    if !owner.has_slots() {
        return Ok(NO_COMPONENT);
    }
    let bone = link.slot_hash;
    let row = bone_row(owner.slot_resource, bone)?;
    attach_joint(reader, child, local, bone, row)
}

/// Attaches an object to a bone the way the clips do. A slot of the parent
/// that follows this bone takes the object, and only such a slot can be
/// occupied. The offset is relative to the bone, whatever the slot adds.
pub(in crate::saved_native_reader) fn attach_to_joint(
    reader: &mut Reader,
    child: u64,
    parent: u64,
    bone: u32,
    offset: NativeTransform,
    occupy: bool,
) -> Result<i32> {
    let world = &reader.world;
    let state = |guid| world.handle_for_guid(guid).and_then(|h| world.get(h));
    if state(child).and_then(|child| child.transform).is_none() {
        return Ok(BAD_CHILD);
    }
    let Some(owner) = state(parent) else {
        return Ok(BAD_PARENT);
    };
    if !owner.has_slots() {
        return Ok(NO_COMPONENT);
    }
    let slot = bone_row(owner.slot_resource, bone)?;
    let local = NativeTransform {
        parent: Some(NativeParent {
            guid: parent,
            slot_hash: slot.map_or(bone, |slot| slot.name_hash),
            flags: [u8::from(occupy), u8::from(slot.is_none())],
        }),
        ..offset
    };
    let code = attach_joint(reader, child, local, bone, slot)?;
    if code == 0 {
        if let Some(joint) = reader.slot_joints.get_mut(&child) {
            joint.of_clip = true;
        }
    }
    Ok(code)
}

/// The slot of the table that follows `bone`.
fn bone_row(slots: Option<oh_dbpf::Tgi>, bone: u32) -> Result<Option<StaticSlot>> {
    let row = slots.map(|key| {
        crate::slots::find_slot_resource(key, |bytes| {
            Ok(parse_slot_table(bytes)?.bone_slot(bone).copied())
        })
    });
    Ok(row.transpose()?.flatten().flatten())
}

/// The child and the owner in `local` are known to exist. `row` is the slot
/// that follows the bone. The body keeps the frame of that slot, or without
/// one the resting bone: animation moves only what is seen. A link that names
/// the slot itself also takes its frame for the bone of an owner without a rig.
fn attach_joint(
    reader: &mut Reader,
    child: u64,
    local: NativeTransform,
    bone: u32,
    row: Option<StaticSlot>,
) -> Result<i32> {
    let link = local.parent.context("missing bone owner")?;
    if bone == 0 {
        return Ok(NO_BONE);
    }
    let slot = row.filter(|_| link.flags[1] == 0);
    let joint = Joint::new(reader, link, bone);
    let frame = match &joint {
        Some(joint) => joint.resolve(reader)?,
        None => slot.map(|slot| slot.matrix),
    };
    let Some(frame) = frame else {
        return Ok(NO_BONE);
    };
    let record = match (row, &joint) {
        (Some(row), _) => row.matrix,
        (None, Some(joint)) => {
            look_target::resting_joint(joint.rig, bone)?.context("missing resting bone")?
        }
        (None, None) => return Ok(NO_BONE),
    };
    let containment = slot.is_some_and(|slot| slot.flags.is_some());
    let bases = super::super::motion::shape_bases(reader, child);
    let before = super::super::motion::subtree_insertions(reader, child);
    let status = reader
        .world
        .attach_with_record(child, local, frame, record, containment, true)
        .context("unresolved bone attachment")?;
    super::super::motion::reindex_moved(reader, before);
    if status == SlotAttachment::Attached {
        attached(reader, child, link.guid, joint);
    } else if status == SlotAttachment::Unchanged {
        adjust_joint(reader, child, None);
        reader.touch(child);
    }
    super::super::motion::register_again(reader, bases);
    Ok(status_code(status))
}

pub(crate) fn attach_to_slot(
    child: u64,
    parent: u64,
    name: u32,
    occupy: u8,
    force_bind_pose: u8,
) -> i32 {
    let Ok(mut readers) = READERS.lock() else {
        return BAD_CHILD;
    };
    let Some(reader) = readers.active.as_mut() else {
        return BAD_CHILD;
    };
    let link = NativeParent {
        guid: parent,
        slot_hash: name,
        flags: [u8::from(occupy != 0), 0],
    };
    match attach(reader, child, link, force_bind_pose != 0, None) {
        Ok(code) => linked_by_script(reader, child, code),
        Err(error) => {
            record_unimplemented_in(reader, "Slots_AttachToSlotImpl");
            let _ = writeln!(
                io::stderr().lock(),
                "Cannot attach {child:016X} to {parent:016X} at {name:08X}: {error:#}"
            );
            MISSING_SLOT
        }
    }
}

/// `Slots_AttachToSlotWithOffsetImpl` for any child and parent: the
/// ordinary slot attachment with the given local offset. Repeating the
/// attachment replaces the offset. Returns the `AttachToSlotImpl` code.
pub(crate) fn attach_with_offset(child: u64, local: NativeTransform, force_bind: bool) -> i32 {
    let Ok(mut readers) = READERS.lock() else {
        return BAD_CHILD;
    };
    let Some(reader) = readers.active.as_mut() else {
        return BAD_CHILD;
    };
    let Some(link) = local.parent else {
        return BAD_PARENT;
    };
    match attach(reader, child, link, force_bind, Some((local, true))) {
        Ok(code) => linked_by_script(reader, child, code),
        Err(error) => {
            record_unimplemented_in(reader, "Slots_AttachToSlotWithOffsetImpl");
            let _ = writeln!(
                io::stderr().lock(),
                "Cannot attach {child:016X} to {:016X} at {:08X} with offset: {error:#}",
                link.guid,
                link.slot_hash
            );
            MISSING_SLOT
        }
    }
}

pub(in crate::saved_native_reader) fn restore_attachment(
    reader: &mut Reader,
    child: u64,
    local: NativeTransform,
) -> Result<i32> {
    attach(
        reader,
        child,
        local.parent.context("imported slot has no parent")?,
        false,
        Some((local, false)),
    )
}

/// `offset` carries the local transform and whether a repeated attachment
/// to the same slot replaces it.
pub(in crate::saved_native_reader) fn attach(
    reader: &mut Reader,
    child: u64,
    link: NativeParent,
    force_bind: bool,
    offset: Option<(NativeTransform, bool)>,
) -> Result<i32> {
    let parent = link.guid;
    let name = link.slot_hash;
    let world = &reader.world;
    if world
        .handle_for_guid(child)
        .and_then(|h| world.get(h)?.transform)
        .is_none()
    {
        return Ok(BAD_CHILD);
    }
    let Some(owner) = world.handle_for_guid(parent).and_then(|h| world.get(h)) else {
        return Ok(BAD_PARENT);
    };
    if force_bind {
        if let Some(actor) = reader.components.get_mut(&child) {
            actor.reset_bind_pose();
        }
    }
    if !owner.has_slots() {
        return Ok(NO_COMPONENT);
    }
    let Some(key) = owner.slot_resource else {
        return Ok(MISSING_SLOT);
    };
    let Some(mut table) =
        crate::slots::find_slot_resource(key, |bytes| Ok(parse_slot_table(bytes)?))?
    else {
        return Ok(MISSING_SLOT);
    };
    let sea = reader
        .routing
        .as_ref()
        .and_then(|routing| routing.sea_level);
    if let (Some(sea), Some(owner)) = (sea, world.transform_pose(parent)) {
        table.float(sea - owner.position[1]);
    }
    let Some(slot) = table.named_slot(name) else {
        return Ok(MISSING_SLOT);
    };
    let containment = slot.flags.is_some();
    let status = world
        .slot_attachment_status(child, link, containment)
        .context("unresolved attachment hierarchy")?;
    let replace = offset.is_some_and(|(_, replace)| replace);
    if status != SlotAttachment::Attached && !(replace && status == SlotAttachment::Unchanged) {
        return Ok(status_code(status));
    }
    let slot = table
        .attachment_slot(name)
        .map_err(anyhow::Error::from)
        .and_then(|slot| slot.context("missing attachment frame"))
        .with_context(|| {
            let flags = table
                .named_slot(name)
                .and_then(|row| row.flags)
                .map_or_else(|| "-".to_owned(), |flags| format!("{flags:#010X}"));
            format!("slot table {key} row flags {flags}")
        })?;
    let routing = table.routing.iter().any(|row| row.name_hash == name);
    // The native attachment never reads the rig: the record always takes
    // the static row frame. Only a parent whose rig has the bone also gets an
    // animated visible frame; without one the record frame is the whole pose.
    let animated = if routing || slot.bone_hash == 0 {
        None
    } else {
        joint_or_record(reader, link, slot).with_context(|| format!("slot table {key}"))?
    };
    let record = slot.frame();
    let (joint, frame) = match animated {
        Some((joint, frame)) => (Some(joint), frame),
        None => (None, record),
    };
    ensure!(
        frame.iter().flatten().all(|v| v.is_finite()),
        "invalid slot frame"
    );
    let bases = super::super::motion::shape_bases(reader, child);
    let before = super::super::motion::subtree_insertions(reader, child);
    // The body composes the slot's static frame, not the joint's pose.
    let status = match (offset, &joint) {
        (offset, Some(_)) => {
            let identity = NativeTransform {
                position: [0.; 3],
                rotation: [0., 0., 0., 1.],
                parent: Some(link),
            };
            let (local, replace) = offset.map_or((identity, false), |(local, _)| (local, true));
            reader
                .world
                .attach_with_record(child, local, frame, record, containment, replace)
        }
        (Some((local, _)), None) => {
            reader
                .world
                .attach_with_offset(child, local, frame, containment)
        }
        (None, None) => reader.world.attach_to_slot(child, link, frame, containment),
    }
    .context("unresolved attachment hierarchy")?;
    super::super::motion::reindex_moved(reader, before);
    if status == SlotAttachment::Attached {
        attached(reader, child, parent, joint);
    } else if status == SlotAttachment::Unchanged && offset.is_some() {
        adjust_joint(reader, child, slot.adjustment());
    }
    super::super::motion::register_again(reader, bases);
    Ok(status_code(status))
}

/// Keeps the joint of a repeated attachment with an offset on the frame that
/// the child was shown at just now. Without an offset nothing was written.
fn adjust_joint(reader: &mut Reader, child: u64, adjustment: Option<[[f32; 4]; 3]>) {
    if let Some(joint) = reader.slot_joints.get_mut(&child) {
        joint.adjustment = adjustment;
    }
}

pub(super) fn attached(reader: &mut Reader, child: u64, parent: u64, joint: Option<Joint>) {
    let placed = reader
        .locations
        .get(&parent)
        .map(|p| SavedPlacedLocation { ..*p });
    let blocked = reader.world.snow_blocked(parent).unwrap_or(false);
    super::propagate(reader, child, placed, blocked);
    follow_holder(reader, child);
    super::beside::after_attach(reader, child);
    super::super::motion::join_holder(reader, child, parent);
    if let Some(joint) = joint {
        reader.slot_joints.insert(child, joint);
    }
}

/// An attached object's Location takes its point from its own world matrix
/// and its level from the root of the attachment, so the spot it was taken
/// from is free at once. A walking root keeps the subtree up to date.
pub(in crate::saved_native_reader) fn follow_holder(reader: &mut Reader, child: u64) {
    let Some(placed) = reader.locations.get(&child).filter(|p| p.lot != 0) else {
        return;
    };
    let level = placed.level;
    let lots = reader.routing.as_ref().map(|routing| &routing.lots);
    let Some(lot) = lots.and_then(|lots| lots.iter().find(|lot| lot.id() == placed.lot).copied())
    else {
        return;
    };
    let mut pending = vec![child];
    while let Some(guid) = pending.pop() {
        let world = &mut reader.world;
        pending.extend(world.children(guid).map(|child| child.guid));
        let Some(state) = world.handle_for_guid(guid).and_then(|h| world.get(h)) else {
            continue;
        };
        let (group, location) = (state.group, state.location);
        let (Some(mut location), Some(pose)) = (location, world.transform_pose(guid)) else {
            continue;
        };
        [location.x, _, location.z] = lot.world_to_local(pose.position);
        location.level = level;
        location.flags &= !0x80;
        // A non-finite pose leaves the stored Location.
        let _ = world.set_placement(guid, group, location);
    }
}

/// A script that finds the object where a clip or the save has put it relies
/// on the link from then on.
fn linked_by_script(reader: &mut Reader, child: u64, code: i32) -> i32 {
    if code == status_code(SlotAttachment::Unchanged) {
        if let Some(joint) = reader.slot_joints.get_mut(&child) {
            (joint.of_clip, joint.saved) = (false, false);
        }
    }
    code
}

fn status_code(status: SlotAttachment) -> i32 {
    match status {
        SlotAttachment::Attached => 0,
        SlotAttachment::Unchanged => 1,
        SlotAttachment::Disabled => MISSING_SLOT,
        SlotAttachment::NotContainment => 5,
        SlotAttachment::Occupied => 6,
        SlotAttachment::Cycle => 7,
    }
}
