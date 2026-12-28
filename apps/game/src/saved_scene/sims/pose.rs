//! Project the shared model-space pose into the scene's skinning palette.
use anyhow::Result;
use glam::Mat4;
use oh_anim::Skeleton;
use oh_dbpf::Tgi;
use oh_formats::morphs::BoneDelta;
use oh_scriptcore::sim_frame::{pose, JointRotationV1, JointTranslationV1, SimSampleV1};
use oh_vfs::Vfs;

use super::read;

pub(super) struct Rig {
    pub skeleton: Skeleton,
    pub adjustments: Vec<(BoneDelta, f32)>,
    playing: pose::Playing,
}

impl Rig {
    pub fn load(vfs: &Vfs, key: Tgi) -> Result<Self> {
        pose::load_skeleton(key, |key| read(vfs, key)).map(Self::new)
    }

    pub fn new(skeleton: Skeleton) -> Self {
        Self {
            skeleton,
            adjustments: Vec::new(),
            playing: pose::Playing::default(),
        }
    }

    /// The final slot moves geometry that has no bone weights along with the actor.
    pub fn palette(
        &mut self,
        vfs: &Vfs,
        samples: &[SimSampleV1],
        rotations: &[JointRotationV1],
        translations: &[JointTranslationV1],
        placement: Mat4,
    ) -> Result<Vec<Mat4>> {
        let pose = self
            .playing
            .sample_pose(&self.skeleton, samples, &self.adjustments, |key| {
                read(vfs, key)
            })?;
        let pose = pose::apply_joint_overrides(&self.skeleton, pose, rotations, translations)?;
        Ok(pose
            .skinning()
            .iter()
            .map(|matrix| placement * *matrix)
            .chain([placement])
            .collect())
    }
}
