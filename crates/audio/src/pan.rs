//! The `Pan2D1` panner of positional voices and the output layouts chosen by
//! `Config.AudioOutputMode`, as the TS3W mixer applies them. See
//! `docs/scriptcore/Audio.md`, section «Сведение по каналам».

use std::f32::consts::{FRAC_PI_2, PI, TAU};

/// Output layout of the mixer. The profile option `AudioOutputMode` selects
/// it: 0 mono, 1 stereo, 2 quad, 3 5.1; any other value
/// falls back to stereo.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum OutputMode {
    Mono,
    #[default]
    Stereo,
    Quad,
    Surround,
}

impl OutputMode {
    /// The mode for a numeric profile option.
    pub fn from_option(value: i32) -> Self {
        match value {
            0 => Self::Mono,
            2 => Self::Quad,
            3 => Self::Surround,
            _ => Self::Stereo,
        }
    }

    /// Interleaved channels of a mixed frame.
    pub fn channels(self) -> usize {
        match self {
            Self::Mono => 1,
            Self::Stereo => 2,
            Self::Quad => 4,
            Self::Surround => 6,
        }
    }

    /// Main (non-LFE) speakers fed by the panner.
    fn mains(self) -> usize {
        match self {
            Self::Surround => 5,
            other => other.channels(),
        }
    }

    /// Channels in mixer order: stereo `L R`, quad `L R SL SR`,
    /// 5.1 `L C R SL SR LFE` (the order of the mixer's submix buffers).
    /// Mono carries the front-left share of the speaker ring.
    pub fn labels(self) -> &'static [Speaker] {
        use Speaker::*;
        match self {
            Self::Mono => &[FrontLeft],
            Self::Stereo => &[FrontLeft, FrontRight],
            Self::Quad => &[FrontLeft, FrontRight, RearLeft, RearRight],
            Self::Surround => &[FrontLeft, Center, FrontRight, RearLeft, RearRight, Lfe],
        }
    }
}

/// A loudspeaker of the mixer's layouts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Speaker {
    FrontLeft,
    FrontRight,
    Center,
    Lfe,
    RearLeft,
    RearRight,
}

/// Parameters of one `Pan2D1` instance. The voice template binds `pan`,
/// `pandistance`, `pansize`, `pantwist` and `panlfe` to slots 0, 1, 2, 3
/// and 6; slots 4 and 5 are the centre and main levels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PanParams {
    /// Direction in degrees, clockwise from straight ahead.
    pub angle: f32,
    /// Distance from the listener in the unit circle.
    pub distance: f32,
    /// Spread of a multichannel input around the sound location.
    pub size: f32,
    /// Rotation of a multichannel input in degrees, clockwise.
    pub twist: f32,
    /// Share of the centre speaker in 5.1.
    pub center: f32,
    /// Level of every main speaker.
    pub main: f32,
    /// Level of the LFE output in 5.1.
    pub lfe: f32,
}

impl Default for PanParams {
    /// The original constructor's defaults.
    fn default() -> Self {
        Self {
            angle: 0.,
            distance: 1.,
            size: 1.,
            twist: 0.,
            center: 1.,
            main: 1.,
            lfe: 0.,
        }
    }
}

/// How the gains of several input channels are scaled
/// (`NORMALIZATIONMODE_*`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Normalization {
    /// Each input keeps unit power.
    Unit,
    /// Scaled by 1/N for correlated inputs.
    Channels,
    /// Scaled by 1/sqrt(N) for uncorrelated inputs. The default.
    #[default]
    SqrtChannels,
}

/// Gains of every input channel on every output channel, in the layout's
/// channel order. Unused entries are zero.
pub type Gains = [[f32; 6]; 6];

/// The `Pan2D1` panner of positional voices.
#[derive(Clone, Debug, PartialEq)]
pub struct Pan2D1 {
    inputs: usize,
    mode: OutputMode,
    front: f32,
    rear: f32,
    norm: f32,
}

/// Unit vectors of the four ring speakers and the centre: `x` ahead,
/// `y` to the left.
struct Ring {
    front_left: [f32; 2],
    front_right: [f32; 2],
    rear_left: [f32; 2],
    rear_right: [f32; 2],
}

// Slots of the per-input gain record: L, C, R, SL, SR.
const FL: usize = 0;
const C: usize = 1;
const FR: usize = 2;
const RL: usize = 3;
const RR: usize = 4;

