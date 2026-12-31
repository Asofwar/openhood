//! Evaluate one snapshot of a Sim's animation controllers in model space.
//! The CLIP cursor comes from the controller, including paused and held poses.

use std::{
    borrow::Cow,
    collections::HashMap,
    io::{self, Write as _},
    sync::{Arc, LazyLock, Mutex, Once, PoisonError},
};

use anyhow::{ensure, Context, Result};
use oh_anim::{Clip, Playback, Pose, Skeleton, Transform};
use oh_dbpf::Tgi;
use oh_formats::{
    clip,
    morphs::BoneDelta,
    rig::{self, IkChain},
    species_definitions::{DynamicAvoidanceDefinitions, RESOURCE_KEY},
    types,
};

use super::{JointRotationV1, JointTranslationV1, SimSampleV1};

mod tracks;
pub use tracks::{with_ik_layers, SampledTrack};

/// Parameters for one draw of a private head scene. The material mask is
/// independent of whether the animation component installed a pose node.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct PieMenuV1 {
    pub radius: f32,
    pub fade_y: f32,
    pub fade_z: f32,
    pub is_active: u32,
    pub(crate) angles: [f32; 2],
    pub(crate) gaze: [f32; 3],
    pub(crate) eye_limit: f32,
}

/// Apply the menu node only after evaluating the same CLIP and BOND layers
/// used by the rest of the character. No cursor advances during a draw.
pub fn sample_pie_pose<'a>(
    skeleton: &Skeleton,
    samples: &[SimSampleV1],
    adjustments: &[(BoneDelta, f32)],
    read: impl Fn(Tgi) -> Result<Cow<'a, [u8]>>,
    pie: PieMenuV1,
) -> Result<Pose> {
    let pose = sample_pose(skeleton, samples, adjustments, read)?;
    if pie.is_active == 0 {
        return Ok(pose);
    }
    skeleton.apply_menu_aim(pose, pie.angles, pie.gaze, pie.eye_limit)
}

/// Load the skeleton named by Animation, retaining the original joint order.
pub fn load_skeleton<'a>(
    key: Tgi,
    read: impl Fn(Tgi) -> Result<Cow<'a, [u8]>>,
) -> Result<Skeleton> {
    ensure!(key.type_id == types::RIG, "invalid Sim rig {key}");
    let mut skeleton = Skeleton::from_rig(&rig::parse(&read(key)?)?)?;
    let species = read(RESOURCE_KEY)
        .and_then(|bytes| Ok(DynamicAvoidanceDefinitions::read([bytes.as_ref()])?))
        .or_else(|error| {
            // An install without animals has no such resource.
            static REPORTED: Once = Once::new();
            REPORTED.call_once(|| {
                let _ = writeln!(
                    io::stderr().lock(),
                    "No installed species definitions, only built-in rigs mirror as animals: {error:#}"
                );
            });
            DynamicAvoidanceDefinitions::read([])
        })?;
    skeleton.set_animal(species.is_animal_rig(key));
    Ok(skeleton)
}

/// Evaluate the same layered pose for both the renderer and bone attachments.
/// `Pose::world` contains model-space transforms, while `Pose::skinning`
/// applies their inverse bind transforms for the weighted mesh.
pub fn sample_pose<'a>(
    skeleton: &Skeleton,
    samples: &[SimSampleV1],
    adjustments: &[(BoneDelta, f32)],
    read: impl Fn(Tgi) -> Result<Cow<'a, [u8]>>,
) -> Result<Pose> {
    let (pose, _) = evaluate(skeleton, samples, adjustments, None, read, None)?;
    Ok(pose)
}

/// The decoded clips and masks that one skeleton plays. A clip runs for many
/// steps, so [`Self::sample_pose`] reads it when it starts and drops it after
/// the first pose without it. The resources must not change meanwhile.
#[derive(Default)]
pub struct Playing {
    /// The rig, when every clip comes from the player's packages.
    shared: Option<Tgi>,
    clips: HashMap<Tgi, Kept<Arc<Clip>>>,
    masks: HashMap<Tgi, Kept<Vec<f32>>>,
}

