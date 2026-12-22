//! A selected controller is immutable. Cursors belong to individual followers.

use super::{Choice, Cycle, GaitClip, Motion, Tgi, Unsupported};
use crate::{
    saved_native_reader::route_animation::clip_speed::{interval, Delta},
    saved_sacs::ClipAction,
    sim_frame::SimSampleV1,
};
use std::sync::Arc;

#[derive(Clone)]
pub(in super::super) struct Track {
    movement: Delta,
    source: Source,
}

#[derive(Clone)]
enum Source {
    Clip {
        key: Tgi,
        mirror: bool,
        data: Arc<GaitClip>,
    },
    Blend {
        pair: Box<[Track; 2]>,
        weight: f32,
    },
}

impl Cycle {
    pub(in super::super) fn track(
        &self,
        measure: impl Fn(Tgi, bool) -> Result<Motion, Unsupported>,
        load: impl Fn(Tgi, bool) -> Result<GaitClip, Unsupported>,
        axes: [f32; 3],
    ) -> Result<Option<Track>, Unsupported> {
        self.choice(measure, axes)?
            .map(|selection| selection.bind(&load))
            .transpose()
    }
}

impl Choice<'_> {
    fn bind(
        self,
        load: &impl Fn(Tgi, bool) -> Result<GaitClip, Unsupported>,
    ) -> Result<Track, Unsupported> {
        let (movement, source) = match self {
            Self::Clip(sample) => {
                let data = sample
                    .data
                    .get_or_init(|| load(sample.key, sample.mirror).map(Arc::new))
                    .as_ref()
                    .map_err(|_| Unsupported)?;
                let delta = sample.motion.delta.ok_or(Unsupported)?;
                (
                    delta,
                    Source::Clip {
                        key: sample.key,
                        mirror: sample.mirror,
                        data: Arc::clone(data),
                    },
                )
            }
            Self::Blend(children, weight) => {
                let [left, right] = *children;
                let pair = Box::new([left.bind(load)?, right.bind(load)?]);
                (
                    pair[0].movement.blend(pair[1].movement, weight)?,
                    Source::Blend { pair, weight },
                )
            }
        };
        Ok(Track { movement, source })
    }
}

impl Track {
    #[cfg(test)]
    pub(in super::super) fn movement(&self) -> Delta {
        self.movement
    }
    pub(in super::super) fn mirrors(&self, out: &mut Vec<bool>) {
        match &self.source {
            Source::Clip { mirror, .. } => out.push(*mirror),
            Source::Blend { pair, .. } => {
                pair[0].mirrors(out);
                pair[1].mirrors(out);
            }
        }
    }

    pub(in super::super) fn length(&self) -> f32 {
        let [x, y, z] = self.movement.position;
        ((z * z + y * y) + x * x).sqrt()
    }

    pub(in super::super) fn duration(&self) -> f32 {
        self.movement.seconds
    }

    /// Of two blended clips only the one from above sends its events.
    fn heard(&self) -> (&GaitClip, f32) {
        match &self.source {
            Source::Clip { data, .. } => (data, self.duration()),
            Source::Blend { pair, .. } => pair[1].heard(),
        }
    }

    /// The events that `clock` has reached since `sent` was last counted.
    pub(in super::super) fn events(
        &self,
        sent: &mut usize,
        clock: f32,
    ) -> impl Iterator<Item = ClipAction> + '_ {
        let (clip, end) = self.heard();
        let time = if clock >= self.duration() {
            // The end also sends what lies up to a second behind it.
            end + 1.
        } else {
            (f64::from(end) / f64::from(self.duration()) * f64::from(clock)) as f32
        };
        clip.events.reach(sent, time)
    }

    /// The events left to a clip that is cut.
    pub(in super::super) fn cut(&self, sent: usize) -> impl Iterator<Item = ClipAction> + '_ {
        self.heard().0.events.cut(sent)
    }

    pub(in super::super) fn frame(
        &self,
        from: f32,
        to: f32,
        samples: &mut Vec<SimSampleV1>,
    ) -> Result<Delta, Unsupported> {
        if !(0. ..=self.duration()).contains(&from) || !(from..=self.duration()).contains(&to) {
            return Err(Unsupported);
        }
        self.sample(from, to, 1., samples)
    }

    fn sample(
        &self,
        from: f32,
        to: f32,
        weight: f32,
        samples: &mut Vec<SimSampleV1>,
    ) -> Result<Delta, Unsupported> {
        match &self.source {
            Source::Clip { key, mirror, data } => {
                let movement = interval(&data.clip, *mirror, from, to)?;
                samples.push(SimSampleV1 {
                    priority:
                        crate::saved_native_reader::component_queries::playback::ROUTE_PRIORITY,
                    clip_group: key.group,
                    clip_instance: key.instance,
                    seconds: to,
                    weight,
                    mirror: u32::from(*mirror),
                    ..Default::default()
                });
                Ok(movement)
            }
            Source::Blend {
                pair,
                weight: upper,
            } => {
                let mut child = |track: &Track, share: f32| {
                    let factor = f64::from(track.duration()) / f64::from(self.duration());
                    let map = |time: f32| (factor * f64::from(time)) as f32;
                    track.sample(map(from), map(to), share * weight, samples)
                };
                let lower = child(&pair[0], 1. - upper)?;
                lower.blend(child(&pair[1], *upper)?, *upper)
            }
        }
    }
}
