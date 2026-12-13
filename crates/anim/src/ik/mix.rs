//! Build the two levels of targets retained by an animation pose.
use super::{compose, rotation, IkChain, Layer, Quat, Skeleton, Target, Track, Transform, Vec3};
use anyhow::{ensure, Result};

const WEIGHT_EPSILON: f32 = 1. / 65536.;

pub(super) struct Group {
    offset: Transform,
    targets: Vec<Contribution>,
    sum: f32,
    weight: f32,
}

struct Contribution {
    target: Target,
    info_rotation: Quat,
    weight: f32,
}

fn factor(mask: Option<&[f32]>, index: usize) -> f32 {
    mask.map_or(1., |values| values[index])
}

impl Layer<'_> {
    fn masked(self, joint: usize, weight: f32) -> f32 {
        weight * factor(self.remaining, joint) * factor(self.mask, joint)
    }
}

fn check_mask(mask: Option<&[f32]>, count: usize) -> Result<()> {
    if let Some(values) = mask {
        ensure!(
            values.len() == count && values.iter().all(|v| v.is_finite()),
            "invalid IK mask"
        );
    }
    Ok(())
}

/// These three local targets travel with the leaf's world offset, independently
/// of the pose being solved. Other self targets stay live during the solve.
fn resolve(
    skeleton: &Skeleton,
    world: Option<usize>,
    deltas: Option<&[Transform]>,
    local: &[Transform],
    target: Target,
    info: Quat,
) -> Result<(Target, Quat)> {
    match target {
        Target::External(slot) => {
            ensure!(
                slot.translation.is_finite(),
                "invalid foreign slot position"
            );
            Ok((Target::External(slot), info))
        }
        Target::Joint(joint) => {
            ensure!(joint < local.len(), "invalid IK target bone {joint}");
            let Some(world) = world else {
                return Ok((target, info));
            };
            let name = &skeleton.joints()[joint].name;
            if !["rootWorld", "L_footWorld", "R_footWorld"]
                .iter()
                .any(|s| s.eq_ignore_ascii_case(name))
            {
                return Ok((target, info));
            }
            let mut slot = local[joint];
            if let Some(deltas) = deltas {
                let delta = deltas[joint];
                ensure!(
                    delta.translation.is_finite()
                        && delta.rotation.is_finite()
                        && delta.scale.is_finite(),
                    "invalid IK world delta at joint {joint}"
                );
                slot.translation += delta.translation;
                slot.scale += delta.scale;
                let sum = slot.rotation + delta.rotation;
                if sum.length_squared() > 1e-12 {
                    slot.rotation = rotation(sum)?;
                }
            }
            Ok((
                Target::External(compose(local[world], slot)),
                Quat::IDENTITY,
            ))
        }
    }
}

pub(super) fn collect<'a>(
    skeleton: &Skeleton,
    chains: &[IkChain],
    layers: impl IntoIterator<Item = (&'a [Track<'a>], Option<Layer<'a>>)>,
    deltas: Option<&[Transform]>,
) -> Result<Vec<Vec<Group>>> {
    let count = skeleton.joints().len();
    ensure!(chains.len() <= 6, "too many IK chains");
    ensure!(
        deltas.map_or(true, |d| d.len() == count),
        "wrong IK world delta length"
    );
    for chain in chains {
        ensure!(
            !chain.bones.is_empty() && chain.bones.iter().all(|&i| i < count),
            "invalid IK joint"
        );
        ensure!(
            chain.span < count - chain.bones[0],
            "invalid IK update range"
        );
        ensure!(
            chain
                .info
                .iter()
                .copied()
                .chain([chain.slot, chain.slot_offset, chain.pole])
                .flatten()
                .all(|i| i < count),
            "invalid IK control bone"
        );
    }
    let mut groups: Vec<Vec<Group>> = (0..chains.len()).map(|_| Vec::new()).collect();
    if chains.is_empty() {
        return Ok(groups);
    }
    let world = skeleton
        .joints()
        .iter()
        .position(|j| j.name.eq_ignore_ascii_case("world_offset"));
    for (tracks, layer) in layers {
        if let Some(layer) = layer {
            ensure!(layer.weight.is_finite(), "invalid IK layer weight");
            check_mask(layer.remaining, count)?;
            check_mask(layer.mask, count)?;
        }
        for &track in tracks {
            ensure!(
                track.local.len() == count && track.weight.is_finite(),
                "invalid IK track"
            );
            if track.weight <= 0. {
                continue;
            }
            check_mask(track.mask, count)?;
            for (ordinal, chain) in chains.iter().enumerate() {
                let Some(offset) = chain.slot_offset else {
                    continue;
                };
                let mut weight = track.weight;
                if let Some(layer) = layer {
                    let Some(slot) = chain.slot else { continue };
                    weight *= layer.weight;
                    weight = layer.masked(slot, weight);
                }
                ensure!(weight.is_finite(), "invalid IK slot weight");
                if weight <= 0. {
                    continue;
                }
                let mut targets = Vec::new();
                let mut sum = 0.;
                for binding in track.bindings.iter().filter(|b| b.chain == ordinal) {
                    let index = binding.index as usize;
                    ensure!(index < chain.info.len(), "invalid IK info index {index}");
                    let Some(info) = chain.info[index] else {
                        continue;
                    };
                    let control = track.local[info];
                    let mut w = control.translation.z * factor(track.mask, info);
                    ensure!(w.is_finite(), "invalid IK control weight");
                    if w <= 0. {
                        continue;
                    }
                    if let Some(layer) = layer {
                        w = layer.masked(info, w);
                        w *= layer.weight;
                    }
                    let (target, info_rotation) = resolve(
                        skeleton,
                        world,
                        deltas,
                        track.local,
                        binding.target,
                        control.rotation,
                    )?;
                    targets.push(Contribution {
                        target,
                        info_rotation,
                        weight: w,
                    });
                    sum += w;
                }
                ensure!(sum.is_finite(), "invalid IK target sum");
                if sum > 0. {
                    groups[ordinal].push(Group {
                        offset: track.local[offset],
                        targets,
                        sum,
                        weight,
                    });
                }
            }
        }
    }
    Ok(groups)
}

