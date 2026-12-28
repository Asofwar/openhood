//! Live changes to the world poses of saved objects.

use super::{
    affine, compose, finite_matrix, Affine, NativeGroupFrame, NativeLocation, NativeObjectState,
    NativeObjects, NativeTransform, SavedPose, ROTATION_TOLERANCE_SQUARED,
};

pub(super) fn translated(current: [f32; 3], position: [f32; 3]) -> bool {
    current
        .into_iter()
        .zip(position)
        .any(|(old, new)| (new - old).abs() > 1. / 65536.)
}

impl NativeTransform {
    /// Position the detached setter would retain, for selecting the same
    /// lot before committing the translation.
    pub fn translated_position(self, requested: [f32; 3]) -> [f32; 3] {
        if translated(self.position, requested) {
            requested
        } else {
            self.position
        }
    }
}

pub(super) fn turned(current: [f32; 4], rotation: [f32; 4]) -> bool {
    let sign = if (current[3] < 0.) != (rotation[3] < 0.) {
        -1.
    } else {
        1.
    };
    let distance = (0..4)
        .map(|axis| {
            let delta = sign * rotation[axis] - current[axis];
            delta * delta
        })
        .sum::<f32>();
    distance > ROTATION_TOLERANCE_SQUARED
}

impl SavedPose {
    pub(super) fn root(transform: NativeTransform) -> Self {
        Self {
            matrix: affine(transform),
            transform,
            body: transform,
            indexed: transform,
        }
    }

    /// The child pose whose body composes `record` instead of the slot
    /// frame, when given. The body always starts from this object's body,
    /// so an animated joint higher in the chain does not reach it.
    pub(super) fn recorded_child(
        &self,
        slot: &Affine,
        record: Option<&Affine>,
        local: NativeTransform,
    ) -> Self {
        let through = |holder: NativeTransform, frame: &Affine| {
            holder
                .compose_child(NativeTransform::from_slot(frame))
                .compose_child(local)
        };
        let body = through(self.body, record.unwrap_or(slot));
        Self {
            matrix: compose(&compose(&self.matrix, slot), &affine(local)),
            transform: through(self.transform, slot),
            body,
            indexed: body,
        }
    }

    pub(super) fn child(&self, slot: &Affine, local: NativeTransform) -> Self {
        self.recorded_child(slot, None, local)
    }

    pub(super) fn valid(&self) -> bool {
        finite_matrix(&self.matrix)
            && [self.transform, self.body].iter().all(|pose| {
                pose.position
                    .iter()
                    .chain(&pose.rotation)
                    .all(|v| v.is_finite())
            })
    }
}

/// Motion within the physics tolerance accumulates relative to the last
/// insertion, independently of the smaller visual transform tolerance.
pub(super) fn index_pose(old: Option<NativeTransform>, next: NativeTransform) -> NativeTransform {
    old.filter(|previous| {
        previous.rotation == next.rotation
            && previous
                .position
                .into_iter()
                .zip(next.position)
                .all(|(a, b)| (b - a).abs() <= 0.01)
    })
    .unwrap_or(next)
}