struct Kept<T> {
    value: T,
    used: bool,
}

/// Decoded clips to share, by the rig and the clip.
#[derive(Default)]
struct Shared {
    clips: HashMap<(Tgi, Tgi), Arc<Clip>>,
    size: usize,
}

static CLIPS: LazyLock<Mutex<Shared>> = LazyLock::new(Mutex::default);

/// Bytes of keys to share. The Sims of a town start the same clips again and
/// again.
const SHARED: usize = 64 << 20;

fn share(
    shared: &Mutex<Shared>,
    key: (Tgi, Tgi),
    limit: usize,
    load: impl FnOnce() -> Result<Arc<Clip>>,
) -> Result<Arc<Clip>> {
    let lock = || shared.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(clip) = lock().clips.get(&key) {
        return Ok(Arc::clone(clip));
    }
    let clip = load()?;
    let size = clip.key_bytes();
    let mut shared = lock();
    if shared.size + size > limit {
        *shared = Shared::default();
    }
    if size <= limit && shared.clips.insert(key, Arc::clone(&clip)).is_none() {
        shared.size += size;
    }
    Ok(clip)
}

impl Playing {
    /// For a skeleton that is `rig` of the player's packages, with clips that
    /// are read from there too: those stay as they are while the game runs,
    /// so all players of the rig share them.
    pub fn of_packages(rig: Tgi) -> Self {
        Self {
            shared: Some(rig),
            ..Self::default()
        }
    }

    /// [`sample_pose`] for the skeleton of all earlier calls. A failed read
    /// is not kept.
    pub fn sample_pose<'a>(
        &mut self,
        skeleton: &Skeleton,
        samples: &[SimSampleV1],
        adjustments: &[(BoneDelta, f32)],
        read: impl Fn(Tgi) -> Result<Cow<'a, [u8]>>,
    ) -> Result<Pose> {
        let (pose, _) = evaluate(skeleton, samples, adjustments, None, read, Some(&mut *self))?;
        self.drop_unused();
        Ok(pose)
    }

    /// The local part of [`Self::sample_pose`] for some `joints`, by their
    /// slots. The others stay at rest.
    #[cfg(native_stubs)]
    pub(crate) fn sample_joints<'a>(
        &mut self,
        skeleton: &Skeleton,
        samples: &[SimSampleV1],
        adjustments: &[(BoneDelta, f32)],
        joints: &[bool],
        read: impl Fn(Tgi) -> Result<Cow<'a, [u8]>>,
    ) -> Result<Vec<Transform>> {
        let playing = Some(&mut *self);
        let (mut local, _) = layers(skeleton, samples, None, Some(joints), read, playing)?;
        self.drop_unused();
        let adjustments = adjustments.iter().map(|(delta, weight)| (delta, *weight));
        skeleton.morph_bones(&mut local, adjustments)?;
        Ok(local)
    }

    /// [`sample_pose_with_tracks`] in the same way.
    pub fn sample_pose_with_tracks<'a>(
        &mut self,
        skeleton: &Skeleton,
        samples: &[SimSampleV1],
        adjustments: &[(BoneDelta, f32)],
        chains: &[IkChain],
        read: impl Fn(Tgi) -> Result<Cow<'a, [u8]>>,
    ) -> Result<(Pose, Vec<SampledTrack>)> {
        let sampled = evaluate(
            skeleton,
            samples,
            adjustments,
            Some(chains),
            read,
            Some(&mut *self),
        )?;
        self.drop_unused();
        Ok(sampled)
    }

    fn drop_unused(&mut self) {
        self.clips.retain(|_, clip| std::mem::take(&mut clip.used));
        self.masks.retain(|_, mask| std::mem::take(&mut mask.used));
    }
}

fn keep<T>(
    kept: &mut HashMap<Tgi, Kept<T>>,
    key: Tgi,
    load: impl FnOnce() -> Result<T>,
) -> Result<&T> {
    use std::collections::hash_map::Entry;
    let entry = match kept.entry(key) {
        Entry::Occupied(entry) => entry.into_mut(),
        Entry::Vacant(entry) => entry.insert(Kept {
            value: load()?,
            used: true,
        }),
    };
    entry.used = true;
    Ok(&entry.value)
}

