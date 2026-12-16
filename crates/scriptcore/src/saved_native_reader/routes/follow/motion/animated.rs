//! Drive a visible follower by the root transformation of its playing track.

use super::{
    orientation, prediction::Prediction, squared, Cursor, Progress, Reader, RoutingPath,
    Unsupported,
};
use crate::{
    saved_native_reader::route_animation::{Request, Timeline},
    sim_frame::SimSampleV1,
};
use oh_world::native_objects::{rotate_vector, NativeTransform};

type Point = [f32; 3];
type Rotation = [f32; 4];
const FORWARD: Point = [0., 0., 1.];
const KEEP_REAR: u64 = 1 << 45;
const NO_CORRECTIONS: u64 = 1 << 49;

#[derive(Clone)]
pub(super) struct Animated {
    pub(super) timeline: Timeline,
    pub(super) distance: f32,
    pub(super) velocity: Point,
    pub(super) samples: Option<Vec<SimSampleV1>>,
    pub(super) prediction: Prediction,
    rear: f32,
    options: u64,
}

fn angle([x, _, z]: Point, [dx, _, dz]: Point) -> f32 {
    let norm = ((x * x + z * z) * (dx * dx + dz * dz)).sqrt();
    if norm <= f32::EPSILON {
        return 0.;
    }
    let cos = ((z * dz + x * dx) / norm).clamp(-1., 1.);
    let radians = f64::from(cos).acos() as f32;
    if z * dx - x * dz < 0. {
        -radians
    } else {
        radians
    }
}

fn face(from: Rotation, dir: Point, seconds: f32, limited: bool) -> Rotation {
    if dir[0] * dir[0] + dir[2] * dir[2] <= 0.003 {
        return from;
    }
    let mut target = orientation(dir);
    let [a, b, c, d] = std::array::from_fn(|i| from[i] * target[i]);
    let dot = d + c + b + a;
    if dot < 0. {
        target = target.map(|v| -v);
    }
    let scale = if limited {
        let facing = rotate_vector(from, FORWARD);
        let unit = |v: Point| {
            let gain = crate::estimates::inverse_sqrt(squared(v), 1);
            v.map(|c| c * gain)
        };
        let [x, y, z] = unit(facing);
        let [dx, dy, dz] = unit(dir);
        let cos = (z * dz + y * dy + x * dx).clamp(-1., 1.);
        let radians = f64::from(cos).acos() as f32;
        let lower = 135f32.to_radians();
        let upper = 135.001f32.to_radians();
        let transition = ((radians - lower) / (upper - lower)).clamp(0., 1.);
        let rate = (450. + (100_000. - 450.) * transition).to_radians();
        let allowed = seconds * rate;
        if allowed > 0. && allowed < radians {
            allowed / radians
        } else {
            1.
        }
    } else {
        1.
    };
    let q: Rotation = std::array::from_fn(|i| from[i] + (target[i] - from[i]) * scale);
    let [a, b, c, d] = q.map(|v| v * v);
    let norm = (d + c + b + a).sqrt();
    if norm <= f32::EPSILON {
        from
    } else {
        q.map(|v| v / norm)
    }
}

fn terminal(path: &RoutingPath) -> Option<Rotation> {
    path.rotation
        .iter()
        .any(|v| v.abs() > super::super::EPSILON)
        .then_some(path.rotation)
}

impl Animated {
    pub(super) fn new(timeline: Timeline, rear: f32, options: u64, prediction: Prediction) -> Self {
        Self {
            timeline,
            rear,
            options,
            prediction,
            distance: 0.,
            velocity: [0.; 3],
            samples: None,
        }
    }

    pub(super) fn update_animation(
        &mut self,
        animation: &super::Animation,
    ) -> Result<(), Unsupported> {
        self.timeline.retarget(animation.timeline()?);
        self.rear = animation.animated_rear();
        self.prediction.update_dimensions(animation);
        Ok(())
    }

    pub(super) fn setup(&mut self, reader: &Reader, guid: u64) -> Result<(), Unsupported> {
        reader
            .components
            .get(&guid)
            .and_then(|c| c.samples())
            .ok_or(Unsupported)?;
        self.prediction
            .set_species(crate::saved_native_reader::steering_flags(guid)?);
        Ok(())
    }

    fn facing(&self, direction: Point) -> Point {
        if self.timeline.backwards() {
            direction.map(|v| -v)
        } else {
            direction
        }
    }

