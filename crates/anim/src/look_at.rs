//! Local pose evaluation for a resolved gaze target. See `docs/look-at-pose.md`.

use std::f32::consts::{FRAC_2_PI, FRAC_PI_2, PI, TAU};

use anyhow::{ensure, Result};
use glam::{Quat, Vec3};

use crate::{Skeleton, Transform};

/// Controller values supplied by the host, independent of a particular rig.
#[derive(Clone, Copy, Debug)]
pub struct Parameters {
    ramp_time: f32,
    turn_time: f32,
    turn_degrees: f32,
    tilt: f32,
    roll: f32,
    animal_turn: f32,
    animal_up: f32,
    animal_down: f32,
    animal_roll: f32,
    roll_transfer: f32,
    counter_weight: f32,
    eye_limit: f32,
    blend_angle: f32,
    side_tilt: f32,
    neck_share: f32,
    head_target: Option<(Vec3, Vec3)>,
}

impl Parameters {
    /// The two durations are in seconds and the seven controller angles in degrees.
    /// `extra` supplies the eye limit and blend cutoff in radians, then two factors.
    pub fn from_words(words: [f32; 11], extra: [f32; 4]) -> Self {
        Self {
            ramp_time: words[0],
            turn_time: words[1],
            turn_degrees: words[2],
            tilt: words[3].to_radians(),
            roll: words[4].to_radians(),
            animal_turn: words[5].to_radians(),
            animal_up: words[6].to_radians(),
            animal_down: words[7].to_radians(),
            animal_roll: words[8].to_radians(),
            roll_transfer: words[9],
            counter_weight: words[10],
            eye_limit: extra[0],
            blend_angle: extra[1],
            side_tilt: extra[2],
            neck_share: extra[3],
            head_target: None,
        }
    }

    /// For scaled owners pass the inverse-rotated world displacement from the owner
    /// to the target, and the owner's scale. The eye target remains a local point.
    #[must_use]
    pub fn with_head_target(mut self, unscaled: [f32; 3], scale: [f32; 3]) -> Self {
        self.head_target = Some((unscaled.into(), scale.into()));
        self
    }

    fn validate(self) -> Result<()> {
        ensure!(
            [self.ramp_time, self.turn_time, self.turn_degrees]
                .into_iter()
                .all(|v| v.is_finite() && v > 0.)
                && self.turn_degrees.to_radians() > 0.,
            "invalid look-at duration or head turn limit"
        );
        ensure!(
            [
                self.tilt,
                self.roll,
                self.animal_turn,
                self.animal_up,
                self.animal_down,
                self.animal_roll,
                self.side_tilt,
                self.neck_share
            ]
            .into_iter()
            .all(|v| v.is_finite() && v >= 0.)
                && self.roll_transfer.is_finite()
                && (0. ..=1.).contains(&self.counter_weight)
                && (0. ..=PI).contains(&self.eye_limit)
                && self.blend_angle > 0.
                && self.blend_angle <= FRAC_PI_2,
            "invalid look-at controller values"
        );
        if let Some((_, scale)) = self.head_target {
            ensure!(
                scale.is_finite() && scale.min_element() > 0.,
                "invalid look-at owner transform"
            );
        }
        Ok(())
    }
}

/// History for one animated owner. Keep it across changes of the selected target.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct State {
    /// Ramp weight before the current animation limits it.
    pub weight: f32,
    /// Head turn in radians.
    pub yaw: f32,
    /// Head tilt in radians.
    pub pitch: f32,
    /// Head roll correction in radians.
    pub roll: f32,
    /// Normalized separation of the animated and reference head directions.
    pub opposition: f32,
}

enum Neck {
    Single {
        slot: usize,
        eye_area: usize,
        eyes: Option<[usize; 2]>,
    },
    Chain {
        slots: [usize; 4],
        eyes: [usize; 2],
    },
}

struct Rig {
    spine: usize,
    head: usize,
    neck: Neck,
}

