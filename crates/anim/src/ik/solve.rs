//! Single-joint placement and pole-guided two-link reach in model space.

use std::f32::consts::PI;

use anyhow::{ensure, Result};
use glam::Mat4;

use super::{compose, rotation, IkChain, Options, Quat, Skeleton, Transform, Vec3};

/// Convert the basis as stored, including scale. The positive trace and the
/// largest diagonal branches make the same choice for both actor and wrist.
pub(super) fn matrix_rotation(matrix: Mat4) -> Result<Quat> {
    ensure!(matrix.is_finite(), "invalid IK basis");
    let [x, y, z] = [matrix.x_axis, matrix.y_axis, matrix.z_axis];
    let trace = x.x + y.y + z.z;
    let (v, axis) = if trace > 0. {
        (
            trace,
            Quat::from_xyzw(y.z - z.y, z.x - x.z, x.y - y.x, 1. + trace),
        )
    } else if x.x > y.y && x.x > z.z {
        let v = x.x - (y.y + z.z);
        (v, Quat::from_xyzw(1. + v, x.y + y.x, x.z + z.x, y.z - z.y))
    } else if y.y > z.z {
        let v = y.y - (x.x + z.z);
        (v, Quat::from_xyzw(x.y + y.x, 1. + v, y.z + z.y, z.x - x.z))
    } else {
        let v = z.z - (x.x + y.y);
        (v, Quat::from_xyzw(x.z + z.x, y.z + z.y, 1. + v, x.y - y.x))
    };
    ensure!(1. + v > 0., "degenerate IK basis");
    Ok(axis * (0.5 / (1. + v).sqrt()))
}

fn turn(from: Vec3, to: Vec3) -> Quat {
    let product = (from.length_squared() * to.length_squared()).sqrt();
    if product <= 1e-6 {
        return Quat::IDENTITY;
    }
    let cosine = (from.dot(to) / product).clamp(-1., 1.);
    let axis = from.cross(to);
    if axis.length_squared() > 1e-12 {
        return Quat::from_axis_angle(axis.normalize(), cosine.acos());
    }
    if cosine >= 0. {
        return Quat::IDENTITY;
    }
    // For a half turn pick a perpendicular by the largest input component.
    let v = from.abs();
    let axis = if v.x > v.y && v.x > v.z {
        Vec3::new(-from.y, from.x, 0.)
    } else if v.y > v.z {
        Vec3::new(0., -from.z, from.y)
    } else {
        Vec3::new(from.z, 0., -from.x)
    };
    Quat::from_axis_angle(axis.normalize(), PI)
}

/// Project the middle joint onto the line to the goal, then displace it
/// towards the pole. Near full extension the height *squared* is softened.
fn bend(start: Vec3, middle: Vec3, end: Vec3, goal: Vec3, pole: Vec3) -> Option<Vec3> {
    let ray = goal - start;
    let reach = ray.length_squared();
    let normal = (pole - start).cross(ray).try_normalize()?;
    let side = ray.cross(normal);
    let upper = (middle - start).length_squared();
    let lower = (end - middle).length_squared();
    let fraction = if reach > 1e-12 {
        ((upper - lower) / reach + 1.) * 0.5
    } else {
        0.
    };
    let mut height = upper - reach * fraction * fraction;
    let limit = upper * 0.001;
    if height <= limit {
        height = (limit + (height - limit) * 0.01).max(0.);
    }
    Some(start + ray * fraction + side * (height / side.length_squared()).sqrt())
}

pub(super) struct Pose {
    pub local: Vec<Transform>,
    pub model: Vec<Transform>,
    parents: Vec<Option<usize>>,
    pelvis: Option<usize>,
}

