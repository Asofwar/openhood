use std::collections::BTreeSet;

use anyhow::{ensure, Context, Result};
use glam::{Quat, Vec3};
use serde::Deserialize;

use super::{skeleton::unit_rotation, Pose, Skeleton};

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
    value: T,
}

#[derive(Deserialize)]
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
        ensure!(
            file.duration.is_finite() && file.duration > 0.,
            "duration must be positive and finite"
        );
        let mut seen = BTreeSet::new();
        for track in &mut file.tracks {
            ensure!(
                skeleton.slot(track.joint).is_some(),
                "unknown joint {}",
                track.joint
            );
            ensure!(
                seen.insert(track.joint),
                "duplicate track for joint {}",
                track.joint
            );
            key_times(&track.translation, file.duration)?;
            key_times(&track.rotation, file.duration)?;
            key_times(&track.scale, file.duration)?;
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
            for key in &mut track.rotation {
                key.value = unit_rotation(key.value)?;
            }
        }
        Ok(Self {
            duration: file.duration,
            tracks: file.tracks,
        })
    }

    /// Returns the clip duration in seconds.
    pub fn duration(&self) -> f32 {
        self.duration
    }

    /// Samples linear translation and scale and shortest-arc quaternion rotation.
    pub fn sample(&self, skeleton: &Skeleton, time: f32, playback: Playback) -> Result<Pose> {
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
        let mut local: Vec<_> = skeleton.joints().iter().map(|joint| joint.rest).collect();
        for track in &self.tracks {
            let slot = skeleton
                .slot(track.joint)
                .with_context(|| format!("unknown joint {}", track.joint))?;
            let joint = &mut local[slot];
            joint.translation = sample(&track.translation, time, joint.translation, Vec3::lerp);
            joint.rotation = sample(&track.rotation, time, joint.rotation, Quat::slerp);
            joint.scale = sample(&track.scale, time, joint.scale, Vec3::lerp);
            *joint = joint.checked()?;
        }
        skeleton.evaluate_owned(local)
    }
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
    let Some(left) = next.checked_sub(1).map(|index| &keys[index]) else {
        return keys[0].value;
    };
    if time == left.time {
        return left.value;
    }
    let Some(right) = keys.get(next) else {
        return left.value;
    };
    interpolate(
        left.value,
        right.value,
        (time - left.time) / (right.time - left.time),
    )
}
