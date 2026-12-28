//! Model-space look targets for the head displayed in an interaction menu.

use super::{ensure, Context, Pose, Quat, Result, Skeleton, Transform, Vec3};

#[cfg(test)]
mod tests;

impl Skeleton {
    /// Apply one menu evaluation to a pose after animation and bone morphs.
    /// Angles are in radians per joint. The gaze target is in model space.
    pub fn apply_menu_aim(
        &self,
        pose: Pose,
        [yaw, pitch]: [f32; 2],
        gaze: [f32; 3],
        eye_limit: f32,
    ) -> Result<Pose> {
        let gaze = Vec3::from_array(gaze);
        ensure!(
            pose.local.len() == self.joints.len()
                && gaze.is_finite()
                && yaw.is_finite()
                && pitch.is_finite()
                && eye_limit.is_finite()
                && eye_limit >= 0.,
            "invalid menu pose or gaze"
        );
        let slot = |name| self.joints.iter().position(|joint| joint.name == name);
        let head = slot("b__Head__").context("missing menu head")?;
        let pet = slot("b__Neck__").is_none();
        let tilt = if pet {
            Quat::from_rotation_z(pitch)
        } else {
            Quat::from_rotation_x(pitch)
        };
        let mut local = pose.local;
        // Descend from the head towards the base of the neck. A correction
        // to a child never changes its parent's original model-space axis.
        let mut turn = |joint| {
            let up = self.model_rotation(&local, joint).conjugate() * Vec3::Y;
            let delta = Quat::from_axis_angle(up, yaw) * tilt;
            local[joint].rotation = (delta * local[joint].rotation).normalize();
        };
        turn(head);
        if pet {
            for name in ["b__Neck3__", "b__Neck2__", "b__Neck1__", "b__Neck0__"] {
                turn(slot(name).context("incomplete menu neck")?);
            }
        }
        let (Some(left), Some(right)) = (slot("b__LeftEye__"), slot("b__RightEye__")) else {
            return self.evaluate_owned(local);
        };
        let pose = self.evaluate_owned(local)?;
        let mut local = pose.local;
        let forward = if pet { Vec3::X } else { Vec3::Z };
        for eye in [right, left] {
            let origin = pose.world[eye].w_axis.truncate();
            let Some(direction) = (gaze - origin).try_normalize() else {
                continue;
            };
            let world = self.model_rotation(&local, eye);
            let ray = world * forward;
            let Some(axis) = ray.cross(direction).try_normalize() else {
                continue;
            };
            let angle = ray.dot(direction).clamp(-1., 1.).acos().min(eye_limit);
            let delta = Quat::from_axis_angle(world.conjugate() * axis, angle);
            local[eye].rotation = (delta * local[eye].rotation).normalize();
        }
        self.evaluate_owned(local)
    }

    // Scale and shear affect eye positions but do not rotate the gaze axes.
    pub(crate) fn model_rotation(&self, local: &[Transform], mut slot: usize) -> Quat {
        let mut rotation = local[slot].rotation;
        while let Some(parent) = self.parents[slot] {
            rotation = local[parent].rotation * rotation;
            slot = parent;
        }
        rotation.normalize()
    }
}
