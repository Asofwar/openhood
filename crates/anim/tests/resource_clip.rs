use std::{
    collections::HashMap,
    env,
    path::Path,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Mutex,
    },
};

use anyhow::{Context, Result};
use glam::{Quat, Vec3};
use oh_anim::{Clip, Playback, Skeleton};
use oh_formats::{
    clip::{self, Channel, Clip as ResourceClip, Key, Values},
    rig, types,
};
use oh_vfs::{GameInstall, Vfs};

#[test]
fn a_clip_without_a_joint_of_the_skeleton_keeps_the_lower_layer() {
    let skeleton =
        Skeleton::from_json(br#"{"version": 1, "joints": [{"id": 42, "name": "root"}]}"#).unwrap();
    let source = ResourceClip {
        name: "a_test",
        seconds_per_frame: 0.25,
        frame_count: 5,
        channels: vec![Channel {
            joint: 7,
            values: Values::Translation(vec![Key {
                frame: 0,
                flags: 0,
                value: [1., 2., 3.],
            }]),
        }],
    };
    let clip = Clip::from_resource(source, &skeleton).unwrap();
    assert_eq!(clip.duration(), 1.);
    let mut local = vec![skeleton.joints()[0].rest];
    local[0].translation = Vec3::X;
    clip.sample_onto(&skeleton, 0.5, Playback::Clamp, &mut local)
        .unwrap();
    assert_eq!(local[0].translation, Vec3::X);
}

#[test]
fn samples_resource_channels_on_joint_hashes_and_preserves_missing_channels() {
    let skeleton = Skeleton::from_json(
        br#"{
        "version": 1,
        "joints": [
            {"id": 42, "name": "root", "rest": {"translation": [0.0, 0.0, 3.0]}},
            {"id": 43, "parent": 42, "name": "tip",
             "rest": {"translation": [0.0, 1.0, 0.0]}}
        ]
    }"#,
    )
    .unwrap();
    let source = ResourceClip {
        name: "a_test",
        seconds_per_frame: 0.25,
        frame_count: 5,
        channels: vec![
            Channel {
                joint: 42,
                values: Values::Translation(vec![
                    Key {
                        frame: 0,
                        flags: 0,
                        value: [0., 0., 3.],
                    },
                    Key {
                        frame: 4,
                        flags: 0,
                        value: [4., 0., 3.],
                    },
                ]),
            },
            Channel {
                joint: 42,
                values: Values::Rotation(vec![Key {
                    frame: 0,
                    flags: 0,
                    value: [0., 0., 0., 0.99],
                }]),
            },
            Channel {
                joint: 77,
                values: Values::Translation(vec![Key {
                    frame: 0,
                    flags: 0,
                    value: [9., 9., 9.],
                }]),
            },
        ],
    };
    let clip = Clip::from_resource(source, &skeleton).unwrap();
    assert_eq!(clip.duration(), 1.);
    let pose = clip.sample(&skeleton, 0.875, Playback::Clamp).unwrap();
    assert_eq!(pose.local()[0].translation, Vec3::new(2., 0., 3.));
    assert!(pose.local()[0].rotation.abs_diff_eq(Quat::IDENTITY, 0.0001));
    assert_eq!(pose.local()[1].translation, Vec3::Y);
}

/// The rotation of a single joint at each of the times.
fn turns(keys: &[(u16, [f32; 4])], times: &[f32]) -> Vec<Quat> {
    let skeleton = Skeleton::from_json(
        br#"{"version": 1, "joints": [{"id": 42, "name": "root",
            "rest": {"rotation": [1.0, 0.0, 0.0, 0.0]}}]}"#,
    )
    .unwrap();
    let source = ResourceClip {
        name: "a_test",
        seconds_per_frame: 1.,
        frame_count: 20,
        channels: vec![Channel {
            joint: 42,
            values: Values::Rotation(
                keys.iter()
                    .map(|&(frame, value)| Key {
                        frame,
                        flags: 0,
                        value,
                    })
                    .collect(),
            ),
        }],
    };
    let clip = Clip::from_resource(source, &skeleton).unwrap();
    let turn = |&time: &f32| {
        let pose = clip.sample(&skeleton, time, Playback::Clamp).unwrap();
        pose.local()[0].rotation
    };
    times.iter().map(turn).collect()
}

