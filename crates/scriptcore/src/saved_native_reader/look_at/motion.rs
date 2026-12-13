//! Evaluate the controller once per simulation step. The pose visitor and
//! attached effects must use the same rotations, even if the camera skips frames.

use std::sync::Arc;

use anyhow::{Context, Result};
use oh_anim::look_at::{Parameters, State};
use oh_dbpf::Tgi;

use super::{look_target, phase::Target, pose_rates::PoseRates, Reader};
use crate::sim_frame::JointRotationV1;

#[derive(Default)]
pub(super) struct Motion {
    rig: Option<Tgi>,
    handle: u32,
    point: [f32; 3],
    state: State,
    rotations: Arc<[JointRotationV1]>,
}

impl Motion {
    pub(super) fn rotations(&self, handle: u32) -> Option<Arc<[JointRotationV1]>> {
        (self.handle == handle).then(|| Arc::clone(&self.rotations))
    }

    fn frame(
        &mut self,
        reader: &Reader,
        owner: u64,
        target: Option<Target>,
        dt: f32,
    ) -> Result<()> {
        let Some((rig, model)) = reader
            .animation_rigs
            .get(&owner)
            .map(|r| r.0)
            .zip(crate::sim_models::built_model(reader.handle, owner))
        else {
            *self = Self::default();
            return Ok(());
        };
        if self.rig != Some(rig) {
            *self = Self {
                rig: Some(rig),
                ..Default::default()
            };
        }
        self.handle = model.frame_handle;
        let input = target.and_then(|t| {
            let guid = reader.world.get(t.object?)?.guid;
            (guid != 0).then_some((guid, t.slot))
        });
        let rates = PoseRates::installed()?;
        if let Some((guid, slot)) = input {
            if let Some(point) =
                look_target::current(reader, guid, slot, rates.target_height_fraction)?
            {
                self.point = point;
            }
        }
        // The animator retains a world point, not local coordinates. Reproject
        // even when the owner is moving during release.
        let aim = look_target::local_target(reader, owner, self.point)?;
        let parameters = Parameters::from_words(rates.words, rates.extra)
            .with_head_target(aim.unscaled, aim.scale);
        let rotations = look_target::with_pose(reader, owner, |skeleton, pose| {
            let mut local = pose.local().to_vec();
            self.state.apply(
                skeleton,
                &mut local,
                aim.point,
                input.is_some(),
                dt,
                &parameters,
            )?;
            let mut updates = Vec::new();
            for (i, (previous, next)) in pose.local().iter().zip(local).enumerate() {
                if previous.rotation != next.rotation {
                    updates.push(JointRotationV1 {
                        index: u32::try_from(i)?,
                        rotation: next.rotation.to_array(),
                    });
                }
            }
            Ok(updates)
        })?;
        self.rotations = rotations.unwrap_or_default().into();
        Ok(())
    }
}

impl super::Queue {
    pub(in crate::saved_native_reader) fn rotations(
        &self,
        owner: u64,
        handle: u32,
    ) -> Arc<[JointRotationV1]> {
        self.motion
            .get(&owner)
            .and_then(|m| m.rotations(handle))
            .unwrap_or_default()
    }

    pub(super) fn animate(
        &mut self,
        reader: &Reader,
        owner: u64,
        target: Option<Target>,
        dt: f32,
    ) -> Result<()> {
        if !self.motion.contains_key(&owner)
            && target
                .and_then(|t| t.object)
                .and_then(|h| reader.world.get(h))
                .is_none()
        {
            return Ok(());
        }
        self.motion
            .entry(owner)
            .or_default()
            .frame(reader, owner, target, dt)
            .with_context(|| format!("look-at pose of {owner:016X}"))
    }
}