impl Rig {
    fn resolve(skeleton: &Skeleton) -> Option<Self> {
        let slot = |name: &str| {
            skeleton
                .joints()
                .iter()
                .position(|j| j.name.eq_ignore_ascii_case(name))
        };
        let spine = slot("b__Spine1__")?;
        let head = slot("b__Head__")?;
        skeleton.joints()[head].parent?;
        let eyes = slot("b__LeftEye__")
            .zip(slot("b__RightEye__"))
            .map(|(l, r)| [l, r]);
        let neck = if let Some(slot_id) = slot("b__Neck__") {
            Neck::Single {
                slot: slot_id,
                eye_area: slot("b__EyeArea__")?,
                eyes,
            }
        } else {
            Neck::Chain {
                eyes: eyes?,
                slots: [
                    slot("b__Neck0__")?,
                    slot("b__Neck1__")?,
                    slot("b__Neck2__")?,
                    slot("b__Neck3__")?,
                ],
            }
        };
        Some(Self { spine, head, neck })
    }

    fn slots(&self) -> Vec<usize> {
        let mut slots = vec![self.spine, self.head];
        match self.neck {
            Neck::Single {
                slot,
                eye_area,
                eyes,
            } => {
                slots.extend([slot, eye_area]);
                slots.extend(eyes.into_iter().flatten());
            }
            Neck::Chain { slots: neck, eyes } => {
                slots.extend(neck);
                slots.extend(eyes);
            }
        }
        slots
    }
}

/// The joints whose sampled pose [`State::apply`] depends on, by their slots.
/// It neither uses nor changes any other, which may stay at rest.
pub fn joints(skeleton: &Skeleton) -> Vec<bool> {
    let slots = Rig::resolve(skeleton).map(|rig| rig.slots());
    skeleton.needed(slots.unwrap_or_default())
}

// Evaluate only the affected paths. A parent composes scale and orientation
// separately, so multiplying affine matrices would introduce unwanted shear.
struct Pose<'a> {
    skeleton: &'a Skeleton,
    local: &'a [Transform],
    ancestry: Vec<usize>,
    rotations: Vec<(usize, Quat)>,
    blend: f32,
    cutoff_cos: f32,
}

impl Pose<'_> {
    fn model(&mut self, slot: usize, rest: bool) -> Transform {
        let joints = self.skeleton.joints();
        self.ancestry.clear();
        let mut next = Some(slot);
        while let Some(index) = next {
            self.ancestry.push(index);
            next = joints[index]
                .parent
                .and_then(|parent| self.skeleton.slot(parent));
        }
        let mut parent = Transform::default();
        for &index in self.ancestry.iter().rev() {
            let mut joint = if rest {
                joints[index].rest
            } else {
                self.local[index]
            };
            if !rest {
                if let Some(&(_, q)) = self.rotations.iter().find(|(i, _)| *i == index) {
                    joint.rotation = q;
                }
            }
            parent.translation += parent.rotation * (parent.scale * joint.translation);
            parent.rotation *= joint.rotation;
            parent.scale *= joint.scale;
        }
        parent
    }

    fn opposition(&mut self, rig: &Rig, head: Quat, spine: Quat) -> f32 {
        let from = self.model(rig.spine, true).rotation * Vec3::Z;
        let to = self.model(rig.head, true).rotation * Vec3::Z;
        let axis = from.cross(to);
        // The bind correction uses the cross product itself, including its length.
        let (s, c) = (0.5 * oriented(from, to, axis)).sin_cos();
        let q = axis * s;
        let forward = spine * Vec3::Z;
        let reference = forward + 2. * q.cross(q.cross(forward) + c * forward);
        let angle = oriented(reference, head * Vec3::Z, Vec3::ZERO);
        (angle * FRAC_2_PI).clamp(0., 1.)
    }

    fn rotate(&mut self, slot: usize, corrections: impl IntoIterator<Item = Quat>) {
        let start = self.local[slot].rotation;
        let goal = corrections.into_iter().fold(start, |q, delta| delta * q);
        self.rotations
            .push((slot, blend(start, goal, self.blend, self.cutoff_cos)));
    }

    fn eyes(&mut self, slots: [usize; 2], target: Vec3, forward: Vec3, limit: f32) {
        for slot in slots {
            let eye = self.model(slot, false);
            let gaze = eye.rotation * forward;
            // An eye without a direction has no axis and keeps its animation.
            let direction = (target - eye.translation).normalize_or_zero();
            let Some(axis) = gaze.cross(direction).try_normalize() else {
                continue;
            };
            let angle = oriented(gaze, direction, axis).min(limit);
            self.rotate(
                slot,
                [Quat::from_axis_angle(eye.rotation.inverse() * axis, angle)],
            );
        }
    }
}

