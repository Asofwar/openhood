//! Evaluate an effect's named bone from the same controller snapshot as its Sim.

use std::{
    borrow::Cow,
    sync::{Arc, Weak},
};

use anyhow::{Context, Result};
use oh_anim::Skeleton;
use oh_dbpf::Tgi;
use oh_formats::morphs::BoneDelta;
use oh_world::particles::ParticlePose;

use crate::{
    saved_native_reader::Reader,
    sim_frame::{pose, JointRotationV1, JointTranslationV1, SimSampleV1},
    sim_models::{self, Model},
};

/// Keep the skeleton while this emitter follows the same outfit. A weak
/// reference lets the registry release old geometry as soon as it is replaced.
pub(in crate::saved_native_reader) struct Binding {
    pub(super) parent: u64,
    rig: Tgi,
    model: Weak<Model>,
    pub(in crate::saved_native_reader) skeleton: Skeleton,
    adjustments: Vec<(BoneDelta, f32)>,
    /// The joints that a look needs.
    look: Vec<bool>,
    playing: pose::Playing,
    last: Option<Sample>,
}

struct Sample {
    bone: u32,
    tracks: Arc<[SimSampleV1]>,
    rotations: Arc<[JointRotationV1]>,
    translations: Arc<[JointTranslationV1]>,
    frame: Option<ParticlePose>,
}

fn read(key: Tgi) -> Result<Cow<'static, [u8]>> {
    if key.type_id == oh_formats::types::CLIP {
        if let Some(clip) = crate::object_factory::catalog_clip(key)? {
            return Ok(Cow::Owned(clip.to_vec()));
        }
    }
    crate::object_factory::catalog_resource(key)?
        .with_context(|| format!("missing animation resource {key}"))
}

impl Binding {
    pub(in crate::saved_native_reader) fn load(
        parent: u64,
        rig: Tgi,
        model: &Arc<Model>,
    ) -> Result<Self> {
        let skeleton = pose::load_skeleton(rig, read)?;
        let adjustments = model
            .adjustments(crate::resources::player_vfs()?)
            .into_iter()
            .map(|item| (item.delta, item.weight))
            .collect();
        Ok(Self {
            parent,
            rig,
            model: Arc::downgrade(model),
            look: oh_anim::look_at::joints(&skeleton),
            skeleton,
            adjustments,
            playing: pose::Playing::of_packages(rig),
            last: None,
        })
    }

    pub(in crate::saved_native_reader) fn matches(
        &self,
        parent: u64,
        rig: Tgi,
        model: &Arc<Model>,
    ) -> bool {
        self.parent == parent && self.rig == rig && self.model.as_ptr() == Arc::as_ptr(model)
    }

    /// Sample every joint with this outfit's bone adjustments. `playing`
    /// holds only clips of this binding.
    pub(in crate::saved_native_reader) fn full_pose(
        &self,
        tracks: &[SimSampleV1],
        playing: &mut pose::Playing,
    ) -> Result<oh_anim::Pose> {
        playing.sample_pose(&self.skeleton, tracks, &self.adjustments, read)
    }

    /// The local part of [`Self::full_pose`] for the joints that a look
    /// needs. The others stay at rest.
    pub(in crate::saved_native_reader) fn look_pose(
        &self,
        tracks: &[SimSampleV1],
        playing: &mut pose::Playing,
    ) -> Result<Vec<oh_anim::Transform>> {
        playing.sample_joints(&self.skeleton, tracks, &self.adjustments, &self.look, read)
    }