#[test]
fn a_key_holds_until_the_last_frame_before_the_next_one() {
    let skeleton =
        Skeleton::from_json(br#"{"version": 1, "joints": [{"id": 42, "name": "root"}]}"#).unwrap();
    let key = |frame, flags, x| Key {
        frame,
        flags,
        value: [x, 0., 0.],
    };
    let source = ResourceClip {
        name: "a_test",
        seconds_per_frame: 0.25,
        frame_count: 13,
        channels: vec![Channel {
            joint: 42,
            // Bit 7 of the last key suppresses the way to it.
            values: Values::Translation(vec![key(2, 0, 1.), key(6, 0, 3.), key(10, 0x80, 7.)]),
        }],
    };
    let clip = Clip::from_resource(source, &skeleton).unwrap();
    let x = |frame: f32, playback| {
        let pose = clip.sample(&skeleton, frame * 0.25, playback).unwrap();
        pose.local()[0].translation.x
    };
    for (frame, expected) in [
        (0., 1.),
        (1.5, 1.),
        (2., 1.),
        (4., 1.),
        (5., 1.),
        (5.5, 2.),
        (6., 3.),
        (9.5, 3.),
        (10., 7.),
        (12., 7.),
    ] {
        assert_eq!(x(frame, Playback::Clamp), expected, "frame {frame}");
    }
    // The last key does not lead back to the first one.
    assert_eq!(x(11.5, Playback::Loop), 7.);
    assert_eq!(x(12., Playback::Loop), 1.);

    let after = Quat::from_rotation_y(1.);
    let keys = [(0, Quat::IDENTITY.to_array()), (4, after.to_array())];
    let found = turns(&keys, &[2., 3., 3.5, 4.]);
    let half = Quat::from_rotation_y(0.5);
    for (found, expected) in found
        .iter()
        .zip([Quat::IDENTITY, Quat::IDENTITY, half, after])
    {
        assert!(found.abs_diff_eq(expected, 1e-6), "{found} {expected}");
    }
}

#[test]
fn a_key_without_a_direction_leaves_the_rotation_to_its_neighbour() {
    // Frame 14 of `ac2o_jungleGym_windowIdle_playCute_x`: only the channel bias.
    const EMPTY: [f32; 4] = [4.324317e-5; 4];
    let before = Quat::from_rotation_y(0.5);
    let after = Quat::from_rotation_y(1.);
    let keys = [(13, before.to_array()), (14, EMPTY), (15, after.to_array())];
    let found = turns(&keys, &[13., 13.5, 14., 14.5, 15.]);
    for (found, expected) in found.iter().zip([before, before, after, after, after]) {
        assert!(found.abs_diff_eq(expected, 1e-6), "{found} {expected}");
    }
}

#[test]
fn keys_without_any_direction_turn_nothing() {
    // The tail of the same clip: zeros and values whose length overflows.
    let keys = [
        (1, [0., 1.6884821e25, 0., 1.812031e25]),
        (2, [0.; 4]),
        (14, [0.; 4]),
    ];
    for found in turns(&keys, &[0., 1., 1.5, 2., 8., 14., 19.]) {
        assert_eq!(found, Quat::IDENTITY);
    }
}

/// The channels of the clip that move a joint of the skeleton: binding skips
/// the others. `None` if there are none.
fn shared<'a>(clip: &ResourceClip<'a>, skeleton: &Skeleton) -> Option<ResourceClip<'a>> {
    fn copy<T: Copy>(keys: &[Key<T>]) -> Vec<Key<T>> {
        let key = |key: &Key<T>| Key { ..*key };
        keys.iter().map(key).collect()
    }
    let channels: Vec<_> = (clip.channels.iter())
        .filter(|channel| skeleton.slot(channel.joint).is_some())
        .map(|channel| Channel {
            joint: channel.joint,
            values: match &channel.values {
                Values::Translation(keys) => Values::Translation(copy(keys)),
                Values::Rotation(keys) => Values::Rotation(copy(keys)),
                Values::Scalar(keys) => Values::Scalar(copy(keys)),
                Values::Unkeyed(rule) => Values::Unkeyed(*rule),
            },
        })
        .collect();
    (!channels.is_empty()).then_some(ResourceClip { channels, ..*clip })
}