impl NativeObjects {
    // Both regular motion and Steering use the current static attachment edges.
    pub(super) fn attached_poses(
        &self,
        handle: u32,
        parent: u64,
        pose: SavedPose,
    ) -> impl Iterator<Item = (u32, u64, SavedPose)> + '_ {
        self.saved_children
            .get(&handle)
            .into_iter()
            .flatten()
            .filter_map(move |&(child, slot)| {
                let state = self.get(child)?;
                let local = state.transform?;
                (local.parent?.guid == parent).then(|| {
                    let record = self.record_frames.get(&child);
                    (child, state.guid, pose.recorded_child(&slot, record, local))
                })
            })
    }

    /// The body's last insertion pose. A Transform update of a parent also
    /// re-inserts its attached descendants; sub-centimetre translations
    /// accumulate.
    pub fn saved_spatial_transform(&self, guid: u64) -> Option<NativeTransform> {
        let index = (self.handle_for_guid(guid)? - self.first_handle) as usize;
        self.world_poses.get(index)?.map(|pose| pose.indexed)
    }

    /// The pose of the last body insertion of any object, attached or not.
    /// `None` for an unknown object, one without a resolved pose, or an
    /// effect bound to a slot frame.
    pub fn body_insertion(&self, guid: u64) -> Option<NativeTransform> {
        Some(self.pose_for_handle(self.handle_for_guid(guid)?)?.indexed)
    }

    /// The stored physics placement of a saved object or a detached live root.
    pub fn spatial_transform(&self, guid: u64) -> Option<NativeTransform> {
        let handle = self.handle_for_guid(guid)?;
        if let Some(place) = self.dynamic.get(&handle) {
            self.get(handle)?.world_transform()?;
            return Some(place.pose?.indexed);
        }
        self.saved_spatial_transform(guid)
    }

    /// Update a saved or newly created object's physical group and Location.
    /// The world transform already includes the old group's frame.
    pub fn set_placement(&mut self, guid: u64, group: u64, location: NativeLocation) -> Option<()> {
        let entity = self.entity_for_handle(self.handle_for_guid(guid)?)?;
        if !location.x.is_finite() || !location.z.is_finite() {
            return None;
        }
        let mut state = self.world.get_mut::<NativeObjectState>(entity)?;
        if state.location? == location && state.group == group {
            return Some(());
        }
        let regrouped = std::mem::replace(&mut state.group, group) != group;
        state.location = Some(location);
        self.regroupings += u64::from(regrouped);
        self.touch(guid);
        Some(())
    }

    pub(super) fn pose_for_handle(&self, handle: u32) -> Option<SavedPose> {
        let index = handle.checked_sub(self.first_handle)? as usize;
        match self.world_poses.get(index) {
            Some(pose) => *pose,
            None => {
                let object = self.dynamic.get(&handle)?;
                if self
                    .world
                    .get::<super::attachment::NativeSlotFrame>(object.entity)
                    .is_some()
                {
                    return None;
                }
                object.pose
            }
        }
    }

    pub(super) fn store_pose(&mut self, handle: u32, pose: SavedPose) {
        if let Some(saved) = self
            .world_poses
            .get_mut((handle - self.first_handle) as usize)
        {
            let moved = saved.map(|old| old.matrix) != Some(pose.matrix);
            *saved = Some(pose);
            let entity = self.by_handle[(handle - self.first_handle) as usize];
            if let Some(object) = self
                .world
                .get::<NativeObjectState>(entity)
                .filter(|_| moved)
            {
                self.displaced.insert(object.guid);
            }
        } else {
            self.dynamic
                .get_mut(&handle)
                .expect("validated dynamic placement")
                .pose = Some(pose);
        }
    }

    // Validate the full subtree before publishing a pose or changing any link.
    // A Transform update re-inserts the body within the physics tolerance and
    // makes every attached descendant re-insert its own body at its composed
    // pose. A new slot frame under an unchanged local pose sends no update,
    // so the subtree keeps its insertions.
    pub(super) fn replace_subtree(
        &mut self,
        handle: u32,
        local: NativeTransform,
        pose: SavedPose,
    ) -> Option<()> {
        self.show_subtree(handle, local, pose)?;
        self.touch_handle(handle);
        Some(())
    }

    /// The same without a revision, for a change of the shown poses alone.
    pub(super) fn show_subtree(
        &mut self,
        handle: u32,
        local: NativeTransform,
        mut pose: SavedPose,
    ) -> Option<()> {
        if !pose.valid() {
            return None;
        }
        let entity = self.entity_for_handle(handle)?;
        let guid = self.get(handle)?.guid;
        let updated = local.parent.is_none() || self.get(handle)?.transform != Some(local);
        let insertion = |old: Option<SavedPose>, pose: &SavedPose| match old {
            Some(old) if updated => index_pose(Some(old.indexed), pose.indexed),
            Some(old) => old.indexed,
            None => pose.indexed,
        };
        pose.indexed = insertion(self.pose_for_handle(handle), &pose);
        let mut changes: Vec<_> = self.attached_poses(handle, guid, pose).collect();
        let mut next = 0;
        while next < changes.len() {
            let (child, owner, holder) = changes[next];
            if !holder.valid() {
                return None;
            }
            changes[next].2.indexed = insertion(self.pose_for_handle(child), &holder);
            changes.extend(self.attached_poses(child, owner, holder));
            next += 1;
        }

        let mut state = self.world.get_mut::<NativeObjectState>(entity)?;
        state.group_origin = [0.; 3];
        state.group_heading = 0.;
        state.destination_frame = Some(NativeGroupFrame::default());
        state.transform = Some(local);
        self.store_pose(handle, pose);
        for (handle, _, pose) in changes {
            self.store_pose(handle, pose);
        }
        Some(())
    }

    /// Write a detached root and update the resolved descendants.
    pub(super) fn replace_saved_transform(
        &mut self,
        guid: u64,
        local: NativeTransform,
        world: NativeTransform,
    ) -> Option<()> {
        if local != world || local.parent.is_some() {
            return None;
        }
        let handle = self.handle_for_guid(guid)?;
        self.by_handle.get((handle - self.first_handle) as usize)?;
        self.replace_subtree(handle, local, SavedPose::root(world))
    }

    /// Set a saved root's world coordinates. The Location flag is cleared on
    /// any difference, including a translation suppressed by the tolerance.
    pub fn set_saved_position(&mut self, guid: u64, position: [f32; 3]) -> Option<bool> {
        let handle = self.handle_for_guid(guid)?;
        let mut transform = self.get(handle)?.world_transform()?;
        let entity = *self.by_handle.get((handle - self.first_handle) as usize)?;
        if !position.into_iter().all(f32::is_finite) {
            return None;
        }
        if transform.position == position {
            return Some(false);
        }
        let moved = translated(transform.position, position);
        if moved {
            transform.position = position;
            self.replace_saved_transform(guid, transform, transform)?;
        } else {
            self.touch(guid);
        }
        let mut state = self.world.get_mut::<NativeObjectState>(entity)?;
        if let Some(location) = &mut state.location {
            location.flags &= !0x80;
        }
        Some(moved)
    }

    /// Update a saved root's orientation and mark its Location as turned
    /// even when the new quaternion represents the same rotation.
    pub fn set_saved_rotation(&mut self, guid: u64, rotation: [f32; 4]) -> Option<bool> {
        let handle = self.handle_for_guid(guid)?;
        let mut transform = self.get(handle)?.world_transform()?;
        let entity = *self.by_handle.get((handle - self.first_handle) as usize)?;
        if !rotation.into_iter().all(f32::is_finite) {
            return None;
        }
        let changed = turned(transform.rotation, rotation);
        if changed {
            transform.rotation = rotation;
            self.replace_saved_transform(guid, transform, transform)?;
        } else {
            self.touch(guid);
        }
        let mut state = self.world.get_mut::<NativeObjectState>(entity)?;
        if let Some(location) = &mut state.location {
            location.flags |= 0x10;
        }
        Some(changed)
    }
}
