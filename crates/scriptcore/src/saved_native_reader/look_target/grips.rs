//! Resolve the IK inputs of a sampled actor without depending on render order.

use anyhow::{Context, Result};
use glam::{Mat4, Quat, Vec3};
use oh_anim::{ik, Skeleton, Transform};
use oh_formats::rig::IkChain;

use super::{pose, resource, with_sample, Binding, Reader, Sample};
use crate::{
    saved_sacs::targets::Target,
    sim_frame::pose::{with_ik_layers, SampledTrack},
};
use oh_world::native_objects::NativeWorldPose;
use std::sync::Arc;

pub(super) struct Rig {
    chains: Vec<IkChain>,
    deltas: Option<Vec<Transform>>,
}

impl Rig {
    pub(super) fn load(key: oh_dbpf::Tgi, source: &Binding) -> Result<Self> {
        let (_, chains) = oh_formats::rig::parse_with_ik(&resource(key)?)?;
        let deltas = (!source.adjustments.is_empty())
            .then(|| deltas(&source.skeleton, &source.adjustments))
            .transpose()?;
        Ok(Self { chains, deltas })
    }
}

pub(super) struct Motion {
    pub(super) rig: Arc<Rig>,
    pub(super) tracks: Vec<SampledTrack>,
}

fn actor_matrix(pose: NativeWorldPose) -> Mat4 {
    let axis = |value| Vec3::from_array(value).extend(0.);
    Mat4::from_cols(
        axis(pose.x_axis()),
        axis(pose.up),
        axis(pose.z_axis()),
        Vec3::from_array(pose.position).extend(1.),
    )
}

fn joint(target: &Target, skeleton: &Skeleton) -> Option<usize> {
    let name = target.resolve_slot(skeleton.joints().iter().map(|j| j.name.as_str()));
    skeleton.slot(name)
}

fn external(reader: &Reader, target: &Target) -> Result<Option<Mat4>> {
    let guid = target.object;
    let Some(&(key, _)) = reader.animation_rigs.get(&guid) else {
        return Ok(None);
    };
    // Always use the other actor's pre-controller sample. Consulting final
    // poses here would introduce both recursion and actor-order dependence.
    if reader.components.get(&guid).is_some_and(|c| c.is_sim()) {
        return Ok(with_sample(reader, guid, |sample| {
            Ok(joint(target, &sample.binding.skeleton).map(|i| sample.pose.world()[i]))
        })?
        .flatten());
    }
    let frame = super::object_slot(reader, guid, key, |rig| {
        target.resolve_slot(rig.bones.iter().map(|b| b.name.as_ref()))
    })?;
    Ok(frame.map(|[x, y, z]| Mat4::from_cols_array_2d(&[x, y, z, [0., 0., 0., 1.]]).transpose()))
}

fn bind(
    reader: &Reader,
    owner: u64,
    skeleton: &Skeleton,
    target: &Target,
) -> Result<Option<ik::Binding>> {
    let destination = if target.object == owner {
        let Some(index) = joint(target, skeleton) else {
            return Ok(None);
        };
        ik::Target::Joint(index)
    } else {
        let Some(origin) = pose(reader, owner)? else {
            return Ok(None);
        };
        let Some(actor) = pose(reader, target.object)? else {
            return Ok(None);
        };
        let Some(slot) = external(reader, target)? else {
            return Ok(None);
        };
        ik::Target::relative(actor_matrix(origin), actor_matrix(actor), slot)?
    };
    Ok(Some(ik::Binding {
        chain: target.chain,
        index: target.index,
        target: destination,
    }))
}

impl Sample {
    pub(in crate::saved_native_reader) fn controlled(
        &self,
        reader: &Reader,
        owner: u64,
        controller: impl FnOnce(&Skeleton, &mut [Transform]) -> Result<()>,
    ) -> Result<Vec<Transform>> {
        let skeleton = &self.binding.skeleton;
        let mut local = self.pose.local().to_vec();
        let drive = |pose: &mut [Transform]| controller(skeleton, pose);
        let Some(motion) = &self.motion else {
            drive(&mut local)?;
            return Ok(local);
        };
        let component = reader
            .components
            .get(&owner)
            .context("missing animation owner")?;
        let bindings = motion
            .tracks
            .iter()
            .map(|sample| {
                component
                    .target_slots(sample.priority)
                    .iter()
                    .filter(|target| target.chain < motion.rig.chains.len())
                    .filter_map(|target| bind(reader, owner, skeleton, target).transpose())
                    .collect::<Result<Vec<_>>>()
            })
            .collect::<Result<Vec<_>>>()?;
        if bindings.iter().all(Vec::is_empty) {
            drive(&mut local)?;
        } else {
            with_ik_layers(&motion.tracks, &bindings, |layers| {
                evaluate(
                    skeleton,
                    &mut local,
                    &motion.rig.chains,
                    layers,
                    motion.rig.deltas.as_deref(),
                    drive,
                )
            })?;
        }
        Ok(local)
    }
}