fn blend(mut start: Quat, goal: Quat, amount: f32, cutoff_cos: f32) -> Quat {
    let dot = start.dot(goal);
    if dot < 0. {
        start = -start;
    }
    let cos = dot.abs();
    if cos > cutoff_cos || cos >= 1. {
        return (start + (goal - start) * amount).normalize();
    }
    let arc = cos.acos();
    let denom = arc.sin();
    start * (((1. - amount) * arc).sin() / denom) + goal * ((amount * arc).sin() / denom)
}

fn oriented(from: Vec3, to: Vec3, axis: Vec3) -> f32 {
    let (Some(a), Some(b)) = (from.try_normalize(), to.try_normalize()) else {
        return 0.;
    };
    let angle = a.dot(b).clamp(-1., 1.).acos();
    if a.cross(b).dot(axis) < 0. {
        TAU - angle
    } else {
        angle
    }
}

const MIN_PROJECTION_SQ: f32 = 1e-4;

fn projected(from: Vec3, to: Vec3, axis: Vec3) -> f32 {
    let from = from - axis * from.dot(axis);
    let to = to - axis * to.dot(axis);
    if from.length_squared() <= MIN_PROJECTION_SQ || to.length_squared() <= MIN_PROJECTION_SQ {
        return 0.;
    }
    // Normalize the projections separately before the angle helper normalizes
    // again. This matters at the limit of acos for nearly parallel directions.
    let turns = (oriented(from.normalize(), to.normalize(), axis) * (1. / TAU)).fract();
    (if turns > 0.5 { turns - 1. } else { turns }) * TAU
}

fn slew(angle: f32, goal: f32, step: f32) -> f32 {
    angle + (goal - angle).clamp(-step, step)
}

fn roll_goal(local_head: Quat, yaw: f32, p: &Parameters) -> f32 {
    let up = local_head * Vec3::Y;
    if up.x * up.x + up.y * up.y <= MIN_PROJECTION_SQ {
        return 0.;
    }
    let current = projected(Vec3::Y, up, Vec3::Z);
    // The transfer curve divides the smoothed radians by the limit in degrees.
    let fraction = yaw / p.turn_degrees * p.roll_transfer;
    let mut goal = if fraction == 0. {
        0.
    } else {
        -fraction.signum() * (1. - fraction.abs()) * p.roll
    };
    if current * goal > 0. && current.abs() > goal.abs() {
        goal = current;
    }
    goal - current
}

// Heading about Y, attitude about Z, bank about X. Preserve the pole
// convention of the four-joint solver, including its zero bank at a pole.
fn angles(q: Quat) -> Vec3 {
    let [x, y, z, w] = q.to_array();
    let test = x * y + z * w;
    let norm = q.length_squared();
    if test.abs() > 0.499 * norm {
        let sign = test.signum();
        Vec3::new(0., sign * 2. * x.atan2(w), sign * FRAC_PI_2)
    } else {
        Vec3::new(
            (2. * w * x - 2. * y * z).atan2(y * y - x * x - z * z + w * w),
            (2. * w * y - 2. * x * z).atan2(x * x - y * y - z * z + w * w),
            (2. * test / norm).asin(),
        )
    }
}

