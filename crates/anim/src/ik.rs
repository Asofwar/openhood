//! Inverse kinematics for sampled animation chains. See `docs/ik.md`.

use anyhow::{ensure, Result};
use glam::{Mat4, Quat, Vec3};
use oh_formats::rig::IkChain;

use crate::{Skeleton, Transform};

mod mix;
mod solve;
#[cfg(test)]
mod tests;

/// A slot is either live on this skeleton or resolved on a different actor.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Target {
    /// Bone index, evaluated when its chain runs, after any dependencies.
    Joint(usize),
    /// Slot pose in the animated actor's frame. Scale does not affect the grip.
    External(Transform),
}

impl Target {
    /// Convert a foreign model-space slot to the animated actor's frame.
    /// The position uses the full foreign transform, then the owner's inverse
    /// orientation. In particular, do not divide the displacement by owner scale.
    pub fn relative(owner_world: Mat4, actor_world: Mat4, slot_model: Mat4) -> Result<Self> {
        let owner = solve::matrix_rotation(owner_world)?.conjugate();
        let actor = solve::matrix_rotation(actor_world)?;
        let slot = solve::matrix_rotation(slot_model)?;
        let point = actor_world.transform_point3(slot_model.w_axis.truncate());
        let delta = point - owner_world.w_axis.truncate();
        let axis = owner.xyz();
        let translation = delta + 2. * axis.cross(axis.cross(delta) + owner.w * delta);
        let rotation = owner * (actor * slot);
        Ok(Self::External(
            Transform {
                translation,
                rotation,
                scale: Vec3::ONE,
            }
            .checked()?,
        ))
    }
}

/// One resolved CLIP target. Keep the original target order within each chain.
#[derive(Clone, Copy, Debug)]
pub struct Binding {
    /// Zero-based chain ordinal in the rig and clip.
    pub chain: usize,
    /// CLIP target index, which can differ from the target's ordinal.
    pub index: u32,
    pub target: Target,
}

/// A leaf's local pose before mixing and its contribution to a crossfade.
#[derive(Clone, Copy, Debug)]
pub struct Track<'a> {
    pub local: &'a [Transform],
    pub weight: f32,
    /// Optional leaf mask indexed by skeleton joint.
    pub mask: Option<&'a [f32]>,
    pub bindings: &'a [Binding],
}

/// A priority node evaluated after its children's crossfades.
#[derive(Clone, Copy, Debug)]
pub struct Layer<'a> {
    pub tracks: &'a [Track<'a>],
    pub weight: f32,
    /// Per-joint weights left by higher-priority layers.
    pub remaining: Option<&'a [f32]>,
    /// Coverage of the child pose before multiplying by the remaining weights.
    pub mask: Option<&'a [f32]>,
}

/// Single-joint and multi-joint passes may surround other procedural nodes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Pass {
    Root,
    Limbs,
    #[default]
    All,
}

/// Host-supplied motion scaling controls for a single update.
#[derive(Clone, Copy, Debug)]
pub struct MotionScale {
    pub visual: [f32; 2],
    pub limit: [f32; 2],
    pub rate: f32,
    pub override_value: Option<f32>,
}

impl MotionScale {
    /// Limit the requested visual multiplier, approach it from the previous
    /// value, and constrain the resulting multiplier for this frame.
    pub fn advance(self, previous: f32, requested: f32, elapsed: f32) -> Result<f32> {
        let step = elapsed * self.rate;
        ensure!(
            previous.is_finite()
                && requested.is_finite()
                && elapsed >= 0.
                && self.rate >= 0.
                && step.is_finite()
                && self
                    .visual
                    .into_iter()
                    .chain(self.limit)
                    .chain(self.override_value)
                    .all(f32::is_finite)
                && self.visual[0] <= self.visual[1]
                && self.limit[0] <= self.limit[1],
            "invalid IK motion scale parameters"
        );
        let target = self
            .override_value
            .unwrap_or_else(|| requested.clamp(self.visual[0], self.visual[1]));
        let next = previous + (target - previous).clamp(-step, step);
        Ok(next.clamp(self.limit[0], self.limit[1]))
    }
}

/// Per-pass inputs, independent of the controller that selected the targets.
#[derive(Clone, Copy, Debug)]
pub struct Options<'a> {
    pub pass: Pass,
    /// Resolved stride multiplier. Use one when motion scaling is disabled.
    pub motion_scale: f32,
    /// Downward displacement of the foot target during motion scaling.
    pub foot_drop: f32,
    /// Optional additive deltas for the three world targets. All fields are
    /// offsets, including the four quaternion components and the scale.
    pub world_deltas: Option<&'a [Transform]>,
}

impl Default for Options<'_> {
    fn default() -> Self {
        Self {
            pass: Pass::All,
            motion_scale: 1.,
            foot_drop: 0.,
            world_deltas: None,
        }
    }
}

/// Apply a crossfade without an additional priority mask.
pub fn apply(
    skeleton: &Skeleton,
    local: &mut [Transform],
    chains: &[IkChain],
    tracks: &[Track<'_>],
    options: Options<'_>,
) -> Result<()> {
    let groups = mix::collect(skeleton, chains, [(tracks, None)], options.world_deltas)?;
    evaluate(skeleton, local, chains, groups, options)
}

/// Apply priority layers in graph order, highest priority first. The caller
/// supplies the blended, morphed local pose and keeps each sampled leaf separate.
/// An invalid active chain leaves the caller's entire pose unchanged.
pub fn apply_layers(
    skeleton: &Skeleton,
    local: &mut [Transform],
    chains: &[IkChain],
    layers: &[Layer<'_>],
    options: Options<'_>,
) -> Result<()> {
    let nodes = layers.iter().map(|layer| (layer.tracks, Some(*layer)));
    let groups = mix::collect(skeleton, chains, nodes, options.world_deltas)?;
    evaluate(skeleton, local, chains, groups, options)
}

fn evaluate(
    skeleton: &Skeleton,
    local: &mut [Transform],
    chains: &[IkChain],
    groups: Vec<Vec<mix::Group>>,
    options: Options<'_>,
) -> Result<()> {
    ensure!(
        local.len() == skeleton.joints().len(),
        "wrong IK pose length"
    );
    ensure!(
        options.motion_scale.is_finite() && options.foot_drop.is_finite(),
        "invalid IK motion scaling"
    );
    if groups.iter().all(Vec::is_empty) {
        return Ok(());
    }
    let mut pose = solve::Pose::new(skeleton, local)?;
    for ordinal in mix::order(chains, &groups) {
        let chain = &chains[ordinal];
        if matches!(
            (options.pass, chain.bones.len()),
            (Pass::Limbs, 1) | (Pass::Root, 2..)
        ) {
            continue;
        }
        if let Some(goal) = mix::goal(&groups[ordinal], &pose.model)? {
            pose.solve(chain, ordinal, chains.len(), goal, options)?;
        }
    }
    local.copy_from_slice(&pose.local);
    Ok(())
}

/// Compose SRTs in parent space without introducing shear in the bone cache.
fn compose(parent: Transform, child: Transform) -> Transform {
    Transform {
        translation: parent.translation + parent.rotation * (parent.scale * child.translation),
        rotation: parent.rotation * child.rotation,
        scale: parent.scale * child.scale,
    }
}

fn rotation(value: Quat) -> Result<Quat> {
    ensure!(
        value.is_finite() && value.length_squared() > 0.,
        "invalid IK rotation"
    );
    let normalized = value.normalize();
    ensure!(normalized.is_normalized(), "degenerate IK rotation");
    Ok(normalized)
}
