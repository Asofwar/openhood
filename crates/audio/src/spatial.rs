//! Distance response, stereo pan and distance filters of positional voices,
//! as the TS3W mixer applies them. See `docs/scriptcore/Audio.md`.

use std::sync::Arc;

use crate::{PanParams, SAMPLE_RATE};

/// Distance response of a positional voice, from its resolved audio tuning.
#[derive(Clone, Debug, PartialEq)]
pub struct Spatial {
    /// Distance up to which the voice keeps its full level.
    pub min_distance: f32,
    /// Distance beyond which a new voice is not started.
    pub max_distance: f32,
    /// Strength of the inverse-distance response; zero keeps the level constant.
    pub rolloff: f32,
    /// Starts the voice even when the listener is beyond `max_distance`.
    pub out_of_range: bool,
    /// Low-pass cutoff in hertz by distance in metres.
    pub lowpass: Option<ResponseCurve>,
    /// High-pass cutoff in hertz by distance in metres.
    pub highpass: Option<ResponseCurve>,
    /// Priority weight by normalized distance between the limits.
    pub priority: Option<ResponseCurve>,
}

impl Spatial {
    /// A response without distance filters or a priority curve.
    pub fn new(min_distance: f32, max_distance: f32, rolloff: f32, out_of_range: bool) -> Self {
        Self {
            min_distance,
            max_distance,
            rolloff,
            out_of_range,
            lowpass: None,
            highpass: None,
            priority: None,
        }
    }

    /// TS3W 0x869A10: full level inside the near limit, then
    /// `1 / (rolloff * (distance / min - 1) + 1)` with no far clamp.
    pub fn attenuation(&self, distance: f32) -> f32 {
        if self.min_distance > distance || self.rolloff == 0. {
            return 1.;
        }
        1. / (self.rolloff * (distance / self.min_distance - 1.) + 1.)
    }

    /// TS3W 0x8B7C7C: voice creation fails past the far limit.
    pub fn culls(&self, distance: f32) -> bool {
        !self.out_of_range && distance > self.max_distance
    }

    /// TS3W 0x8B7B40: the voice's priority at creation. Full gain inside the
    /// near limit or without rolloff, none past the far limit, otherwise the
    /// gain weighted by the curve at the normalized distance (identity curve
    /// when the event has none).
    pub fn priority(&self, gain: f32, distance: f32) -> f32 {
        if distance < self.min_distance || self.rolloff == 0. {
            return gain;
        }
        if distance > self.max_distance {
            return 0.;
        }
        let t = (distance - self.min_distance) / (self.max_distance - self.min_distance);
        gain * self.priority.as_ref().map_or(t, |curve| curve.evaluate(t))
    }

    pub(crate) fn valid(&self) -> bool {
        self.min_distance.is_finite() && self.max_distance.is_finite() && self.rolloff.is_finite()
    }
}

/// Piecewise-linear response curve of the audio tuning data (TS3W 0x8AAAD0,
/// evaluated by 0x8AA6B0): constant before the first and after the last point.
#[derive(Clone, Debug, PartialEq)]
pub struct ResponseCurve(Arc<[[f32; 2]]>);

impl ResponseCurve {
    /// Interleaved `x, y` pairs; at least two points with ascending `x`.
    pub fn new(values: &[f32]) -> Option<Self> {
        if values.len() < 4 || values.len() % 2 != 0 || !values.iter().all(|v| v.is_finite()) {
            return None;
        }
        let points: Arc<[[f32; 2]]> = values.chunks_exact(2).map(|p| [p[0], p[1]]).collect();
        points
            .windows(2)
            .all(|w| w[0][0] <= w[1][0])
            .then_some(Self(points))
    }

    /// The `y` of the segment holding `x`. At a repeated `x` the later point wins.
    pub fn evaluate(&self, x: f32) -> f32 {
        let points = &self.0;
        let after = points.partition_point(|p| p[0] <= x);
        if after == 0 {
            return points[0][1];
        }
        if after == points.len() {
            return points[after - 1][1];
        }
        let [x0, y0] = points[after - 1];
        let [x1, y1] = points[after];
        y0 + (x - x0) * (y1 - y0) / (x1 - x0)
    }
}

/// Listener position and unit right and forward axes, in the voices'
/// coordinate system. The third axis is not used for panning.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Listener {
    pub(crate) position: [f32; 3],
    pub(crate) right: [f32; 3],
    pub(crate) forward: [f32; 3],
}

impl Listener {
    pub(crate) fn distance(&self, source: [f32; 3]) -> f32 {
        let d: [f32; 3] = std::array::from_fn(|i| source[i] - self.position[i]);
        d.iter().map(|x| x * x).sum::<f32>().sqrt()
    }

