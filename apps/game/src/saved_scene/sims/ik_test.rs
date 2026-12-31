//! A Sim on a vehicle: its clip holds the root elsewhere, IK brings it to the seat.
use super::*;
use glam::Quat;
use oh_formats::{clip, rig, types};
use std::borrow::Cow;

const CHAIN: rig::IkChain = rig::IkChain {
    bones: Vec::new(),
    info: [
        Some(2),
        None,
        None,
        None,
        None,
        None,
        None,
        None,
        None,
        None,
        None,
    ],
    pole: None,
    slot: Some(3),
    slot_offset: Some(4),
    span: 0,
};

/// Moves joint 3 from 0 to 4 m along Y within a second and keeps joint 7 at zero.
fn clip_bytes() -> Vec<u8> {
    let mut body = Vec::from(*b"_pilC3S_");
    let head = [2u32, 0, 1f32.to_bits(), 2, 2, 0, 56, 96, 48, 54];
    body.extend(head.into_iter().flat_map(u32::to_le_bytes));
    body.extend(b"pose\0\0\0\0");
    let one = 1f32.to_bits();
    let channels = [
        [96u32, 3, 0, 4f32.to_bits(), 0x0112_0002],
        [96, 7, 0, one, u32::from(clip::ZERO_TRANSLATION) << 16],
    ];
    let keys = [0u32, 0, 1, 1023 << 10];
    let channel = channels.concat().into_iter().chain(keys);
    body.extend(channel.flat_map(u32::to_le_bytes));
    let mut bytes = vec![0; 56];
    bytes[8..12].copy_from_slice(&(body.len() as u32).to_le_bytes());
    bytes[12..16].copy_from_slice(&44u32.to_le_bytes());
    bytes.extend(body);
    bytes
}

#[test]
fn the_root_follows_a_target_on_another_object_in_every_frame() -> Result<()> {
    let mut rig = pose::Rig::new(oh_anim::Skeleton::from_json(
        br#"{"version":1,"joints":[
            {"id":1,"name":"origin"},
            {"id":3,"name":"body","parent":1},
            {"id":4,"name":"weight","parent":1,"rest":{"translation":[0,0,1]}},
            {"id":5,"name":"grip","parent":1},
            {"id":6,"name":"offset","parent":1},
            {"id":7,"name":"switched_off","parent":1,"rest":{"translation":[0,0,1]}}
        ]}"#,
    )?);
    rig.chains = Some(vec![rig::IkChain {
        bones: vec![1],
        ..CHAIN
    }]);
    let seat = Vec3::new(0.25, 0.5, -1.);
    let target = SimIkTargetV1 {
        priority: 7,
        external: 1,
        translation: seat.to_array(),
        rotation: Quat::from_rotation_y(0.5).to_array(),
        ..Default::default()
    };
    // The clip gives this one no weight, although the rig does.
    let own = SimIkTargetV1 {
        priority: 7,
        index: 1,
        slot: 1,
        ..Default::default()
    };
    let mut at = |seconds, targets: &[SimIkTargetV1]| {
        let sample = SimSampleV1 {
            priority: 7,
            clip_instance: 1,
            seconds,
            weight: 1.,
            ..Default::default()
        };
        let read = |_| Ok(Cow::Owned(clip_bytes()));
        let pose = rig.pose(read, &[sample], &[], &[], targets)?;
        anyhow::Ok(pose.world()[1].w_axis.truncate())
    };
    for seconds in [0., 0.25, 0.75, 1.] {
        let clip = at(seconds, &[])?;
        assert!(clip.abs_diff_eq(Vec3::Y * 4. * seconds, 0.01), "{clip}");
        let held = at(seconds, &[own, target])?;
        assert!(held.abs_diff_eq(seat, 1e-4), "{held} at {seconds}");
        // A chain that the rig does not have leaves the clip alone.
        let other = SimIkTargetV1 { chain: 9, ..target };
        assert!(at(seconds, &[other])?.abs_diff_eq(clip, 1e-5));
    }
    Ok(())
}

