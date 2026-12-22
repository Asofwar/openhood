use super::{clip_key, clip_speed::GaitClip, locomotion, Motion, OnceLock, Tgi, Unsupported};
use locomotion::Side;
use std::sync::Arc;

mod track;
pub(super) use track::Track;

enum Source {
    Direct(Option<Tgi>),
    Controller(locomotion::Controller),
}

/// Many variants can share a controller. Only the first query evaluates its clips.
pub(super) struct Cycle {
    source: Source,
    samples: OnceLock<Result<Vec<Sample>, Unsupported>>,
    initial: OnceLock<Result<Option<Motion>, Unsupported>>,
}

impl Cycle {
    pub(super) fn controller(controller: locomotion::Controller) -> Self {
        Self {
            source: Source::Controller(controller),
            samples: OnceLock::new(),
            initial: OnceLock::new(),
        }
    }

    pub(super) fn direct(key: Option<Tgi>) -> Self {
        Self {
            source: Source::Direct(key),
            samples: OnceLock::new(),
            initial: OnceLock::new(),
        }
    }

    /// Every clip of the cycle that has a name.
    #[cfg(test)]
    pub(super) fn keys(&self) -> Vec<Tgi> {
        match &self.source {
            Source::Direct(key) => key.iter().copied().collect(),
            Source::Controller(controller) => controller
                .clips
                .iter()
                .filter_map(|clip| clip_key(&clip.name, clip.products).ok())
                .collect(),
        }
    }

    pub(super) fn speed(
        &self,
        measure: impl Fn(Tgi, bool) -> Result<Motion, Unsupported>,
    ) -> Result<f32, Unsupported> {
        Ok(self.query(measure)?.ok_or(Unsupported)?.speed)
    }

    pub(super) fn empty(&self) -> bool {
        matches!(&self.source, Source::Controller(controller) if controller.clips.is_empty())
    }

    /// Distance-first controllers expose their pivot directly. This query
    /// does not sample an animation and does not supply a new speed.
    pub(super) fn phase(
        &self,
        measure: impl Fn(Tgi, bool) -> Result<Motion, Unsupported>,
    ) -> Result<(f32, Option<f32>), Unsupported> {
        if let Source::Controller(controller) = &self.source {
            if matches!(controller.classifiers.as_str(), "d" | "dt" | "dmt") {
                let pivot = controller
                    .clips
                    .iter()
                    .rposition(|clip| clip.pivot)
                    .unwrap_or(0);
                let samples = self.samples(measure)?;
                return Ok((samples.get(pivot).map_or(0., |s| s.motion.distance), None));
            }
        }
        Ok(self.query(measure)?.map_or((f32::MAX, None), |motion| {
            (motion.length, Some(motion.speed))
        }))
    }

    fn samples(
        &self,
        measure: impl Fn(Tgi, bool) -> Result<Motion, Unsupported>,
    ) -> Result<&[Sample], Unsupported> {
        self.samples
            .get_or_init(|| match &self.source {
                Source::Direct(Some(key)) => Ok(vec![Sample {
                    key: *key,
                    mirror: false,
                    data: OnceLock::new(),
                    motion: measure(*key, false)?,
                    blend_up: true,
                }]),
                Source::Direct(None) => Ok(Vec::new()),
                Source::Controller(controller) => controller
                    .clips
                    .iter()
                    .map(|clip| {
                        let key = clip_key(&clip.name, clip.products)?;
                        let mut motion = measure(key, clip.mirror)?;
                        motion.angle = signed(motion.angle, clip.turn_side);
                        motion.heading = signed(
                            motion.heading,
                            clip.move_side.or_else(|| side_from_name(&clip.name)),
                        );
                        Ok(Sample {
                            key,
                            mirror: clip.mirror,
                            data: OnceLock::new(),
                            motion,
                            blend_up: clip.allow_blend_up,
                        })
                    })
                    .collect(),
            })
            .as_deref()
            .map_err(|_| Unsupported)
    }

    fn query(
        &self,
        measure: impl Fn(Tgi, bool) -> Result<Motion, Unsupported>,
    ) -> Result<Option<Motion>, Unsupported> {
        *self
            .initial
            .get_or_init(|| self.select(measure, 2000., 0., 0.))
    }

    pub(super) fn select(
        &self,
        measure: impl Fn(Tgi, bool) -> Result<Motion, Unsupported>,
        distance: f32,
        heading: f32,
        angle: f32,
    ) -> Result<Option<Motion>, Unsupported> {
        self.choice(measure, [distance, heading, angle])?
            .map(|choice| choice.motion())
            .transpose()
    }