fn from_x(direction: Vec3) -> Quat {
    let sum = 1. + direction.x;
    if sum < f32::EPSILON {
        return Quat::from_xyzw(0., 0., 1., 0.);
    }
    let w = (sum * 0.5).sqrt();
    Quat::from_xyzw(0., -direction.z / (2. * w), direction.y / (2. * w), w)
}

fn wrap(angle: f32) -> f32 {
    if angle.abs() < PI {
        return angle;
    }
    let offset = PI.copysign(angle);
    ((f64::from(angle) + f64::from(offset)) % f64::from(TAU) - f64::from(offset)) as f32
}

// An authored angle outside the interval may move back into it, but a gaze
// correction must never increase the excursion.
fn limited(delta: f32, current: f32, lo: f32, hi: f32) -> f32 {
    let current = wrap(current);
    delta.clamp((lo - current).min(0.), (hi - current).max(0.))
}

impl State {
    fn single_angles(
        &mut self,
        p: &Parameters,
        time: f32,
        head: Quat,
        local_head: Quat,
        desired: Option<Vec3>,
    ) {
        let counter = self.opposition * p.counter_weight;
        let forward = head * Vec3::Z;
        let turn_limit = p.turn_degrees.to_radians();
        // A lost direction has no projection either: both goals are zero.
        let toward = |axis| desired.map_or(0., |to| projected(forward, to, axis));
        let yaw = toward(Vec3::Y).clamp(-turn_limit, turn_limit);
        let mut pitch = toward(Vec3::X).clamp(-p.tilt, p.tilt);
        if pitch > 0. {
            let side = yaw.abs() / turn_limit;
            pitch += (pitch * p.side_tilt - pitch) * (side * side);
        }
        self.pitch = slew(self.pitch, pitch - pitch * counter, time * (2. * p.tilt));
        self.yaw = slew(self.yaw, yaw - yaw * counter, time * (2. * turn_limit))
            .clamp(-turn_limit, turn_limit);
        let roll = roll_goal(local_head, self.yaw, p);
        self.roll = slew(self.roll, roll, time * (2. * p.roll));
    }

    fn chain_angles(
        &mut self,
        p: &Parameters,
        time: f32,
        spine: Quat,
        head: Quat,
        desired: Option<Vec3>,
    ) {
        let counter = self.opposition * p.counter_weight;
        // The limits of this solver take a lost direction for their lower end,
        // unlike the single neck, which returns to the animation.
        let [bank, heading, attitude] = desired.map_or([f32::NEG_INFINITY; 3], |to| {
            angles(from_x(head.inverse() * to)).to_array().map(wrap)
        });
        let current = angles(head);
        let pitch = limited(attitude, current.z, -p.animal_down, p.animal_up);
        let turn = limited(
            heading,
            current.y - angles(spine).y,
            -p.animal_turn,
            p.animal_turn,
        );
        let roll = limited(bank, current.x, -p.animal_roll, p.animal_roll);
        self.pitch = slew(
            self.pitch,
            pitch - pitch * counter,
            time * (p.animal_up + p.animal_down),
        );
        self.yaw = slew(self.yaw, turn - turn * counter, time * (2. * p.animal_turn));
        self.roll = slew(
            self.roll,
            roll - roll * counter,
            time * (2. * p.animal_roll),
        );
    }

