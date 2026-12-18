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
        let aim = look_target::local_target(reader, owner, self.point)?;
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
fn a_failed_owner_is_refused_once_and_the_pass_goes_on() -> Result<()> {
    use super::super::{
        component_queries::SavedComponents, NativeObjects, SavedNativeReader, READERS, TEST_WORLD,
    };
    const BAD: u64 = 0x1234_0000_0001;
    const GOOD: u64 = 0x1235_0000_0001;
    let _serial = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let world = NativeObjects::from_saved([])?;
    let mounted = SavedNativeReader::mount(world, [], vec![], 1, vec![], Default::default(), None)?;
    let turn = JointRotationV1 {
        index: 1,
        rotation: [0., 0., 0., 1.],
    };
    let step = |reinsert: bool| {
        let mut readers = READERS.lock().unwrap();
        let reader = readers.active.as_mut().unwrap();
        for owner in [BAD, GOOD] {
            reader.components.insert(
                owner,
                SavedComponents::created_sim(
                    Tgi {
                        type_id: 1,
                        group: 2,
                        instance: 3,
                    },
                    true,
                ),
            );
        }
        if reinsert {
            reader.look_at.motion.insert(BAD, Motion::default());
            reader.look_at.motion.entry(GOOD).or_insert_with(|| Motion {
                handle: 7,
                rotations: Arc::from([turn]),
                ..Default::default()
            });
        }
    };
    let animate = |_: &mut super::Queue, _: &Reader, owner, _, _| -> Result<()> {
        anyhow::ensure!(owner != BAD, "invalid LookAt owner frame of {owner:016X}");
        Ok(())
    };
    for _ in 0..2 {
        step(true);
        assert!(super::advance_with(0.25, 0.25, animate));
    }
    let readers = READERS.lock().unwrap();
    let queue = &readers.active.as_ref().unwrap().look_at;
    assert_eq!(queue.rotations(GOOD, 7).as_ref(), &[turn]);
    assert!(queue.rotations(BAD, 0).is_empty());
    drop(readers);
    assert_eq!(
        mounted.unsupported_calls()?.get(super::ENABLED_BY),
        Some(&1)
    );
    Ok(())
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