    /// The panner parameters of a voice at `source`. Only
    /// the right and forward axes count. The direction is the clockwise
    /// azimuth from straight ahead; the pan distance is the planar distance
    /// over the near limit, capped at 1; a multichannel source also gets
    /// its spread from the planar distance clamped between the limits.
    pub(crate) fn pan(&self, spatial: &Spatial, source: [f32; 3], channels: usize) -> PanParams {
        let d: [f32; 3] = std::array::from_fn(|i| source[i] - self.position[i]);
        let dot = |axis: [f32; 3]| d.iter().zip(axis).map(|(a, b)| a * b).sum::<f32>();
        let (lateral, ahead) = (dot(self.right), dot(self.forward));
        let planar = lateral.hypot(ahead);
        let mut angle = lateral.atan2(ahead);
        if angle < 0. {
            angle += std::f32::consts::TAU;
        }
        let distance = if spatial.min_distance > planar {
            planar / spatial.min_distance
        } else {
            1.
        };
        let (min, max) = (spatial.min_distance, spatial.max_distance);
        let size = if channels > 1 && min != max {
            1. - (planar.max(min).min(max) - min) / (max - min)
        } else {
            PanParams::default().size
        };
        PanParams {
            angle: angle.to_degrees(),
            distance,
            size,
            ..PanParams::default()
        }
    }
}

/// The voice's low-pass then high-pass stage (`LowPassIir2`, `HighPassIir2`).
#[derive(Clone, Debug, Default)]
pub(crate) struct DistanceFilters {
    lowpass: Biquad,
    highpass: Biquad,
    /// Low-pass cutoff set when the voice was made, kept while no distance
    /// curve drives the stage.
    base_lowpass: Option<f32>,
}

impl DistanceFilters {
    /// The voice's initial low-pass cutoff.
    pub(crate) fn set_base_lowpass(&mut self, cutoff: f32) {
        self.base_lowpass = Some(cutoff);
        self.lowpass.set(Some(cutoff), Pass::Low);
    }

    /// TS3W 0x8AD188: cutoffs from the curves at the listener distance.
    pub(crate) fn update(&mut self, spatial: &Spatial, distance: f32) {
        let cutoff = |curve: &Option<ResponseCurve>| curve.as_ref().map(|c| c.evaluate(distance));
        self.lowpass
            .set(cutoff(&spatial.lowpass).or(self.base_lowpass), Pass::Low);
        self.highpass.set(cutoff(&spatial.highpass), Pass::High);
    }

    pub(crate) fn process(&mut self, sample: f32) -> f32 {
        self.highpass.process(self.lowpass.process(sample))
    }
}

#[derive(Clone, Copy)]
enum Pass {
    Low,
    High,
}

/// Second-order section with unit Q (TS3W 0xEF0CB0 and 0xEF0710), direct
/// form I. `None` coefficients bypass the stage with cleared history.
#[derive(Clone, Debug, Default)]
struct Biquad {
    coefficients: Option<[f32; 5]>,
    history: [f32; 4],
}

impl Biquad {
    fn set(&mut self, cutoff: Option<f32>, pass: Pass) {
        // 0xEF9270 and 0xEF8D70: the stage is bypassed past the Nyquist
        // edge (low pass) or at zero (high pass); the other edge is clamped.
        const EDGE: f32 = 0.001 * std::f32::consts::PI;
        const NYQUIST: f32 = 0.999 * std::f32::consts::PI;
        let omega = cutoff.map(|hz| hz * std::f32::consts::TAU / SAMPLE_RATE as f32);
        let omega = match (pass, omega) {
            (Pass::Low, Some(w)) if w < NYQUIST => Some(w.max(EDGE)),
            (Pass::High, Some(w)) if w > EDGE => Some(w.min(NYQUIST)),
            _ => None,
        };
        let Some(omega) = omega else {
            self.coefficients = None;
            self.history = [0.; 4];
            return;
        };
        let (cos, alpha) = (omega.cos(), omega.sin() * 0.5);
        let norm = 1. + alpha;
        let (b0, b1) = match pass {
            Pass::Low => ((1. - cos) * 0.5, 1. - cos),
            Pass::High => ((1. + cos) * 0.5, -(1. + cos)),
        };
        self.coefficients = Some([
            b0 / norm,
            b1 / norm,
            b0 / norm,
            -2. * cos / norm,
            (1. - alpha) / norm,
        ]);
    }

    fn process(&mut self, x: f32) -> f32 {
        let Some([b0, b1, b2, a1, a2]) = self.coefficients else {
            return x;
        };
        let [x1, x2, y1, y2] = self.history;
        let y = b0 * x + b1 * x1 + b2 * x2 - a1 * y1 - a2 * y2;
        self.history = [x, x1, y, y1];
        y
    }
}
