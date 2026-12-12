//! One body activation owns both projection caches for its current path.
//! See docs/scriptcore/RouteVehicleMotion.md and docs/scriptcore/RouteMotion.md.

use super::{route_animation::Animation, Body, Reader, RoutingPath, Unsupported};
use crate::route_search::planner::path::{advance::Cursor, segments};
use oh_world::native_objects::slot_rotation;

mod prediction;
mod simple;
#[cfg(test)]
mod tests;
mod vehicle;

fn squared([x, y, z]: [f32; 3]) -> f32 {
    z * z + y * y + x * x
}

/// Face a nonzero direction. On a slope the two cross products retain
/// their lengths when the basis is converted to a quaternion.
fn orientation([dx, dy, dz]: [f32; 3]) -> [f32; 4] {
    let ([x, y, z, _], _) = segments::normalize([dx, dy, dz, 0.]);
    let right = [z, 0., -x];
    let up = [-x * y, z * z + x * x, -z * y];
    slot_rotation(right, up, [x, y, z])
}

#[derive(Clone)]
pub(super) struct Motion {
    pub(super) cursor: Cursor,
    drive: Drive,
}

#[derive(Clone)]
enum Drive {
    Vehicle(vehicle::Vehicle),
    Simple(simple::Simple),
    Animated,
    Rail,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Progress {
    /// Absolute path distance of the tracking point.
    pub(super) distance: f32,
    /// The simple controller reports its segment during the step.
    pub(super) projected: Option<usize>,
    /// Explicit stop and normal arrival produce distinct notifications.
    pub(super) stopped: bool,
    pub(super) finished: bool,
    pub(super) position: [f32; 3],
    pub(super) rotation: [f32; 4],
}

impl Motion {
    pub(super) fn new(body: Body, animation: &Animation, options: u64) -> Self {
        let prediction = || prediction::Prediction::new(animation, options);
        let drive = match body {
            Body::Bicycle | Body::Car | Body::Paddleboat => Drive::Vehicle(vehicle::Vehicle::new(
                body,
                animation.speed,
                animation.acceleration,
                (body == Body::Paddleboat).then(prediction),
            )),
            Body::Simple => Drive::Simple(simple::Simple::new(
                animation.speed,
                animation.rear(),
                Some(prediction()),
            )),
            Body::Animated => Drive::Animated,
            Body::Rail => Drive::Rail,
        };
        Self {
            cursor: Cursor::default(),
            drive,
        }
    }

    pub(super) fn setup(&mut self, reader: &Reader, guid: u64) -> Result<(), Unsupported> {
        match &mut self.drive {
            Drive::Vehicle(vehicle) => vehicle.setup(reader, guid),
            Drive::Simple(simple) => simple.setup(reader, guid),
            Drive::Animated | Drive::Rail => Err(Unsupported),
        }
    }

    /// Replacing a body leaves the path's saved projection intact.
    pub(super) fn resume_at(&mut self, distance: f32) {
        match &mut self.drive {
            Drive::Simple(simple) => simple.resume_at(distance),
            Drive::Vehicle(vehicle) => vehicle.resume_at(distance),
            Drive::Animated | Drive::Rail => {}
        }
    }

    pub(super) fn distance(&self) -> f32 {
        match &self.drive {
            Drive::Simple(simple) => simple.distance(),
            Drive::Vehicle(vehicle) => vehicle.distance(),
            // Setup rejects these bodies before they accumulate distance.
            Drive::Animated | Drive::Rail => 0.,
        }
    }

    /// The vehicle controller samples the path before body integration,
    /// including before the front is first projected onto it.
    pub(super) fn controller_index(&mut self, path: &RoutingPath) -> Result<usize, Unsupported> {
        if !matches!(self.drive, Drive::Vehicle(_)) {
            return Err(Unsupported);
        }
        Ok(self.cursor.pose_at(path, self.distance())?.index)
    }

    pub(super) fn step(
        &mut self,
        path: &RoutingPath,
        seconds: f32,
        stop: Option<i32>,
        position: [f32; 3],
        rotation: [f32; 4],
    ) -> Result<Progress, Unsupported> {
        if path.nodes.is_empty() {
            return Err(Unsupported);
        }
        let cursor = &mut self.cursor;
        match &mut self.drive {
            Drive::Vehicle(vehicle) => {
                vehicle.step(cursor, path, seconds, stop, position, rotation)
            }
            Drive::Simple(simple) => simple.step(cursor, path, seconds, stop, position, rotation),
            Drive::Animated | Drive::Rail => Err(Unsupported),
        }
    }
}
