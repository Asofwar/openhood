//! Follow one assembled path using a simple, non-animated body.
//! See docs/scriptcore/RouteMotion.md.

use super::{
    orientation, prediction::Prediction, segments, squared, Cursor, Progress, Reader, RoutingPath,
    Unsupported,
};

const EPSILON: f32 = 1. / 65536.;

type Vector = [f32; 3];

fn facing(mut delta: Vector, is_sim: bool) -> Option<[f32; 4]> {
    if is_sim {
        delta[1] = 0.;
    }
    (squared(delta) > 0.001).then(|| orientation(delta))
}

#[derive(Clone, Debug)]
pub(super) struct Simple {
    speed: f32,
    pub(super) velocity: Vector,
    rear: f32,
    is_sim: bool,
    distance: f32,
    pending_end: bool,
    pub(super) prediction: Option<Prediction>,
}

impl Simple {
    pub(super) fn new(speed: f32, rear: f32, prediction: Option<Prediction>) -> Self {
        Self {
            speed,
            velocity: [0.; 3],
            rear,
            is_sim: false,
            distance: 0.,
            pending_end: false,
            prediction,
        }
    }

    pub(super) fn resume_at(&mut self, distance: f32) {
        self.distance = distance;
    }

    pub(super) fn distance(&self) -> f32 {
        self.distance
    }

    pub(super) fn update_animation(&mut self, animation: &super::Animation) {
        self.speed = animation.speed;
        self.rear = animation.rear();
        if let Some(prediction) = &mut self.prediction {
            prediction.update_dimensions(animation);
        }
    }

    pub(super) fn setup(&mut self, reader: &Reader, guid: u64) -> Result<(), Unsupported> {
        let handle = reader.world.handle_for_guid(guid).ok_or(Unsupported)?;
        let object = reader.world.get(handle).ok_or(Unsupported)?;
        self.is_sim = object.spatial.steering_kind == 1;
        if !self.is_sim {
            self.prediction = None;
        } else if let Some(prediction) = &mut self.prediction {
            prediction.set_species(crate::saved_native_reader::steering_flags(guid)?);
        }
        Ok(())
    }

    fn endpoint(
        &self,
        cursor: &mut Cursor,
        path: &RoutingPath,
    ) -> Result<(f32, Vector), Unsupported> {
        let reduced = path.length - self.rear;
        if self.rear > 0. && reduced > 0. {
            Ok((reduced, cursor.pose_at(path, reduced)?.position))
        } else {
            Ok((path.length, path.end_point().ok_or(Unsupported)?))
        }
    }

    /// The controller runs even when the body will not take another step.
    fn steer(
        &mut self,
        cursor: &mut Cursor,
        path: &RoutingPath,
        length: f32,
        seconds: f32,
        position: Vector,
    ) -> Result<(usize, Vector), Unsupported> {
        let (mut index, along) = cursor.projection(path, position).ok_or(Unsupported)?;
        let speed = self.speed.max(1.);
        let dt = seconds.clamp(1. / 30., 0.5);
        let mut distance = self.distance.max(along);
        if (distance - self.distance).abs() < EPSILON {
            // The small initial advance is accumulated before rounding the result.
            distance =
                (f64::from(distance) + f64::from(speed) * f64::from(dt) * f64::from(0.3f32)) as f32;
            index = cursor.pose_at(path, distance)?.index;
        }
        self.distance = distance;
        let lead = (speed * dt).max(0.5);
        let target = (distance + lead).min(length);
        let point = cursor.pose_at(path, target)?.position;
        let point = self
            .prediction
            .as_ref()
            .and_then(|p| p.target(lead))
            .unwrap_or(point);
        Ok((index, std::array::from_fn(|i| point[i] - position[i])))
    }

    pub(super) fn step(
        &mut self,
        cursor: &mut Cursor,
        path: &RoutingPath,
        seconds: f32,
        stop: Option<i32>,
        position: Vector,
        rotation: [f32; 4],
    ) -> Result<Progress, Unsupported> {
        if let Some(prediction) = &mut self.prediction {
            prediction.rebuild(cursor, path, self.distance, position, position)?;
        }
        let (length, end) = self.endpoint(cursor, path)?;
        let (index, [x, y, z]) = self.steer(cursor, path, length, seconds, position)?;
        let mut progress = Progress {
            distance: self.distance,
            projected: Some(index),
            stopped: stop.is_some(),
            finished: false,
            position,
            rotation,
        };
        if progress.stopped {
            return Ok(progress);
        }

        // BeginFollowing assigns the path before constructing this body.
        // Only reassignment on an existing body installs an arrival window.
        if self.pending_end || length <= self.distance {
            progress.finished = true;
            progress.position = end;
            if path.rotation.iter().any(|value| value.abs() > EPSILON) {
                progress.rotation = path.rotation;
            }
            return Ok(progress);
        }
        if z * z + x * x == 0. {
            self.pending_end = true;
            return Ok(progress);
        }

        let (direction, _) = segments::normalize([x, y, z, 0.]);
        let mut delta = std::array::from_fn(|i| direction[i] * self.speed * seconds);
        let remaining = std::array::from_fn(|i| end[i] - position[i]);
        if squared(delta).sqrt() >= squared(remaining).sqrt() {
            delta = remaining;
        }
        self.velocity = if seconds > 0. {
            let inverse = 1. / seconds;
            delta.map(|d| d * inverse)
        } else {
            [0.; 3]
        };
        progress.position = std::array::from_fn(|i| position[i] + delta[i]);
        progress.rotation = facing(delta, self.is_sim).unwrap_or(rotation);
        Ok(progress)
    }
}

#[cfg(test)]
mod tests;
