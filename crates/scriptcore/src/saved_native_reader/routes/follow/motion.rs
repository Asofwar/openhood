//! One body activation owns both projection caches for its current path.
//! See docs/scriptcore/RouteVehicleMotion.md and docs/scriptcore/RouteMotion.md.

use super::{
    route_animation::{Animation, Ask},
    Body, Reader, RoutingPath, Unsupported,
};
use crate::route_search::planner::path::{advance::Cursor, segments};
use crate::saved_world_routing::rails::Journey;
use crate::sim_frame::SimSampleV1;
use oh_world::native_objects::{rotate_vector, slot_rotation, NativeTransform};

mod animated;
pub(super) mod obstacles;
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
pub(super) fn orientation([dx, dy, dz]: [f32; 3]) -> [f32; 4] {
    let ([x, y, z, _], _) = segments::normalize([dx, dy, dz, 0.]);
    let right = [z, 0., -x];
    let up = [-x * y, z * z + x * x, -z * y];
    slot_rotation(right, up, [x, y, z])
}

#[derive(Clone)]
pub(super) struct Motion {
    pub(super) cursor: Cursor,
    drive: Drive,
    retained: Option<Box<animated::Animated>>,
}

#[derive(Clone)]
enum Drive {
    Vehicle(vehicle::Vehicle),
    Simple(simple::Simple),
    Animated(Box<animated::Animated>),
    Rail(Option<Box<Journey>>),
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
    pub(super) fn new(
        body: Body,
        animation: &Animation,
        options: u64,
    ) -> Result<Self, Unsupported> {
        let prediction = || prediction::Prediction::new(animation, options);
        let drive = match body {
            Body::Bicycle | Body::Car | Body::Paddleboat => Drive::Vehicle(vehicle::Vehicle::new(
                body,
                animation.speed,
                animation.acceleration,
                (body == Body::Paddleboat).then(prediction),
            )),
            Body::Simple => Self::simple(animation, options),
            Body::Animated => Drive::Animated(Box::new(animated::Animated::new(
                animation.timeline()?,
                animation.animated_rear(),
                options,
                prediction(),
            ))),
            Body::Rail => Drive::Rail(None),
        };
        Ok(Self {
            cursor: Cursor::default(),
            drive,
            retained: None,
        })
    }

    fn simple(animation: &Animation, options: u64) -> Drive {
        Drive::Simple(simple::Simple::new(
            animation.speed,
            animation.rear(),
            Some(prediction::Prediction::new(animation, options)),
        ))
    }

    pub(super) fn refresh_clearance(&mut self, reader: &Reader, guid: u64) {
        let Some(settings) = reader.world.vehicle_route_settings(guid) else {
            return;
        };
        if let Some(body) = self.track() {
            body.replans = settings.avoidance.handle_obstructions;
        }
        let prediction = match &mut self.drive {
            Drive::Simple(body) => body.prediction.as_mut(),
            Drive::Animated(body) => Some(&mut body.prediction),
            Drive::Vehicle(body) => body.prediction.as_mut(),
            Drive::Rail(_) => None,
        };
        for field in prediction
            .into_iter()
            .chain(self.retained.as_mut().map(|body| &mut body.prediction))
        {
            field.range(settings.avoidance.range_scale);
            if let Some(shape) = settings.avoidance.clearance {
                field.clearance(shape);
            }
        }
    }

    pub(super) fn has_retained_body(&self) -> bool {
        self.retained.is_some()
    }

    pub(super) fn update_animation(&mut self, animation: &Animation) -> Result<(), Unsupported> {
        if let Some(body) = self.track() {
            body.update_animation(animation)?;
        }
        match &mut self.drive {
            Drive::Simple(simple) => simple.update_animation(animation),
            Drive::Vehicle(vehicle) => vehicle.update_animation(animation),
            Drive::Animated(_) | Drive::Rail(_) => {}
        }
        Ok(())
    }

    pub(super) fn hide(&self, animation: &Animation, options: u64, retain: bool) -> Self {
        let retained = match &self.drive {
            Drive::Animated(body) if retain => Some(body.clone()),
            _ => None,
        };
        let mut motion = Self {
            cursor: self.cursor,
            drive: Self::simple(animation, options),
            retained,
        };
        motion.resume_at(self.distance());
        motion
    }

    pub(super) fn show(
        &self,
        animation: &Animation,
        options: u64,
        path: &RoutingPath,
        position: [f32; 3],
    ) -> Result<Self, Unsupported> {
        let mut next = if let Some(mut body) = self.retained.clone() {
            body.timeline.restore();
            Self {
                cursor: self.cursor,
                drive: Drive::Animated(body),
                retained: None,
            }
        } else {
            let mut motion = Self::new(Body::Animated, animation, options)?;
            motion.cursor = self.cursor;
            motion
        };
        let mut distance = self.distance();
        if self
            .retained
            .as_ref()
            .is_some_and(|body| !body.timeline.playing())
        {
            distance = distance.max(next.cursor.distance_at(path, position)?);
        }
        next.resume_at(distance);
        Ok(next)
    }

    pub(super) fn timeline(&self) -> Option<&super::route_animation::Timeline> {
        match &self.drive {
            Drive::Animated(body) => Some(&body.timeline),
            _ => self.retained.as_ref().map(|body| &body.timeline),
        }
    }

    fn track(&mut self) -> Option<&mut animated::Animated> {
        match &mut self.drive {
            Drive::Animated(body) => Some(body),
            _ => self.retained.as_deref_mut(),
        }
    }

