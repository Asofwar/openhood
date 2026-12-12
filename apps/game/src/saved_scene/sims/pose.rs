//! Evaluate the native controller snapshot. Frame time is the saved CLIP
//! cursor; wall-clock time must not advance a held or paused pose.
use anyhow::{ensure, Context, Result};
use glam::Mat4;
use oh_anim::{Clip, Playback, Skeleton, Transform};
use oh_dbpf::Tgi;
use oh_formats::{clip, morphs::BoneDelta, rig, types};
use oh_scriptcore::sim_frame::SimSampleV1;
use oh_vfs::Vfs;

use super::read;

pub(super) struct Rig {
    pub skeleton: Skeleton,
    pub adjustments: Vec<(BoneDelta, f32)>,
}

impl Rig {
    pub fn load(vfs: &Vfs, key: Tgi) -> Result<Self> {
        ensure!(key.type_id == types::RIG, "invalid Sim rig {key}");
        let bytes = read(vfs, key)?;
        let skeleton = Skeleton::from_rig(&rig::parse(&bytes)?)?;
        Ok(Self {
            skeleton,
            adjustments: Vec::new(),
        })
    }

    /// The final slot moves geometry that has no bone weights along with the actor.
    pub fn palette(
        &self,
        vfs: &Vfs,
        samples: &[SimSampleV1],
        placement: Mat4,
    ) -> Result<Vec<Mat4>> {
        let mut local: Vec<_> = self
            .skeleton
            .joints()
            .iter()
            .map(|joint| joint.rest)
            .collect();
        for group in samples.chunk_by(|a, b| a.priority == b.priority) {
            let mut layer = Layer::new(&local);
            for sample in group {
                let key = Tgi {
                    type_id: types::CLIP,
                    group: sample.clip_group,
                    instance: sample.clip_instance,
                };
                let bytes = read(vfs, key)?;
                let clip = Clip::from_resource(clip::parse(&bytes)?, &self.skeleton)
                    .with_context(|| format!("bind animation {key}"))?;
                let mut next = local.clone();
                clip.sample_onto(&self.skeleton, sample.seconds, Playback::Clamp, &mut next)?;
                let mask = sample
                    .mask
                    .key()
                    .map(|key| {
                        ensure!(
                            key.type_id == types::TRACK_MASK,
                            "unexpected animation mask {key}"
                        );
                        Ok::<_, anyhow::Error>(clip::parse_track_mask(&read(vfs, key)?)?)
                    })
                    .transpose()?;
                layer.add(&next, sample.weight, mask.as_deref())?;
            }
            layer.apply(&mut local);
        }
        let pose = self.skeleton.apply_bone_morphs(
            local,
            self.adjustments
                .iter()
                .map(|(delta, weight)| (delta, *weight)),
        )?;
        Ok(pose
            .skinning()
            .iter()
            .map(|matrix| placement * *matrix)
            .chain([placement])
            .collect())
    }
}

/// Mix both sides of a crossfade at a given priority before compositing the
/// result over lower priorities. A masked-out joint retains its previous pose.
struct Layer {
    pose: Vec<Transform>,
    coverage: Vec<f32>,
}

impl Layer {
    fn new(base: &[Transform]) -> Self {
        Self {
            pose: base.to_vec(),
            coverage: vec![0.; base.len()],
        }
    }

    fn add(&mut self, pose: &[Transform], weight: f32, mask: Option<&[f32]>) -> Result<()> {
        ensure!((0. ..=1.).contains(&weight), "invalid animation weight");
        ensure!(
            pose.len() == self.pose.len() && mask.map_or(true, |values| values.len() == pose.len()),
            "animation mask and skeleton have different sizes"
        );
        for (index, &next) in pose.iter().enumerate() {
            let contribution = weight * mask.map_or(1., |values| values[index]);
            if contribution > 0. {
                self.coverage[index] += contribution;
                let alpha = contribution / self.coverage[index];
                self.pose[index] = blend(self.pose[index], next, alpha);
            }
        }
        Ok(())
    }

    fn apply(self, base: &mut [Transform]) {
        for ((joint, target), coverage) in base.iter_mut().zip(self.pose).zip(self.coverage) {
            *joint = blend(*joint, target, coverage.min(1.));
        }
    }
}

fn blend(a: Transform, b: Transform, alpha: f32) -> Transform {
    if alpha == 0. {
        return a;
    }
    if alpha == 1. {
        return b;
    }
    Transform {
        translation: a.translation.lerp(b.translation, alpha),
        rotation: a.rotation.slerp(b.rotation, alpha),
        scale: a.scale.lerp(b.scale, alpha),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::{Quat, Vec3};

    #[test]
    fn crossfade_then_partial_mask_retains_lower_layer() -> Result<()> {
        let mut local = [Transform::default(); 3];
        let pose = |x, angle| {
            [Transform {
                translation: Vec3::X * x,
                rotation: Quat::from_rotation_y(angle),
                ..Default::default()
            }; 3]
        };
        let mut transition = Layer::new(&local);
        transition.add(&pose(1., 0.), 0.75, None)?;
        transition.add(&pose(5., 1.), 0.25, None)?;
        transition.apply(&mut local);
        assert!((local[0].translation.x - 2.).abs() < 1e-6);
        assert!(local[0]
            .rotation
            .abs_diff_eq(Quat::from_rotation_y(0.25), 1e-6));
        let mut layer = Layer::new(&local);
        assert!(layer.add(&pose(7., 0.), 1., Some(&[1., 1.])).is_err());
        assert!(layer.add(&pose(7., 0.), f32::NAN, None).is_err());
        layer.add(&pose(10., 0.), 1., Some(&[0., 0.25, 1.]))?;
        layer.apply(&mut local);
        assert_eq!(local.map(|joint| joint.translation.x), [2., 4., 10.]);
        Ok(())
    }
}
