//! Ordered membership of live slots, including children with no resolved world pose.

use std::collections::HashMap;

use super::{
    attachment::NativeSlotFrame, compose, NativeObjectState, NativeObjects, NativeParent,
    NativeTransform,
};

/// Result of a resolved named-slot attachment. Rejected changes leave all links intact.
#[derive(Debug, PartialEq, Eq)]
pub enum SlotAttachment {
    /// The child was placed at the new slot origin.
    Attached,
    /// Same slot, including any existing local adjustment.
    Unchanged,
    /// The named slot is disabled.
    Disabled,
    /// Occupancy requires a containment slot.
    NotContainment,
    /// The requested holder position is already taken.
    Occupied,
    /// Parenting would make the child an ancestor of itself.
    Cycle,
}

struct Child {
    guid: u64,
    held_slot: Option<u32>,
}

#[derive(Default)]
pub(super) struct Links(HashMap<u64, Vec<Child>>);

impl Links {
    pub(super) fn attach(&mut self, guid: u64, parent: NativeParent) {
        let children = self.0.entry(parent.guid).or_default();
        let held_slot = (parent.flags[0] != 0 && parent.flags[1] == 0).then_some(parent.slot_hash);
        if let Some(name) = held_slot {
            // Replacing a holder does not remove its link or restore it on a later detach.
            if let Some(previous) = children.iter_mut().find(|c| c.held_slot == Some(name)) {
                previous.held_slot = None;
            }
        }
        children.push(Child { guid, held_slot });
    }

    pub(super) fn remove(&mut self, guid: u64, parent: NativeParent) {
        if let Some(children) = self.0.get_mut(&parent.guid) {
            children.retain(|child| child.guid != guid);
            if children.is_empty() {
                self.0.remove(&parent.guid);
            }
        }
    }

    pub(super) fn has_children(&self, guid: u64) -> bool {
        self.0.contains_key(&guid)
    }
}

impl NativeObjects {
    /// Direct attachments, including bone links, in the order they joined the parent.
    pub fn children(&self, owner: u64) -> impl Iterator<Item = &NativeObjectState> {
        self.links
            .0
            .get(&owner)
            .into_iter()
            .flatten()
            .filter_map(|child| self.get(self.handle_for_guid(child.guid)?))
    }

    fn has_named_slots(&self, owner: u64, name: u32) -> bool {
        name != 0
            && self
                .handle_for_guid(owner)
                .and_then(|h| self.get(h))
                .is_some_and(NativeObjectState::has_slots)
    }

