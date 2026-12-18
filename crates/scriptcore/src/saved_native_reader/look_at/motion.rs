//! Evaluate the controller once per simulation step. The pose visitor and
//! attached effects must use the same local pose, even if the camera skips frames.

use std::sync::Arc;

use anyhow::{Context, Result};
use oh_anim::look_at::{Parameters, State};
use oh_dbpf::Tgi;

use super::{look_target, phase::Target, pose_rates::PoseRates, Reader};
use crate::sim_frame::{JointRotationV1, JointTranslationV1};

#[derive(Default)]
pub(super) struct Motion {
    rig: Option<Tgi>,
    handle: u32,
    point: [f32; 3],
    state: State,
    rotations: Arc<[JointRotationV1]>,
    translations: Arc<[JointTranslationV1]>,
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
        let Some(aim) = look_target::local_target(reader, owner, self.point)? else {
            // The original controller leaves this step's pose untouched.
            self.handle = model.frame_handle;
            self.rotations = Arc::default();
            self.translations = Arc::default();
            return Ok(());
        };
        let parameters = Parameters::from_words(rates.words, rates.extra)
            .with_head_target(aim.unscaled, aim.scale);
        let updates = look_target::with_pose(reader, owner, |skeleton, pose| {
            let mut local = pose.local().to_vec();
            self.state.apply(
                skeleton,
                &mut local,
                aim.point,
                input.is_some(),
                dt,
                &parameters,
            )?;
            let mut rotations = Vec::new();
            let mut translations = Vec::new();
            for (i, (previous, next)) in pose.local().iter().zip(local).enumerate() {
                if previous.rotation != next.rotation {
                    rotations.push(JointRotationV1 {
                        index: u32::try_from(i)?,
                        rotation: next.rotation.to_array(),
                    });
                }
                if previous.translation != next.translation {
                    translations.push(JointTranslationV1 {
                        index: u32::try_from(i)?,
                        translation: next.translation.to_array(),
                    });
                }
            }
            Ok((rotations, translations))
        })?;
        let (rotations, translations) = updates.unwrap_or_default();
        self.handle = model.frame_handle;
        self.rotations = rotations.into();
        self.translations = translations.into();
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

    pub(in crate::saved_native_reader) fn translations(
        &self,
        owner: u64,
        handle: u32,
    ) -> Arc<[JointTranslationV1]> {
        self.motion
            .get(&owner)
            .filter(|m| m.handle == handle)
            .map(|m| Arc::clone(&m.translations))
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

#[test]
fn a_refused_owner_loses_its_joints_and_is_reported_once() {
    let mut queue = super::Queue::default();
    let turn = JointRotationV1 {
        index: 1,
        rotation: [0., 0., 0., 1.],
    };
    queue.motion.insert(
        42,
        Motion {
            handle: 7,
            rotations: Arc::from([turn]),
            ..Default::default()
        },
    );
    assert!(queue.refuse(42));
    assert!(queue.rotations(42, 7).is_empty());
    assert!(!queue.refuse(42));
    queue.forget(42);
    assert!(queue.refuse(42));
}

#[test]
fn translations_stay_with_the_actor_and_model_that_produced_them() {
    let mut queue = super::Queue::default();
    let position = JointTranslationV1 {
        index: 3,
        translation: [1., 2., 3.],
    };
    queue.motion.insert(
        42,
        Motion {
            handle: 7,
            translations: Arc::from([position]),
            ..Default::default()
        },
    );
    let snapshot = queue.translations(42, 7);
    assert!(queue.rotations(42, 7).is_empty());
    assert!(queue.translations(42, 8).is_empty());
    assert!(queue.translations(43, 7).is_empty());
    queue.motion.clear();
    assert!(queue.translations(42, 7).is_empty());
    assert_eq!(snapshot.as_ref(), &[position]);
}
