//! Publish a Steering transform and the static slot chains attached to it.

use super::{
    affine, finite_matrix, NativeGroupFrame, NativeLocation, NativeObjectState, NativeObjects,
    NativeTransform, NativeWorldPose, SavedPose,
};
use bevy_ecs::entity::Entity;

struct Update {
    handle: u32,
    entity: Entity,
    pose: SavedPose,
    location: Option<(u64, NativeLocation)>,
}

impl NativeObjects {
    /// Move a detached route follower in world space. For each placed object the caller
    /// resolves the new manager and local coordinates before any changes are published.
    /// Returns `None` if the placement cannot be resolved, and `Some(false)` when
    /// the combined Transform update falls within its component-wise tolerance.
    pub fn set_route_pose(
        &mut self,
        guid: u64,
        position: [f32; 3],
        rotation: [f32; 4],
        mut locate: impl FnMut(&NativeObjectState, [f32; 3]) -> Option<(u64, NativeLocation)>,
    ) -> Option<bool> {
        let root = self.handle_for_guid(guid)?;
        let object = self.get(root)?;
        let old = object.world_transform()?;
        if !object.spatial.steering || !position.into_iter().chain(rotation).all(f32::is_finite) {
            return None;
        }
        // A combined pose update compares the quaternion components directly.
        // Setting just the rotation uses a different, sign-adjusted test.
        if old
            .position
            .into_iter()
            .chain(old.rotation)
            .zip(position.into_iter().chain(rotation))
            .all(|(a, b)| (b - a).abs() <= 1. / 65536.)
        {
            return Some(false);
        }
        let transform = NativeTransform {
            position,
            rotation,
            parent: None,
        };
        let mut pending = vec![(
            root,
            SavedPose {
                matrix: affine(transform),
                transform,
                indexed: transform,
            },
        )];
        let mut updates = Vec::new();
        while let Some((handle, pose)) = pending.pop() {
            if !finite_matrix(&pose.matrix) {
                return None;
            }
            let entity = self.entity_for_handle(handle)?;
            let object = self.world.get::<NativeObjectState>(entity)?;
            let location = if object.location.is_some() {
                let (group, location) = locate(object, pose.transform.position)?;
                if !location.x.is_finite() || !location.z.is_finite() {
                    return None;
                }
                Some((group, location))
            } else {
                None
            };
            updates.push(Update {
                handle,
                entity,
                pose,
                location,
            });
            pending.extend(
                self.attached_poses(handle, object.guid, pose)
                    .map(|(child, _, pose)| (child, pose)),
            );
        }

        for Update {
            handle,
            entity,
            pose,
            location,
        } in updates
        {
            let mut state = self
                .world
                .get_mut::<NativeObjectState>(entity)
                .expect("validated route placement");
            if handle == root {
                state.transform = Some(pose.transform);
                state.group_origin = [0.; 3];
                state.group_heading = 0.;
                state.destination_frame = Some(NativeGroupFrame::default());
            }
            if let Some((group, location)) = location {
                state.group = group;
                state.location = Some(location);
            }
            if let Some(dynamic) = self.dynamic.get_mut(&handle) {
                dynamic.pose = Some(NativeWorldPose::from_affine(pose.matrix));
                dynamic.indexed = Some(pose.indexed);
            } else {
                self.world_poses[(handle - self.first_handle) as usize] = Some(pose);
            }
        }
        self.bump_revision();
        Some(true)
    }
}
