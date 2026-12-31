use anyhow::{ensure, Context, Result};
use glam::{Mat4, Quat, Vec3};
use oh_formats::{rcol::MeshSkin, rig::Rig};

use crate::{Skeleton, Transform};

/// Per-model SKIN data bound to the actual object's animation skeleton.
pub struct ObjectSkin {
    skeleton: Skeleton,
    rest: Vec<Transform>,
    slots: Vec<(usize, Mat4)>,
    influences: Vec<([u32; 4], [f32; 4])>,
}

impl ObjectSkin {
    /// Resolve MLOD palette hashes against the rig without assuming either ordering.
    pub fn bind(skin: MeshSkin, rig: &Rig<'_>) -> Result<Self> {
        let skeleton = Skeleton::from_rig(rig)?;
        let slots = skin
            .palette
            .into_iter()
            .map(|joint| {
                let slot = skeleton
                    .slot(joint.hash)
                    .with_context(|| format!("missing SKIN bone {:08X}", joint.hash))?;
                let [x, y, z] = joint.inverse_bind;
                let inverse = Mat4::from_cols_array_2d(&[
                    [x[0], y[0], z[0], 0.],
                    [x[1], y[1], z[1], 0.],
                    [x[2], y[2], z[2], 0.],
                    [x[3], y[3], z[3], 1.],
                ]);
                ensure!(
                    inverse.determinant().is_finite() && inverse.determinant() != 0.,
                    "singular SKIN inverse bind"
                );
                Ok((slot, inverse))
            })
            .collect::<Result<Vec<_>>>()?;
        ensure!(!slots.is_empty(), "object has no vertex skin palette");
        let rest = skeleton.joints().iter().map(|joint| joint.rest).collect();
        Ok(Self {
            skeleton,
            rest,
            slots,
            influences: skin.influences,
        })
    }

    /// VBUF influences in original vertex order, with indices into `palette`.
    pub fn influences(&self) -> &[([u32; 4], [f32; 4])] {
        &self.influences
    }

    /// Whether the rest pose of the rig leaves these vertices of the mesh in place.
    pub fn rests_at(&self, positions: impl Iterator<Item = [f32; 3]>) -> Result<bool> {
        let palette = self.palette(&[])?;
        let palette: Vec<_> = palette.iter().map(Mat4::from_cols_array_2d).collect();
        Ok(positions
            .zip(&self.influences)
            .all(|(position, (joints, weights))| {
                let position = Vec3::from_array(position);
                joints.iter().zip(weights).all(|(&joint, &weight)| {
                    weight == 0.
                        || palette[joint as usize]
                            .transform_point3(position)
                            .abs_diff_eq(position, 1e-3)
                })
            }))
    }

    /// Evaluate registered local-space rotation channels, leaving translation and scale at bind.
    pub fn palette(&self, rotations: &[(u32, [f32; 4])]) -> Result<Vec<[[f32; 4]; 4]>> {
        self.palette_with_positions(rotations, &[])
    }

    /// Evaluate both streams before composing the skinning matrices.
    pub fn palette_with_positions(
        &self,
        rotations: &[(u32, [f32; 4])],
        positions: &[(u32, [f32; 3])],
    ) -> Result<Vec<[[f32; 4]; 4]>> {
        let mut local = self.rest.clone();
        for &(hash, rotation) in rotations {
            let slot = self
                .skeleton
                .slot(hash)
                .with_context(|| format!("unknown rotation track {hash:08X}"))?;
            local[slot].rotation = Quat::from_array(rotation);
        }
        for &(hash, p) in positions {
            let slot = self
                .skeleton
                .slot(hash)
                .with_context(|| format!("unknown position track {hash:08X}"))?;
            local[slot].translation = p.into();
        }
        let pose = self.skeleton.evaluate(&local)?;
        Ok(self
            .slots
            .iter()
            .map(|(slot, inverse)| (pose.world()[*slot] * *inverse).to_cols_array_2d())
            .collect())
    }
}
