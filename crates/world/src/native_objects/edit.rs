//! A Transform stores a local offset while an object occupies a slot.
//! An edit to the world pose never changes that edge or its occupancy.

use super::{
    attachment::NativeSlotFrame, motion::turned, Affine, NativeObjects, NativeTransform, SavedPose,
};

impl NativeObjects {
    fn binding(&self, handle: u32, owner: u64) -> Option<(SavedPose, Affine)> {
        let parent = self.handle_for_guid(owner)?;
        let pose = self.pose_for_handle(parent)?;
        let entity = self.entity_for_handle(handle)?;
        if let Some(slot) = self.world.get::<NativeSlotFrame>(entity) {
            return Some((pose, slot.record));
        }
        let &(_, frame) = self
            .saved_children
            .get(&parent)?
            .iter()
            .find(|(child, _)| *child == handle)?;
        Some((pose, frame))
    }

    /// The current local transform and the world-space reference frame
    /// used to turn a requested world transform into a new local offset.
    /// That frame composes the static slot frames, never an animated joint.
    pub fn edit_frame(&self, guid: u64) -> Option<(NativeTransform, Option<NativeTransform>)> {
        let handle = self.handle_for_guid(guid)?;
        let state = self.get(handle)?;
        let local = state.transform?;
        let Some(parent) = local.parent else {
            return Some((state.world_transform()?, None));
        };
        let (owner, slot) = self.binding(handle, parent.guid)?;
        let slot = self.record_frames.get(&handle).unwrap_or(&slot);
        Some((
            local,
            Some(owner.body.compose_child(NativeTransform::from_slot(slot))),
        ))
    }

    /// The pose of an attached object in the frame of its holder, through
    /// the static slot frame. `None` for a root and an unread slot.
    pub fn held_transform(&self, guid: u64) -> Option<NativeTransform> {
        let handle = self.handle_for_guid(guid)?;
        let local = self.get(handle)?.transform?;
        let (_, slot) = self.binding(handle, local.parent?.guid)?;
        let slot = self.record_frames.get(&handle).unwrap_or(&slot);
        Some(NativeTransform::from_slot(slot).compose_child(local))
    }

    /// Write the pose computed in the current reference frame. Resolve
    /// and validate the complete subtree before modifying any component.
    pub fn write_edit_pose(&mut self, guid: u64, local: NativeTransform) -> Option<()> {
        let handle = self.handle_for_guid(guid)?;
        if self.get(handle)?.transform?.parent != local.parent {
            return None;
        }
        let pose = if let Some(parent) = local.parent {
            let (owner, slot) = self.binding(handle, parent.guid)?;
            owner.recorded_child(&slot, self.record_frames.get(&handle), local)
        } else {
            SavedPose::root(local)
        };
        self.replace_subtree(handle, local, pose)
    }
}

impl NativeTransform {
    /// The orientation-only setter compares quaternion distance after
    /// sign alignment. A matrix write instead compares each component.
    pub fn rotation_changes(self, rotation: [f32; 4]) -> bool {
        turned(self.rotation, rotation)
    }
}
