//! Transform attachments for native effects.

use bevy_ecs::component::Component;

use super::{
    affine, compose, finite_matrix, NativeObjectState, NativeObjects, NativeTransform,
    NativeWorldPose,
};

/// The frame prescribed by a resolved RSLT slot.
#[derive(Clone, Copy, Component, Debug, PartialEq)]
pub struct NativeSlotFrame {
    /// The authored local affine matrix.
    pub matrix: [[f32; 4]; 3],
    /// Nonzero when this slot follows a named animation bone.
    pub bone_hash: u32,
}

impl NativeObjects {
    /// Attaches an effect's Transform to a slot of a saved object.
    ///
    /// Reattaching to the same slot updates the offset and returns false, as native does.
    pub fn attach_effect_to_saved_slot(
        &mut self,
        guid: u64,
        offset: NativeTransform,
        slot: NativeSlotFrame,
    ) -> bool {
        let Some(parent) = offset.parent else {
            return false;
        };
        let Some(parent_handle) = self.handle_for_guid(parent.guid) else {
            return false;
        };
        let Some(parent_state) = self.get(parent_handle) else {
            return false;
        };
        if self.dynamic.contains_key(&parent_handle)
            || parent_state.transform.is_none()
            || self.effect(guid).is_none()
            || !finite_matrix(&slot.matrix)
            || !finite_matrix(&affine(offset))
        {
            return false;
        }
        let Some(child) = self
            .handle_for_guid(guid)
            .and_then(|handle| self.dynamic.get(&handle))
        else {
            return false;
        };
        let entity = child.entity;
        let Some(mut child_state) = self.world.get_mut::<NativeObjectState>(entity) else {
            return false;
        };
        let Some(previous) = child_state.transform else {
            return false;
        };
        child_state.transform = Some(offset);
        let changed = previous.parent != offset.parent;
        self.world.entity_mut(entity).insert(slot);
        changed
    }

    pub(super) fn attached_effect_pose(
        &self,
        transform: NativeTransform,
        slot: &NativeSlotFrame,
    ) -> Option<NativeWorldPose> {
        if slot.bone_hash != 0 {
            // Live animation is the position authority for a bone-driven slot.
            return None;
        }
        let parent = self.world_pose(transform.parent?.guid)?;
        let local = compose(&slot.matrix, &affine(transform));
        let world = parent.transform_affine(local);
        finite_matrix(&world).then(|| NativeWorldPose::from_affine(world))
    }
}
