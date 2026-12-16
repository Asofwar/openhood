//! Integrate distance at the front axle, then place the center of the body.

use super::{
    orientation, prediction::Prediction, squared, Body, Cursor, Progress, Reader, RoutingPath,
    Unsupported,
};
use crate::route_search::planner::path::segments;
use oh_formats::rig::Rig;
use oh_world::native_objects::{attachment::resting_bone_frame, rotate_vector};
use std::array::from_fn;

#[cfg(test)]
mod tests;

type Point = [f32; 3];

#[derive(Clone)]
pub(super) struct Vehicle {
    kind: Body,
    front_offset: f32,
    distance: Option<f32>,
    initial_distance: f32,
    speed: f32,
    pub(super) velocity: Point,
    limit: f32,
    acceleration: f32,
    pub(super) prediction: Option<Prediction>,
}

impl Vehicle {
    pub(super) fn new(
        kind: Body,
        limit: f32,
        acceleration: f32,
        prediction: Option<Prediction>,
    ) -> Self {
        Self {
            kind,
            front_offset: 2.,
            distance: None,
            initial_distance: 0.,
            speed: 0.,
            velocity: [0.; 3],
            limit,
            acceleration,
            prediction,
        }
    }

    pub(super) fn update_animation(&mut self, animation: &super::Animation) {
        self.limit = animation.speed;
        self.acceleration = animation.acceleration;
        if let Some(prediction) = &mut self.prediction {
            prediction.update_dimensions(animation);
        }
    }

    pub(super) fn setup(&mut self, reader: &Reader, guid: u64) -> Result<(), Unsupported> {
        if let Some(prediction) = &mut self.prediction {
            prediction.set_species(crate::saved_native_reader::steering_flags(guid)?);
        }
        // With no animation rig the body keeps its four-meter default base.
        if !reader.animation_rigs.contains_key(&guid) && !reader.dynamic.contains_key(&guid) {
            return Ok(());
        }
        let source = crate::saved_native_reader::rig_source(reader, guid).ok_or(Unsupported)?;
        let Some((_, bytes)) = source
            .rig_bytes(crate::object_factory::saved_or_catalog)
            .map_err(|_| Unsupported)?
        else {
            return Ok(());
        };
        let rig = oh_formats::rig::parse(&bytes).map_err(|_| Unsupported)?;
        self.front_offset = wheelbase(self.kind, &rig)? * 0.5;
        Ok(())
    }

    pub(super) fn resume_at(&mut self, distance: f32) {
        self.initial_distance = distance;
    }

    pub(super) fn distance(&self) -> f32 {
        self.distance.unwrap_or(self.initial_distance)
    }

    pub(super) fn forecast_offset(&self) -> f32 {
        if self.kind == Body::Paddleboat {
            if self.distance.is_some() {
                self.front_offset
            } else {
                2.
            }
        } else {
            0.
        }
    }

    pub(super) fn step(
        &mut self,
        cursor: &mut Cursor,
        path: &RoutingPath,
        seconds: f32,
        stop: Option<i32>,
        position: Point,
        rotation: [f32; 4],
    ) -> Result<Progress, Unsupported> {
        let offset = rotate_vector(rotation, [0., 0., self.front_offset]);
        let front = from_fn(|i| position[i] + offset[i]);
        if let Some(prediction) = &mut self.prediction {
            // The first controller tick precedes the body's rig setup.
            let reference = if self.distance.is_some() {
                front
            } else {
                let initial = rotate_vector(rotation, [0., 0., 2.]);
                from_fn(|i| position[i] + initial[i])
            };
            prediction.rebuild(
                cursor,
                path,
                self.distance.unwrap_or(self.initial_distance),
                reference,
                position,
            )?;
        }
        let distance = match self.distance {
            Some(distance) => distance,
            None => cursor.distance_at(path, front)?.max(self.initial_distance),
        };
        let mut progress = Progress {
            distance,
            projected: None,
            stopped: stop.is_some(),
            finished: false,
            position,
            rotation,
        };
        if progress.stopped {
            self.halt();
        } else if distance >= path.length {
            // The front arrived on a previous call. Correct the center by
            // half the remaining displacement once per update, even on a slope.
            progress.distance = path.length;
            let end = path.end_point().ok_or(Unsupported)?;
            let delta = from_fn(|i| end[i] - position[i]);
            if squared(delta).sqrt() <= 0.001 {
                self.halt();
                progress.finished = true;
            } else {
                progress.position = from_fn(|i| position[i] + delta[i] * 0.5);
                self.speed *= 0.5;
            }
        } else {
            let speed = (self.speed + self.acceleration * seconds)
                .max(0.)
                .min(self.limit);
            let step = speed * seconds;
            progress.distance = (distance + step).min(path.length);
            let target = cursor.pose_at(path, progress.distance)?.position;
            let target = self
                .prediction
                .as_ref()
                .and_then(|p| p.target(step))
                .unwrap_or(target);
            let [x, y, z] = std::array::from_fn(|i| target[i] - front[i]);
            let (direction, _) = segments::normalize([x, y, z, 0.]);
            self.velocity = from_fn(|i| direction[i] * speed);
            place(&mut progress, front, target, self.front_offset);
            self.speed = speed;
        }
        self.distance = Some(progress.distance);
        Ok(progress)
    }

    fn halt(&mut self) {
        self.speed = 0.;
        self.acceleration = 0.;
    }
}

fn place(pose: &mut Progress, front: Point, target: Point, offset: f32) {
    let delta = from_fn(|i| target[i] - front[i]);
    if squared(delta) == 0. {
        return;
    }
    // Preserve the rounding of the displacement before adding it back.
    let adjusted: Point = from_fn(|i| front[i] + delta[i]);
    let toward = from_fn(|i| adjusted[i] - pose.position[i]);
    if squared(toward) == 0. {
        return;
    }
    pose.rotation = orientation(toward);
    let [dx, dy, dz] = toward;
    let (back, _) = segments::normalize([-dx, -dy, -dz, 0.]);
    pose.position = from_fn(|i| adjusted[i] + back[i] * offset);
}

fn wheel_id(name: &str) -> u32 {
    name.bytes().fold(0x811c_9dc5_u32, |hash, byte| {
        hash.wrapping_mul(0x0100_0193) ^ u32::from(byte.to_ascii_lowercase())
    })
}

fn wheelbase(kind: Body, rig: &Rig<'_>) -> Result<f32, Unsupported> {
    let [front, rear] = match kind {
        Body::Bicycle => ["front_wheel_position", "rear_wheel_position"],
        Body::Car => ["front_L_wheelStructure", "rear_L_wheelStructure"],
        Body::Paddleboat => return Ok(1.),
        _ => return Err(Unsupported),
    }
    .map(wheel_id);
    if kind == Body::Bicycle
        && [front, rear]
            .iter()
            .any(|&id| !rig.bones.iter().any(|bone| bone.hash == id))
    {
        return Ok(1.);
    }
    let front = resting_bone_frame(rig, front).ok_or(Unsupported)?;
    let rear = resting_bone_frame(rig, rear).ok_or(Unsupported)?;
    Ok(squared(from_fn(|i| front[i][3] - rear[i][3])).sqrt())
}