#[test]
#[ignore = "requires OPENHOOD_GAME_DIR"]
fn installed_riders_sit_on_their_seats() -> Result<()> {
    let game = std::env::var_os("OPENHOOD_GAME_DIR").context("set OPENHOOD_GAME_DIR")?;
    let install = oh_vfs::GameInstall::discover(std::path::Path::new(&game))?;
    let vfs = Vfs::new(install.sources().to_vec())?;
    for (name, clip, rig, ending) in [
        ("cyclist", 0xcda3_74de_ce11_4d03, "curig", ""), // c2o_bicycle_ride_pose_x
        ("driver", 0x0f73_fa6a_28f1_a022, "aurig", ""),  // a2o_sedan_drive_driver_x
        // a2o_sedan_drive_passenger_x, whose state adds the number of the seat.
        ("passenger", 0x39fd_3a89_8a28_0312, "aurig", "_03"),
    ] {
        rider_sits(&vfs, clip, rig, ending).context(name)?;
    }
    Ok(())
}

fn rider_sits(vfs: &Vfs, clip: u64, rig_name: &str, ending: &str) -> Result<()> {
    let slot_of = |target: &clip::IkTarget<'_>| {
        oh_formats::audio_layers::name_hash(&format!("{}{ending}", target.slot))
    };
    let found = vfs.instance_matches(types::CLIP, clip);
    let key = found.first().context("missing clip")?.tgi();
    let bytes = read(vfs, key)?.into_owned();
    let own = clip::actor_hash(&bytes)?;
    let links = clip::parse_ik_chains(&bytes)?;
    let foreign = |target: &&clip::IkTarget<'_>| Some(target.actor_hash) != own;
    let wanted: Vec<_> = links
        .iter()
        .flat_map(|chain| chain.targets.iter().filter(foreign))
        .map(slot_of)
        .collect();
    let is_seat = |target: &clip::IkTarget<'_>| target.slot.starts_with("_IKtarget_seat");
    // The root comes last.
    let seated = links.len() - 1;
    let mut held = links[seated].targets.iter();
    let seat = slot_of(held.find(|target| is_seat(target)).context("no seat")?);
    let vehicle = vfs
        .iter_type(types::RIG)
        .filter_map(|entry| {
            let bytes = read(vfs, entry.tgi()).ok()?;
            oh_anim::Skeleton::from_rig(&rig::parse(&bytes).ok()?).ok()
        })
        .find(|rig| wanted.iter().all(|&slot| rig.slot(slot).is_some()))
        .context("no vehicle rig")?;
    let rest = vehicle.rest_pose()?;
    let mut targets = Vec::new();
    for (chain, links) in (0..).zip(&links) {
        for target in &links.targets {
            let mut goal = SimIkTargetV1 {
                chain,
                index: target.index,
                slot: target.slot_hash,
                ..Default::default()
            };
            if foreign(&target) {
                let slot = vehicle.slot(slot_of(target)).context("slot")?;
                let (_, rotation, place) = rest.world()[slot].to_scale_rotation_translation();
                goal.external = 1;
                goal.translation = place.to_array();
                goal.rotation = rotation.to_array();
            }
            targets.push(goal);
        }
    }
    let place = |hash| rest.world()[vehicle.slot(hash).unwrap()].w_axis.truncate();
    let name = rig_name
        .bytes()
        .fold(0xcbf2_9ce4_8422_2325u64, |hash, byte| {
            hash.wrapping_mul(0x0100_0000_01b3) ^ u64::from(byte)
        });
    let found = vfs.instance_matches(types::RIG, name);
    let mut rider = pose::Rig::load(vfs, found.first().context("missing rig")?.tgi())?;
    let frames = clip::parse(&bytes)?;
    let end = f32::from(frames.frame_count - 1) * frames.seconds_per_frame;
    for part in [0., 0.5, 1.] {
        let sample = SimSampleV1 {
            clip_instance: key.instance,
            clip_group: key.group,
            seconds: end * part,
            weight: 1.,
            ..Default::default()
        };
        let mut gap = |targets: &[SimIkTargetV1]| {
            let posed = rider.pose(|key| read(vfs, key), &[sample], &[], &[], targets)?;
            let chains = match &rider.chains {
                Some(chains) => chains.clone(),
                None => rig::parse_with_ik(&read(vfs, found[0].tgi())?)?.1,
            };
            let chain = &chains[seated];
            let root = chain.bones.last().context("no root")?;
            let offset = chain.slot_offset.context("no offset of the root")?;
            let gap = posed.world()[*root].w_axis.truncate() - place(seat);
            // The clip keeps the root this far from the seat.
            anyhow::Ok(gap.length() - posed.local()[offset].translation.length())
        };
        let (before, after) = (gap(&[])?, gap(&targets)?);
        println!("{clip:016X} {part}: root to seat {before:.3} m, with IK {after:.3} m");
        assert!(before > 0.2 && after.abs() < 0.001, "{before} {after}");
    }
    Ok(())
}