impl Pan2D1 {
    /// A panner with the default speaker angles (front 45°, rear 135°) and
    /// normalization; the game's voice templates pass no angles.
    /// `inputs` is the channel count of the source after rechanneling:
    /// 1, 2, 4, 5 or 6 (5.1, whose LFE goes straight to the LFE output).
    /// Three inputs place no channels in the original and are refused.
    pub fn new(inputs: usize, mode: OutputMode) -> Option<Self> {
        Self::with_geometry(inputs, mode, 45., 135., Normalization::default())
    }

    /// A panner with explicit speaker angles in degrees.
    pub fn with_geometry(
        inputs: usize,
        mode: OutputMode,
        front: f32,
        rear: f32,
        normalization: Normalization,
    ) -> Option<Self> {
        if !matches!(inputs, 1 | 2 | 4 | 5 | 6) || !front.is_finite() || !rear.is_finite() {
            return None;
        }
        let placed = Self::placed(inputs) as f32;
        let norm = match normalization {
            Normalization::Unit => 1.,
            Normalization::Channels => 1. / placed,
            Normalization::SqrtChannels => 1. / placed.sqrt(),
        };
        Some(Self {
            inputs,
            mode,
            front: front.to_radians(),
            rear: rear.to_radians(),
            norm,
        })
    }

    /// The 5.1 input places its five main channels.
    fn placed(inputs: usize) -> usize {
        if inputs == 6 {
            5
        } else {
            inputs
        }
    }

    pub fn mode(&self) -> OutputMode {
        self.mode
    }

    fn ring(&self) -> Ring {
        let at = |angle: f32| [angle.cos(), angle.sin()];
        Ring {
            front_left: at(self.front),
            front_right: at(-self.front),
            rear_left: at(self.rear),
            rear_right: at(-self.rear),
        }
    }

    /// Each placed input channel's point in the unit circle (the
    /// point is pulled onto the circle when outside), its squared radius
    /// and its direction.
    fn positions(&self, p: &PanParams) -> ([([f32; 2], f32, f32); 5], usize) {
        let azimuth = -p.angle.to_radians();
        let twist = -p.twist.to_radians();
        let centre = [p.distance * azimuth.cos(), p.distance * azimuth.sin()];
        let around = |angle: f32| {
            [
                centre[0] + p.size * angle.cos(),
                centre[1] + p.size * angle.sin(),
            ]
        };
        let base = azimuth + twist;
        let none = [0.; 2];
        let (points, count) = match Self::placed(self.inputs) {
            1 => ([centre, none, none, none, none], 1),
            2 => (
                [
                    around(base + FRAC_PI_2),
                    around(base - FRAC_PI_2),
                    none,
                    none,
                    none,
                ],
                2,
            ),
            4 => (
                [
                    around(base + self.front),
                    around(base - self.front),
                    around(base + self.rear),
                    around(base - self.rear),
                    none,
                ],
                4,
            ),
            _ => (
                [
                    around(base + self.front),
                    around(base),
                    around(base - self.front),
                    around(base + self.rear),
                    around(base - self.rear),
                ],
                5,
            ),
        };
        let single = count == 1;
        let placed = points.map(|[x, y]| {
            let squared = x * x + y * y;
            let (point, squared) = if squared > 1. {
                let r = squared.sqrt();
                ([x / r, y / r], 1.)
            } else {
                ([x, y], squared)
            };
            // A single channel keeps the requested direction, turned
            // around when it sits at the listener.
            let direction = if single {
                azimuth + if p.distance > 0. { 0. } else { PI }
            } else {
                point[1].atan2(point[0])
            };
            (point, squared, direction)
        });
        (placed, count)
    }

