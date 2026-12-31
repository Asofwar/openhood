use std::collections::BTreeMap;

use anyhow::{ensure, Context, Result};
use glam::{Affine3A, Mat4, Quat, Vec3};
use oh_formats::{morphs::BoneDelta, rig::Rig};
use serde::{Deserialize, Serialize};

mod menu;
mod mirror;

use mirror::Mirror;

/// Local translation in metres, XYZW rotation, and positive per-axis scale.
#[derive(Clone, Copy, Debug, PartialEq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct Transform {
    pub translation: Vec3,
    pub rotation: Quat,
    pub scale: Vec3,
}

impl Default for Transform {
    fn default() -> Self {
        Self {
            translation: Vec3::ZERO,
            rotation: Quat::IDENTITY,
            scale: Vec3::ONE,
        }
    }
}

impl Transform {
    pub(super) fn checked(mut self) -> Result<Self> {
        ensure!(self.translation.is_finite(), "non-finite translation");
        ensure!(
            self.scale.is_finite() && self.scale.min_element() > 0.,
            "scale must be positive and finite"
        );
        self.rotation = unit_rotation(self.rotation)?;
        Ok(self)
    }

    fn matrix(self) -> Mat4 {
        Mat4::from_scale_rotation_translation(self.scale, self.rotation, self.translation)
    }
}

pub(super) fn unit_rotation(rotation: Quat) -> Result<Quat> {
    let length = rotation.length_squared();
    ensure!(
        length.is_finite() && length > f32::EPSILON,
        "invalid quaternion"
    );
    Ok(rotation / length.sqrt())
}

/// Stable joint ID and its rest transform relative to its parent.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Joint {
    pub id: u32,
    pub name: String,
    pub parent: Option<u32>,
    #[serde(default)]
    pub rest: Transform,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SkeletonFile {
    version: u32,
    joints: Vec<Joint>,
}

/// Validated tree and inverse bind matrices in original joint order.
pub struct Skeleton {
    joints: Vec<Joint>,
    indices: BTreeMap<u32, usize>,
    parents: Vec<Option<usize>>,
    order: Vec<usize>,
    inverse_bind: Vec<Mat4>,
    shape_corrections: Option<Vec<Mat4>>,
    mirror: Vec<Mirror>,
    animal: bool,
}

impl Skeleton {
    /// Reads a version 1 skeleton, validates the tree, and computes inverse binds.
    pub fn from_json(bytes: &[u8]) -> Result<Self> {
        let file: SkeletonFile = serde_json::from_slice(bytes).context("invalid skeleton JSON")?;
        ensure!(
            file.version == 1,
            "unsupported skeleton version {}",
            file.version
        );
        Self::from_joints(file.joints, None)
    }

    /// Builds the pose and inverse binds using a rig's stored bone hashes as joint IDs.
    pub fn from_rig(rig: &Rig<'_>) -> Result<Self> {
        let joints = rig
            .bones
            .iter()
            .map(|bone| {
                let parent = bone
                    .parent
                    .map(|index| {
                        rig.bones
                            .get(index)
                            .map(|parent| parent.hash)
                            .with_context(|| format!("unknown parent slot {index}"))
                    })
                    .transpose()?;
                Ok(Joint {
                    id: bone.hash,
                    parent,
                    name: bone.name.to_string(),
                    rest: Transform {
                        translation: Vec3::from_array(bone.translation),
                        rotation: Quat::from_array(bone.rotation),
                        scale: if bone.scale_shear.is_some() && bone.scale.iter().any(|s| *s <= 0.)
                        {
                            Vec3::ONE
                        } else {
                            Vec3::from_array(bone.scale)
                        },
                    },
                })
            })
            .collect::<Result<Vec<_>>>()?;
        Self::from_joints(joints, Some(rig))
    }

