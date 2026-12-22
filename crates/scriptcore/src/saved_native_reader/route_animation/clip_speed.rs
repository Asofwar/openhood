//! End-to-end root movement of a locomotion cycle. See docs/scriptcore/ClipSpeed.md.

use std::f32::consts::{PI, TAU};

use oh_dbpf::Tgi;
use oh_formats::{
    clip::{self, Clip, Key, Values},
    types,
};
use oh_world::native_objects::{rotate_vector, NativeTransform};

use crate::{
    estimates::{inverse_sqrt, reciprocal},
    route_plan::Unsupported,
    saved_native_reader::component_queries::playback::GaitEvents,
};

#[cfg(test)]
mod tests;

type Point = [f32; 3];
type Rotation = [f32; 4];
const IDENTITY: Rotation = [0., 0., 0., 1.];

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Motion {
    /// Unrounded end-to-end displacement in metres.
    pub(super) length: f32,
    /// Controller distance in metres, rounded to the nearest centimetre.
    pub(super) distance: f32,
    /// Direction of movement relative to the initial forward axis.
    pub(super) heading: f32,
    /// Signed controller turn, quantized to whole degrees, stored in radians.
    pub(super) angle: f32,
    /// Metres per second from the unrounded length.
    pub(super) speed: f32,
    /// A blend needs both components of the original movement and its timing.
    pub(super) delta: Option<Delta>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Delta {
    pub(super) seconds: f32,
    pub(super) position: Point,
    pub(super) rotation: Rotation,
}

fn data(clip: Tgi) -> Result<std::borrow::Cow<'static, [u8]>, Unsupported> {
    if clip.type_id != types::CLIP {
        return Err(Unsupported);
    }
    crate::object_factory::catalog_resource(clip)
        .map_err(|_| Unsupported)?
        .ok_or(Unsupported)
}

#[cfg(test)]
thread_local! {
    static TEST_CLIPS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static TEST_EVENTS: std::cell::RefCell<GaitEvents> = std::cell::RefCell::default();
}

/// Gives every synthetic clip loaded on this thread these script events, by
/// id and time, for as long as the result lives.
#[cfg(test)]
#[must_use]
pub(in crate::saved_native_reader) fn use_test_events(events: &[(u32, f32)]) -> impl Drop {
    struct Reset;
    impl Drop for Reset {
        fn drop(&mut self) {
            TEST_EVENTS.with(|cell| cell.take());
        }
    }
    TEST_EVENTS.with(|cell| cell.replace(GaitEvents::scripts(events)));
    Reset
}

#[cfg(test)]
pub(super) fn test_events() -> GaitEvents {
    TEST_EVENTS.with(|cell| cell.borrow().clone())
}

/// Synthetic clips: every key moves the root straight ahead, 1 m over 0.5 s.
#[cfg(test)]
pub(super) fn use_test_clips(enabled: bool) {
    TEST_CLIPS.with(|cell| cell.set(enabled));
}

#[cfg(test)]
fn test_clip() -> Clip<'static> {
    let keys = (0..5u16)
        .map(|frame| Key {
            frame,
            flags: 0,
            value: [0., 0., f32::from(frame) * 0.25],
        })
        .collect();
    Clip {
        name: "",
        frame_count: 5,
        seconds_per_frame: 0.125,
        channels: vec![clip::Channel {
            joint: 0x2af0_a8ae,
            values: Values::Translation(keys),
        }],
    }
}

/// What a follower needs of a clip: its root movement and its events.
pub(super) struct GaitClip {
    pub(super) clip: Clip<'static>,
    pub(super) events: GaitEvents,
}

impl From<Clip<'static>> for GaitClip {
    fn from(clip: Clip<'static>) -> Self {
        Self {
            clip,
            events: GaitEvents::default(),
        }
    }
}

pub(super) fn gait(key: Tgi, mirror: bool) -> Result<GaitClip, Unsupported> {
    #[cfg(test)]
    if TEST_CLIPS.with(std::cell::Cell::get) {
        return Ok(GaitClip {
            clip: test_clip(),
            events: test_events(),
        });
    }
    let bytes = data(key)?;
    let clip = clip::parse_root_motion(&bytes).map_err(|_| Unsupported)?;
    Ok(GaitClip {
        clip: Clip { name: "", ..clip },
        events: GaitEvents::read(key, &bytes, mirror),
    })
}

pub(super) fn motion(clip: Tgi, mirror: bool) -> Result<Motion, Unsupported> {
    #[cfg(test)]
    if TEST_CLIPS.with(std::cell::Cell::get) {
        return evaluate(&test_clip(), mirror);
    }
    motion_from_bytes(&data(clip)?, mirror)
}

