use anyhow::{ensure, Context, Result};
use glam::{FloatExt, Quat, Vec2, Vec3};
use oh_anim::{Pose, Skeleton, Transform};

use super::{approach, FootContact, Walker, DT};
use crate::navigation::{Location, Navigation};

const STANCE: f32 = 0.57;
const FADE: f32 = 0.10;
const MAX_HIP_DROP: f32 = 0.19;

#[derive(Clone, Copy, Default, serde::Serialize, serde::Deserialize)]
pub(super) struct Foot {
    anchor: Option<Vec2>,
    height: Option<f32>,
    strength: f32,
}

impl Foot {
    pub(super) fn valid(self) -> bool {
        self.anchor.map_or(true, |value| value.is_finite())
            && self.height.map_or(true, f32::is_finite)
            && (0.0..=1.0).contains(&self.strength)
    }
}

pub(super) struct Leg {
    pub slots: [usize; 3],
    pub sole: f32,
    parent: usize,
    lengths: [f32; 2],
}

impl Leg {
    pub fn new(skeleton: &Skeleton, [hip, knee, ankle]: [u32; 3]) -> Result<Self> {
        let slot = |joint| {
            skeleton
                .slot(joint)
                .with_context(|| format!("missing leg joint {joint}"))
        };
        let slots = [slot(hip)?, slot(knee)?, slot(ankle)?];
        let joints = skeleton.joints();
        let parent = slot(joints[slots[0]].parent.context("leg has no parent")?)?;
        ensure!(
            joints[slots[1]].parent == Some(hip) && joints[slots[2]].parent == Some(knee),
            "leg joints must form one chain"
        );
        let lengths = [
            joints[slots[1]].rest.translation.length(),
            joints[slots[2]].rest.translation.length(),
        ];
        ensure!(
            lengths.iter().all(|&length| length > 0.001),
            "leg segment has no length"
        );
        let sole = skeleton.rest_pose()?.world()[slots[2]].w_axis.y;
        ensure!(
            sole > 0. && sole < 0.25,
            "invalid distance from ankle to sole"
        );
        Ok(Self {
            slots,
            sole,
            parent,
            lengths,
        })
    }

    fn hip_drop(&self, hip: Vec3, ankle: Vec3) -> f32 {
        let reach = self.lengths[0] + self.lengths[1] - 0.001;
        let delta = hip - ankle;
        let vertical = (reach * reach - delta.x * delta.x - delta.z * delta.z)
            .max(0.)
            .sqrt();
        (delta.y - vertical).max(0.)
    }

    fn solve(
        &self,
        baseline: &Pose,
        local: &mut [Transform],
        target: Vec3,
        rotation: Quat,
        weight: f32,
    ) {
        let [hip_index, knee_index, ankle_index] = self.slots;
        let world = baseline.world();
        let hip = world[hip_index].w_axis.truncate();
        let knee = world[knee_index].w_axis.truncate();
        let ankle = world[ankle_index].w_axis.truncate();
        let [upper, lower] = self.lengths;
        let delta = target - hip;
        let Some(axis) = delta.try_normalize() else {
            return;
        };
        let distance = delta
            .length()
            .clamp((upper - lower).abs() + 0.001, upper + lower - 0.001);
        let parallel = (upper * upper - lower * lower + distance * distance) / (2. * distance);
        let perpendicular = (upper * upper - parallel * parallel).max(0.).sqrt();
        let project = |direction: Vec3| (direction - axis * direction.dot(axis)).try_normalize();
        let bend = project(Vec3::Z)
            .or_else(|| project(Vec3::X))
            .unwrap_or(Vec3::Y);
        let new_knee = hip + axis * parallel + bend * perpendicular;
        let new_ankle = hip + axis * distance;
        let model_rotation = |slot: usize| world[slot].to_scale_rotation_translation().1;
        let hip_delta =
            Quat::from_rotation_arc((knee - hip).normalize(), (new_knee - hip).normalize());
        let new_hip_rotation = hip_delta * model_rotation(hip_index);
        let knee_delta = Quat::from_rotation_arc(
            (hip_delta * (ankle - knee)).normalize(),
            (new_ankle - new_knee).normalize(),
        );
        let new_knee_rotation = knee_delta * hip_delta * model_rotation(knee_index);
        local[hip_index].rotation = model_rotation(self.parent).conjugate() * new_hip_rotation;
        local[knee_index].rotation = new_hip_rotation.conjugate() * new_knee_rotation;
        local[ankle_index].rotation =
            new_knee_rotation.conjugate() * model_rotation(ankle_index).slerp(rotation, weight);
    }
}