    fn from_joints(mut joints: Vec<Joint>, rig: Option<&Rig<'_>>) -> Result<Self> {
        let mut indices = BTreeMap::new();
        for (slot, joint) in joints.iter_mut().enumerate() {
            ensure!(
                indices.insert(joint.id, slot).is_none(),
                "duplicate joint {}",
                joint.id
            );
            ensure!(
                !joint.name.trim().is_empty(),
                "joint {} has an empty name",
                joint.id
            );
            joint.rest = joint
                .rest
                .checked()
                .with_context(|| format!("invalid rest transform for joint {}", joint.id))?;
        }
        let parents = joints
            .iter()
            .map(|joint| {
                joint
                    .parent
                    .map(|parent| {
                        indices.get(&parent).copied().with_context(|| {
                            format!("unknown parent {parent} for joint {}", joint.id)
                        })
                    })
                    .transpose()
            })
            .collect::<Result<Vec<_>>>()?;
        let mut children = vec![Vec::new(); joints.len()];
        let mut order = Vec::with_capacity(joints.len());
        for (slot, parent) in parents.iter().enumerate() {
            if let Some(parent) = parent {
                children[*parent].push(slot);
            } else {
                order.push(slot);
            }
        }
        ensure!(order.len() == 1, "a skeleton must have exactly one root");
        let mut visit = 0;
        while visit < order.len() {
            order.extend_from_slice(&children[order[visit]]);
            visit += 1;
        }
        ensure!(order.len() == joints.len(), "disconnected joint cycle");
        let shape_corrections = rig
            .filter(|rig| rig.bones.iter().any(|bone| bone.scale_shear.is_some()))
            .map(|rig| {
                rig.bones
                    .iter()
                    .zip(&joints)
                    .map(|(bone, joint)| {
                        let Some(rows) = bone.scale_shear else {
                            return Mat4::IDENTITY;
                        };
                        let [x, y, z] = joint.rest.scale.to_array();
                        let cols = [
                            [rows[0][0] / x, rows[1][0] / y, rows[2][0] / z, 0.],
                            [rows[0][1] / x, rows[1][1] / y, rows[2][1] / z, 0.],
                            [rows[0][2] / x, rows[1][2] / y, rows[2][2] / z, 0.],
                            [0., 0., 0., 1.],
                        ];
                        Mat4::from_cols_array_2d(&cols)
                    })
                    .collect::<Vec<_>>()
            });
        let mirror = rig.map_or_else(Vec::new, |rig| rig.bones.iter().map(Mirror::from).collect());
        let rest: Vec<_> = joints.iter().map(|joint| joint.rest).collect();
        let rest_world = world_matrices(&rest, &parents, &order, shape_corrections.as_deref())?;
        let inverse_bind = rest_world
            .iter()
            .enumerate()
            .map(|(slot, matrix)| {
                let inverse = rig
                    .and_then(|rig| rig.bones[slot].inverse_bind)
                    .map_or_else(
                        || Mat4::from(Affine3A::from_mat4(*matrix).inverse()),
                        |bind| Mat4::from_cols_array_2d(&bind),
                    );
                ensure!(
                    inverse.is_finite() && inverse.determinant() != 0.,
                    "invalid inverse bind"
                );
                Ok(inverse)
            })
            .collect::<Result<Vec<_>>>()?;
        Ok(Self {
            joints,
            indices,
            parents,
            order,
            inverse_bind,
            shape_corrections,
            mirror,
            animal: false,
        })
    }

    /// Returns the joints in file order.
    pub fn joints(&self) -> &[Joint] {
        &self.joints
    }

    /// Resolves a joint ID into a pose or palette slot.
    pub fn slot(&self, id: u32) -> Option<usize> {
        self.indices.get(&id).copied()
    }

    /// Returns inverses of the model-space rest transforms in file order.
    pub fn inverse_bind(&self) -> &[Mat4] {
        &self.inverse_bind
    }

    /// Evaluates the skeleton's rest pose.
    pub fn rest_pose(&self) -> Result<Pose> {
        self.evaluate_owned(self.joints.iter().map(|joint| joint.rest).collect())
    }

    /// Evaluates weighted local bone changes against the original inverse bind palette.
    pub fn bone_morph_pose<'a>(
        &self,
        adjustments: impl IntoIterator<Item = (&'a BoneDelta, f32)>,
    ) -> Result<Pose> {
        let local = self.joints.iter().map(|joint| joint.rest).collect();
        self.apply_bone_morphs(local, adjustments)
    }

    /// Combines a sampled local animation with the current outfit's BOND controls.
    pub fn apply_bone_morphs<'a>(
        &self,
        mut local: Vec<Transform>,
        adjustments: impl IntoIterator<Item = (&'a BoneDelta, f32)>,
    ) -> Result<Pose> {
        self.morph_bones(&mut local, adjustments)?;
        self.evaluate_owned(local).context("validate morphed pose")
    }

