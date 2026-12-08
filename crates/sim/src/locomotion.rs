use std::time::Duration;

use anyhow::{ensure, Context, Result};
use glam::{Quat, Vec2, Vec3};
use oh_anim::{demo, Clip, Playback, Pose, Skeleton, Transform};

use crate::navigation::{Location, Navigation, Route, RouteError};

mod checkpoint;
mod feet;
pub(crate) use checkpoint::WalkerCheckpoint;
use feet::{Foot, Leg};

pub(crate) const TICKS_PER_SECOND: u64 = 60;
const DT: f32 = 1. / TICKS_PER_SECOND as f32;
const WALK_SPEED: f32 = 1.25;
const STAIR_SPEED: f32 = 0.85;
const ACCEL: f32 = 3.5;
const DECEL: f32 = 4.;
const CYCLE_DISTANCE: f32 = 0.93;
const NANOS_PER_SECOND: u64 = 1_000_000_000;

#[derive(Clone, Copy, Default, serde::Serialize, serde::Deserialize)]
pub(crate) struct TickClock(u64);

impl TickClock {
    pub(crate) fn steps(&mut self, elapsed: Duration) -> Result<u64> {
        ensure!(
            elapsed <= Duration::from_secs(1),
            "simulation update exceeds one second"
        );
        let units = self.0 + elapsed.as_nanos() as u64 * TICKS_PER_SECOND;
        self.0 = units % NANOS_PER_SECOND;
        Ok(units / NANOS_PER_SECOND)
    }

    pub(crate) fn alpha(&self) -> f32 {
        self.0 as f32 / NANOS_PER_SECOND as f32
    }

    pub(crate) fn valid(self) -> bool {
        self.0 < NANOS_PER_SECOND
    }
}

/// State of the fixed-step movement controller.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum WalkState {
    Idle,
    Starting,
    Walking,
    Stopping,
    Blocked,
}

/// Support diagnostics for one foot at a simulation tick.
#[derive(Clone, Copy, Default, Debug, serde::Serialize, serde::Deserialize)]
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
    /// Feet crossing the start of support during this tick.
    pub footfalls: [bool; 2],
}

/// Interpolated presentation state in world coordinates and its model-space skeleton pose.
pub struct WalkFrame {
    pub position: Vec3,
    pub yaw: f32,
    pub pose: Pose,
}

/// Progress along the current smoothed route.
#[derive(Clone, Copy, Debug)]
pub struct RouteProgress {
    pub segment: usize,
    pub segments: usize,
    pub remaining_m: f64,
}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
struct Path {
    route: Route,
    next: usize,
    remaining: f64,
    progress: f32,
}

struct Gesture {
    clip: Clip,
    motion: demo::Motion,
    duration: u16,
    tick: u16,
    cancelled: Option<u8>,
    offset: Vec3,
}

impl Gesture {
    fn progress(&self) -> f32 {
        let ramp = (f32::from(self.duration) * 0.24).max(1.);
        (f32::from(self.tick.min(self.duration - self.tick)) / ramp).clamp(0., 1.)
    }

    fn weight(&self) -> f32 {
        (4. * self.progress()).min(1.) * self.cancelled.map_or(1., |ticks| f32::from(ticks) / 12.)
    }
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
    clock: TickClock,
    weight: f32,
    idle_clock: f32,
    aim: Option<f32>,
    gesture: Option<Gesture>,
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
            footfalls: [false; 2],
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
            clock: TickClock::default(),
            weight: 0.,
            idle_clock: 0.,
            aim: None,
            gesture: None,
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

    /// Returns route diagnostics while traversing or stopping on a path.
    pub fn route_progress(&self) -> Option<RouteProgress> {
        self.path.as_ref().map(|path| RouteProgress {
            segment: path.next,
            segments: path.route.waypoints().len() - 1,
            remaining_m: path.remaining,
        })
    }