fn play(clip: ResourceClip<'_>, skeleton: &Skeleton) -> Result<()> {
    let (step, frames) = (clip.seconds_per_frame, clip.frame_count);
    let clip = Clip::from_resource(clip, skeleton)?;
    let mut local: Vec<_> = skeleton.joints().iter().map(|joint| joint.rest).collect();
    for frame in [0., 0.5, 1., 14., 14.5, f32::from(frames)] {
        clip.sample_onto(skeleton, frame * step, Playback::Clamp, &mut local)?;
    }
    Ok(())
}

#[test]
#[ignore = "requires OPENHOOD_GAME_DIR pointing to an installation"]
fn every_installed_clip_plays_on_every_rig_that_has_its_joints() -> Result<()> {
    let game = env::var_os("OPENHOOD_GAME_DIR").context("missing game path")?;
    let install = GameInstall::discover_with_user_content(Path::new(&game), None)?;
    let vfs = Vfs::new(install.sources().to_vec())?;
    let mut rigs = HashMap::new();
    for resource in vfs.iter().filter(|r| r.tgi().type_id == types::RIG) {
        let key = resource.tgi();
        let skeleton = vfs
            .read(&resource)
            .and_then(|bytes| Skeleton::from_rig(&rig::parse(&bytes)?));
        match skeleton {
            Ok(skeleton) => {
                let mut joints: Vec<_> = skeleton.joints().iter().map(|j| j.id).collect();
                joints.sort_unstable();
                rigs.entry(joints).or_insert((key, skeleton));
            }
            Err(error) => println!("rig {key}: {error:#}"),
        }
    }
    let resources: Vec<_> = vfs
        .iter()
        .filter(|r| r.tgi().type_id == types::CLIP)
        .collect();
    let next = AtomicUsize::new(0);
    let [deleted, binds] = [(); 2].map(|()| AtomicUsize::new(0));
    let failed = Mutex::new(Vec::new());
    let fail = |message| failed.lock().unwrap().push(message);
    std::thread::scope(|scope| {
        for _ in 0..12 {
            scope.spawn(|| {
                while let Some(resource) = resources.get(next.fetch_add(1, Ordering::Relaxed)) {
                    let key = resource.tgi();
                    let bytes = match vfs.read(resource) {
                        Ok(bytes) => bytes,
                        // A patch deletes a clip with an empty record.
                        Err(error) if format!("{error:#}").contains("has no stream") => {
                            deleted.fetch_add(1, Ordering::Relaxed);
                            continue;
                        }
                        Err(error) => {
                            fail(format!("{key}: {error:#}"));
                            continue;
                        }
                    };
                    let decoded = match clip::parse(&bytes) {
                        Ok(decoded) => decoded,
                        Err(error) => {
                            fail(format!("{key}: {error}"));
                            continue;
                        }
                    };
                    for (rig, skeleton) in rigs.values() {
                        let Some(clip) = shared(&decoded, skeleton) else {
                            continue;
                        };
                        binds.fetch_add(1, Ordering::Relaxed);
                        if let Err(error) = play(clip, skeleton) {
                            fail(format!("{key} on {rig}: {error:#}"));
                        }
                    }
                }
            });
        }
    });
    let failed = failed.into_inner().unwrap();
    println!(
        "{} clips, {deleted:?} of them deleted, {} rigs, {binds:?} binds, {} failed",
        resources.len(),
        rigs.len(),
        failed.len()
    );
    assert!(!resources.is_empty() && failed.is_empty(), "{failed:#?}");
    Ok(())
}
