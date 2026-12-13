//! A single controller-local displacement of the perspective window.

use super::{record_unimplemented_in, Reader, READERS};

#[cfg(test)]
mod tests;

type Point = [f32; 2];
type Array = Option<Option<Vec<f32>>>;

struct Curve(Vec<Point>);

impl Curve {
    fn pair(x: Array, y: Array) -> Option<Self> {
        let x = x?.unwrap_or_default();
        let y = y?.unwrap_or_default();
        // Each pair has its own timeline. A length mismatch zeroes just that
        // pair. Empty arrays likewise have no sample to contribute.
        if x.len() != y.len() || x.is_empty() {
            return Some(Self(vec![[0.; 2]]));
        }
        if !x.iter().chain(&y).all(|v| v.is_finite()) {
            return None;
        }
        Some(Self(x.into_iter().zip(y).map(|(x, y)| [x, y]).collect()))
    }

    fn sample(&self, fraction: f32) -> Point {
        let t = fraction * (self.0.len() - 1) as f32;
        let index = t as usize;
        let from = self.0[index];
        let weight = t - index as f32;
        if weight == 0. {
            return from;
        }
        let to = self.0[index + 1];
        std::array::from_fn(|i| from[i] + (to[i] - from[i]) * weight)
    }
}

struct Motion {
    lifespan: f32,
    elapsed: f32,
    frequency: Curve,
    amplitude: Curve,
}

impl Motion {
    fn new(lifespan: f32, [fx, fy, ax, ay]: [Array; 4]) -> Option<Self> {
        if !lifespan.is_finite() {
            return None;
        }
        Some(Self {
            lifespan,
            elapsed: 0.,
            frequency: Curve::pair(fx, fy)?,
            amplitude: Curve::pair(ax, ay)?,
        })
    }

    fn sample(&self) -> Point {
        let t = self.elapsed / self.lifespan;
        let frequency = self.frequency.sample(t);
        let amplitude = self.amplitude.sample(t);
        std::array::from_fn(|i| {
            let phase = frequency[i] * self.elapsed;
            f64::from(phase).sin() as f32 * amplitude[i]
        })
    }
}

#[derive(Default)]
pub(in crate::saved_native_reader) struct Shake {
    active: Option<Motion>,
    pending: f32,
    pub(super) offset: Point,
}

impl Shake {
    fn advance(&mut self, seconds: f32) -> bool {
        if !seconds.is_finite() || seconds < 0. {
            return false;
        }
        // The camera service consumes real scene time, before pause or
        // simulation speed. Accumulate short passes and discard excess time.
        self.pending += seconds;
        if self.pending < 0.0001 {
            return true;
        }
        let step = std::mem::take(&mut self.pending).min(0.5);
        let Some(motion) = &mut self.active else {
            return true;
        };
        if motion.elapsed >= motion.lifespan {
            self.active = None;
            self.offset = [0.; 2];
            return true;
        }
        // The current sample is published before advancing the playhead.
        let offset = motion.sample();
        if !offset.iter().all(|v| v.is_finite()) {
            *self = Self::default();
            return false;
        }
        self.offset = offset;
        motion.elapsed += step;
        true
    }
}

pub(crate) fn request(lifespan: f32, curves: [Array; 4]) {
    let motion = Motion::new(lifespan, curves);
    let Ok(mut readers) = READERS.lock() else {
        return;
    };
    let Some(reader) = readers.active.as_mut() else {
        return;
    };
    if let Some(motion) = motion {
        // Replacement leaves the previous projection intact until the next
        // camera update. The new envelope starts at zero elapsed seconds.
        reader.camera_shake.active = Some(motion);
    } else {
        record_unimplemented_in(reader, "Camera_Shake");
    }
}

pub(in crate::saved_native_reader) fn advance(reader: &mut Reader, seconds: f32) {
    if !reader.camera_shake.advance(seconds) {
        record_unimplemented_in(reader, "Camera_Shake");
    }
}