    /// Advance by `elapsed` seconds and update rotations of a fresh sampled pose.
    /// Pass the last resolved target in the owner's current coordinates during
    /// release (`active=false`). Missing joint chains leave the pose unchanged.
    /// A target without a finite distance is valid. It has no direction: see
    /// `docs/look-at-pose.md` for the angles each kind of neck then takes.
    pub fn apply(
        &mut self,
        skeleton: &Skeleton,
        local: &mut [Transform],
        target: [f32; 3],
        active: bool,
        elapsed: f32,
        parameters: &Parameters,
    ) -> Result<()> {
        let p = parameters;
        p.validate()?;
        let target = Vec3::from_array(target);
        ensure!(
            elapsed.is_finite() && elapsed >= 0. && (elapsed / p.turn_time).is_finite(),
            "invalid look-at frame"
        );
        ensure!(
            local.len() == skeleton.joints().len(),
            "wrong number of local transforms"
        );
        ensure!(
            local.iter().all(|t| t.translation.is_finite()
                && t.rotation.is_normalized()
                && t.scale.is_finite()
                && t.scale.cmpne(Vec3::ZERO).all()),
            "invalid look-at pose"
        );
        ensure!(
            [self.weight, self.yaw, self.pitch, self.roll]
                .into_iter()
                .all(f32::is_finite),
            "invalid look-at history"
        );
        let ramp = elapsed / p.ramp_time;
        let mut next = *self;
        next.weight = (self.weight + if active { ramp } else { -ramp }).clamp(0., 1.);
        let Some(rig) = Rig::resolve(skeleton) else {
            *self = next;
            return Ok(());
        };

        let mut pose = Pose {
            skeleton,
            local,
            ancestry: Vec::new(),
            rotations: Vec::with_capacity(7),
            blend: 0.,
            cutoff_cos: p.blend_angle.cos(),
        };
        let spine = pose.model(rig.spine, false).rotation;
        let head = pose.model(rig.head, false).rotation;
        next.opposition = pose.opposition(&rig, head, spine);
        let counter = next.opposition * p.counter_weight;
        pose.blend = next.weight.min(1. - counter);
        let time = elapsed / p.turn_time;
        let (point, scale) = p.head_target.unwrap_or((target, Vec3::ONE));
        let aim = |origin: Vec3| {
            let to = point - origin * scale;
            to.length_squared()
                .is_finite()
                .then(|| to.normalize_or_zero())
        };
        let (eyes, eye_axis) = match rig.neck {
            Neck::Single {
                slot,
                eye_area,
                eyes,
            } => {
                let desired = aim(pose.model(eye_area, false).translation);
                next.single_angles(p, time, head, local[rig.head].rotation, desired);
                let tilt = Quat::from_rotation_x(0.5 * next.pitch);
                for joint in [slot, rig.head] {
                    let inv = pose.model(joint, false).rotation.inverse();
                    let turn = Quat::from_axis_angle(inv * Vec3::Y, 0.5 * next.yaw);
                    let twist = if joint == rig.head {
                        Quat::from_rotation_z(next.roll)
                    } else {
                        Quat::IDENTITY
                    };
                    pose.rotate(joint, [tilt, turn, twist]);
                }
                (eyes, Vec3::Z)
            }
            Neck::Chain { slots: chain, eyes } => {
                let [left, right] = eyes;
                let midpoint = (pose.model(left, false).translation
                    + pose.model(right, false).translation)
                    * 0.5;
                next.chain_angles(p, time, spine, head, aim(midpoint));
                let tilt = Quat::from_rotation_z(p.neck_share * next.pitch);
                for joint in chain.into_iter().chain([rig.head]) {
                    let inv = pose.model(joint, false).rotation.inverse();
                    let yaw = Quat::from_axis_angle(inv * Vec3::Y, p.neck_share * next.yaw);
                    let twist = if joint == chain[3] || joint == rig.head {
                        Quat::from_axis_angle(inv * Vec3::Z, 0.5 * next.roll)
                    } else {
                        Quat::IDENTITY
                    };
                    pose.rotate(joint, [tilt, yaw, twist]);
                }
                (Some(eyes), Vec3::X)
            }
        };
        if let Some(eyes) = eyes {
            pose.eyes(eyes, target, eye_axis, p.eye_limit);
        }
        ensure!(
            [next.yaw, next.pitch, next.roll, next.opposition]
                .into_iter()
                .all(f32::is_finite)
                && pose.rotations.iter().all(|(_, r)| r.is_normalized()),
            "invalid gaze rotation"
        );
        if pose.blend > 0. {
            for (slot, q) in pose.rotations {
                local[slot].rotation = q;
            }
        }
        *self = next;
        Ok(())
    }
}

#[cfg(test)]
mod tests;
