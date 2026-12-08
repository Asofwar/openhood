use std::time::Duration;

use anyhow::{ensure, Context, Result};
use glam::{Quat, Vec3};
use oh_anim::{demo, Clip, Playback, Pose, Skeleton, Transform};

use crate::navigation::{Location, Navigation, Route, RouteError};

mod feet;
use feet::{Foot, Leg};

const TICKS_PER_SECOND: u64 = 60;
const DT: f32 = 1. / TICKS_PER_SECOND as f32;
const WALK_SPEED: f32 = 1.25;
const STAIR_SPEED: f32 = 0.85;
const ACCEL: f32 = 3.5;
const DECEL: f32 = 4.;
const CYCLE_DISTANCE: f32 = 0.93;
const NANOS_PER_SECOND: u64 = 1_000_000_000;

/// State of the fixed-step movement controller.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WalkState {
    Idle,
    Starting,
    Walking,
    Stopping,
    Blocked,
}

/// Support diagnostics for one foot at a simulation tick.
#[derive(Clone, Copy, Default, Debug)]
pub struct FootContact {
    pub sole: Vec3,
    pub planted: bool,
    pub error: Option<f32>,
}

/// Authoritative movement and pose at the most recent tick.
pub struct WalkSample {
    pub position: Vec3,
    pub yaw: f32,
    pub level: u32,
    pub transition: Option<u32>,
    pub speed: f32,
    pub phase: f32,
    pub state: WalkState,
    pub failure: Option<RouteError>,
    pub pose: Pose,
    pub feet: [FootContact; 2],
}

/// Interpolated presentation state in world coordinates and its model-space skeleton pose.
pub struct WalkFrame {
    pub position: Vec3,
    pub yaw: f32,
    pub pose: Pose,
}

struct Path {
    route: Route,
    next: usize,
    remaining: f64,
    progress: f32,
}

impl Path {
    fn new(route: Route) -> Option<Self> {
        let points = route.waypoints();
        let remaining = points
            .windows(2)
            .map(|pair| {
                f64::from(
                    Vec3::from_array(pair[0].position).distance(Vec3::from_array(pair[1].position)),
                )
            })
            .sum::<f64>();
        (remaining > 0.).then_some(Self {
            route,
            next: 1,
            remaining,
            progress: 0.,
        })
    }

    fn landing(&self) -> Option<u32> {
        self.route.waypoints().get(self.next)?.transition
    }

    fn direction(&self, position: Vec3) -> Option<f32> {
        let to = Vec3::from_array(self.route.waypoints().get(self.next)?.position);
        let delta = to - position;
        (delta.x != 0. || delta.z != 0.).then(|| delta.x.atan2(delta.z))
    }
}

/// Follows navigation routes using the original Courtyard rig and animation clips.
pub struct Walker {
    skeleton: Skeleton,
    idle: Clip,
    walk: Clip,
    legs: [Leg; 2],
    foot_memory: [Foot; 2],
    hips: usize,
    current: WalkSample,
    previous: WalkFrame,
    path: Option<Path>,
    goal: Vec<Location>,
    replan_on_landing: bool,
    obstacle_revision: u64,
    remainder: u64,
    weight: f32,
    idle_clock: f32,
}

impl Walker {
    /// Creates the authored walker on a supported point of a lot.
    pub fn courtyard(nav: &Navigation, start: Location) -> Result<Self> {
        let skeleton = demo::skeleton()?;
        let idle = demo::clip(&skeleton, demo::Motion::Idle)?;
        let walk = demo::clip(&skeleton, demo::Motion::Walk)?;
        let legs = [
            Leg::new(&skeleton, [30, 31, 32])?,
            Leg::new(&skeleton, [40, 41, 42])?,
        ];
        let hips = skeleton.slot(10).context("missing Courtyard hips")?;
        let pose = skeleton.rest_pose()?;
        let point = nav.route(start, &[start])?.waypoints()[0].position;
        let position = Vec3::from_array(point);
        let current = WalkSample {
            position,
            yaw: 0.,
            level: start.level,
            transition: None,
            speed: 0.,
            phase: 0.,
            state: WalkState::Idle,
            failure: None,
            pose,
            feet: [FootContact::default(); 2],
        };
        let mut actor = Self {
            previous: WalkFrame {
                position,
                yaw: 0.,
                pose: current.pose.clone(),
            },
            skeleton,
            idle,
            walk,
            legs,
            hips,
            current,
            foot_memory: Default::default(),
            path: None,
            goal: Vec::new(),
            replan_on_landing: false,
            obstacle_revision: nav.obstacle_revision(),
            remainder: 0,
            weight: 0.,
            idle_clock: 0.,
        };
        actor.animate(nav)?;
        actor.previous.pose = actor.current.pose.clone();
        Ok(actor)
    }