/// Evaluate the ordinary pose and retain every input CLIP for IK in sample
/// order. Both paths read each CLIP and optional mask just once per sample.
/// The `chains` of the rig name the bones that carry the weights of targets.
pub fn sample_pose_with_tracks<'a>(
    skeleton: &Skeleton,
    samples: &[SimSampleV1],
    adjustments: &[(BoneDelta, f32)],
    chains: &[IkChain],
    read: impl Fn(Tgi) -> Result<Cow<'a, [u8]>>,
) -> Result<(Pose, Vec<SampledTrack>)> {
    evaluate(skeleton, samples, adjustments, Some(chains), read, None)
}

/// Retains the tracks if there are `chains` to solve with them.
fn evaluate<'a>(
    skeleton: &Skeleton,
    samples: &[SimSampleV1],
    adjustments: &[(BoneDelta, f32)],
    chains: Option<&[IkChain]>,
    read: impl Fn(Tgi) -> Result<Cow<'a, [u8]>>,
    playing: Option<&mut Playing>,
) -> Result<(Pose, Vec<SampledTrack>)> {
    let (local, tracks) = layers(skeleton, samples, chains, None, read, playing)?;
    let pose = skeleton.apply_bone_morphs(
        local,
        adjustments.iter().map(|(delta, weight)| (delta, *weight)),
    )?;
    Ok((pose, tracks))
}

/// The local pose of the clips, of all joints or of those in `joints`.
fn layers<'a>(
    skeleton: &Skeleton,
    samples: &[SimSampleV1],
    chains: Option<&[IkChain]>,
    joints: Option<&[bool]>,
    read: impl Fn(Tgi) -> Result<Cow<'a, [u8]>>,
    mut playing: Option<&mut Playing>,
) -> Result<(Vec<Transform>, Vec<SampledTrack>)> {
    let mut local: Vec<_> = skeleton.joints().iter().map(|joint| joint.rest).collect();
    // `local` as IK reads it: a weight that a clip has switched off stays so
    // for the clips above. The pose to draw keeps the rest there.
    let mut controls = chains.map(|chains| (chains, local.clone()));
    let mut tracks = Vec::with_capacity(chains.map_or(0, |_| samples.len()));
    for group in samples.chunk_by(|a, b| a.priority == b.priority) {
        let first = tracks.len();
        let mut layer = Layer::new(&local);
        let mut control_layer = (controls.as_ref()).map(|(_, controls)| Layer::new(controls));
        for sample in group {
            let key = Tgi {
                type_id: types::CLIP,
                group: sample.clip_group,
                instance: sample.clip_instance,
            };
            let load = || {
                let bytes = read(key)?;
                let clip = Clip::from_resource(clip::parse(&bytes)?, skeleton);
                clip.map(Arc::new)
                    .with_context(|| format!("bind animation {key}"))
            };
            let fresh;
            let clip = match &mut playing {
                Some(playing) => keep(&mut playing.clips, key, || match playing.shared {
                    Some(rig) => share(&CLIPS, (rig, key), SHARED, load),
                    None => load(),
                })?,
                None => {
                    fresh = load()?;
                    &fresh
                }
            };
            let mirrored = sample.mirror != 0;
            let play = |lower: &[Transform], chains: &[IkChain]| {
                let mut next = lower.to_vec();
                // Unkeyed channels keep the lower pose: it is mirrored twice.
                if mirrored {
                    skeleton.mirror(&mut next)?;
                }
                clip.sample_joints(skeleton, sample.seconds, Playback::Clamp, joints, &mut next)?;
                clip.clear_unkeyed_weights(chains, &mut next);
                if mirrored {
                    skeleton.mirror(&mut next)?;
                }
                anyhow::Ok(next)
            };
            let next = play(&local, &[])?;
            let leaf = controls.as_ref().map(|(chains, lower)| play(lower, chains));
            let leaf = leaf.transpose()?;
            let mask = sample
                .mask
                .key()
                .map(|name| {
                    ensure!(
                        name.type_id == types::TRACK_MASK,
                        "unexpected animation mask {name}"
                    );
                    let load = || {
                        read(name)
                            .and_then(|bytes| Ok(clip::parse_track_mask(&bytes)?))
                            .with_context(|| format!("read mask {name} of animation {key}"))
                    };
                    let mask = match &mut playing {
                        Some(playing) => {
                            Cow::Borrowed(keep(&mut playing.masks, name, load)?.as_slice())
                        }
                        None => Cow::Owned(load()?),
                    };
                    Ok::<_, anyhow::Error>(if mirrored {
                        Cow::Owned(skeleton.mirror_mask(&mask))
                    } else {
                        mask
                    })
                })
                .transpose()?;
            layer
                .add(&next, sample.weight, mask.as_deref())
                .with_context(|| format!("mix animation {key}"))?;
            if let (Some(leaf), Some(layer)) = (leaf, &mut control_layer) {
                layer.add(&leaf, sample.weight, mask.as_deref())?;
                // A control bone that the mask lacks gives no IK target.
                let mask = mask.map(|mask| {
                    let mut mask = mask.into_owned();
                    mask.resize(leaf.len(), 0.);
                    mask
                });
                tracks.push(SampledTrack::new(sample, leaf, mask));
            }
        }
        layer.apply(&mut local);
        if let (Some((_, controls)), Some(controlled)) = (&mut controls, control_layer) {
            controlled.apply(controls);
            tracks[first].set_coverage(layer.coverage);
        }
    }
    tracks::distribute(&mut tracks);
    Ok((local, tracks))
}