pub(super) fn motion_from_bytes(bytes: &[u8], mirror: bool) -> Result<Motion, Unsupported> {
    evaluate(
        &clip::parse_root_motion(bytes).map_err(|_| Unsupported)?,
        mirror,
    )
}

#[derive(Clone, Copy, Default)]
struct Frame {
    index: u32,
    fraction: f32,
}

impl Frame {
    fn at(time: f32, step: f32) -> Self {
        let step = f64::from(step);
        let rate = (1. / step + 0.5).floor();
        let index = (f64::from(time) * rate) as u32;
        let fraction = ((f64::from(time) - f64::from(index) * step) * rate).clamp(0., 1.);
        Self {
            index,
            fraction: fraction as f32,
        }
    }

    // A sparse channel holds its preceding key. Only a key on the next
    // integer frame can participate in the transition.
    fn pair<T: Copy>(self, keys: &[Key<T>]) -> Result<(T, T), Unsupported> {
        let index = keys
            .partition_point(|key| u32::from(key.frame) <= self.index)
            .saturating_sub(1);
        let first = keys.get(index).ok_or(Unsupported)?;
        let second = keys
            .get(index + 1)
            .filter(|key| {
                u32::from(key.frame) <= self.index.saturating_add(1) && key.flags & 0x80 == 0
            })
            .unwrap_or(first);
        Ok((first.value, second.value))
    }

    fn translation(self, keys: &[Key<Point>]) -> Result<Point, Unsupported> {
        let (a, b) = self.pair(keys)?;
        Ok(std::array::from_fn(|i| {
            (b[i] - a[i]) * self.fraction + a[i]
        }))
    }

    fn rotation(self, keys: &[Key<Rotation>]) -> Result<Rotation, Unsupported> {
        let (mut a, b) = self.pair(keys)?;
        let mut cosine = dot(a, b);
        if cosine < 0. {
            a = a.map(|v| -v);
            cosine = -cosine;
        }
        if cosine > f64::from(5f32.to_radians()).cos() as f32 {
            return unit(
                std::array::from_fn(|i| (b[i] - a[i]) * self.fraction + a[i]),
                2,
            );
        }
        if self.fraction == 0. {
            return Ok(a);
        }
        let arc = f64::from(cosine).acos() as f32;
        let weight = |t: f32| f64::from(t * arc).sin() as f32 / f64::from(arc).sin() as f32;
        let (left, right) = (weight(1. - self.fraction), weight(self.fraction));
        Ok(std::array::from_fn(|i| left * a[i] + right * b[i]))
    }
}

fn dot(a: Rotation, b: Rotation) -> f32 {
    (a[3] * b[3] + a[1] * b[1]) + (a[2] * b[2] + a[0] * b[0])
}

fn unit(q: Rotation, steps: u8) -> Result<Rotation, Unsupported> {
    let squared = dot(q, q);
    if squared <= 0. || !squared.is_finite() {
        return Err(Unsupported);
    }
    let scale = inverse_sqrt(squared, steps);
    Ok(q.map(|v| v * scale))
}

fn conjugate([x, y, z, w]: Rotation) -> Rotation {
    [-x, -y, -z, w]
}

fn squared_length([x, y, z]: Point) -> f32 {
    (z * z + y * y) + x * x
}

pub(super) fn displacement(clip: &Clip<'_>) -> Result<[f32; 3], Unsupported> {
    let end = (f32::from(clip.frame_count) - 1.) * clip.seconds_per_frame;
    if end <= 0. {
        return Ok([0.; 3]);
    }
    Ok(interval(clip, false, 0., end)?.position)
}

pub(super) fn evaluate(clip: &Clip<'_>, mirror: bool) -> Result<Motion, Unsupported> {
    let duration = (f32::from(clip.frame_count) - 1.) * clip.seconds_per_frame;
    if !duration.is_finite() {
        return Err(Unsupported);
    }
    if duration <= 0. {
        return Ok(Motion {
            speed: 1.,
            ..Motion::default()
        });
    }
    interval(clip, mirror, 0., duration)?.measure()
}