    pub(super) fn take_samples(&mut self) -> Option<Vec<SimSampleV1>> {
        self.track()?.samples.take()
    }

    pub(super) fn take_events(&mut self) -> Vec<super::route_animation::Heard> {
        self.track()
            .map(|body| body.timeline.take_events())
            .unwrap_or_default()
    }

    pub(super) fn reconcile(&mut self, owned: bool) {
        if !owned {
            if let Some(body) = self.track().filter(|body| body.timeline.playing()) {
                body.timeline.interrupted();
            }
        }
    }

    /// The step was not taken: the scripts have to be asked first.
    pub(super) fn question(&self) -> Option<Ask> {
        match &self.drive {
            Drive::Animated(body) => body.timeline.question(),
            _ => None,
        }
    }

    /// The scripts forbade the last turn or step.
    pub(super) fn refused(&self) -> bool {
        matches!(&self.drive, Drive::Animated(body) if body.timeline.refused())
    }

    pub(super) fn goal(&self, path: &RoutingPath) -> Result<[f32; 3], Unsupported> {
        match &self.drive {
            Drive::Animated(body) => body.goal(path),
            _ => Err(Unsupported),
        }
    }

    pub(super) fn reply(&mut self, ask: Ask, allowed: bool) {
        if let Some(body) = self.track() {
            body.timeline.reply(ask, allowed);
        }
    }

    pub(super) fn detached_idle(&self) -> bool {
        self.retained
            .as_ref()
            .is_some_and(|body| !body.timeline.playing())
    }

    pub(super) fn setup(&mut self, reader: &Reader, guid: u64) -> Result<(), Unsupported> {
        match &mut self.drive {
            Drive::Vehicle(vehicle) => vehicle.setup(reader, guid),
            Drive::Simple(simple) => simple.setup(reader, guid),
            Drive::Animated(body) => body.setup(reader, guid),
            Drive::Rail(ride) => {
                let rails = &reader.routing.as_ref().ok_or(Unsupported)?.rails;
                let stations = reader.world.rail_indices(guid).ok_or(Unsupported)?;
                *ride = Some(Box::new(
                    rails
                        .journey(stations, reader.world.rail_clock(guid))
                        .ok_or(Unsupported)?,
                ));
                Ok(())
            }
        }
    }

    /// Replacing a body leaves the path's saved projection intact.
    pub(super) fn resume_at(&mut self, distance: f32) {
        match &mut self.drive {
            Drive::Simple(simple) => simple.resume_at(distance),
            Drive::Vehicle(vehicle) => vehicle.resume_at(distance),
            Drive::Animated(body) => body.distance = distance,
            Drive::Rail(ride) => {
                if let Some(r) = ride {
                    r.distance = distance;
                }
            }
        }
    }

    /// The point of the body at `pose` from which its controller looks ahead.
    /// Only a paddle boat looks from its front.
    pub(super) fn reference(&self, pose: NativeTransform) -> [f32; 3] {
        let Drive::Vehicle(vehicle) = &self.drive else {
            return pose.position;
        };
        let ahead = rotate_vector(pose.rotation, [0., 0., vehicle.forecast_offset()]);
        std::array::from_fn(|i| pose.position[i] + ahead[i])
    }

    pub(super) fn velocity(&self) -> [f32; 3] {
        match &self.drive {
            Drive::Simple(body) => body.velocity,
            Drive::Animated(body) => body.velocity,
            Drive::Vehicle(body) => body.velocity,
            Drive::Rail(r) => r.as_ref().map_or([0.; 3], |r| r.velocity),
        }
    }

    pub(super) fn distance(&self) -> f32 {
        match &self.drive {
            Drive::Simple(simple) => simple.distance(),
            Drive::Vehicle(vehicle) => vehicle.distance(),
            Drive::Animated(body) => body.distance,
            Drive::Rail(r) => r.as_ref().map_or(0., |r| r.distance),
        }
    }

    /// Vehicle and animated controllers sample the path before body integration,
    /// including before the front is first projected onto it.
    pub(super) fn controller_index(&mut self, path: &RoutingPath) -> Result<usize, Unsupported> {
        if !matches!(
            self.drive,
            Drive::Vehicle(_) | Drive::Animated(_) | Drive::Rail(_)
        ) {
            return Err(Unsupported);
        }
        Ok(self.cursor.pose_at(path, self.distance())?.index)
    }

    pub(super) fn rail_clock(&self) -> Option<(u8, f32)> {
        if let Drive::Rail(Some(r)) = &self.drive {
            Some(r.clock())
        } else {
            None
        }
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
            Drive::Simple(simple) => {
                if let Some(body) = &mut self.retained {
                    body.samples = body.timeline.hidden(seconds)?;
                }
                simple.step(cursor, path, seconds, stop, position, rotation)
            }
            Drive::Animated(body) => body.step(cursor, path, seconds, stop, position, rotation),
            Drive::Rail(state) => {
                let train = state.as_mut().ok_or(Unsupported)?;
                let stopped = stop.is_some();
                let pose = if stopped {
                    None
                } else {
                    train.advance(seconds, rotation).ok_or(Unsupported)?
                };
                let finished = pose.is_none() && !stopped;
                let (position, rotation) =
                    pose.map_or((position, rotation), |p| (p.position, p.rotation));
                if finished {
                    train.distance = path.length;
                } else if !stopped {
                    train.distance = cursor.distance_at(path, position)?;
                }
                Ok(Progress {
                    distance: train.distance,
                    projected: None,
                    stopped,
                    finished,
                    position,
                    rotation,
                })
            }
        }
    }
}
