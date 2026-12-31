//! Clips carry the object they play on. A clip that sits a Sim down or puts
//! him to bed moves his root there; the bones only move around that root.
//! See docs/scriptcore/Animation.md.

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock, PoisonError};

use oh_world::native_objects::NativeTransform;

use super::{Actor, AnimationTracks, SimSampleV1, Tgi};
use crate::saved_native_reader::{motion, Reader};

/// The setter of a place ignores a change of 1/65536 in each component.
const PERCEPTIBLE: f32 = 1. / 32768.;

/// One clip's way in this frame: priority, weight at that priority, step.
pub(super) type Step = (u32, f32, NativeTransform);

const STILL: NativeTransform = NativeTransform {
    position: [0.; 3],
    rotation: [0., 0., 0., 1.],
    parent: None,
};

fn dot(a: [f32; 4], b: [f32; 4]) -> f32 {
    a.iter().zip(b).map(|(a, b)| a * b).sum()
}

/// A weighted sum of steps. Rotations are added on the same half sphere.
#[derive(Clone, Copy, Default)]
struct Mix {
    position: [f32; 3],
    rotation: [f32; 4],
    weight: f32,
}

impl Mix {
    fn add(&mut self, weight: f32, step: NativeTransform) {
        let side = if dot(self.rotation, step.rotation) < 0. {
            -weight
        } else {
            weight
        };
        for (sum, value) in self.position.iter_mut().zip(step.position) {
            *sum += value * weight;
        }
        for (sum, value) in self.rotation.iter_mut().zip(step.rotation) {
            *sum += value * side;
        }
        self.weight += weight;
    }

    fn finish(self) -> Option<NativeTransform> {
        let length = dot(self.rotation, self.rotation).sqrt();
        (self.weight > 0. && length > 0.).then(|| NativeTransform {
            position: self.position.map(|v| v / self.weight),
            rotation: self.rotation.map(|v| v / length),
            parent: None,
        })
    }
}

/// The `part` of a step, 1 for all of it.
fn portion(part: f32, step: NativeTransform) -> Option<NativeTransform> {
    let mut mix = Mix::default();
    mix.add(part, step);
    mix.add(1. - part, STILL);
    mix.finish()
}

/// What the clips together do with their owner. A priority takes the share of
/// the root that the ones above leave, held poses included. The steps in
/// `leaving` are of clips on their way out, with the share of the root that
/// their own masks leave them. They come before those of `steps`.
fn mix(
    samples: &[SimSampleV1],
    leaving: &[Step],
    steps: &[Step],
    share: impl Fn(&SimSampleV1) -> f32,
) -> Option<NativeTransform> {
    let mut total = Mix::default();
    let mut free = 1.;
    for layer in samples.chunk_by(|a, b| a.priority == b.priority).rev() {
        let covered: f32 = layer.iter().map(|s| s.weight * share(s)).sum();
        let covered = covered.min(1.);
        let before = || leaving.iter().filter(|(p, ..)| *p == layer[0].priority);
        let whole = before().fold(covered, |most, &(_, share, _)| most.max(share));
        let mut own = Mix::default();
        let here = steps.iter().filter(|(p, ..)| *p == layer[0].priority);
        here.for_each(|&(_, weight, step)| own.add(weight, step));
        // A clip without root motion holds its owner in place.
        own.add((1. - own.weight).max(0.), STILL);
        if whole > 0. {
            let mut way = None;
            for &(_, share, step) in before() {
                way = both(way, portion(share / whole, step));
            }
            way = both(way, portion(covered / whole, own.finish()?));
            total.add(free * whole, way?);
            free *= 1. - whole;
        }
        if free <= 0. {
            break;
        }
    }
    total.finish()
}

/// How much of the root, the first bone, a mask leaves to its clip.
fn mask_share(mask: Tgi) -> f32 {
    static SHARES: OnceLock<Mutex<HashMap<Tgi, f32>>> = OnceLock::new();
    let shares = SHARES.get_or_init(Mutex::default);
    let mut shares = shares.lock().unwrap_or_else(PoisonError::into_inner);
    *shares.entry(mask).or_insert_with(|| {
        let bytes = crate::object_factory::saved_or_catalog(mask).ok().flatten();
        let weights = bytes.and_then(|bytes| oh_formats::clip::parse_track_mask(&bytes).ok());
        if weights.is_none() && crate::saved_native_reader::sacs::query_trace() {
            eprintln!(
                "ROOT_MOTION_MASK_UNREAD mask={:08X}:{:016X}",
                mask.group, mask.instance
            );
        }
        // Bones past the end of a mask take the clip in full.
        weights.map_or(1., |weights| weights.first().copied().unwrap_or(1.))
    })
}

/// How much of the root the mask of a sample leaves to its clip.
pub(super) fn share(sample: &SimSampleV1) -> f32 {
    sample.mask.key().map_or(1., mask_share)
}

/// One way after the other.
fn both(first: Option<NativeTransform>, then: Option<NativeTransform>) -> Option<NativeTransform> {
    match (first, then) {
        (Some(first), Some(then)) => Some(first.compose_child(then)),
        (first, then) => first.or(then),
    }
}

impl Actor {
    /// Where the clip takes its owner during its next `delta` seconds.
    pub(super) fn travel(&self, delta: f32, end: f32, mirrored: bool) -> Option<NativeTransform> {
        let root = self.root.as_ref()?;
        // A procedural clip has its own way instead of the recorded one.
        if self.procedural.is_some() || end <= 0. {
            return None;
        }
        let (mut from, mut left) = (self.seconds, delta);
        // None for a clip without end.
        let mut rounds =
            (self.rounds.asked != 0).then(|| self.rounds.asked.saturating_sub(self.rounds.played));
        let mut way = STILL;
        while left > 0. {
            let to = (from + left).min(end);
            way = way.compose_child(root.between(from, to, mirrored)?);
            left -= to - from;
            if to < end || rounds.is_some_and(|rounds| rounds <= 1) {
                break;
            }
            rounds = rounds.map(|rounds| rounds - 1);
            from = 0.;
        }
        Some(way)
    }
}

impl AnimationTracks {
    pub(super) fn carry(&mut self, leaving: &[Step], steps: &[Step]) {
        if leaving.is_empty() && steps.is_empty() {
            return;
        }
        // A clip carries its owner in full from its start, also while the one
        // before it still shows.
        let mut settled = Vec::new();
        let samples = if self.fades() {
            settled.extend_from_slice(&self.samples);
            self.settle(&mut settled);
            &settled[..]
        } else {
            &self.samples[..]
        };
        if let Some(step) = mix(samples, leaving, steps, share) {
            let before = self.playback.carried.unwrap_or(STILL);
            self.playback.carried = Some(before.compose_child(step));
        }
    }
}

impl super::Playback {
    /// Hands out the way once it is long enough for the setter of a place.
    pub(super) fn take_way(&mut self) -> Option<NativeTransform> {
        let way = self.carried?;
        let [x, y, z, _] = way.rotation;
        let mut change = way.position.into_iter().chain([x, y, z]);
        if change.any(|v| v.abs() > PERCEPTIBLE) {
            self.carried.take()
        } else {
            None
        }
    }
}

pub(super) fn carry(reader: &mut Reader, owner: u64, step: NativeTransform) {
    if motion::carry(reader, owner, step).is_none()
        && crate::saved_native_reader::sacs::query_trace()
    {
        eprintln!("ROOT_MOTION_FAIL object={owner:016X} step={step:?}");
    }
}

#[cfg(test)]
pub(super) mod tests;
