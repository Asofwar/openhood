//! Transform attachments for native effects.

use bevy_ecs::component::Component;

use super::{
    affine, compose, finite_matrix, Affine, NativeObjectState, NativeObjects, NativeTransform,
    NativeWorldPose,
};

/// The frame prescribed by a resolved RSLT slot.
#[derive(Clone, Copy, Component, Debug, PartialEq)]
pub struct NativeSlotFrame {
    /// The authored local affine matrix.
    pub matrix: [[f32; 4]; 3],
    /// The matrix of the slot's row, where the Transform stands even while the
    /// slot follows a bone on screen.
    pub record: [[f32; 4]; 3],
    /// Nonzero when this slot follows a named animation bone.
    pub bone_hash: u32,
    /// Current model-space frame, initially available for a resting animator.
    pub resting_bone_frame: Option<[[f32; 4]; 3]>,
}

impl NativeObjects {
    /// Refresh a named attachment from its parent's current model-space pose.
    /// Leave the frame alone for an unrelated animator and clear it if the
    /// requested pose cannot be supplied. Only the shown pose follows the bone,
    /// so no reader of the Transform has to hear of it.
    pub fn update_effect_bone(
        &mut self,
        guid: u64,
        update: impl FnOnce(u64, u32, &mut Option<Affine>),
    ) {
        let Some(child) = self
            .handle_for_guid(guid)
            .and_then(|h| self.dynamic.get(&h))
        else {
            return;
        };
        let Some(parent) = self
            .world
            .get::<NativeObjectState>(child.entity)
            .and_then(|object| object.transform?.parent)
        else {
            return;
        };
        let Some(mut slot) = self.world.get_mut::<NativeSlotFrame>(child.entity) else {
            return;
        };
        if slot.bone_hash == 0 {
            return;
        }
        let mut current = slot.resting_bone_frame;
        update(parent.guid, slot.bone_hash, &mut current);
        let current = current.filter(finite_matrix);
        if slot.resting_bone_frame != current {
            slot.resting_bone_frame = current;
        }
    }

    /// Stops using the rest pose for slots whose parent has started animation.
    pub fn invalidate_resting_attachment_bones(&mut self, parent: u64) {
        self.touch(parent);
        for child in self.dynamic.values() {
            let follows_parent = self
                .world
                .get::<NativeObjectState>(child.entity)
                .and_then(|state| state.transform?.parent)
                .is_some_and(|link| link.guid == parent);
            if follows_parent {
                if let Some(mut slot) = self.world.get_mut::<NativeSlotFrame>(child.entity) {
                    slot.resting_bone_frame = None;
                }
            }
        }
    }

    /// Attaches an effect's Transform to a slot of a saved object.
    ///
    /// Reattaching to the same slot updates the offset and returns false, as native does.
    pub fn attach_effect_to_saved_slot(
        &mut self,
        guid: u64,
        offset: NativeTransform,
        slot: NativeSlotFrame,
    ) -> bool {
        self.touch(guid);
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
            || !finite_matrix(&slot.record)
            || slot
                .resting_bone_frame
                .as_ref()
                .is_some_and(|bone| !finite_matrix(bone))
            || !finite_matrix(&affine(offset))
        {
            return false;
        }
        let Some(handle) = self.handle_for_guid(guid) else {
            return false;
        };
        let Some(child) = self.dynamic.get(&handle) else {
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
        if changed {
            if let Some(old) = previous.parent {
                self.forget_link(handle, guid, old);
            }
            self.links.attach(guid, parent);
        }
        self.world.entity_mut(entity).insert(slot);
        if changed {
            self.reset_parent_visibility(guid);
        }
        changed
    }

    /// The pose of the attached effect's Transform.
    pub(super) fn attached_effect_transform(
        &self,
        transform: NativeTransform,
        slot: &NativeSlotFrame,
    ) -> Option<NativeWorldPose> {
        let parent = self.transform_pose(transform.parent?.guid)?;
        let world = parent.transform_affine(compose(&slot.record, &affine(transform)));
        finite_matrix(&world).then(|| NativeWorldPose::from_affine(world))
    }

    pub(super) fn attached_effect_pose(
        &self,
        transform: NativeTransform,
        slot: &NativeSlotFrame,
    ) -> Option<NativeWorldPose> {
        let parent = self.world_pose(transform.parent?.guid)?;
        let local = compose(&slot.matrix, &affine(transform));
        let local = if slot.bone_hash != 0 {
            compose(&slot.resting_bone_frame?, &local)
        } else {
            local
        };
        let world = parent.transform_affine(local);
        finite_matrix(&world).then(|| NativeWorldPose::from_affine(world))
    }
}

/// Composes the authored rest transforms from the root to the selected bone.
pub fn resting_bone_frame(rig: &oh_formats::rig::Rig<'_>, hash: u32) -> Option<[[f32; 4]; 3]> {
    let mut matches = rig.bones.iter().filter(|bone| bone.hash == hash);
    let mut bone = matches.next()?;
    if matches.next().is_some() {
        return None;
    }
    let mut matrix = [[1., 0., 0., 0.], [0., 1., 0., 0.], [0., 0., 1., 0.]];
    for _ in 0..rig.bones.len() {
        matrix = compose(&local_bone_frame(bone)?, &matrix);
        let Some(parent) = bone.parent else {
            return finite_matrix(&matrix).then_some(matrix);
        };
        bone = rig.bones.get(parent)?;
    }
    None
}

fn local_bone_frame(bone: &oh_formats::rig::Bone<'_>) -> Option<Affine> {
    let norm = bone.rotation.iter().map(|v| v * v).sum::<f32>().sqrt();
    if !(norm.is_finite() && norm > 0.) {
        return None;
    }
    let transform = affine(NativeTransform {
        position: bone.translation,
        rotation: bone.rotation.map(|v| v / norm),
        parent: None,
    });
    let shape = bone.scale_shear.unwrap_or_else(|| {
        let [x, y, z] = bone.scale;
        [[x, 0., 0.], [0., y, 0.], [0., 0., z]]
    });
    let scaled = shape.map(|[x, y, z]| [x, y, z, 0.]);
    Some(compose(&transform, &scaled))
}