    /// Gains of every input channel. The LFE output carries `panlfe` for
    /// each input, or only for the LFE input of a 5.1 source.
    pub fn gains(&self, p: &PanParams) -> Gains {
        let mut gains = [[0.; 6]; 6];
        let scale = self.norm * p.main;
        let (positions, count) = self.positions(p);
        for (input, &(point, radius, direction)) in positions[..count].iter().enumerate() {
            let row = &mut gains[input];
            if self.mode == OutputMode::Stereo {
                // A linear split of the lateral coordinate.
                let left = 0.5 + 0.5 * point[1];
                let right = 1. - left;
                let k = scale / left.hypot(right);
                row[0] = left * k;
                row[1] = right * k;
                continue;
            }
            let mut slots = self.diffuse(point, radius, p.center);
            self.directional(&mut slots, radius, direction, p.center);
            let k = scale / slots.iter().map(|g| g * g).sum::<f32>().sqrt();
            let order: &[usize] = match self.mode {
                OutputMode::Quad => &[FL, FR, RL, RR],
                OutputMode::Mono => &[FL],
                _ => &[FL, C, FR, RL, RR],
            };
            for (out, &slot) in order.iter().enumerate() {
                row[out] = slots[slot] * k;
            }
        }
        if self.mode == OutputMode::Surround {
            // The LFE output takes the source's LFE channel, or
            // the sum of every input for other sources.
            let lfe = self.mode.mains();
            if self.inputs == 6 {
                gains[5][lfe] = p.lfe;
            } else {
                for row in gains.iter_mut().take(count) {
                    row[lfe] = p.lfe;
                }
            }
        }
        gains
    }

    /// The spread share. Each speaker is weighted by its distance
    /// from the point, front and rear pairs split the power by the point's
    /// depth, and the whole share shrinks as the point leaves the centre.
    fn diffuse(&self, point: [f32; 2], radius: f32, center: f32) -> [f32; 5] {
        let ring = self.ring();
        let weight =
            |speaker: [f32; 2]| 1. - 0.5 * (speaker[0] - point[0]).hypot(speaker[1] - point[1]);
        let [front_left, front_right, rear_left, rear_right] = [
            weight(ring.front_left),
            weight(ring.front_right),
            weight(ring.rear_left),
            weight(ring.rear_right),
        ];
        let mut front = 0.5 + 0.5 * point[0];
        if front.abs() < 0.0005 {
            front = 0.;
        }
        let mut rear = 1. - front;
        if rear.abs() <= 0.0005 {
            rear = 0.;
        }
        let centre = if self.mode == OutputMode::Surround {
            weight([1., 0.]) * center
        } else {
            0.
        };
        let front_scale = (front
            / (front_left * front_left + front_right * front_right + centre * centre))
            .sqrt();
        let rear_scale = (rear / (rear_left * rear_left + rear_right * rear_right)).sqrt();
        let share = (1. - radius * radius).sqrt();
        [
            share * front_scale * front_left,
            share * front_scale * centre,
            share * front_scale * front_right,
            share * rear_scale * rear_left,
            share * rear_scale * rear_right,
        ]
    }

    /// Pairwise vector-base amplitude panning of the direction,
    /// added with a weight equal to the squared radius. In 5.1 the front
    /// pair hands its common part to the centre speaker.
    fn directional(&self, slots: &mut [f32; 5], radius: f32, direction: f32, center: f32) {
        let ring = self.ring();
        let turns = (direction + self.front) / TAU;
        let phi = (turns - turns.floor()) * TAU - self.front;
        // Solve a·A + b·B = (cos φ, sin φ) for the two speakers.
        let pair = |a: [f32; 2], b: [f32; 2]| {
            let det = a[0] * b[1] - a[1] * b[0];
            let (c, s) = (phi.cos(), phi.sin());
            ((c * b[1] - s * b[0]) / det, (s * a[0] - c * a[1]) / det)
        };
        let (first, second, a, b) = if phi < self.front {
            let (mut right, mut left) = pair(ring.front_right, ring.front_left);
            let mut centre = 0.;
            if self.mode == OutputMode::Surround {
                let common = right.min(left) * center;
                right -= common;
                left -= common;
                centre = common * 2. * self.front.cos();
            }
            let n = radius / (right * right + left * left + centre * centre).sqrt();
            slots[FR] += n * right;
            slots[FL] += n * left;
            slots[C] += n * centre;
            return;
        } else if phi < self.rear {
            (FL, RL, ring.front_left, ring.rear_left)
        } else if phi < TAU - self.rear {
            (RL, RR, ring.rear_left, ring.rear_right)
        } else {
            (RR, FR, ring.rear_right, ring.front_right)
        };
        let (ga, gb) = pair(a, b);
        let n = radius / ga.hypot(gb);
        slots[first] += n * ga;
        slots[second] += n * gb;
    }
}

/// Frames over which a changed gain reaches its new value
/// (`CopyWithGainRamp` in the original mixer).
pub const GAIN_RAMP_FRAMES: u32 = 64;

