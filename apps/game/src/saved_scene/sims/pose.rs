//! Project the shared model-space pose into the scene's skinning palette.
use std::borrow::Cow;

use anyhow::{Context, Result};
use glam::{Mat4, Quat, Vec3};
use oh_anim::{ik, Pose, Skeleton, Transform};
use oh_dbpf::Tgi;
use oh_formats::{morphs::BoneDelta, rig};
use oh_scriptcore::sim_frame::{
    pose, JointRotationV1, JointTranslationV1, SimIkTargetV1, SimSampleV1,
};
use oh_vfs::Vfs;

use super::read;

pub(super) struct Rig {
    pub skeleton: Skeleton,
    pub adjustments: Vec<(BoneDelta, f32)>,
    playing: pose::Playing,
    key: Option<Tgi>,
    /// Read with the first IK target.
    pub(super) chains: Option<Vec<rig::IkChain>>,
    /// A failure of its IK has been named.
    named: bool,
}

impl Rig {
    pub fn load(vfs: &Vfs, key: Tgi) -> Result<Self> {
        let skeleton = pose::load_skeleton(key, |key| read(vfs, key))?;
        Ok(Self {
            key: Some(key),
            ..Self::new(skeleton)
        })
    }

    pub fn new(skeleton: Skeleton) -> Self {
        Self {
            skeleton,
            adjustments: Vec::new(),
            playing: pose::Playing::default(),
            key: None,
            chains: None,
            named: false,
        }
    }

    /// The final slot moves geometry that has no bone weights along with the actor.
    pub fn palette(
        &mut self,
        vfs: &Vfs,
        samples: &[SimSampleV1],
        rotations: &[JointRotationV1],
        translations: &[JointTranslationV1],
        ik_targets: &[SimIkTargetV1],
        placement: Mat4,
    ) -> Result<Vec<Mat4>> {
        let pose = self.pose(
            |key| read(vfs, key),
            samples,
            rotations,
            translations,
            ik_targets,
        )?;
        Ok(pose
            .skinning()
            .iter()
            .map(|matrix| placement * *matrix)
            .chain([placement])
            .collect())
    }

    pub(super) fn pose<'a>(
        &mut self,
        read: impl Fn(Tgi) -> Result<Cow<'a, [u8]>>,
        samples: &[SimSampleV1],
        rotations: &[JointRotationV1],
        translations: &[JointTranslationV1],
        ik_targets: &[SimIkTargetV1],
    ) -> Result<Pose> {
        if !ik_targets.is_empty() && self.chains.is_none() {
            match self.read_chains(&read) {
                Ok(chains) => self.chains = Some(chains),
                Err(error) => self.without_ik(&error),
            }
        }
        let (skeleton, adjustments) = (&self.skeleton, &self.adjustments);
        let chains = self.chains.as_ref().filter(|_| !ik_targets.is_empty());
        let Some(chains) = chains else {
            let pose = (self.playing).sample_pose(skeleton, samples, adjustments, read)?;
            return pose::apply_joint_overrides(skeleton, pose, rotations, translations);
        };
        let (pose, tracks) = (self.playing).sample_pose_with_tracks(
            skeleton,
            samples,
            adjustments,
            chains,
            &read,
        )?;
        let pose = pose::apply_joint_overrides(skeleton, pose, rotations, translations)?;
        match self.reach(chains, &pose, samples, &tracks, ik_targets) {
            Ok(reached) => Ok(reached),
            Err(error) => {
                self.without_ik(&error);
                Ok(pose)
            }
        }
    }

    fn read_chains<'a>(
        &self,
        read: impl Fn(Tgi) -> Result<Cow<'a, [u8]>>,
    ) -> Result<Vec<rig::IkChain>> {
        let key = self.key.context("a model without a rig")?;
        Ok(rig::parse_with_ik(&read(key)?)?.1)
    }

    /// Every frame fails again, so a Sim is named once.
    fn without_ik(&mut self, error: &anyhow::Error) {
        if !std::mem::replace(&mut self.named, true) {
            eprintln!("A Sim keeps the pose of its clips without IK: {error:#}");
        }
    }

    /// `pose` with the root and the limbs on the targets of the clips.
    fn reach(
        &self,
        chains: &[rig::IkChain],
        pose: &Pose,
        samples: &[SimSampleV1],
        tracks: &[pose::SampledTrack],
        ik_targets: &[SimIkTargetV1],
    ) -> Result<Pose> {
        let mut bindings = vec![Vec::new(); samples.len()];
        for goal in ik_targets {
            let (chain, index) = (goal.chain as usize, goal.index as usize);
            let weighted = chains
                .get(chain)
                .and_then(|chain| chain.info.get(index))
                .is_some_and(Option::is_some);
            let sample = samples.iter().position(|s| s.priority == goal.priority);
            let (true, Some(sample)) = (weighted, sample) else {
                continue;
            };
            let target = if goal.external != 0 {
                ik::Target::External(Transform {
                    translation: goal.translation.into(),
                    rotation: Quat::from_array(goal.rotation),
                    scale: Vec3::ONE,
                })
            } else if let Some(slot) = self.skeleton.slot(goal.slot) {
                ik::Target::Joint(slot)
            } else {
                continue;
            };
            bindings[sample].push(ik::Binding {
                chain,
                index: goal.index,
                target,
            });
        }
        after_ik(
            &self.skeleton,
            pose,
            &self.adjustments,
            chains,
            tracks,
            &bindings,
        )
    }
}

/// `posed` with the limbs moved to the `bindings` of each track.
pub(super) fn after_ik(
    skeleton: &Skeleton,
    posed: &Pose,
    adjustments: &[(BoneDelta, f32)],
    chains: &[rig::IkChain],
    tracks: &[pose::SampledTrack],
    bindings: &[Vec<ik::Binding>],
) -> Result<Pose> {
    let mut local = posed.local().to_vec();
    let zero = Transform {
        translation: Vec3::ZERO,
        rotation: Quat::from_array([0.; 4]),
        scale: Vec3::ZERO,
    };
    let mut world_deltas = vec![zero; local.len()];
    for (delta, weight) in adjustments {
        if let Some(slot) = skeleton.slot(delta.hash) {
            world_deltas[slot].translation += Vec3::from_array(delta.translation) * *weight;
            world_deltas[slot].scale += Vec3::from_array(delta.scale) * *weight;
            world_deltas[slot].rotation += Quat::from_array(delta.rotation) * *weight;
        }
    }
    pose::with_ik_layers(tracks, bindings, |layers| {
        ik::apply_layers(
            skeleton,
            &mut local,
            chains,
            layers,
            ik::Options {
                world_deltas: Some(&world_deltas),
                ..Default::default()
            },
        )
    })?;
    // An outfit may reflect a joint, as on a lot.
    skeleton.apply_bone_morphs(local, [])
}