    /// Skeleton used by the model skinning palette.
    pub fn skeleton(&self) -> &Skeleton {
        &self.skeleton
    }

    /// Most recent simulation state, including foot contact error.
    pub fn current(&self) -> &WalkSample {
        &self.current
    }

    /// Indicates motion or a pose transition that still needs simulation ticks.
    pub fn needs_ticks(&self) -> bool {
        self.current.speed > 0.
            || self.weight > 0.
            || (self.path.is_some() && !self.goal.is_empty() && self.current.failure.is_none())
    }

    /// Changes the goal without restarting the gait. A walker on a transition replans at its landing.
    pub fn set_goal(&mut self, nav: &Navigation, goals: &[Location]) -> Result<(), RouteError> {
        if goals.is_empty() && self.current.transition.is_some() {
            return Err(RouteError::InvalidEndpoint);
        }
        self.goal.clear();
        self.goal.extend_from_slice(goals);
        if self.current.transition.is_some() && self.path.is_some() && !goals.is_empty() {
            self.replan_on_landing = true;
            return Ok(());
        }
        self.obstacle_revision = nav.obstacle_revision();
        self.plan(nav)
    }

    /// Brakes along the remaining path and blends to idle.
    pub fn stop(&mut self) {
        self.goal.clear();
        self.replan_on_landing = false;
        if self.current.transition.is_none() {
            self.current.failure = None;
        }
    }

    /// Advances integer 60 Hz ticks from presentation time without accumulating floating-point drift.
    pub fn advance(&mut self, nav: &Navigation, elapsed: Duration) -> Result<()> {
        ensure!(
            elapsed <= Duration::from_secs(1),
            "locomotion update exceeds one second"
        );
        let units = self.remainder + elapsed.as_nanos() as u64 * TICKS_PER_SECOND;
        for _ in 0..units / NANOS_PER_SECOND {
            self.tick(nav)?;
        }
        self.remainder = units % NANOS_PER_SECOND;
        Ok(())
    }

    /// Interpolates the two most recent samples for GPU skinning.
    pub fn frame(&self) -> Result<WalkFrame> {
        let alpha = self.remainder as f32 / NANOS_PER_SECOND as f32;
        Ok(WalkFrame {
            position: self.previous.position.lerp(self.current.position, alpha),
            yaw: self.previous.yaw + angle_delta(self.current.yaw, self.previous.yaw) * alpha,
            pose: self
                .skeleton
                .evaluate(&blend(&self.previous.pose, &self.current.pose, alpha))?,
        })
    }

    fn plan(&mut self, nav: &Navigation) -> Result<(), RouteError> {
        let p = self.current.position;
        let start = Location::new(self.current.level, [p.x, p.z]);
        match nav.route(start, &self.goal) {
            Ok(route) => {
                self.path = Path::new(nav.smooth_route(route));
                self.current.failure = None;
                if self.path.is_none() {
                    self.goal.clear();
                }
                Ok(())
            }
            Err(error) => {
                self.current.failure = Some(error);
                self.path = None;
                // Invalid targets cannot recover through a later obstacle change.
                if error == RouteError::InvalidEndpoint {
                    self.goal.clear();
                }
                Err(error)
            }
        }
    }