    /// GUIDs attached to the named slot. Slot availability and occupancy are independent.
    pub fn slot_children(&self, owner: u64, name: u32) -> impl Iterator<Item = u64> + '_ {
        let valid = self.has_named_slots(owner, name);
        self.children(owner).filter_map(move |child| {
            let parent = child.transform?.parent?;
            (valid && parent.flags[1] == 0 && parent.slot_hash == name).then_some(child.guid)
        })
    }

    /// Child registered as the current holder, excluding non-occupying attachments.
    pub fn slot_occupant(&self, owner: u64, name: u32) -> Option<u64> {
        if !self.has_named_slots(owner, name) {
            return None;
        }
        self.links
            .0
            .get(&owner)?
            .iter()
            .find(|child| child.held_slot == Some(name))
            .map(|child| child.guid)
    }

    /// Check an ordinary slot or a joint before resolving the animated frame.
    /// A direct bone binding never reserves a containment slot.
    pub fn slot_attachment_status(
        &self,
        guid: u64,
        parent: NativeParent,
        containment: bool,
    ) -> Option<SlotAttachment> {
        use SlotAttachment::*;

        let child = self.handle_for_guid(guid)?;
        let old = self.get(child)?.transform?.parent;
        let owner = self.handle_for_guid(parent.guid)?;
        let bone = parent.flags[1] != 0;
        if !self.get(owner)?.has_slots() || parent.slot_hash == 0 {
            return None;
        }
        if old.is_some_and(|p| {
            p.guid == parent.guid && p.slot_hash == parent.slot_hash && (p.flags[1] != 0) == bone
        }) {
            return Some(Unchanged);
        }
        if !bone && !self.slot_enabled(parent.guid, parent.slot_hash) {
            return Some(Disabled);
        }
        if parent.flags[0] != 0 {
            if bone || !containment {
                return Some(NotContainment);
            }
            if self.slot_occupant(parent.guid, parent.slot_hash).is_some() {
                return Some(Occupied);
            }
        }
        let mut ancestor = owner;
        loop {
            if ancestor == child {
                return Some(Cycle);
            }
            let Some(next) = self.get(ancestor)?.transform?.parent else {
                break;
            };
            ancestor = self.handle_for_guid(next.guid)?;
        }
        Some(Attached)
    }

    /// Bind a Transform to a resolved slot in the owner's local frame.
    /// A missing pose cannot be committed, even when the slot is available.
    pub fn attach_to_slot(
        &mut self,
        guid: u64,
        parent: NativeParent,
        frame: super::Affine,
        containment: bool,
    ) -> Option<SlotAttachment> {
        if parent.flags[1] != 0 {
            return None;
        }
        self.attach_local(
            guid,
            NativeTransform {
                position: [0.; 3],
                rotation: [0., 0., 0., 1.],
                parent: Some(parent),
            },
            frame,
            None,
            containment,
            false,
        )
    }

    /// Bind a child at a local offset. Writing another offset to the same
    /// attachment updates its pose without changing the holder or list order.
    pub fn attach_with_offset(
        &mut self,
        guid: u64,
        local: NativeTransform,
        frame: super::Affine,
        containment: bool,
    ) -> Option<SlotAttachment> {
        self.attach_local(guid, local, frame, None, containment, true)
    }

    /// Bind a child to a slot whose visual frame follows an animated joint
    /// while its physics body composes the slot's static `record` frame.
    /// `replace_offset` as for [`Self::attach_with_offset`].
    pub fn attach_with_record(
        &mut self,
        guid: u64,
        local: NativeTransform,
        frame: super::Affine,
        record: super::Affine,
        containment: bool,
        replace_offset: bool,
    ) -> Option<SlotAttachment> {
        self.attach_local(
            guid,
            local,
            frame,
            Some(record),
            containment,
            replace_offset,
        )
    }

    /// Whether the child's body composes a static slot frame of its own.
    pub fn has_record_frame(&self, guid: u64) -> bool {
        self.record_frame(guid).is_some()
    }

    /// The static slot frame the child's body composes, if it has its own.
    pub fn record_frame(&self, guid: u64) -> Option<[[f32; 4]; 3]> {
        let handle = self.handle_for_guid(guid)?;
        self.record_frames.get(&handle).copied()
    }

    /// `record` is the static frame the body composes; `None` keeps an
    /// unchanged attachment's frame and gives a new one the slot frame.
    fn attach_local(
        &mut self,
        guid: u64,
        mut local: NativeTransform,
        frame: super::Affine,
        record: Option<super::Affine>,
        containment: bool,
        replace_offset: bool,
    ) -> Option<SlotAttachment> {
        use SlotAttachment::*;
        let parent = local.parent?;
        let status = self.slot_attachment_status(guid, parent, containment)?;
        if status != Attached && !(replace_offset && status == Unchanged) {
            return Some(status);
        }
        let child = self.handle_for_guid(guid)?;
        let entity = self.entity_for_handle(child)?;
        let old = self.get(child)?.transform?.parent;
        let owner = self.handle_for_guid(parent.guid)?;
        if status == Unchanged {
            local.parent = old;
            let index = self
                .saved_children
                .get(&owner)?
                .iter()
                .position(|&(handle, _)| handle == child)?;
            let record = record.or_else(|| self.record_frames.get(&child).copied());
            let pose = self
                .pose_for_handle(owner)?
                .recorded_child(&frame, record.as_ref(), local);
            self.replace_subtree(child, local, pose)?;
            self.saved_children
                .get_mut(&owner)
                .expect("validated attachment")[index]
                .1 = frame;
            if let Some(record) = record {
                self.record_frames.insert(child, record);
            }
            return Some(status);
        }
        let pose = self
            .pose_for_handle(owner)?
            .recorded_child(&frame, record.as_ref(), local);
        self.replace_subtree(child, local, pose)?;
        if let Some(old) = old {
            self.forget_link(child, guid, old);
            self.world.entity_mut(entity).remove::<NativeSlotFrame>();
        }
        if let Some(record) = record {
            self.record_frames.insert(child, record);
        }
        self.saved_children
            .entry(owner)
            .or_default()
            .push((child, frame));
        self.links.attach(guid, parent);
        self.reset_parent_visibility(guid);
        Some(Attached)
    }

    /// Replace only the slot's local frame after animation sampling.
    /// This keeps the attachment order, local offset and holder intact. The
    /// frame of a link without a record is the static one: it becomes the record.
    pub fn update_slot_frame(
        &mut self,
        guid: u64,
        parent: NativeParent,
        frame: super::Affine,
    ) -> Option<bool> {
        let child = self.handle_for_guid(guid)?;
        let local = self.get(child)?.transform?;
        if local.parent != Some(parent) {
            return None;
        }
        let owner = self.handle_for_guid(parent.guid)?;
        let children = self.saved_children.get(&owner)?;
        let index = children.iter().position(|&(id, _)| id == child)?;
        if children[index].1 == frame {
            return Some(false);
        }
        let known = self.record_frames.get(&child).copied();
        let record = known.unwrap_or(children[index].1);
        let pose = self
            .pose_for_handle(owner)?
            .recorded_child(&frame, Some(&record), local);
        self.record_frames.insert(child, record);
        self.show_subtree(child, local, pose)?;
        if known.is_none() {
            // The first sample also gives a saved link its record.
            self.touch_handle(child);
        }
        self.saved_children
            .get_mut(&owner)
            .expect("validated attachment")[index]
            .1 = frame;
        Some(true)
    }

    pub(super) fn forget_link(&mut self, child: u32, guid: u64, parent: NativeParent) {
        self.links.remove(guid, parent);
        self.record_frames.remove(&child);
        if let Some(owner) = self.handle_for_guid(parent.guid) {
            if let Some(children) = self.saved_children.get_mut(&owner) {
                children.retain(|&(handle, _)| handle != child);
                if children.is_empty() {
                    self.saved_children.remove(&owner);
                }
            }
        }
    }

    /// Releases the parent link, keeping the static world transform and any descendants.
    /// A child shown on an animated joint moves to where the static frames put it.
    /// Returns `Some(false)` for a missing link. An unresolved pose leaves the link intact.
    pub fn detach_from_parent(&mut self, guid: u64) -> Option<bool> {
        self.unlink(guid, true)
    }

    /// Transform event 6 snapshots the immediate children in attachment order.
    /// It releases their links without the script wrapper's world pose override.
    pub fn release_children(&mut self, owner: u64) -> Option<Vec<u64>> {
        let children: Vec<_> = self.children(owner).map(|child| child.guid).collect();
        for &guid in &children {
            if !self.unlink(guid, false)? {
                return None;
            }
        }
        Some(children)
    }

    fn unlink(&mut self, guid: u64, keep_world_pose: bool) -> Option<bool> {
        let Some(handle) = self.handle_for_guid(guid) else {
            return Some(false);
        };
        let state = self.get(handle)?;
        let Some(parent) = state.transform.and_then(|transform| transform.parent) else {
            return Some(false);
        };
        let dynamic = self.dynamic.get(&handle);
        let pose = if !keep_world_pose {
            NativeTransform {
                parent: None,
                ..state.transform?
            }
        } else if let Some(slot) =
            dynamic.and_then(|object| self.world.get::<NativeSlotFrame>(object.entity))
        {
            let frame = if slot.bone_hash == 0 {
                slot.matrix
            } else {
                compose(&slot.resting_bone_frame?, &slot.matrix)
            };
            self.pose_for_handle(self.handle_for_guid(parent.guid)?)?
                .body
                .compose_child(NativeTransform::from_slot(&frame))
                .compose_child(state.transform?)
        } else {
            self.pose_for_handle(handle)?.body
        };
        if dynamic.is_some() {
            if !self.place_dynamic(handle, state.group, Some(pose)) {
                return None;
            }
        } else {
            self.replace_saved_transform(guid, pose, pose)?;
            self.forget_link(handle, guid, parent);
            self.reset_parent_visibility(guid);
        }
        Some(true)
    }
}