    fn sample<'a>(
        &mut self,
        bone: u32,
        tracks: Arc<[SimSampleV1]>,
        rotations: Arc<[JointRotationV1]>,
        translations: Arc<[JointTranslationV1]>,
        source: impl Fn(Tgi) -> Result<Cow<'a, [u8]>>,
    ) -> Option<ParticlePose> {
        if let Some(sample) = self.last.as_ref().filter(|s| {
            s.bone == bone
                && s.tracks == tracks
                && s.rotations == rotations
                && s.translations == translations
        }) {
            return sample.frame;
        }
        let result = self.evaluate(bone, &tracks, &rotations, &translations, source);
        if let Err(error) = &result {
            eprintln!(
                "Swarm attachment {:016X} bone {bone:08X}: {error:#}",
                self.parent
            );
        }
        let frame = result.ok();
        self.last = Some(Sample {
            bone,
            tracks,
            rotations,
            translations,
            frame,
        });
        frame
    }

    fn evaluate<'a>(
        &mut self,
        bone: u32,
        tracks: &[SimSampleV1],
        rotations: &[JointRotationV1],
        translations: &[JointTranslationV1],
        source: impl Fn(Tgi) -> Result<Cow<'a, [u8]>>,
    ) -> Result<ParticlePose> {
        let index = self
            .skeleton
            .slot(bone)
            .context("missing attachment joint")?;
        let pose = self
            .playing
            .sample_pose(&self.skeleton, tracks, &self.adjustments, source)?;
        let pose = pose::apply_joint_overrides(&self.skeleton, pose, rotations, translations)?;
        // Native transforms store the three rows of a model matrix.
        let [x, y, z, _] = pose.world()[index].transpose().to_cols_array_2d();
        Ok([x, y, z])
    }
}

pub(in crate::saved_native_reader) fn refresh(reader: &mut Reader) {
    if reader.particle_scene.view.is_some() {
        update(reader, None);
        super::target::refresh(reader);
    }
}

/// Start can be observed by the frame reader before the next simulation
/// update. Supply the same pose to the graph (including its sound children)
/// and transfer a new binding to the instance after the graph is built.
pub(super) fn starting(reader: &mut Reader, guid: u64) -> Option<Box<Binding>> {
    super::target::refresh_one(reader, guid);
    update(reader, Some(guid))
}

/// The second endpoint of a beam can be attached to a different Sim.
/// Sample the same final pose, including outfit and LookAt adjustments.
pub(super) fn target_joint(
    reader: &Reader,
    parent: u64,
    rig: Tgi,
    bone: u32,
    cache: &mut Option<Box<Binding>>,
) -> Option<ParticlePose> {
    let tracks = reader.components.get(&parent)?.samples()?;
    let model = sim_models::built_model(reader.handle, parent)?;
    if !cache
        .as_ref()
        .is_some_and(|binding| binding.matches(parent, rig, &model))
    {
        *cache = Some(Box::new(Binding::load(parent, rig, &model).ok()?));
    }
    cache.as_mut()?.sample(
        bone,
        tracks,
        reader.look_at.rotations(parent, model.frame_handle),
        reader.look_at.translations(parent, model.frame_handle),
        read,
    )
}

