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
            solved = after_ik(
                skeleton,
                &self.pose,
                &self.model.rig.adjustments,
                &self.chains,
                &self.tracks,
                &[bindings],
            )?;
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

/// `pose` with the limbs moved to the `bindings` of each track.
fn after_ik(
    skeleton: &oh_anim::Skeleton,
    pose: &Pose,
    adjustments: &[(oh_formats::morphs::BoneDelta, f32)],
    chains: &[rig::IkChain],
    tracks: &[abi::pose::SampledTrack],
    bindings: &[Vec<ik::Binding>],
) -> Result<Pose> {
    let mut local = pose.local().to_vec();
    let zero = Transform {
        translation: Vec3::ZERO,
        rotation: glam::Quat::from_array([0.; 4]),
        scale: Vec3::ZERO,
    };
    let mut world_deltas = vec![zero; local.len()];
    for (delta, weight) in adjustments {
        if let Some(slot) = skeleton.slot(delta.hash) {
            world_deltas[slot].translation += Vec3::from_array(delta.translation) * *weight;
            world_deltas[slot].scale += Vec3::from_array(delta.scale) * *weight;
            world_deltas[slot].rotation += glam::Quat::from_array(delta.rotation) * *weight;
        }
    }
    abi::pose::with_ik_layers(tracks, bindings, |layers| {
        ik::apply_layers(
            skeleton,
            &mut local,
            chains,
            layers,
            ik::Options {
                world_deltas: Some(&world_deltas),
                ..Default::default()
            },
        )
    })?;
    // An outfit may reflect a joint, as on a lot.
    skeleton.apply_bone_morphs(local, [])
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
        .enumerate()
        .map(|(i, m)| Sample::load(m, vfs).with_context(|| format!("pose member {i}")))
        .collect::<Result<Vec<_>>>()?;
    let roles = index_roles(samples.iter().map(|s| s.role));
    // Resolve all external targets against one immutable snapshot. Rendering
    // order cannot change how a partner's slot was positioned.
    let palettes = samples
        .iter()
        .enumerate()
        .map(|(i, sample)| {
            let palette = sample.solve(i, &samples, &roles);
            palette.with_context(|| format!("solve the pose of member {i}"))
        })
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

#[test]
fn a_joint_that_an_outfit_reflects_keeps_its_pose_after_ik() -> Result<()> {
    let skeleton = oh_anim::Skeleton::from_json(
        br#"{"version":1,"joints":[{"id":1,"name":"root"},{"id":2,"name":"ear","parent":1}]}"#,
    )?;
    let mirror = oh_formats::morphs::BoneDelta {
        hash: 2,
        translation: [0.; 3],
        rotation: [0.; 4],
        scale: [-1.5, 0., 0.],
    };
    let adjustments = [(mirror, 1.)];
    let pose = skeleton.bone_morph_pose(adjustments.iter().map(|(d, w)| (d, *w)))?;
    assert_eq!(pose.local()[1].scale.x, -0.5);
    let solved = after_ik(&skeleton, &pose, &adjustments, &[], &[], &[])?;
    assert_eq!(solved.world(), pose.world());
    Ok(())
}

/// Counts only: the outfits belong to the Sims of a save.
#[test]
#[ignore = "requires OPENHOOD_GAME_DIR, OPENHOOD_USER_DIR and OPENHOOD_BOOT_SAVE"]
fn every_saved_outfit_can_take_a_portrait_pose() -> Result<()> {
    use oh_formats::{saved_outfits, sim_presets};
    use std::{env::var_os, path::Path};
    let game = var_os("OPENHOOD_GAME_DIR").context("set OPENHOOD_GAME_DIR")?;
    let user = var_os("OPENHOOD_USER_DIR").context("set OPENHOOD_USER_DIR")?;
    let slot = var_os("OPENHOOD_BOOT_SAVE").context("set OPENHOOD_BOOT_SAVE")?;
    let install =
        oh_vfs::GameInstall::discover_with_user_content(Path::new(&game), Some(Path::new(&user)))?;
    let cache = tempfile::tempdir()?;
    let vfs = Vfs::with_cache(install.sources().to_vec(), &cache.path().join("index"))?;
    let home = crate::saved_scene::SavedLotSelection::open(Path::new(&slot))?;
    let save = oh_dbpf::Package::open(&home.world)?;
    let find = |key: Tgi| {
        let entry = save.entries().iter().find(|entry| entry.tgi == key);
        entry.map(|entry| save.read(entry)).transpose()
    };
    let ids = saved_outfits::parse_key_ids(&find(saved_outfits::KEY_TABLE)?.context("key table")?)?;
    // The first Sim of a couple, a2a_couple_simA_portraitPose_armBehindBack_x.
    let clip = vfs.instance_matches(types::CLIP, 0x2ea7_fd6d_b6e7_b2e1);
    let couple = [SimSampleV1 {
        clip_instance: clip
            .first()
            .context("the first household pose")?
            .tgi()
            .instance,
        clip_group: clip[0].tgi().group,
        weight: 1.,
        ..Default::default()
    }];
    let (mut taken, mut reflected, mut without_rig) = (0, 0, 0);
    for instance in saved_outfits::FIRST_OUTFIT_CHUNK.. {
        let key = Tgi {
            type_id: saved_outfits::STREAM_TYPE,
            group: 0,
            instance,
        };
        let Some(chunk) = find(key)? else { break };
        for (key, bytes) in saved_outfits::parse_outfit_chunk(&chunk, &ids)? {
            let outfit = sim_presets::parse_simo(&bytes)?;
            let character = oh_assets::game_character::from_outfit(&vfs, key, outfit)?;
            let Some(rig) = character.rig_key().filter(|rig| vfs.get(rig).is_some()) else {
                without_rig += 1;
                continue;
            };
            let skeleton = abi::pose::load_skeleton(rig, |key| read(&vfs, key))?;
            let adjustments: Vec<_> = character
                .bone_morphs(&vfs)
                .adjustments
                .into_iter()
                .map(|a| (a.delta, a.weight))
                .collect();
            let grown = character.outfit.appearance.age_gender_species() & 0x70 != 0;
            let samples = if grown { &couple[..] } else { &[] };
            let (pose, tracks) =
                abi::pose::sample_pose_with_tracks(&skeleton, samples, &adjustments, |key| {
                    Ok(read(&vfs, key)?.into_owned().into())
                })?;
            let mirrored = pose
                .local()
                .iter()
                .any(|joint| joint.scale.min_element() <= 0.);
            reflected += i32::from(mirrored);
            let bindings = vec![Vec::new(); tracks.len()];
            let solved = after_ik(&skeleton, &pose, &adjustments, &[], &tracks, &bindings);
            solved.with_context(|| format!("mirrored: {mirrored}"))?;
            taken += 1;
        }
    }
    println!("{taken} outfits, {reflected} reflect a joint, {without_rig} without a rig");
    assert!(taken > 0);
    Ok(())
}