fn deltas(
    skeleton: &Skeleton,
    values: &[(oh_formats::morphs::BoneDelta, f32)],
) -> Result<Vec<Transform>> {
    let zero = Transform {
        translation: Vec3::ZERO,
        rotation: Quat::from_array([0.; 4]),
        scale: Vec3::ZERO,
    };
    let mut result = vec![zero; skeleton.joints().len()];
    for (delta, weight) in values {
        if *weight == 0. {
            continue;
        }
        let index = skeleton
            .slot(delta.hash)
            .context("missing IK morph joint")?;
        let out = &mut result[index];
        out.translation += Vec3::from_array(delta.translation) * *weight;
        out.rotation += Quat::from_array(delta.rotation) * *weight;
        out.scale += Vec3::from_array(delta.scale) * *weight;
    }
    Ok(result)
}

fn evaluate(
    skeleton: &Skeleton,
    local: &mut [Transform],
    chains: &[IkChain],
    layers: &[ik::Layer<'_>],
    deltas: Option<&[Transform]>,
    controller: impl FnOnce(&mut [Transform]) -> Result<()>,
) -> Result<()> {
    let run = |local: &mut [Transform], pass| {
        let options = ik::Options {
            pass,
            world_deltas: deltas,
            ..Default::default()
        };
        // A single unmasked crossfade has no parent layer.
        if let [layer] = layers {
            if layer.tracks.iter().all(|t| t.mask.is_none()) {
                return ik::apply(skeleton, local, chains, layer.tracks, options);
            }
        }
        ik::apply_layers(skeleton, local, chains, layers, options)
    };
    run(local, ik::Pass::Root)?;
    controller(local)?;
    run(local, ik::Pass::Limbs)
}

#[cfg(test)]
mod tests {
    use super::*;
    use oh_formats::morphs::BoneDelta;

    #[test]
    fn morph_offsets_have_no_rest_rotation_or_scale() -> Result<()> {
        let (skeleton, _) = crate::sim_frame::pose::tests::linear_clip()?;
        let change = BoneDelta {
            hash: 3,
            translation: [2., 0., 0.],
            rotation: [0., 1., 0., 0.],
            scale: [0., 0.25, 0.],
        };
        let delta = deltas(&skeleton, &[(change, 0.5)])?;
        assert_eq!(delta[1].scale, Vec3::ZERO);
        assert_eq!(delta[1].rotation.to_array(), [0.; 4]);
        assert_eq!(delta[2].translation, Vec3::X);
        assert_eq!(delta[2].rotation.to_array(), [0., 0.5, 0., 0.]);
        assert_eq!(delta[2].scale, Vec3::Y * 0.125);
        Ok(())
    }

    #[test]
    fn controller_sees_the_new_root_before_adjusting_the_head() -> Result<()> {
        let skeleton = Skeleton::from_json(
            br#"{"version":1,"joints":[
            {"id":1,"name":"rig"},
            {"id":2,"name":"body","parent":1},
            {"id":3,"name":"slot","parent":2},
            {"id":4,"name":"info","parent":1,"rest":{"translation":[0,0,1]}}
        ]}"#,
        )?;
        let mut local: Vec<_> = skeleton.joints().iter().map(|j| j.rest).collect();
        let chains = [IkChain {
            bones: vec![1],
            info: std::array::from_fn(|i| (i == 2).then_some(3)),
            pole: None,
            slot: Some(2),
            slot_offset: Some(0),
            span: 1,
        }];
        let goal = Transform {
            translation: Vec3::new(1., 2., 3.),
            ..Transform::default()
        };
        let binding = [ik::Binding {
            chain: 0,
            index: 2,
            target: ik::Target::External(goal),
        }];
        let sampled = local.clone();
        let tracks = [ik::Track {
            local: &sampled,
            mask: None,
            weight: 1.,
            bindings: &binding,
        }];
        let layers = [ik::Layer {
            tracks: &tracks,
            weight: 1.,
            mask: None,
            remaining: None,
        }];
        let mut calls = 0;
        evaluate(&skeleton, &mut local, &chains, &layers, None, |pose| {
            calls += 1;
            assert_eq!(pose[1].translation, goal.translation);
            pose[1].translation += Vec3::Y;
            Ok(())
        })?;
        assert_eq!(calls, 1);
        assert_eq!(local[1].translation, goal.translation + Vec3::Y);
        Ok(())
    }
}
