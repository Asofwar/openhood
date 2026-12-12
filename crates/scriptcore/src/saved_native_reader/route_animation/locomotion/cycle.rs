use super::{clip_key, locomotion, Motion, OnceLock, Tgi, Unsupported};

enum Source {
    Direct(Option<Tgi>),
    Controller(locomotion::Controller),
}

/// Many variants can share a controller. Only the first query evaluates its clips.
pub(super) struct Cycle {
    source: Source,
    speed: OnceLock<Result<f32, Unsupported>>,
}

impl Cycle {
    pub(super) fn controller(controller: locomotion::Controller) -> Self {
        Self {
            source: Source::Controller(controller),
            speed: OnceLock::new(),
        }
    }

    pub(super) fn direct(key: Option<Tgi>) -> Self {
        Self {
            source: Source::Direct(key),
            speed: OnceLock::new(),
        }
    }

    pub(super) fn speed(
        &self,
        measure: impl Fn(Tgi, bool) -> Result<Motion, Unsupported>,
    ) -> Result<f32, Unsupported> {
        *self.speed.get_or_init(|| match &self.source {
            Source::Direct(Some(key)) => Ok(measure(*key, false)?.speed),
            Source::Direct(None) => Err(Unsupported),
            Source::Controller(controller) => speed(controller, measure),
        })
    }
}

#[derive(Clone, Copy)]
struct Sample {
    motion: Motion,
    blend_up: bool,
}

fn speed(
    controller: &locomotion::Controller,
    measure: impl Fn(Tgi, bool) -> Result<Motion, Unsupported>,
) -> Result<f32, Unsupported> {
    let by_turn = match controller.classifiers.as_str() {
        "d" => false,
        "td" => true,
        _ => return Err(Unsupported),
    };
    let mut samples = Vec::with_capacity(controller.clips.len());
    for clip in &controller.clips {
        let key = clip_key(&clip.name, clip.products)?;
        let mut motion = measure(key, clip.mirror)?;
        motion.angle = match clip.turn_side {
            Some(locomotion::Side::Left) => -motion.angle.abs(),
            Some(locomotion::Side::Right) => motion.angle.abs(),
            None => motion.angle,
        };
        samples.push(Sample {
            motion,
            blend_up: clip.allow_blend_up,
        });
    }
    if by_turn {
        let selected = select(&samples, 0., |s| s.motion.angle, |_| true)?;
        samples.retain(|sample| sample.motion.angle.to_bits() == selected.motion.angle.to_bits());
    }
    // This initial speed query uses a fixed forward distance, not the pivot.
    Ok(
        select(&samples, 2000., |s| s.motion.distance, |s| s.blend_up)?
            .motion
            .speed,
    )
}

/// Lower and upper buckets use signed-zero ordering. Equal keys replace the
/// previous descriptor. A true two-clip blend needs the composed root motion.
fn select(
    samples: &[Sample],
    query: f32,
    key: impl Fn(Sample) -> f32,
    blend_up: impl Fn(Sample) -> bool,
) -> Result<Sample, Unsupported> {
    let mut lower = None;
    let mut upper = None;
    for &sample in samples {
        let value = key(sample);
        if !value.is_finite() {
            return Err(Unsupported);
        }
        if value.total_cmp(&query).is_le() {
            if lower.map_or(true, |old| value.total_cmp(&key(old)).is_ge()) {
                lower = Some(sample);
            }
        } else if upper.map_or(true, |old| value.total_cmp(&key(old)).is_le()) {
            upper = Some(sample);
        }
    }
    let (low, high) = match (lower, upper) {
        (None, None) => return Err(Unsupported),
        (None, Some(sample)) | (Some(sample), None) => return Ok(sample),
        (Some(low), Some(high)) => (low, high),
    };
    let from = key(low);
    let to = key(high);
    if !blend_up(if from < 0. { high } else { low }) || from == query || to <= from {
        return Ok(low);
    }
    let fraction = (query - from) / (to - from);
    if fraction < 1e-5 {
        Ok(low)
    } else if (1. - fraction).abs() < 1e-5 {
        Ok(high)
    } else {
        Err(Unsupported)
    }
}