/// A voice's channel gains with the mixer's linear ramp: after a change the
/// gain moves by a 1/64 of the difference per frame, then holds.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct RampedGains {
    from: Gains,
    to: Gains,
    step: u32,
    started: bool,
}

impl RampedGains {
    /// Set the target. The first target applies at once; later changes ramp
    /// from the gains in effect.
    pub(crate) fn set(&mut self, target: Gains) {
        if !self.started {
            *self = Self {
                from: target,
                to: target,
                step: GAIN_RAMP_FRAMES,
                started: true,
            };
            return;
        }
        if target == self.to {
            return;
        }
        self.from = self.current();
        self.to = target;
        self.step = 0;
    }

    pub(crate) fn current(&self) -> Gains {
        if self.step >= GAIN_RAMP_FRAMES {
            return self.to;
        }
        let t = self.step as f32 / GAIN_RAMP_FRAMES as f32;
        std::array::from_fn(|i| {
            std::array::from_fn(|j| self.from[i][j] + (self.to[i][j] - self.from[i][j]) * t)
        })
    }

    pub(crate) fn advance(&mut self) {
        self.step = (self.step + 1).min(GAIN_RAMP_FRAMES);
    }
}

/// Share of a channel spread over a speaker pair by the mixer's channel
/// conversion (a rounded −3 dB).
const PAIR_SHARE: f32 = 0.707;

/// The mixer's channel conversion (`Rechannel`, and the same table in
/// `Send`): the gain of each input channel on each output channel, both in
/// mixer order, for 1, 2, 4 or 6 inputs. Mono goes to the front pair at
/// −3 dB, or to the centre alone in 5.1; the centre is shared by the front
/// pair; surrounds fold onto their front side; LFE is dropped unless the
/// output has one. Unknown counts give silence.
pub fn rechannel(inputs: usize, mode: OutputMode) -> Gains {
    let mut m = [[0.; 6]; 6];
    let outputs = mode.channels();
    // Input roles by mixer order, as indices into L C R SL SR LFE.
    let roles: &[usize] = match inputs {
        1 => &[1],
        2 => &[0, 2],
        4 => &[0, 2, 3, 4],
        6 => &[0, 1, 2, 3, 4, 5],
        _ => return m,
    };
    for (input, &role) in roles.iter().enumerate() {
        let row = &mut m[input];
        match (mode, role) {
            (_, 1) if inputs == 1 => match mode {
                OutputMode::Mono => row[0] = 1.,
                OutputMode::Surround => row[1] = 1.,
                _ => (row[0], row[1]) = (PAIR_SHARE, PAIR_SHARE),
            },
            (OutputMode::Mono, 5) => {}
            (OutputMode::Mono, _) => row[0] = 1.,
            (OutputMode::Surround, role) => row[role] = 1.,
            (_, 5) => {}
            (_, 1) => (row[0], row[1]) = (PAIR_SHARE, PAIR_SHARE),
            (OutputMode::Stereo, 0 | 3) => row[0] = 1.,
            (OutputMode::Stereo, _) => row[1] = 1.,
            // Quad: L R SL SR.
            (_, 0) => row[0] = 1.,
            (_, 2) => row[1] = 1.,
            (_, 3) => row[2] = 1.,
            (_, _) => row[3] = 1.,
        }
        debug_assert!(row[outputs..].iter().all(|g| *g == 0.));
    }
    m
}

/// Fold a frame in mixer order down to stereo with the mixer's channel
/// conversion ([`rechannel`]): LFE dropped, surrounds added to their front
/// side, the centre shared by both fronts.
pub fn fold_to_stereo(mode: OutputMode, frame: &[f32]) -> [f32; 2] {
    let m = rechannel(mode.channels(), OutputMode::Stereo);
    let mut out = [0.; 2];
    for (row, sample) in m.iter().zip(frame) {
        out[0] += row[0] * sample;
        out[1] += row[1] * sample;
    }
    out
}

/// Reorder a frame in mixer order into the Windows speaker order (front
/// left, front right, centre, LFE, back left, back right) used by
/// multichannel endpoints.
pub fn to_device_order(mode: OutputMode, frame: &[f32], out: &mut [f32]) {
    match (mode, frame) {
        (OutputMode::Surround, [l, c, r, sl, sr, lfe]) => {
            out[..6].copy_from_slice(&[*l, *r, *c, *lfe, *sl, *sr])
        }
        _ => out[..frame.len()].copy_from_slice(frame),
    }
}