pub(super) fn interval(
    clip: &Clip<'_>,
    mirror: bool,
    from: f32,
    to: f32,
) -> Result<Delta, Unsupported> {
    let duration = (f32::from(clip.frame_count) - 1.) * clip.seconds_per_frame;
    if !duration.is_finite()
        || !(0. ..=duration).contains(&from)
        || !(from..=duration).contains(&to)
    {
        return Err(Unsupported);
    }
    let beginning = Frame::at(from, clip.seconds_per_frame);
    let end = Frame::at(to, clip.seconds_per_frame);
    let mut origin_position = [0.; 3];
    let mut orientation = IDENTITY;
    let mut start = NativeTransform {
        position: [0.; 3],
        rotation: IDENTITY,
        parent: None,
    };
    let mut finish = start;
    for channel in &clip.channels {
        match &channel.values {
            Values::Translation(keys) => {
                origin_position = Frame::default().translation(keys)?;
                start.position = beginning.translation(keys)?;
                finish.position = end.translation(keys)?;
            }
            Values::Rotation(keys) => {
                orientation = keys.first().ok_or(Unsupported)?.value;
                start.rotation = beginning.rotation(keys)?;
                finish.rotation = end.rotation(keys)?;
            }
            Values::Unkeyed(0x010b | 0x0211) => {}
            Values::Unkeyed(_) | Values::Scalar(_) => return Err(Unsupported),
        }
    }

    // The frame-zero inverse and the sampled initial pose are calculated
    // separately. Cancelling them algebraically changes the rounded result.
    let origin = unit(orientation, 1)?;
    let inverse = reciprocal(dot(origin, origin));
    let rotation = conjugate(origin).map(|v| v * inverse);
    let reference = NativeTransform {
        position: rotate_vector(rotation, origin_position).map(|v| -v),
        rotation,
        parent: None,
    };
    let scale = reciprocal(1.);
    let relative = |mut pose: NativeTransform| {
        pose.position = pose.position.map(|v| v * scale);
        reference.compose_child(pose)
    };
    let start = relative(start);
    let finish = relative(finish);
    let mut movement = NativeTransform {
        position: [0.; 3],
        rotation: conjugate(start.rotation),
        parent: None,
    }
    .compose_child(NativeTransform {
        position: std::array::from_fn(|i| finish.position[i] - start.position[i]),
        ..finish
    });
    if mirror {
        movement.position[0] = -movement.position[0];
        movement.rotation[1] = -movement.rotation[1];
        movement.rotation[2] = -movement.rotation[2];
    }
    Ok(Delta {
        seconds: to - from,
        position: movement.position,
        rotation: movement.rotation,
    })
}

impl Delta {
    /// The duration is rounded once after interpolation. Positions and
    /// quaternions accumulate in single precision in child order.
    pub(super) fn blend(self, rhs: Self, weight: f32) -> Result<Self, Unsupported> {
        if !(0. ..=1.).contains(&weight) {
            return Err(Unsupported);
        }
        let left = 1. - weight;
        let total = left + weight;
        let position =
            std::array::from_fn(|i| (self.position[i] * left + rhs.position[i] * weight) / total);
        let first = self.rotation.map(|v| v * left);
        let sign = if dot(first, rhs.rotation) < 0. {
            -weight
        } else {
            weight
        };
        let rotation = unit(
            std::array::from_fn(|i| (first[i] + rhs.rotation[i] * sign) / total),
            2,
        )?;
        let a = f64::from(self.seconds);
        let seconds = (a + (f64::from(rhs.seconds) - a) * f64::from(weight)) as f32;
        Ok(Self {
            seconds,
            position,
            rotation,
        })
    }

    pub(super) fn measure(self) -> Result<Motion, Unsupported> {
        let length = squared_length(self.position).sqrt();
        let speed = length / self.seconds;
        let angle = turn(self.rotation);
        let centimetres = (f64::from(length) * 100. + 0.5).floor();
        let heading = if centimetres > 0. {
            direction(self.position)
        } else {
            0.
        };
        if !speed.is_finite() || !angle.is_finite() || !heading.is_finite() {
            return Err(Unsupported);
        }
        Ok(Motion {
            length,
            distance: (centimetres * f64::from(0.01f32)) as f32,
            heading,
            angle,
            speed,
            delta: Some(self),
        })
    }
}

/// Compare the initial forward axis with the final horizontal heading.
/// Preserve the direction around the half-turn and the order of rounding.
fn turn(rotation: Rotation) -> f32 {
    let mut heading = rotate_vector(rotation, [0., 0., 1.]);
    heading[1] = 0.;
    direction(heading)
}

fn direction(heading: Point) -> f32 {
    let forward = [0., 0., 1.];
    let normalize = |v: Point, steps| {
        let gain = inverse_sqrt(squared_length(v), steps);
        v.map(|x| x * gain)
    };
    let to = normalize(normalize(heading, 2), 1);
    let from = normalize(forward, 1);
    let cosine = (to[2] * from[2]).clamp(-1., 1.);
    let absolute = f64::from(cosine).acos() as f32;
    let radians = if from[2] * to[0] < 0. {
        TAU - absolute
    } else {
        absolute
    };
    let turns = f64::from(radians) * f64::from(1. / TAU);
    let mut fraction = turns as f32 - turns.floor() as f32;
    if fraction > 0.5 {
        fraction -= 1.;
    }
    let mut angle = fraction * TAU;
    if angle > PI {
        angle -= TAU;
    }
    let degrees = (f64::from(angle.clamp(-PI, PI).to_degrees()) + 0.5).floor() as f32;
    degrees.to_radians().clamp(-PI, PI)
}
