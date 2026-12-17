//! Bind the CLIP actor names inside one prepared photograph. A second
//! couple in the same scene can reuse both role names in another namespace.
use super::*;
use oh_anim::{ik, Pose, Transform};
use oh_formats::{clip, rig};

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Role {
    namespace: u32,
    actor: u32,
}

struct Target {
    role: Role,
    slot: u32,
    chain: usize,
    index: u32,
}

struct Sample {
    model: model::Model,
    role: Option<Role>,
    placement: Mat4,
    occult: u32,
    pose: Pose,
    chains: Vec<rig::IkChain>,
    targets: Vec<Target>,
    tracks: Vec<abi::pose::SampledTrack>,
}

impl Sample {
    fn load(member: Member, vfs: &Vfs) -> Result<Self> {
        let model = member.model.unpack(vfs)?;
        let skeleton = &model.rig.skeleton;
        let mut role = None;
        let mut targets = Vec::new();
        let mut chains = Vec::new();
        let mut tracks = Vec::new();
        let pose = if let Some(key) = member.pose {
            ensure!(key.type_id == types::CLIP, "expected a portrait CLIP");
            let data = read(vfs, key)?;
            let role_for = |actor| Role {
                namespace: member.namespace,
                actor,
            };
            role = clip::actor_hash(&data)?.map(role_for);
            for (chain, links) in clip::parse_ik_chains(&data)?.into_iter().enumerate() {
                for link in links.targets {
                    targets.push(Target {
                        role: role_for(link.actor_hash),
                        slot: link.slot_hash,
                        chain,
                        index: link.index,
                    });
                }
            }
            if !targets.is_empty() {
                chains = rig::parse_with_ik(&read(vfs, member.rig)?)?.1;
            }
            let sample = SimSampleV1 {
                clip_instance: key.instance,
                clip_group: key.group,
                weight: 1.,
                ..Default::default()
            };
            let (pose, leaves) = abi::pose::sample_pose_with_tracks(
                skeleton,
                &[sample],
                &model.rig.adjustments,
                |asked| {
                    ensure!(asked == key, "unexpected additional pose resource");
                    Ok(Cow::Borrowed(data.as_ref()))
                },
            )?;
            tracks = leaves;
            pose
        } else {
            skeleton.bone_morph_pose(model.rig.adjustments.iter().map(|(d, w)| (d, *w)))?
        };
        Ok(Self {
            model,
            role,
            placement: member.placement,
            occult: member.occult,
            pose,
            chains,
            targets,
            tracks,
        })
    }

    fn solve(
        &self,
        i: usize,
        samples: &[Sample],
        roles: &BTreeMap<Role, usize>,
    ) -> Result<Vec<Mat4>> {
        let skeleton = &self.model.rig.skeleton;
        let mut bindings = Vec::new();
        for goal in &self.targets {
            let Some(chain) = self.chains.get(goal.chain) else {
                continue;
            };
            if chain
                .info
                .get(goal.index as usize)
                .map_or(true, Option::is_none)
            {
                continue;
            }
            let Some(&partner) = roles.get(&goal.role) else {
                continue;
            };
            let actor = &samples[partner];
            let Some(slot) = actor.model.rig.skeleton.slot(goal.slot) else {
                continue;
            };
            let target = if partner == i {
                ik::Target::Joint(slot)
            } else {
                ik::Target::relative(self.placement, actor.placement, actor.pose.world()[slot])?
            };
            bindings.push(ik::Binding {
                chain: goal.chain,
                index: goal.index,
                target,
            });
        }
        let solved;
        let pose = if bindings.is_empty() {
            &self.pose
        } else {
            let mut local = self.pose.local().to_vec();
            let zero = Transform {
                translation: Vec3::ZERO,
                rotation: glam::Quat::from_array([0.; 4]),
                scale: Vec3::ZERO,
            };
            let mut world_deltas = vec![zero; local.len()];
            for (delta, weight) in &self.model.rig.adjustments {
                if let Some(slot) = skeleton.slot(delta.hash) {
                    world_deltas[slot].translation += Vec3::from_array(delta.translation) * *weight;
                    world_deltas[slot].scale += Vec3::from_array(delta.scale) * *weight;
                    world_deltas[slot].rotation += glam::Quat::from_array(delta.rotation) * *weight;
                }
            }
            abi::pose::with_ik_layers(&self.tracks, &[bindings], |layers| {
                ik::apply_layers(
                    skeleton,
                    &mut local,
                    &self.chains,
                    layers,
                    ik::Options {
                        world_deltas: Some(&world_deltas),
                        ..Default::default()
                    },
                )
            })?;
            solved = skeleton.restore_pose(local)?;
            &solved
        };
        Ok(pose
            .skinning()
            .iter()
            .map(|matrix| self.placement * *matrix)
            .chain([self.placement])
            .collect())
    }
}

pub(super) struct Resolved {
    pub model: model::Model,
    pub palette: Vec<Mat4>,
    pub occult: u32,
}

fn index_roles(roles: impl Iterator<Item = Option<Role>>) -> BTreeMap<Role, usize> {
    let mut index = BTreeMap::new();
    for (i, role) in roles.enumerate() {
        if let Some(role) = role {
            index.entry(role).or_insert(i);
        }
    }
    index
}

pub(super) fn resolve(members: Vec<Member>, vfs: &Vfs) -> Result<Vec<Resolved>> {
    let samples = members
        .into_iter()
        .map(|m| Sample::load(m, vfs))
        .collect::<Result<Vec<_>>>()?;
    let roles = index_roles(samples.iter().map(|s| s.role));
    // Resolve all external targets against one immutable snapshot. Rendering
    // order cannot change how a partner's slot was positioned.
    let palettes = samples
        .iter()
        .enumerate()
        .map(|(i, sample)| sample.solve(i, &samples, &roles))
        .collect::<Result<Vec<_>>>()?;
    Ok(samples
        .into_iter()
        .zip(palettes)
        .map(|(sample, palette)| Resolved {
            model: sample.model,
            palette,
            occult: sample.occult,
        })
        .collect())
}

#[test]
fn repeated_roles_match_the_first_actor_in_the_right_namespace() {
    let x = Role {
        namespace: 4,
        actor: 1,
    };
    let y = Role { actor: 2, ..x };
    let other_x = Role { namespace: 8, ..x };
    let roles = index_roles([Some(x), None, Some(y), Some(other_x), Some(x)].into_iter());
    assert_eq!(roles.get(&x), Some(&0));
    assert_eq!(roles.get(&y), Some(&2));
    assert_eq!(roles.get(&other_x), Some(&3));
    assert!(!roles.contains_key(&Role { namespace: 8, ..y }));
}