impl Pose {
    pub fn new(skeleton: &Skeleton, local: &[Transform]) -> Result<Self> {
        let mut parents = Vec::with_capacity(local.len());
        let mut pelvis = None;
        for (index, joint) in skeleton.joints().iter().enumerate() {
            ensure!(
                local[index].rotation.is_normalized(),
                "invalid local IK rotation at joint {index}"
            );
            let parent = joint.parent.and_then(|id| skeleton.slot(id));
            ensure!(
                parent.map_or(true, |p| p < index),
                "IK requires parent-first rig order"
            );
            if joint.name.eq_ignore_ascii_case("b__Pelvis__") {
                pelvis = Some(index);
            }
            parents.push(parent);
        }
        let mut pose = Self {
            parents,
            pelvis,
            local: local.to_owned(),
            model: local.to_owned(),
        };
        pose.update(0, local.len())?;
        Ok(pose)
    }

    fn update(&mut self, first: usize, count: usize) -> Result<()> {
        for i in first..first + count {
            let joint = self.local[i];
            let model = self.parents[i].map_or(joint, |parent| compose(self.model[parent], joint));
            ensure!(
                model.translation.is_finite()
                    && model.rotation.is_finite()
                    && model.scale.is_finite()
                    && model.scale.abs().min_element() > 0.,
                "invalid IK transform at joint {i}"
            );
            self.model[i] = model;
        }
        Ok(())
    }

    /// The joint's transposed basis maps both directions, including its scale.
    fn aim(&mut self, index: usize, child: usize, goal: Vec3) -> Result<()> {
        let joint = self.model[index];
        let direction =
            |point: Vec3| joint.scale * (joint.rotation.conjugate() * (point - joint.translation));
        let from = direction(self.model[child].translation);
        let to = direction(goal);
        let q = &mut self.local[index].rotation;
        *q = rotation(*q * turn(from, to))?;
        Ok(())
    }

    pub fn solve(
        &mut self,
        chain: &IkChain,
        ordinal: usize,
        count: usize,
        mut goal: Transform,
        options: Options<'_>,
    ) -> Result<()> {
        if chain.bones.len() > 1 && chain.pole.is_none() {
            return Ok(());
        }
        let mut pole = chain.pole.map_or(Vec3::ZERO, |i| self.model[i].translation);
        if options.motion_scale != 1. {
            if matches!(ordinal, 2 | 3) {
                let ankle = goal.translation;
                let pivot = Vec3::new(
                    ankle.x,
                    ankle.y,
                    self.pelvis.map_or(0., |i| self.model[i].translation.z),
                );
                let stride = (ankle - pivot) * options.motion_scale;
                goal.translation = pivot + stride - Vec3::Y * options.foot_drop.max(0.);
                pole += stride;
            } else if (ordinal == 4 || count == 1) && options.motion_scale < 1. {
                goal.translation.z *= options.motion_scale;
            }
        }

        let start = chain.bones[0];
        let end = match *chain.bones.as_slice() {
            [root] => {
                let parent = self.parents[root].map_or_else(Transform::default, |i| self.model[i]);
                self.local[root].translation = (parent.rotation.conjugate()
                    * (goal.translation - parent.translation))
                    / parent.scale;
                self.update(root, 1)?;
                root
            }
            [first, middle, last] => {
                ensure!(first < middle && middle < last, "invalid IK chain order");
                let span = last - first + 1;
                if let Some(elbow) = bend(
                    self.model[first].translation,
                    self.model[middle].translation,
                    self.model[last].translation,
                    goal.translation,
                    pole,
                ) {
                    self.aim(first, middle, elbow)?;
                    self.update(first, span)?;
                }
                self.aim(middle, last, goal.translation)?;
                self.update(first, span)?;
                last
            }
            _ => anyhow::bail!("unsupported IK chain length {}", chain.bones.len()),
        };

        let joint = self.model[end];
        let basis =
            Mat4::from_scale_rotation_translation(joint.scale, joint.rotation, joint.translation);
        let correction = matrix_rotation(basis)?.conjugate() * goal.rotation;
        self.local[end].rotation = rotation(self.local[end].rotation * correction)?;
        if chain.span == 0 {
            self.update(0, self.local.len())
        } else {
            self.update(start, chain.span)
        }
    }
}