fn update(reader: &mut Reader, starting: Option<u64>) -> Option<Box<Binding>> {
    let mut resolve = |guid, cache: &mut Option<Box<Binding>>| {
        reader
            .world
            .update_effect_bone(guid, |parent, bone, frame| {
                let Some(sim) = reader.components.get(&parent).filter(|item| item.is_sim()) else {
                    return;
                };
                let samples = sim.samples();
                let rig = reader.animation_rigs.get(&parent).map(|item| item.0);
                // Slots can already have supplied a static joint. Never keep a
                // sampled joint after losing its tracks, rig or assembled model.
                if cache.is_some() || samples.as_ref().is_some_and(|t| !t.is_empty()) {
                    *frame = None;
                }
                let (Some(tracks), Some(rig)) = (samples, rig) else {
                    *cache = None;
                    return;
                };
                if reader.time_controllers.contains_key(&parent) {
                    *cache = None;
                    *frame = None;
                    return;
                }
                let Some(model) = sim_models::built_model(reader.handle, parent) else {
                    *cache = None;
                    return;
                };
                if !cache
                    .as_ref()
                    .is_some_and(|binding| binding.matches(parent, rig, &model))
                {
                    *cache = Binding::load(parent, rig, &model).ok().map(Box::new);
                }
                // An animator with zero tracks still has its outfit-adjusted
                // skeleton, just like the Sim renderer.
                *frame = cache.as_mut().and_then(|binding| {
                    binding.sample(
                        bone,
                        tracks,
                        reader.look_at.rotations(parent, model.frame_handle),
                        reader.look_at.translations(parent, model.frame_handle),
                        read,
                    )
                });
            });
    };
    let instances = &mut reader.particle_scene.instances;
    let mut pending = None;
    if let Some(guid) = starting {
        let cache = instances
            .get_mut(&guid)
            .map_or(&mut pending, |instance| &mut instance.attachment);
        resolve(guid, cache);
    } else {
        for (&guid, instance) in instances {
            resolve(guid, &mut instance.attachment);
        }
    }
    pending
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn held_frame_is_reused_but_a_new_joint_or_cursor_replaces_it() -> Result<()> {
        let (skeleton, bytes) = pose::tests::linear_clip()?;
        let mut binding = Binding {
            parent: 9,
            rig: Tgi {
                type_id: oh_formats::types::RIG,
                group: 0,
                instance: 1,
            },
            model: Weak::new(),
            skeleton,
            adjustments: vec![(
                BoneDelta {
                    hash: 3,
                    translation: [0., 0.5, 0.],
                    scale: [0.; 3],
                    rotation: [0.; 4],
                },
                0.25,
            )],
            look: Vec::new(),
            playing: pose::Playing::default(),
            last: None,
        };
        let layer = |seconds| {
            Arc::from([SimSampleV1 {
                clip_instance: 2,
                seconds,
                weight: 1.,
                ..Default::default()
            }])
        };
        let asset = |_| Ok(Cow::Borrowed(bytes.as_slice()));
        let first = binding
            .sample(3, layer(0.25), Arc::default(), Arc::default(), asset)
            .unwrap();
        assert_eq!(
            first,
            [[1., 0., 0., 0.], [0., 1., 0., 2.125], [0., 0., 1., 0.]]
        );
        assert_eq!(
            binding.sample(3, layer(0.25), Arc::default(), Arc::default(), |_| panic!(
                "held pose read the CLIP again"
            )),
            Some(first)
        );
        let turn = Arc::from([JointRotationV1 {
            index: binding.skeleton.slot(3).unwrap() as u32,
            rotation: [0., 1., 0., 0.],
        }]);
        let rotated = binding
            .sample(3, layer(0.25), turn, Arc::default(), asset)
            .unwrap();
        assert_eq!(rotated[0][0], -1.);
        assert_eq!(rotated[1][3], first[1][3]);
        let slide = Arc::from([crate::sim_frame::JointTranslationV1 {
            index: binding.skeleton.slot(3).unwrap() as u32,
            translation: [2., 3., 4.],
        }]);
        let shifted = binding
            .sample(3, layer(0.25), Arc::default(), Arc::clone(&slide), asset)
            .unwrap();
        assert_eq!(shifted.map(|row| row[3]), [2., 4., 4.]);
        assert_eq!(
            binding.sample(3, layer(0.25), Arc::default(), slide, |_| panic!(
                "unchanged final pose"
            )),
            Some(shifted)
        );
        assert_eq!(
            binding.sample(3, layer(0.25), Arc::default(), Arc::default(), asset),
            Some(first)
        );
        assert_eq!(
            binding
                .sample(3, layer(0.75), Arc::default(), Arc::default(), asset)
                .unwrap()[1][3],
            4.125
        );
        let resting = binding
            .sample(3, Arc::default(), Arc::default(), Arc::default(), |_| {
                panic!("no active clips")
            })
            .unwrap();
        assert_eq!(resting[1][3], 1.625);
        assert_eq!(
            binding.sample(3, layer(0.25), Arc::default(), Arc::default(), asset),
            Some(first)
        );
        assert_eq!(
            binding
                .sample(2, layer(0.75), Arc::default(), Arc::default(), asset)
                .unwrap()[1][3],
            1.
        );
        assert!(binding
            .sample(99, layer(0.75), Arc::default(), Arc::default(), asset)
            .is_none());
        // The clip that plays is kept, so only another one can be missing.
        let unread = Arc::from([SimSampleV1 {
            clip_instance: 5,
            weight: 1.,
            ..Default::default()
        }]);
        assert!(binding
            .sample(
                3,
                unread,
                Arc::default(),
                Arc::default(),
                |_| anyhow::bail!("missing clip")
            )
            .is_none());
        assert_eq!(
            binding.sample(3, layer(0.25), Arc::default(), Arc::default(), asset),
            Some(first)
        );
        Ok(())
    }
}
