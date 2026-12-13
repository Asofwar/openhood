//! Ordered membership of live slots, including children with no resolved world pose.

use std::collections::HashMap;

use super::{
    attachment::NativeSlotFrame, compose, NativeObjectState, NativeObjects, NativeParent,
    NativeTransform,
};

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

    /// Releases the parent link, keeping the current world transform and any descendants.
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
        } else if let Some(effect) = dynamic {
            let slot = self.world.get::<NativeSlotFrame>(effect.entity)?;
            let frame = if slot.bone_hash == 0 {
                slot.matrix
            } else {
                compose(&slot.resting_bone_frame?, &slot.matrix)
            };
            self.saved_world_transform(parent.guid)?
                .compose_child(NativeTransform::from_slot(&frame))
                .compose_child(state.transform?)
        } else {
            self.saved_world_transform(guid)?
        };
        if dynamic.is_some() {
            if !self.place_dynamic(handle, state.group, Some(pose)) {
                return None;
            }
        } else {
            self.replace_saved_transform(guid, pose, pose)?;
            self.links.remove(guid, parent);
            self.reset_parent_visibility(guid);
        }
        Some(true)
    }
}
