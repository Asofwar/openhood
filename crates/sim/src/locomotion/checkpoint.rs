use super::*;
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct WalkerCheckpoint {
    current: Sample,
    previous: Frame,
    foot_memory: [Foot; 2],
    path: Option<Path>,
    goal: Vec<Location>,
    replan_on_landing: bool,
    obstacle_revision: u64,
    clock: TickClock,
    weight: f32,
    idle_clock: f32,
    aim: Option<f32>,
    gesture: Option<GestureData>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Sample {
    frame: Frame,
    level: u32,
    transition: Option<u32>,
    speed: f32,
    phase: f32,
    state: WalkState,
    failure: Option<RouteError>,
    feet: [FootContact; 2],
    footfalls: [bool; 2],
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Frame {
    position: Vec3,
    yaw: f32,
    local: Vec<Transform>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct GestureData {
    motion: demo::Motion,
    duration: u16,
    tick: u16,
    cancelled: Option<u8>,
    offset: Vec3,
}

impl Frame {
    fn capture(position: Vec3, yaw: f32, pose: &Pose) -> Self {
        Self {
            position,
            yaw,
            local: pose.local().to_vec(),
        }
    }

    fn restore(self, skeleton: &Skeleton) -> Result<WalkFrame> {
        ensure!(
            self.position.is_finite() && self.yaw.is_finite(),
            "invalid walker frame"
        );
        Ok(WalkFrame {
            position: self.position,
            yaw: self.yaw,
            pose: skeleton.restore_pose(self.local)?,
        })
    }
}

impl Walker {
    pub(crate) fn checkpoint(&self) -> WalkerCheckpoint {
        let sample = &self.current;
        WalkerCheckpoint {
            current: Sample {
                frame: Frame::capture(sample.position, sample.yaw, &sample.pose),
                level: sample.level,
                transition: sample.transition,
                speed: sample.speed,
                phase: sample.phase,
                state: sample.state,
                failure: sample.failure,
                feet: sample.feet,
                footfalls: sample.footfalls,
            },
            previous: Frame::capture(
                self.previous.position,
                self.previous.yaw,
                &self.previous.pose,
            ),
            foot_memory: self.foot_memory,
            path: self.path.clone(),
            goal: self.goal.clone(),
            replan_on_landing: self.replan_on_landing,
            obstacle_revision: self.obstacle_revision,
            clock: self.clock,
            weight: self.weight,
            idle_clock: self.idle_clock,
            aim: self.aim,
            gesture: self.gesture.as_ref().map(|gesture| GestureData {
                motion: gesture.motion,
                duration: gesture.duration,
                tick: gesture.tick,
                cancelled: gesture.cancelled,
                offset: gesture.offset,
            }),
        }
    }

    pub(crate) fn restore_checkpoint(
        &mut self,
        nav: &Navigation,
        saved: WalkerCheckpoint,
    ) -> Result<()> {
        let Sample {
            frame,
            level,
            transition,
            speed,
            phase,
            state,
            failure,
            feet,
            footfalls,
        } = saved.current;
        let current = frame.restore(&self.skeleton)?;
        let location = Location::new(level, [current.position.x, current.position.z]);
        ensure!(
            nav.checkpoint_location(location)
                && nav.checkpoint_transition(transition)
                && nav.checkpoint_height(location, transition, current.position.y)
                && (0.0..=WALK_SPEED).contains(&speed)
                && (0.0..=1.0).contains(&phase)
                && feet.iter().all(|foot| foot.sole.is_finite()
                    && foot
                        .error
                        .map_or(true, |value| value.is_finite() && value >= 0.))
                && saved.foot_memory.into_iter().all(Foot::valid)
                && saved
                    .goal
                    .iter()
                    .all(|&point| nav.checkpoint_location(point))
                && saved.clock.valid()
                && (0.0..=1.0).contains(&saved.weight)
                && (0.0..=self.idle.duration()).contains(&saved.idle_clock)
                && saved.aim.map_or(true, f32::is_finite),
            "invalid walker checkpoint"
        );
        if let Some(path) = &saved.path {
            let points = path.route.waypoints();
            ensure!(
                (1..points.len()).contains(&path.next)
                    && path.remaining.is_finite()
                    && path.remaining >= 0.
                    && path.progress.is_finite()
                    && path.progress >= 0.
                    && points.iter().all(|point| {
                        let [x, y, z] = point.position;
                        let at = Location::new(point.level, [x, z]);
                        nav.checkpoint_location(at)
                            && nav.checkpoint_transition(point.transition)
                            && nav.checkpoint_height(at, point.transition, y)
                    }),
                "invalid saved path"
            );
            let from = Vec3::from(points[path.next - 1].position);
            let to = Vec3::from(points[path.next].position);
            ensure!(
                path.progress <= from.distance(to) + 0.001,
                "invalid saved path progress"
            );
        }
        let gesture = saved
            .gesture
            .map(|data| -> Result<_> {
                ensure!(
                    data.tick < data.duration
                        && data
                            .cancelled
                            .map_or(true, |ticks| (1..=12).contains(&ticks))
                        && data.offset.is_finite(),
                    "invalid animation checkpoint"
                );
                Ok(Gesture {
                    clip: demo::clip(&self.skeleton, data.motion)?,
                    motion: data.motion,
                    duration: data.duration,
                    tick: data.tick,
                    cancelled: data.cancelled,
                    offset: data.offset,
                })
            })
            .transpose()?;
        self.previous = saved.previous.restore(&self.skeleton)?;
        self.current = WalkSample {
            position: current.position,
            yaw: current.yaw,
            pose: current.pose,
            level,
            transition,
            speed,
            phase,
            state,
            failure,
            feet,
            footfalls,
        };
        self.foot_memory = saved.foot_memory;
        self.path = saved.path;
        self.goal = saved.goal;
        self.replan_on_landing = saved.replan_on_landing;
        self.obstacle_revision = saved.obstacle_revision;
        self.clock = saved.clock;
        self.weight = saved.weight;
        self.idle_clock = saved.idle_clock;
        self.aim = saved.aim;
        self.gesture = gesture;
        Ok(())
    }
}