    /// The local part of [`Self::apply_bone_morphs`].
    pub fn morph_bones<'a>(
        &self,
        local: &mut [Transform],
        adjustments: impl IntoIterator<Item = (&'a BoneDelta, f32)>,
    ) -> Result<()> {
        ensure!(
            local.len() == self.joints.len(),
            "wrong number of local transforms"
        );
        for (delta, weight) in adjustments {
            ensure!(weight.is_finite(), "non-finite bone morph weight");
            if weight == 0. {
                continue;
            }
            let slot = self
                .slot(delta.hash)
                .with_context(|| format!("missing morph bone {:08X}", delta.hash))?;
            let transform = &mut local[slot];
            transform.translation += Vec3::from_array(delta.translation) * weight;
            transform.scale += Vec3::from_array(delta.scale) * weight;
            // The four stored components are offsets from the local bind quaternion.
            transform.rotation += Quat::from_array(delta.rotation) * weight;
        }
        // BOND can reflect a joint. The world evaluator rejects singular matrices.
        for transform in local {
            transform.rotation = unit_rotation(transform.rotation)?;
        }
        Ok(())
    }

    /// Evaluates local transforms in joint order into world and skinning matrices.
    pub fn evaluate(&self, local: &[Transform]) -> Result<Pose> {
        ensure!(
            self.joints.len() == local.len(),
            "wrong number of local transforms"
        );
        self.evaluate_owned(
            local
                .iter()
                .copied()
                .map(Transform::checked)
                .collect::<Result<_>>()?,
        )
    }

    /// Restores checked local transforms without renormalizing the saved rotations.
    pub fn restore_pose(&self, local: Vec<Transform>) -> Result<Pose> {
        ensure!(
            self.joints.len() == local.len(),
            "wrong number of local transforms"
        );
        for transform in &local {
            transform.checked()?;
            ensure!(
                (transform.rotation.length_squared() - 1.).abs() < 0.0001,
                "checkpoint rotation is not normalized"
            );
        }
        self.evaluate_owned(local)
    }

    pub(super) fn evaluate_owned(&self, local: Vec<Transform>) -> Result<Pose> {
        let world = world_matrices(
            &local,
            &self.parents,
            &self.order,
            self.shape_corrections.as_deref(),
        )?;
        let skinning: Vec<_> = world
            .iter()
            .zip(&self.inverse_bind)
            .map(|(world, bind)| *world * *bind)
            .collect();
        ensure!(
            skinning.iter().all(|matrix| matrix.is_finite()),
            "non-finite skinning matrix"
        );
        Ok(Pose {
            local,
            world,
            skinning,
        })
    }
}

fn world_matrices(
    local: &[Transform],
    parents: &[Option<usize>],
    order: &[usize],
    shape_corrections: Option<&[Mat4]>,
) -> Result<Vec<Mat4>> {
    let mut matrices = vec![Mat4::IDENTITY; local.len()];
    for &slot in order {
        let local_matrix = local[slot].matrix();
        let local_matrix =
            shape_corrections.map_or(local_matrix, |corrections| local_matrix * corrections[slot]);
        let matrix = parents[slot].map_or(Mat4::IDENTITY, |parent| matrices[parent]) * local_matrix;
        let determinant = matrix.determinant();
        ensure!(
            matrix.is_finite() && determinant.is_finite() && determinant != 0.,
            "singular world transform at slot {slot}"
        );
        matrices[slot] = matrix;
    }
    Ok(matrices)
}

/// Evaluated transforms in skeleton file order.
#[derive(Clone)]
pub struct Pose {
    local: Vec<Transform>,
    world: Vec<Mat4>,
    skinning: Vec<Mat4>,
}

impl Pose {
    /// Returns parent-relative transforms.
    pub fn local(&self) -> &[Transform] {
        &self.local
    }
    /// Returns model-space joint transforms.
    pub fn world(&self) -> &[Mat4] {
        &self.world
    }
    /// Returns model-space pose matrices multiplied by the inverse binds.
    pub fn skinning(&self) -> &[Mat4] {
        &self.skinning
    }
}