/// Replace selected local rotations in an already sampled CLIP + BOND pose.
/// Both the lot renderer and attached effects consume these final values.
pub fn apply_rotations(
    skeleton: &Skeleton,
    pose: Pose,
    rotations: &[JointRotationV1],
) -> Result<Pose> {
    apply_joint_overrides(skeleton, pose, rotations, &[])
}

/// Replace final parent-local components after CLIP and BOND, then rebuild
/// the hierarchy once. Each stream may address a joint independently.
pub fn apply_joint_overrides(
    skeleton: &Skeleton,
    pose: Pose,
    rotations: &[JointRotationV1],
    translations: &[JointTranslationV1],
) -> Result<Pose> {
    let count = skeleton.joints().len();
    ensure!(
        pose.local().len() == count,
        "wrong number of local transforms"
    );
    if rotations.is_empty() && translations.is_empty() {
        return Ok(pose);
    }
    ensure!(rotations.len() <= count, "too many Sim joint rotations");
    ensure!(
        translations.len() <= count,
        "too many Sim joint translations"
    );
    let mut local = pose.local().to_vec();
    let mut seen = vec![false; count];
    for change in rotations {
        let index = change.index as usize;
        let joint = local.get_mut(index).context("invalid Sim rotation index")?;
        ensure!(!seen[index], "duplicate Sim rotation at joint {index}");
        seen[index] = true;
        let q = &mut joint.rotation;
        [q.x, q.y, q.z, q.w] = change.rotation;
        ensure!(
            q.is_finite() && (q.length_squared() - 1.).abs() < 0.0001,
            "invalid Sim rotation at joint {index}"
        );
    }
    if !rotations.is_empty() && !translations.is_empty() {
        seen.fill(false);
    }
    for change in translations {
        let index = change.index as usize;
        let joint = local
            .get_mut(index)
            .context("invalid Sim translation index")?;
        ensure!(!seen[index], "duplicate Sim translation at joint {index}");
        seen[index] = true;
        joint.translation = change.translation.into();
        ensure!(
            joint.translation.is_finite(),
            "invalid Sim translation at joint {index}"
        );
    }
    // A BOND can reflect a joint. Rebuild its matrices with the morph
    // evaluator's scale rules, without applying any of the deltas again.
    skeleton.apply_bone_morphs(local, std::iter::empty())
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

    /// A mask may be made for a skeleton of another size, as in the original:
    /// weights past the last bone are unused, and bones past the end of the
    /// mask take the clip in full.
    fn add(&mut self, pose: &[Transform], weight: f32, mask: Option<&[f32]>) -> Result<()> {
        ensure!((0. ..=1.).contains(&weight), "invalid animation weight");
        ensure!(
            pose.len() == self.pose.len(),
            "animation and skeleton have different sizes"
        );
        for (index, &next) in pose.iter().enumerate() {
            let covered = mask.and_then(|values| values.get(index).copied());
            let contribution = weight * covered.unwrap_or(1.);
            if contribution > 0. {
                self.coverage[index] += contribution;
                let alpha = contribution / self.coverage[index];
                self.pose[index] = blend(self.pose[index], next, alpha);
            }
        }
        Ok(())
    }

    fn apply(&self, base: &mut [Transform]) {
        for ((joint, &target), coverage) in base.iter_mut().zip(&self.pose).zip(&self.coverage) {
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
pub(crate) mod tests {
    use super::*;

    /// One damaged table must not take every Sim out of the frame.
    #[test]
    fn a_skeleton_loads_without_a_usable_species_table() -> Result<()> {
        // A version four rig with one bone and no chains.
        let mut rig = Vec::new();
        for word in [4u32, 2, 1, 0, 0, 0, 0, 0, 0] {
            rig.extend(word.to_le_bytes());
        }
        for value in [1f32; 4] {
            rig.extend(value.to_le_bytes());
        }
        rig.extend(1u32.to_le_bytes());
        rig.extend(b"a");
        for word in [u32::MAX, u32::MAX, 1, 0, 0, 0] {
            rig.extend(word.to_le_bytes());
        }
        let dog = Tgi {
            type_id: types::RIG,
            group: 0,
            instance: 0x5238_5bc5_7e4d_b284,
        };
        for table in [None, Some(&b"damaged"[..])] {
            let skeleton = load_skeleton(dog, |key| {
                let bytes = if key == dog { Some(&rig[..]) } else { table };
                bytes.map(Cow::Borrowed).context("unreadable")
            })?;
            // The built-in rows still know a dog.
            assert!(skeleton.is_animal());
        }
        Ok(())
    }

    #[test]
    fn a_mask_alone_preserves_the_sampled_pose() -> Result<()> {
        let (skeleton, _) = linear_clip()?;
        let params = PieMenuV1 {
            radius: 0.7,
            ..Default::default()
        };
        let pose = sample_pie_pose(&skeleton, &[], &[], |_| unreachable!(), params)?;
        assert_eq!(pose.local(), skeleton.rest_pose()?.local());
        Ok(())
    }

    pub(crate) fn linear_clip() -> Result<(Skeleton, Vec<u8>)> {
        let skeleton = Skeleton::from_json(
            br#"{"version":1,"joints":[
                {"id":1,"name":"root"},
                {"id":2,"name":"base","parent":1,"rest":{"translation":[0,1,0]}},
                {"id":3,"name":"anchor","parent":2,"rest":{"translation":[0,0.5,0]}}
            ]}"#,
        )?;
        // A two-key linear translation on the last joint, from 0 to 4 at one second.
        let mut body = Vec::from(*b"_pilC3S_");
        for word in [2u32, 0, 1f32.to_bits(), 2, 1, 0, 56, 76, 48, 54] {
            body.extend(word.to_le_bytes());
        }
        body.extend(b"pose\0\0\0\0");
        for word in [
            76u32,
            3,
            0,
            4f32.to_bits(),
            0x0112_0002,
            0,
            0,
            1,
            1023 << 10,
        ] {
            body.extend(word.to_le_bytes());
        }
        let mut bytes = vec![0; 56];
        bytes[8..12].copy_from_slice(&(body.len() as u32).to_le_bytes());
        bytes[12..16].copy_from_slice(&44u32.to_le_bytes());
        bytes.extend(body);
        Ok((skeleton, bytes))
    }

    #[test]
    fn a_playing_clip_is_read_once_and_poses_as_a_fresh_one() -> Result<()> {
        let (skeleton, bytes) = linear_clip()?;
        let reads = std::cell::Cell::new(0);
        let read = |_| {
            reads.set(reads.get() + 1);
            Ok(Cow::Borrowed(bytes.as_slice()))
        };
        let at = |clip_instance, seconds| SimSampleV1 {
            clip_instance,
            seconds,
            weight: 1.,
            ..Default::default()
        };
        let mut playing = Playing::default();
        for seconds in [0., 0.25, 0.5, 1.] {
            let kept = playing.sample_pose(&skeleton, &[at(1, seconds)], &[], read)?;
            let fresh = sample_pose(&skeleton, &[at(1, seconds)], &[], |_| {
                Ok(Cow::Borrowed(bytes.as_slice()))
            })?;
            assert_eq!(kept.local(), fresh.local());
            assert_eq!(kept.world(), fresh.world());
        }
        assert_eq!(reads.replace(0), 1);
        // A crossfade keeps both, and the one that ends is let go.
        playing.sample_pose(&skeleton, &[at(1, 0.), at(2, 0.)], &[], read)?;
        playing.sample_pose(&skeleton, &[at(2, 0.5)], &[], read)?;
        assert_eq!(reads.replace(0), 1);
        playing.sample_pose(&skeleton, &[at(1, 0.)], &[], read)?;
        assert_eq!(reads.replace(0), 1);
        // A clip that cannot be read is asked for again.
        let missing = |_| anyhow::bail!("missing clip");
        assert!(playing
            .sample_pose(&skeleton, &[at(3, 0.)], &[], missing)
            .is_err());
        playing.sample_pose(&skeleton, &[at(3, 0.)], &[], read)?;
        assert_eq!(reads.get(), 1);
        Ok(())
    }

    #[test]
    fn clips_are_shared_by_the_players_of_a_rig_and_the_store_stays_small() -> Result<()> {
        let (skeleton, bytes) = linear_clip()?;
        let key = |instance| Tgi {
            type_id: types::CLIP,
            group: 0,
            instance,
        };
        let load = || {
            Ok(Arc::new(Clip::from_resource(
                clip::parse(&bytes)?,
                &skeleton,
            )?))
        };
        let size = load()?.key_bytes();
        assert!(size > 0);
        let store = Mutex::default();
        let never = || -> Result<Arc<Clip>> { panic!("decoded again") };
        let limit = 2 * size;
        assert!(share(&store, (key(1), key(5)), limit, || anyhow::bail!(
            "unreadable"
        ))
        .is_err());
        let first = share(&store, (key(1), key(5)), limit, load)?;
        let again = share(&store, (key(1), key(5)), limit, never)?;
        assert!(Arc::ptr_eq(&first, &again));
        // Another rig has other slots.
        let other = share(&store, (key(2), key(5)), limit, load)?;
        assert!(!Arc::ptr_eq(&first, &other));
        // The third does not fit beside the others.
        share(&store, (key(1), key(6)), limit, load)?;
        assert_eq!(store.lock().unwrap().size, size);
        assert!(!Arc::ptr_eq(
            &first,
            &share(&store, (key(1), key(5)), limit, load)?
        ));
        // One that never fits is not kept.
        share(&store, (key(1), key(7)), size - 1, load)?;
        assert_eq!(store.lock().unwrap().size, 0);
        Ok(())
    }

    #[cfg(native_stubs)]
    #[test]
    fn some_joints_pose_as_in_the_whole_and_the_others_rest() -> Result<()> {
        let (skeleton, bytes) = linear_clip()?;
        let adjustments = [(
            BoneDelta {
                hash: 3,
                translation: [0., 0.25, 0.],
                rotation: [0.; 4],
                scale: [0.; 3],
            },
            0.5,
        )];
        let samples = [SimSampleV1 {
            clip_instance: 1,
            seconds: 0.25,
            weight: 0.5,
            ..Default::default()
        }];
        let read = |_| Ok(Cow::Borrowed(bytes.as_slice()));
        let whole = sample_pose(&skeleton, &samples, &adjustments, read)?;
        let mut playing = Playing::default();
        let mut some = |joints: &[bool]| {
            playing.sample_joints(&skeleton, &samples, &adjustments, joints, read)
        };
        assert_eq!(some(&[true; 3])?, whole.local());
        let rest = some(&[true, true, false])?;
        assert_eq!(rest[..2], whole.local()[..2]);
        assert_ne!(rest[2], whole.local()[2]);
        Ok(())
    }

    #[test]
    fn model_and_skinning_matrices_share_clip_time_and_bone_delta() -> Result<()> {
        let (skeleton, bytes) = linear_clip()?;
        let adjustments = [(
            BoneDelta {
                hash: 3,
                translation: [0., 0.25, 0.],
                rotation: [0.; 4],
                scale: [0.; 3],
            },
            0.5,
        )];
        let slot = skeleton.slot(3).unwrap();
        for (seconds, y) in [(0.25, 2.125), (0.75, 4.125)] {
            let samples = [SimSampleV1 {
                clip_group: 2,
                clip_instance: 0x1_0000_0001,
                seconds,
                weight: 1.,
                ..Default::default()
            }];
            let pose = sample_pose(&skeleton, &samples, &adjustments, |key| {
                assert_eq!(
                    (key.type_id, key.group, key.instance),
                    (types::CLIP, 2, 0x1_0000_0001)
                );
                Ok(Cow::Borrowed(bytes.as_slice()))
            })?;
            assert_eq!(pose.world()[slot].w_axis.y, y);
            assert_eq!(pose.skinning()[slot].w_axis.y, y - 1.5);
        }
        Ok(())
    }

    #[test]
    fn final_local_rotation_preserves_a_reflected_bond_and_updates_children() -> Result<()> {
        let (skeleton, _) = linear_clip()?;
        let delta = BoneDelta {
            hash: 2,
            translation: [0., 0.25, 0.],
            rotation: [0., 0., 1., -1.],
            scale: [-2., 0., 0.],
        };
        let pose = sample_pose(&skeleton, &[], &[(delta, 1.)], |_| unreachable!())?;
        let before = apply_rotations(&skeleton, pose.clone(), &[])?;
        assert_eq!(before.local(), pose.local());
        assert_eq!(before.skinning(), pose.skinning());
        let change = JointRotationV1 {
            index: 1,
            rotation: [0., 1., 0., 0.],
        };
        let after = apply_rotations(&skeleton, pose, &[change])?;
        assert_eq!(after.local()[1].rotation.to_array(), change.rotation);
        assert_eq!(after.local()[1].scale.x, -1.);
        assert_eq!(after.local()[1].translation.y, 1.25);
        assert_eq!(before.world()[2].w_axis.y, 0.75);
        assert_eq!(after.world()[2].w_axis.y, 1.75);
        assert_ne!(before.skinning()[2], after.skinning()[2]);
        Ok(())
    }

    #[test]
    fn joint_position_replaces_bond_and_keeps_the_held_child_sample() -> Result<()> {
        let (skeleton, bytes) = linear_clip()?;
        let samples = [SimSampleV1 {
            seconds: 0.25,
            weight: 1.,
            ..Default::default()
        }];
        let delta = BoneDelta {
            hash: 2,
            translation: [0., 0.25, 0.],
            rotation: [0.; 4],
            scale: [-2., 0., 0.],
        };
        let pose = sample_pose(&skeleton, &samples, &[(delta, 1.)], |_| {
            Ok(Cow::Borrowed(bytes.as_slice()))
        })?;
        assert_eq!(pose.world()[2].w_axis.y, 2.25);
        let position = JointTranslationV1 {
            index: 1,
            translation: [3., 4., 5.],
        };
        let moved = apply_joint_overrides(&skeleton, pose.clone(), &[], &[position])?;
        assert_eq!(
            moved.local()[1].translation.to_array(),
            position.translation
        );
        assert_eq!(moved.local()[1].scale.x, -1.);
        assert_eq!(moved.local()[2], pose.local()[2]);
        assert_eq!(moved.world()[2].w_axis.y, 5.);
        assert_eq!(moved.skinning()[2].w_axis.y, 3.5);
        let rotation = JointRotationV1 {
            index: position.index,
            rotation: [0., 0., 1., 0.],
        };
        let both = apply_joint_overrides(&skeleton, pose, &[rotation], &[position])?;
        assert_eq!(both.local()[1].translation.to_array(), position.translation);
        assert_eq!(both.local()[1].rotation.to_array(), rotation.rotation);
        assert_eq!(both.world()[2].w_axis.y, 3.);
        Ok(())
    }

    #[test]
    fn invalid_joint_positions_reject_the_whole_pose() -> Result<()> {
        let (skeleton, _) = linear_clip()?;
        let pose = skeleton.rest_pose()?;
        let valid = JointTranslationV1 {
            index: 0,
            translation: [1., 2., 3.],
        };
        let apply = |items: &[JointTranslationV1]| {
            apply_joint_overrides(&skeleton, pose.clone(), &[], items)
        };
        assert!(apply(&[valid; 2]).is_err());
        assert!(apply(&[valid; 4]).is_err());
        for index in [3, u32::MAX] {
            assert!(apply(&[valid, JointTranslationV1 { index, ..valid }]).is_err());
        }
        for value in [f32::INFINITY, f32::NEG_INFINITY, f32::NAN] {
            let bad = JointTranslationV1 {
                index: 2,
                translation: [0., value, 0.],
            };
            assert!(apply(&[valid, bad]).is_err());
        }
        Ok(())
    }

    #[test]
    fn rotations_reject_wrong_rigs_slots_duplicates_and_invalid_quaternions() -> Result<()> {
        let (skeleton, _) = linear_clip()?;
        let pose = skeleton.rest_pose()?;
        let other = Skeleton::from_json(br#"{"version":1,"joints":[{"id":3,"name":"root"}]}"#)?;
        let change = JointRotationV1 {
            index: 0,
            rotation: [0., 0., 0., 1.],
        };
        assert!(apply_rotations(&other, pose.clone(), &[change]).is_err());
        assert!(apply_rotations(&skeleton, pose.clone(), &[change; 2]).is_err());
        assert!(apply_rotations(&skeleton, pose.clone(), &[change; 4]).is_err());
        for index in [3, u32::MAX] {
            let bad = JointRotationV1 { index, ..change };
            assert!(apply_rotations(&skeleton, pose.clone(), &[bad]).is_err());
        }
        for w in [0., 2., f32::INFINITY, f32::NAN] {
            let mut bad = change;
            bad.rotation[3] = w;
            assert!(apply_rotations(&skeleton, pose.clone(), &[bad]).is_err());
        }
        Ok(())
    }

    #[test]
    fn crossfade_then_partial_mask_retains_lower_layer() -> Result<()> {
        let mut local = [Transform::default(); 3];
        let pose = |x, angle: f32| {
            let mut joint = Transform::default();
            joint.translation.x = x;
            (joint.rotation.y, joint.rotation.w) = (angle * 0.5).sin_cos();
            [joint; 3]
        };
        let mut transition = Layer::new(&local);
        transition.add(&pose(1., 0.), 0.75, None)?;
        transition.add(&pose(5., 1.), 0.25, None)?;
        transition.apply(&mut local);
        assert!((local[0].translation.x - 2.).abs() < 1e-6);
        assert!(local[0]
            .rotation
            .abs_diff_eq(pose(0., 0.25)[0].rotation, 1e-6));
        let mut layer = Layer::new(&local);
        assert!(layer.add(&pose(7., 0.), f32::NAN, None).is_err());
        layer.add(&pose(10., 0.), 1., Some(&[0., 0.25, 1.]))?;
        layer.apply(&mut local);
        assert_eq!(local.map(|joint| joint.translation.x), [2., 4., 10.]);
        Ok(())
    }
}