    fn choice(
        &self,
        measure: impl Fn(Tgi, bool) -> Result<Motion, Unsupported>,
        [distance, heading, angle]: [f32; 3],
    ) -> Result<Option<Choice<'_>>, Unsupported> {
        let samples = self.samples(measure)?;
        let Some(first) = samples.first() else {
            return Ok(None);
        };
        let Source::Controller(controller) = &self.source else {
            return Ok(Some(Choice::Clip(first)));
        };
        if !matches!(
            controller.classifiers.as_str(),
            "d" | "m" | "t" | "dt" | "td" | "dmt" | "md" | "mt"
        ) {
            return Err(Unsupported);
        }
        let query = Query {
            distance,
            heading,
            angle,
        };
        let samples = samples.iter().collect::<Vec<_>>();
        query
            .choose(&samples, controller.classifiers.as_bytes())
            .map(Some)
    }
}

fn signed(value: f32, side: Option<Side>) -> f32 {
    match side {
        Some(Side::Left) => -value.abs(),
        Some(Side::Right) => value.abs(),
        None => value,
    }
}

fn side_from_name(name: &str) -> Option<Side> {
    if name.ends_with(['r', 'R']) || name.contains("_R_x") || name.contains("_r_x") {
        Some(Side::Right)
    } else if name.ends_with(['l', 'L']) || name.contains("_L_x") || name.contains("_l_x") {
        Some(Side::Left)
    } else {
        None
    }
}

struct Sample {
    key: Tgi,
    mirror: bool,
    data: OnceLock<Result<Arc<GaitClip>, Unsupported>>,
    motion: Motion,
    blend_up: bool,
}

struct Query {
    distance: f32,
    heading: f32,
    angle: f32,
}

enum Choice<'a> {
    Clip(&'a Sample),
    Blend(Box<[Choice<'a>; 2]>, f32),
}

impl Choice<'_> {
    fn motion(&self) -> Result<Motion, Unsupported> {
        match self {
            Self::Clip(sample) => Ok(sample.motion),
            Self::Blend(pair, weight) => {
                let lower = pair[0].motion()?.delta.ok_or(Unsupported)?;
                let upper = pair[1].motion()?.delta.ok_or(Unsupported)?;
                lower.blend(upper, *weight)?.measure()
            }
        }
    }
}

impl Query {
    /// Classifier order determines the nesting of both selection and mixing.
    /// Equal keys share a subtree and the last leaf replaces earlier clips.
    fn choose<'a>(&self, samples: &[&'a Sample], axes: &[u8]) -> Result<Choice<'a>, Unsupported> {
        let Some((&axis, rest)) = axes.split_first() else {
            return Ok(Choice::Clip(samples.last().ok_or(Unsupported)?));
        };
        let value = match axis {
            b'd' => self.distance,
            b'm' => self.heading,
            b't' => self.angle,
            _ => return Err(Unsupported),
        };
        let key = |s: &Sample| match axis {
            b'd' => s.motion.distance,
            b'm' => s.motion.heading,
            _ => s.motion.angle,
        };
        if !value.is_finite() {
            return Err(Unsupported);
        }
        let (mut lower, mut upper) = (None, None);
        for &sample in samples {
            let k = key(sample);
            if !k.is_finite() {
                return Err(Unsupported);
            }
            if k.total_cmp(&value).is_le() {
                if lower.map_or(true, |old| k.total_cmp(&key(old)).is_ge()) {
                    lower = Some(sample);
                }
            } else if upper.map_or(true, |old| k.total_cmp(&key(old)).is_le()) {
                upper = Some(sample);
            }
        }
        let child = |sample: &'a Sample| {
            if rest.is_empty() {
                return Ok(Choice::Clip(sample));
            }
            let bucket: Vec<_> = samples
                .iter()
                .copied()
                .filter(|s| key(s).to_bits() == key(sample).to_bits())
                .collect();
            self.choose(&bucket, rest)
        };
        let (low, high) = match (lower, upper) {
            (Some(low), Some(high)) => (low, high),
            (None, Some(only)) | (Some(only), None) => return child(only),
            (None, None) => return Err(Unsupported),
        };
        let from = key(low);
        let to = key(high);
        let permit = if from < 0. {
            high.blend_up
        } else {
            low.blend_up
        };
        if (rest.is_empty() && !permit) || from == value || to <= from {
            return child(low);
        }
        let weight = ((value - from) / (to - from)).clamp(0., 1.);
        if weight < 1e-5 {
            child(low)
        } else if (1. - weight).abs() < 1e-5 {
            child(high)
        } else {
            Ok(Choice::Blend(Box::new([child(low)?, child(high)?]), weight))
        }
    }
}