pub(super) fn place(
    nav: &Navigation,
    walker: &mut Walker,
    local: &mut [Transform],
) -> Result<[FootContact; 2]> {
    let baseline = walker.skeleton.evaluate(local)?;
    let current = &walker.current;
    let yaw = Quat::from_rotation_y(current.yaw);
    let inverse = yaw.conjugate();
    let support = |xz: Vec2| {
        if let Some(id) = current.transition {
            nav.transition_height(id, xz.to_array())
        } else {
            nav.surface_height(Location::new(current.level, xz.to_array()))
        }
    };
    let mut goals = [None; 2];
    let mut contacts = [FootContact::default(); 2];
    let mut drop = 0.025 * walker.weight;
    for (index, ((leg, memory), contact)) in walker
        .legs
        .iter()
        .zip(&mut walker.foot_memory)
        .zip(&mut contacts)
        .enumerate()
    {
        let phase = (current.phase + index as f32 * 0.5).fract();
        let stance = (phase / FADE).min((STANCE - phase) / FADE).clamp(0., 1.);
        let base = baseline.world()[leg.slots[2]].w_axis.truncate();
        let world = current.position + yaw * base;
        let xz = Vec2::new(world.x, world.z);
        if phase <= STANCE && walker.weight > 0.15 {
            memory.anchor.get_or_insert_with(|| {
                current
                    .transition
                    .and_then(|id| nav.tread_anchor(id, xz))
                    .unwrap_or(xz)
            });
        } else {
            memory.anchor = None;
        }
        let plant = walker.weight * stance;
        let target_xz = xz.lerp(memory.anchor.unwrap_or(xz), plant);
        let observed = support(target_xz);
        memory.strength = approach(
            memory.strength,
            if observed.is_some() { 1. } else { 0. },
            9. * DT,
        );
        if let Some(height) = observed {
            memory.height = Some(
                memory
                    .height
                    .map_or(height, |previous| approach(previous, height, 5. * DT)),
            );
        }
        let Some(height) = memory.height.filter(|_| memory.strength > 0.) else {
            continue;
        };
        // A swing may clear the ground, but should not tunnel into rising terrain or treads.
        let blend_to_ground = (1. - walker.weight + plant).clamp(0., 1.);
        let animated_sole = world.y - leg.sole;
        let target_sole = animated_sole.max(height).lerp(height, blend_to_ground);
        let target = Vec3::new(target_xz.x, target_sole + leg.sole, target_xz.y);
        let target = base.lerp(inverse * (target - current.position), memory.strength);
        let hip = baseline.world()[leg.slots[0]].w_axis.truncate();
        drop = drop.max(leg.hip_drop(hip, target) * memory.strength);
        let normal = [Vec2::X, Vec2::Y].map(|axis| {
            if current
                .transition
                .and_then(|id| nav.tread_anchor(id, target_xz))
                .is_some()
            {
                return 0.;
            }
            let offset = axis * 0.025;
            support(target_xz + offset)
                .zip(support(target_xz - offset))
                .map_or(0., |(high, low)| ((high - low) / 0.05).clamp(-0.8, 0.8))
        });
        let normal = Vec3::new(-normal[0], 1., -normal[1]).normalize();
        let orientation = Quat::from_rotation_arc(Vec3::Y, inverse * normal);
        goals[index] = Some((target, orientation, memory.strength * blend_to_ground));
        contact.planted = blend_to_ground >= 0.96 && memory.strength >= 0.99 && observed.is_some();
    }
    local[walker.hips].translation.y -= drop.min(MAX_HIP_DROP);
    let baseline = walker.skeleton.evaluate(local)?;
    for (leg, goal) in walker.legs.iter().zip(goals) {
        if let Some((target, rotation, weight)) = goal {
            leg.solve(&baseline, local, target, rotation, weight);
        }
    }
    Ok(contacts)
}