    /// Indicates motion or a pose transition that still needs simulation ticks.
    pub fn needs_ticks(&self) -> bool {
        self.gesture.is_some()
            || self.current.speed > 0.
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
        for _ in 0..self.clock.steps(elapsed)? {
            self.tick(nav)?;
        }
        Ok(())
    }

    /// Interpolates the two most recent samples for GPU skinning.
    pub fn frame(&self) -> Result<WalkFrame> {
        self.frame_at(self.clock.alpha())
    }

    pub(crate) fn frame_at(&self, alpha: f32) -> Result<WalkFrame> {
        Ok(WalkFrame {
            position: self.previous.position.lerp(self.current.position, alpha),
            yaw: self.previous.yaw + angle_delta(self.current.yaw, self.previous.yaw) * alpha,
            pose: self
                .skeleton
                .evaluate(&blend(&self.previous.pose, &self.current.pose, alpha))?,
        })
    }

    pub(crate) fn play_gesture(
        &mut self,
        motion: demo::Motion,
        duration: u16,
        facing: Vec2,
        anchor: Option<Vec3>,
    ) -> Result<()> {
        let position = Vec2::new(self.current.position.x, self.current.position.z);
        self.face_toward(facing);
        self.gesture = Some(Gesture {
            clip: demo::clip(&self.skeleton, motion)?,
            motion,
            duration,
            tick: 0,
            cancelled: None,
            offset: anchor.map_or(Vec3::ZERO, |point| {
                point - Vec3::new(position.x, 0., position.y)
            }),
        });
        Ok(())
    }

    pub(crate) fn face_toward(&mut self, facing: Vec2) {
        let position = Vec2::new(self.current.position.x, self.current.position.z);
        if let Some(unit) = (facing - position).try_normalize() {
            self.aim = Some(unit.x.atan2(unit.y));
        }
    }

    pub(crate) fn cancel_gesture(&mut self) {
        if let Some(gesture) = &mut self.gesture {
            gesture.cancelled.get_or_insert(12);
        }
    }

    pub(crate) fn gesture_active(&self) -> bool {
        self.gesture.is_some()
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
        self.current.footfalls = [false; 2];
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
            } else if let Some(yaw) = self.aim {
                self.current.yaw += angle_delta(yaw, self.current.yaw).clamp(-9. * DT, 9. * DT);
            }
        }
        self.current.speed = if traveled > 0. && self.path.is_some() {
            speed
        } else {
            0.
        };
        let previous_phase = self.current.phase;
        let phase_delta = traveled / CYCLE_DISTANCE;
        self.current.phase = (previous_phase + phase_delta).rem_euclid(1.);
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
        if let Some(gesture) = &mut self.gesture {
            if let Some(ticks) = &mut gesture.cancelled {
                *ticks -= 1;
            } else {
                gesture.tick += 1;
            }
            if gesture.cancelled == Some(0) || gesture.tick == gesture.duration {
                self.gesture = None;
            }
        }
        self.animate(nav)?;
        self.current.footfalls = [0.115f32, 0.615].map(|contact| {
            let distance = (contact - previous_phase).rem_euclid(1.);
            traveled > 0.002 && distance > 0. && distance <= phase_delta
        });
        for (fall, foot) in self.current.footfalls.iter_mut().zip(self.current.feet) {
            *fall &= foot.error.is_some_and(|error| error < 0.12);
        }
        Ok(())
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
        if let Some(gesture) = &self.gesture {
            let phase = gesture.progress();
            let gesture_pose = gesture.clip.sample(
                &self.skeleton,
                phase * gesture.clip.duration(),
                Playback::Clamp,
            )?;
            local = blend(&idle, &gesture_pose, gesture.weight());
            let root = self.skeleton.slot(1).context("missing Courtyard origin")?;
            let offset = gesture.offset * phase * gesture.weight();
            local[root].translation += Quat::from_rotation_y(-self.current.yaw) * offset;
        }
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