    /// Advances one fixed simulation tick.
    pub fn tick(&mut self, nav: &Navigation) -> Result<()> {
        self.previous = WalkFrame {
            position: self.current.position,
            yaw: self.current.yaw,
            pose: self.current.pose.clone(),
        };
        if self.obstacle_revision != nav.obstacle_revision() {
            self.obstacle_revision = nav.obstacle_revision();
            let open = self
                .path
                .as_ref()
                .is_some_and(|path| nav.route_is_open(&path.route, path.next - 1));
            if self.current.transition.is_some() {
                self.current.failure = (!open).then_some(RouteError::Isolated);
            } else if !open && !self.goal.is_empty() {
                let _ = self.plan(nav);
            } else if !open && self.path.is_some() {
                self.path = None;
            }
        }
        let requested = if self.current.failure.is_some() || self.goal.is_empty() {
            0.
        } else if let Some(path) = &self.path {
            let limit = if path.landing().is_some() {
                STAIR_SPEED
            } else {
                WALK_SPEED
            };
            let reaction = DECEL * DT;
            let brake_speed =
                (reaction * reaction + 2. * DECEL * path.remaining as f32).sqrt() - reaction;
            limit.min(brake_speed)
        } else {
            0.
        };
        let old_speed = self.current.speed;
        let speed = approach(
            old_speed,
            requested,
            if old_speed < requested { ACCEL } else { DECEL } * DT,
        );
        let mut traveled = 0.;
        if self.current.failure.is_none() {
            if let Some(path) = &self.path {
                if let Some(yaw) = path.direction(self.current.position) {
                    self.current.yaw += angle_delta(yaw, self.current.yaw).clamp(-9. * DT, 9. * DT);
                }
                let distance = if !self.goal.is_empty() && path.remaining < 0.002 {
                    0.002
                } else {
                    (old_speed + speed) * 0.5 * DT
                };
                traveled = self.follow(nav, distance);
            }
        }
        self.current.speed = if traveled > 0. && self.path.is_some() {
            speed
        } else {
            0.
        };
        self.current.phase = (self.current.phase + traveled / CYCLE_DISTANCE).rem_euclid(1.);
        let desired_weight = (speed / 0.7).clamp(0., 1.);
        self.weight = approach(
            self.weight,
            if traveled > 0. { desired_weight } else { 0. },
            5.5 * DT,
        );
        self.current.state = if self.current.failure.is_some() {
            WalkState::Blocked
        } else if requested == 0. || self.path.is_none() {
            if self.weight > 0. {
                WalkState::Stopping
            } else {
                WalkState::Idle
            }
        } else if self.weight < 0.98 && speed >= old_speed {
            WalkState::Starting
        } else if speed < old_speed {
            WalkState::Stopping
        } else {
            WalkState::Walking
        };
        if self.current.speed == 0. && self.goal.is_empty() && self.current.transition.is_none() {
            self.path = None;
        }
        self.idle_clock = (self.idle_clock + DT).rem_euclid(self.idle.duration());
        self.animate(nav)
    }

    fn follow(&mut self, nav: &Navigation, mut distance: f32) -> f32 {
        let mut traveled = 0.;
        while distance > 0. {
            let Some(path) = self.path.as_mut() else {
                break;
            };
            let Some(point) = path.route.waypoints().get(path.next) else {
                break;
            };
            let target = Vec3::from_array(point.position);
            let from = Vec3::from_array(path.route.waypoints()[path.next - 1].position);
            let length = from.distance(target);
            let left = (length - path.progress).max(0.);
            let step = distance.min(left);
            path.remaining = (path.remaining - f64::from(step)).max(0.);
            traveled += step;
            distance -= step;
            if step < left {
                path.progress += step;
                self.current.position = from.lerp(target, path.progress / length);
                self.current.transition = point.transition;
                break;
            }
            self.current.position = target;
            self.current.level = point.level;
            self.current.transition = None;
            path.next += 1;
            path.progress = 0.;
            if point.transition.is_some() && self.replan_on_landing {
                self.replan_on_landing = false;
                let _ = self.plan(nav);
                break;
            }
            if path.next == path.route.waypoints().len() {
                self.path = None;
                self.goal.clear();
            }
        }
        traveled
    }

    fn animate(&mut self, nav: &Navigation) -> Result<()> {
        let idle = self
            .idle
            .sample(&self.skeleton, self.idle_clock, Playback::Loop)?;
        let walk = self.walk.sample(
            &self.skeleton,
            self.current.phase * self.walk.duration(),
            Playback::Loop,
        )?;
        let mut local = blend(&idle, &walk, self.weight);
        self.current.feet = feet::place(nav, self, &mut local)?;
        self.current.pose = self.skeleton.evaluate(&local)?;
        for (leg, contact) in self.legs.iter().zip(&mut self.current.feet) {
            let leg_position = self.current.pose.world()[leg.slots[2]].transform_point3(Vec3::ZERO);
            let rotation = Quat::from_rotation_y(self.current.yaw);
            contact.sole = self.current.position + rotation * leg_position - Vec3::Y * leg.sole;
            let xz = [contact.sole.x, contact.sole.z];
            let height = self.current.transition.map_or_else(
                || nav.surface_height(Location::new(self.current.level, xz)),
                |id| nav.transition_height(id, xz),
            );
            contact.error = height.map(|height| (contact.sole.y - height).abs());
            contact.planted &= contact.error.is_some();
        }
        Ok(())
    }
}

fn blend(a: &Pose, b: &Pose, weight: f32) -> Vec<Transform> {
    a.local()
        .iter()
        .zip(b.local())
        .map(|(a, b)| Transform {
            rotation: a.rotation.slerp(b.rotation, weight),
            translation: a.translation.lerp(b.translation, weight),
            scale: a.scale.lerp(b.scale, weight),
        })
        .collect()
}

fn approach(value: f32, target: f32, step: f32) -> f32 {
    value + (target - value).clamp(-step, step)
}

fn angle_delta(target: f32, current: f32) -> f32 {
    (target - current + std::f32::consts::PI).rem_euclid(std::f32::consts::TAU)
        - std::f32::consts::PI
}