    fn request(
        &self,
        path: &RoutingPath,
        position: Point,
        rotation: Rotation,
        stop: Option<i32>,
    ) -> Result<Request, Unsupported> {
        let target = (path.length - self.rear).max(0.);
        let remaining = (target - self.distance).max(0.);
        let forward = rotate_vector(rotation, FORWARD);
        let mut req = Request {
            remaining,
            stop,
            ..Default::default()
        };
        if let Some(node) = path
            .nodes
            .iter()
            .find(|n| n.start_distance + n.length > self.distance + 0.005)
        {
            let [dx, dy, dz, _] = node.direction;
            req.initial_turn = angle(forward, self.facing([dx, dy, dz]));
        }
        if self.options & NO_CORRECTIONS == 0 && stop.is_none() {
            let end = if self.rear > 0. {
                path.pose_at(target)?.position
            } else {
                path.end_point().ok_or(Unsupported)?
            };
            let delta = [end[0] - position[0], 0., end[2] - position[2]];
            req.step = squared(delta).sqrt();
            req.heading = angle(forward, delta);
            if let Some(rotation) = terminal(path) {
                req.final_turn = angle(forward, rotate_vector(rotation, FORWARD));
            }
        }
        Ok(req)
    }

    fn along(
        &mut self,
        cursor: &mut Cursor,
        path: &RoutingPath,
        length: f32,
    ) -> Result<(Point, Point), Unsupported> {
        let (position, direction) = if let Some((point, direction)) = self.prediction.travel(length)
        {
            let along = cursor.distance_at(path, point)?;
            self.distance = along.max(self.distance + length * 0.5).min(path.length);
            (point, direction)
        } else {
            self.distance = (self.distance + length).min(path.length);
            let pose = cursor.pose_at(path, self.distance)?;
            (pose.position, pose.direction)
        };
        Ok((position, self.facing(direction)))
    }

    pub(super) fn step(
        &mut self,
        cursor: &mut Cursor,
        path: &RoutingPath,
        seconds: f32,
        stop: Option<i32>,
        position: Point,
        rotation: Rotation,
    ) -> Result<Progress, Unsupported> {
        self.prediction
            .rebuild(cursor, path, self.distance, position, position)?;
        let mut progress = Progress {
            position,
            rotation,
            distance: self.distance,
            projected: None,
            finished: false,
            stopped: false,
        };
        let request = self.request(path, position, rotation, stop)?;
        let Some(frame) = self.timeline.frame(request, seconds)? else {
            progress.finished = stop.is_none();
            progress.stopped = stop.is_some();
            if progress.finished && self.options & KEEP_REAR == 0 {
                progress.position = path.end_point().ok_or(Unsupported)?;
                progress.rotation = terminal(path).unwrap_or(rotation);
            }
            return Ok(progress);
        };
        // The animation component reports its own world-space root
        // motion before Steering projects the body back onto the path.
        self.velocity = if seconds > 0. {
            let inverse = 1. / seconds;
            rotate_vector(rotation, frame.local().0).map(|d| d * inverse)
        } else {
            [0.; 3]
        };
        match frame.path_distance() {
            Some(length) if length > 0. => {
                let (point, dir) = self.along(cursor, path, length)?;
                progress.position = point;
                progress.rotation = face(rotation, dir, seconds, self.timeline.limited_turn());
                progress.distance = self.distance;
            }
            _ => {
                let parent = NativeTransform {
                    position,
                    rotation,
                    parent: None,
                };
                let (position, rotation) = frame.local();
                let moved = parent.compose_child(NativeTransform {
                    position,
                    rotation,
                    parent: None,
                });
                progress.position = moved.position;
                progress.rotation = moved.rotation;
            }
        }
        self.samples = Some(frame.samples);
        Ok(progress)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_turn_limit_uses_the_forward_vector_and_does_not_slow_animals() {
        let identity = [0., 0., 0., 1.];
        let yaw = [1., 0., 0.];
        let human = face(identity, yaw, 1. / 30., true);
        let animal = face(identity, yaw, 1. / 30., false);
        let dir = |q| rotate_vector(q, FORWARD);
        assert!(dir(human)[0] > 0. && dir(human)[2] > 0.);
        assert!((dir(animal)[0] - 1.).abs() < 1e-5);
        let roll = [0., 0., 1., 0.];
        assert_eq!(face(roll, FORWARD, 1. / 30., true), identity);
    }
}
