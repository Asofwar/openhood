use std::collections::{BTreeMap, BTreeSet};

use anyhow::{ensure, Context, Result};
use glam::{Quat, Vec3};
use oh_formats::{clip as resource, rig::IkChain};
use serde::Deserialize;

use super::{skeleton::unit_rotation, Pose, Skeleton, Transform};

/// Determines how sample time outside the clip interval is interpreted.
#[derive(Clone, Copy, Debug)]
pub enum Playback {
    Clamp,
    Loop,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Key<T> {
    time: f32,
    /// When the way from the key before starts: until then that key holds.
    /// Authored clips leave it out and use the whole gap.
    #[serde(skip)]
    start: f32,
    value: T,
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct Track {
    joint: u32,
    #[serde(default)]
    translation: Vec<Key<Vec3>>,
    #[serde(default)]
    rotation: Vec<Key<Quat>>,
    #[serde(default)]
    scale: Vec<Key<Vec3>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ClipFile {
    version: u32,
    duration: f32,
    #[serde(default)]
    tracks: Vec<Track>,
}

/// Validated keyed local transforms, with absent channels inherited from rest.
pub struct Clip {
    duration: f32,
    tracks: Vec<Track>,
    /// Skeleton slot of each track.
    slots: Vec<usize>,
    /// Skeleton slots whose translation the resource declares without keys.
    unkeyed: Vec<usize>,
}

impl Clip {
    /// Reads version 1 animation JSON and validates joint IDs and keyframes.
    pub fn from_json(bytes: &[u8], skeleton: &Skeleton) -> Result<Self> {
        let mut file: ClipFile = serde_json::from_slice(bytes).context("invalid clip JSON")?;
        ensure!(
            file.version == 1,
            "unsupported clip version {}",
            file.version
        );
        for key in file.tracks.iter_mut().flat_map(|track| &mut track.rotation) {
            key.value = unit_rotation(key.value)?;
        }
        Self::from_tracks(file.duration, file.tracks, skeleton)
    }

    /// Adapts a decoded CLIP to the joints that belong to this skeleton.
    /// Scalar targets and rules without keys are omitted from the pose.
    /// A clip that shares no joint with the skeleton moves nothing.
    pub fn from_resource(decoded: resource::Clip<'_>, skeleton: &Skeleton) -> Result<Self> {
        use resource::Values;

        let mut tracks = BTreeMap::<u32, Track>::new();
        let mut unkeyed = Vec::new();
        let step = decoded.seconds_per_frame;
        let mut duration = f32::from(decoded.frame_count.saturating_sub(1).max(1)) * step;
        for channel in decoded.channels {
            let joint = channel.joint;
            let Some(index) = skeleton.slot(joint) else {
                continue;
            };
            let track = || Track {
                joint,
                ..Track::default()
            };
            let last_time = match channel.values {
                Values::Unkeyed(resource::ZERO_TRANSLATION) => {
                    unkeyed.push(index);
                    None
                }
                Values::Translation(keys) if !keys.is_empty() => {
                    let slot = &mut tracks.entry(joint).or_insert_with(track).translation;
                    ensure!(
                        slot.is_empty(),
                        "duplicate translation for joint {joint:08X}"
                    );
                    *slot = time_keys(keys, step, Vec3::from_array);
                    slot.last().map(|key| key.time)
                }
                Values::Rotation(keys) if !keys.is_empty() => {
                    let slot = &mut tracks.entry(joint).or_insert_with(track).rotation;
                    ensure!(slot.is_empty(), "duplicate rotation for joint {joint:08X}");
                    *slot = time_keys(keys, step, |value| {
                        unit_rotation(Quat::from_array(value)).unwrap_or(NO_DIRECTION)
                    });
                    slot.last().map(|key| key.time)
                }
                _ => None,
            };
            if let Some(time) = last_time {
                duration = duration.max(time);
            }
        }
        let clip = Self::from_tracks(duration, tracks.into_values().collect(), skeleton)?;
        Ok(Self { unkeyed, ..clip })
    }

    fn from_tracks(duration: f32, tracks: Vec<Track>, skeleton: &Skeleton) -> Result<Self> {
        ensure!(
            duration.is_finite() && duration > 0.,
            "duration must be positive and finite"
        );
        let mut seen = BTreeSet::new();
        let mut slots = Vec::with_capacity(tracks.len());
        for track in &tracks {
            let slot = skeleton.slot(track.joint);
            slots.push(slot.with_context(|| format!("unknown joint {}", track.joint))?);
            ensure!(
                seen.insert(track.joint),
                "duplicate track for joint {}",
                track.joint
            );
            key_times(&track.translation, duration)?;
            key_times(&track.rotation, duration)?;
            key_times(&track.scale, duration)?;
            ensure!(
                track.translation.iter().all(|key| key.value.is_finite()),
                "non-finite translation key"
            );
            ensure!(
                track
                    .scale
                    .iter()
                    .all(|key| key.value.is_finite() && key.value.min_element() > 0.),
                "invalid scale key"
            );
        }
        Ok(Self {
            duration,
            tracks,
            slots,
            unkeyed: Vec::new(),
        })
    }

    /// About how much memory the keys take.
    pub fn key_bytes(&self) -> usize {
        let of = |track: &Track| {
            std::mem::size_of_val(&track.translation[..])
                + std::mem::size_of_val(&track.rotation[..])
                + std::mem::size_of_val(&track.scale[..])
        };
        self.tracks.iter().map(of).sum()
    }

    /// Returns the clip duration in seconds.
    pub fn duration(&self) -> f32 {
        self.duration
    }

    /// Samples linear translation and scale and shortest-arc quaternion rotation.
    /// A resource key holds until the last frame before the next one.
    pub fn sample(&self, skeleton: &Skeleton, time: f32, playback: Playback) -> Result<Pose> {
        let mut local: Vec<_> = skeleton.joints().iter().map(|joint| joint.rest).collect();
        self.sample_onto(skeleton, time, playback, &mut local)?;
        skeleton.evaluate_owned(local)
    }

    /// Clears the weights of IK targets that the resource declares without keys:
    /// with the rest pose a target the clip has switched off would still pull.
    /// What the declaration means for other bones is not known.
    pub fn clear_unkeyed_weights(&self, chains: &[IkChain], local: &mut [Transform]) {
        for &index in &self.unkeyed {
            if chains.iter().any(|chain| chain.info.contains(&Some(index))) {
                local[index].translation = Vec3::ZERO;
            }
        }
    }

    /// Replaces only keyed channels, retaining the lower layer's unkeyed transforms.
    pub fn sample_onto(
        &self,
        skeleton: &Skeleton,
        time: f32,
        playback: Playback,
        local: &mut [Transform],
    ) -> Result<()> {
        self.sample_joints(skeleton, time, playback, None, local)
    }

    /// [`Self::sample_onto`] for a part of the `joints`, by their slots.
    pub fn sample_joints(
        &self,
        skeleton: &Skeleton,
        time: f32,
        playback: Playback,
        joints: Option<&[bool]>,
        local: &mut [Transform],
    ) -> Result<()> {
        ensure!(
            local.len() == skeleton.joints().len()
                && joints.map_or(true, |joints| joints.len() == local.len()),
            "wrong animation layer size"
        );
        ensure!(time.is_finite(), "non-finite sample time");
        let time = match playback {
            Playback::Clamp => time.clamp(0., self.duration),
            Playback::Loop => {
                let wrapped = time.rem_euclid(self.duration);
                if wrapped >= self.duration {
                    0.
                } else {
                    wrapped
                }
            }
        };
        for (track, &slot) in self.tracks.iter().zip(&self.slots) {
            let own = skeleton.joints().get(slot);
            let slot = own
                .filter(|joint| joint.id == track.joint)
                .map(|_| slot)
                .or_else(|| skeleton.slot(track.joint))
                .with_context(|| format!("unknown joint {}", track.joint))?;
            if joints.is_some_and(|joints| !joints[slot]) {
                continue;
            }
            let joint = &mut local[slot];
            joint.translation = sample(&track.translation, time, joint.translation, Vec3::lerp);
            joint.rotation = sample(&track.rotation, time, joint.rotation, turn);
            joint.scale = sample(&track.scale, time, joint.scale, Vec3::lerp);
            *joint = joint.checked()?;
        }
        Ok(())
    }
}

/// A rotation key of a resource that gives no direction. Two installed clips
/// have a frame of zeros in nearly every channel.
const NO_DIRECTION: Quat = Quat::from_xyzw(0., 0., 0., 0.);

/// The original blends two keys and then normalises, so a key without a
/// direction leaves the other one, and two of them leave no rotation.
fn turn(left: Quat, right: Quat, amount: f32) -> Quat {
    match (left == NO_DIRECTION, right == NO_DIRECTION) {
        (false, false) if amount > 0. => left.slerp(right, amount),
        (false, _) => left,
        (true, false) => right,
        (true, true) => Quat::IDENTITY,
    }
}

fn time_keys<T, U>(
    keys: Vec<resource::Key<T>>,
    frame_step: f32,
    convert: impl Fn(T) -> U,
) -> Vec<Key<U>> {
    keys.into_iter()
        .map(|key| {
            let time = f32::from(key.frame) * frame_step;
            // The rule of root motion: only the frame before a key leads to
            // it, and bit 7 suppresses that too.
            let start = if key.flags & 0x80 == 0 {
                f32::from(key.frame.saturating_sub(1)) * frame_step
            } else {
                time
            };
            Key {
                time,
                start,
                value: convert(key.value),
            }
        })
        .collect()
}

fn key_times<T>(keys: &[Key<T>], duration: f32) -> Result<()> {
    let mut last = f32::NEG_INFINITY;
    for key in keys {
        ensure!(
            (0. ..=duration).contains(&key.time) && key.time > last,
            "keys must have strictly increasing times within the clip"
        );
        last = key.time;
    }
    Ok(())
}

fn sample<T: Copy>(
    keys: &[Key<T>],
    time: f32,
    rest: T,
    interpolate: impl FnOnce(T, T, f32) -> T,
) -> T {
    if keys.is_empty() {
        return rest;
    }
    let next = keys.partition_point(|key| key.time <= time);
    let left = &keys[next.saturating_sub(1)];
    let right = keys
        .get(next)
        .filter(|key| key.start <= time)
        .unwrap_or(left);
    let start = right.start.max(left.time);
    let amount = if right.time > start {
        (time - start) / (right.time - start)
    } else {
        0.
    };
    interpolate(left.value, right.value, amount)
}