#[derive(Default)]
struct Average {
    position: Vec3,
    orientation: glam::Vec4,
}

impl Average {
    fn add(&mut self, position: Vec3, orientation: Quat, weight: f32) {
        self.position += position * weight;
        let q = glam::Vec4::from_array(orientation.to_array());
        let sign = if self.orientation.dot(q) < 0. {
            -1.
        } else {
            1.
        };
        self.orientation += q * (weight * sign);
    }

    fn finish(self) -> Result<Transform> {
        ensure!(self.position.is_finite(), "invalid IK position");
        Ok(Transform {
            translation: self.position,
            rotation: rotation(Quat::from_array(self.orientation.to_array()))?,
            scale: Vec3::ONE,
        })
    }
}

/// First mix candidates from a single leaf, then apply that leaf's grip offset.
/// The outer average uses only the crossfade and slot weights, not the sum of
/// the inner influences. Very small skipped groups still affect its divisor.
pub(super) fn goal(groups: &[Group], model: &[Transform]) -> Result<Option<Transform>> {
    let total = groups.iter().map(|g| g.weight).sum::<f32>();
    ensure!(total.is_finite(), "invalid IK group weight");
    if total <= WEIGHT_EPSILON {
        return Ok(None);
    }
    let mut outer = Average::default();
    for group in groups.iter().filter(|g| g.sum > WEIGHT_EPSILON) {
        let mut inner = Average::default();
        for item in &group.targets {
            let fraction = item.weight * group.sum.recip();
            if fraction <= WEIGHT_EPSILON {
                continue;
            }
            let slot = match item.target {
                Target::Joint(joint) => model[joint],
                Target::External(slot) => slot,
            };
            inner.add(
                slot.translation,
                rotation(slot.rotation * item.info_rotation)?,
                fraction,
            );
        }
        let goal = compose(inner.finish()?, group.offset);
        outer.add(
            goal.translation,
            rotation(goal.rotation)?,
            group.weight * total.recip(),
        );
    }
    if outer.orientation.abs().max_element() <= f32::EPSILON {
        return Ok(None);
    }
    outer.finish().map(Some)
}

/// An overlapping target uses the first other chain covering that joint.
/// The last such target wins. Cycles keep the current insertion order.
pub(super) fn order(chains: &[IkChain], groups: &[Vec<Group>]) -> Vec<usize> {
    let mut dependencies = vec![None; chains.len()];
    for (i, groups) in groups.iter().enumerate() {
        for item in groups.iter().flat_map(|g| &g.targets) {
            if let Target::Joint(slot) = item.target {
                if let Some((index, _)) = chains.iter().enumerate().find(|(j, c)| {
                    let first = c.bones[0];
                    i != *j && (first..=first + c.span).contains(&slot)
                }) {
                    dependencies[i] = Some(index);
                }
            }
        }
    }
    let before = |a: usize, b: usize| match (dependencies[a], dependencies[b]) {
        (left, right) if left == right => chains[a].bones[0] < chains[b].bones[0],
        (None, _) => true,
        (_, None) => false,
        (Some(left), Some(right)) => left != b && (right == a || left > right),
    };
    // This pairwise precedence is not a total ordering for circular bindings.
    let mut order: Vec<_> = (0..chains.len()).collect();
    for i in 1..order.len() {
        let mut next = i;
        while next > 0 && before(order[next], order[next - 1]) {
            order.swap(next, next - 1);
            next -= 1;
        }
    }
    order
}
