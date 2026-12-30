use std::{borrow::Cow, cell::Cell};

use anyhow::Result;
use oh_anim::{ik, Skeleton, Transform};
use oh_formats::{
    clip::ZERO_TRANSLATION,
    morphs::BoneDelta,
    rig::{Bone, IkChain, Rig},
    types,
};

use crate::sim_frame::{
    pose::{sample_pose, sample_pose_with_tracks, tests::linear_clip, with_ik_layers},
    SimKeyV1, SimSampleV1,
};

fn mask(weights: &[f32]) -> Vec<u8> {
    let size = 60 + 4 * weights.len() as u32;
    let mut bytes = Vec::new();
    for word in [3, 1, 0, 0, 1, 1, 0, types::TRACK_MASK, 0, 44, size] {
        bytes.extend(word.to_le_bytes());
    }
    bytes.extend(b"TkMk");
    bytes.extend(0x201_u32.to_le_bytes());
    bytes.resize(100, 0);
    bytes.extend((weights.len() as u32).to_le_bytes());
    for weight in weights {
        bytes.extend(weight.to_le_bytes());
    }
    bytes
}

fn sample(priority: u32, seconds: f32, weight: f32, mask: u64) -> SimSampleV1 {
    SimSampleV1 {
        priority,
        seconds,
        weight,
        clip_instance: 1,
        mask: if mask == 0 {
            SimKeyV1::default()
        } else {
            SimKeyV1 {
                type_id: types::TRACK_MASK,
                group: 0,
                instance: mask,
            }
        },
        ..Default::default()
    }
}

#[test]
fn per_joint_coverage_survives_a_masked_crossfade_between_two_priorities() -> Result<()> {
    let (skeleton, clip) = linear_clip()?;
    let masks = [mask(&[1., 0., 0.5]), mask(&[0.25, 0.5, 0.25])];
    let reads = Cell::new(0usize);
    let read = |key: oh_dbpf::Tgi| {
        reads.set(reads.get() + 1);
        Ok(Cow::Borrowed(match key.type_id {
            types::CLIP => clip.as_slice(),
            types::TRACK_MASK => masks[key.instance as usize - 1].as_slice(),
            _ => unreachable!(),
        }))
    };
    let samples = [
        sample(10, 0.25, 1., 0),
        sample(20, 0.5, 0.75, 1),
        sample(20, 1., 0.25, 0),
        sample(30, 0., 1., 2),
    ];
    let bond = [(
        BoneDelta {
            hash: 3,
            translation: [0., 0.25, 0.],
            rotation: [0.; 4],
            scale: [0.; 3],
        },
        0.5,
    )];
    let plain = sample_pose(&skeleton, &samples, &bond, read)?;
    assert_eq!(reads.replace(0), 6);
    let (pose, tracks) = sample_pose_with_tracks(&skeleton, &samples, &bond, &[], read)?;
    assert_eq!(reads.get(), 6);
    assert_eq!(pose.local(), plain.local());
    assert_eq!(pose.world(), plain.world());
    assert_eq!(pose.skinning(), plain.skinning());
    assert!((pose.local()[2].translation.y - 1.71875).abs() < 1e-6);
    assert_eq!(tracks.len(), 4);
    for ((leaf, sample), expected) in tracks.iter().zip(samples).zip([1., 2., 4., 0.]) {
        assert_eq!(leaf.priority, sample.priority);
        assert_eq!(leaf.weight, sample.weight);
        assert_eq!(leaf.local[2].translation.y, expected);
    }
    assert_eq!(tracks[1].mask.as_deref(), Some(&[1., 0., 0.5][..]));
    let bindings = vec![vec![]; samples.len()];
    with_ik_layers(&tracks, &bindings, |layers| {
        let [high, fade, low] = layers else {
            panic!("expected three priority layers")
        };
        assert_eq!(high.remaining, None);
        assert_eq!(high.mask, Some(&[0.25, 0.5, 0.25][..]));
        assert_eq!(fade.remaining, Some(&[0.75, 0.5, 0.75][..]));
        assert_eq!(fade.mask, Some(&[1., 0.25, 0.625][..]));
        assert_eq!(fade.tracks.len(), 2);
        assert_eq!(fade.tracks[0].weight, 0.75);
        assert_eq!(fade.tracks[1].weight, 0.25);
        assert_eq!(fade.tracks[0].mask, tracks[1].mask.as_deref());
        assert_eq!(fade.tracks[1].mask, None);
        assert_eq!(low.remaining, Some(&[0., 0.375, 0.28125][..]));
        Ok(())
    })
}

/// Some installed masks were made for a skeleton of another size. A bone past
/// the end of the mask plays the clip in full, but offers no IK target.
#[test]
fn a_mask_of_another_size_covers_the_bones_it_has() -> Result<()> {
    let (skeleton, clip) = linear_clip()?;
    let rest = skeleton.joints()[2].rest.translation.y;
    for (weights, expected, kept) in [
        (&[0., 0.][..], 4., [0., 0., 0.]),
        (&[1., 1., 0., 1., 1.][..], rest, [1., 1., 0.]),
    ] {
        let mask = mask(weights);
        let read = |key: oh_dbpf::Tgi| {
            Ok(Cow::Borrowed(if key.type_id == types::CLIP {
                clip.as_slice()
            } else {
                mask.as_slice()
            }))
        };
        let samples = [sample(10, 1., 1., 1)];
        let (pose, tracks) = sample_pose_with_tracks(&skeleton, &samples, &[], &[], read)?;
        assert_eq!(pose.local()[2].translation.y, expected);
        assert_eq!(tracks[0].mask.as_deref(), Some(&kept[..]));
    }
    Ok(())
}

/// The clip moves the right hand only. Mirrored, it must move the left one,
/// with the mask of the right one, and leave the pose below it alone.
#[test]
fn a_mirrored_sample_moves_the_other_hand_over_the_lower_layers() -> Result<()> {
    let bone = |hash, parent, opposite, flags| Bone {
        name: format!("bone{hash}").into(),
        parent,
        opposite: Some(opposite),
        flags,
        hash,
        translation: [0.; 3],
        rotation: [0., 0., 0., 1.],
        scale: [1.; 3],
        scale_shear: None,
        inverse_bind: None,
    };
    let skeleton = Skeleton::from_rig(&Rig {
        major: 4,
        minor: 2,
        name: "hands".into(),
        bones: vec![
            bone(1, None, 0, 0b11),
            bone(2, Some(0), 2, 0b11111),
            bone(3, Some(0), 1, 0b11),
        ],
    })?;
    let (_, clip) = linear_clip()?;
    let weights = mask(&[0., 0., 0.5]);
    let read = |key: oh_dbpf::Tgi| {
        Ok(Cow::Borrowed(if key.type_id == types::CLIP {
            clip.as_slice()
        } else {
            weights.as_slice()
        }))
    };
    let mut upper = sample(2, 1., 1., 0);
    for (mirror, mask, hands) in [(0, 0, [0., 4.]), (1, 0, [4., 2.]), (1, 1, [2., 2.])] {
        upper.mirror = mirror;
        upper.mask = sample(0, 0., 0., mask).mask;
        let samples = [sample(1, 0.5, 1., 0), upper];
        let (pose, tracks) = sample_pose_with_tracks(&skeleton, &samples, &[], &[], read)?;
        let height = |joint: usize| pose.local()[joint].translation.y;
        assert_eq!(
            [height(1), height(2)],
            hands,
            "mirror {mirror}, mask {mask}"
        );
        if mask != 0 {
            assert_eq!(tracks[1].mask.as_deref(), Some(&[0., 0.5, 0.][..]));
        }
    }
    Ok(())
}

#[test]
fn a_higher_layer_without_targets_can_hide_a_lower_grip() -> Result<()> {
    let (skeleton, mut clip) = linear_clip()?;
    // Put the synthetic translation on Z to drive the information joint.
    let n = clip.len();
    clip[n - 4..].copy_from_slice(&(1023_u32 << 20).to_le_bytes());
    let mut info = [None; 11];
    info[0] = Some(2);
    let chain = IkChain {
        bones: vec![1],
        info,
        slot: Some(1),
        slot_offset: Some(0),
        pole: None,
        span: 1,
    };
    let mut goal = Transform::default();
    goal.translation.y = 6.;
    let bindings = [
        vec![ik::Binding {
            chain: 0,
            index: 0,
            target: ik::Target::External(goal),
        }],
        vec![],
    ];
    for (coverage, y) in [(0., 6.), (1., 1.)] {
        let weights = mask(&[0., coverage, 0.]);
        let (pose, tracks) = sample_pose_with_tracks(
            &skeleton,
            &[sample(1, 1., 1., 0), sample(2, 0., 1., 1)],
            &[],
            std::slice::from_ref(&chain),
            |key| {
                Ok(Cow::Borrowed(if key.type_id == types::CLIP {
                    clip.as_slice()
                } else {
                    weights.as_slice()
                }))
            },
        )?;
        let mut local = pose.local().to_vec();
        with_ik_layers(&tracks, &bindings, |layers| {
            ik::apply_layers(
                &skeleton,
                &mut local,
                std::slice::from_ref(&chain),
                layers,
                ik::Options::default(),
            )
        })?;
        assert_eq!(local[1].translation.y, y);
    }
    Ok(())
}

#[test]
fn zero_weight_samples_keep_their_binding_index_and_empty_input_is_valid() -> Result<()> {
    let (skeleton, clip) = linear_clip()?;
    let (pose, empty) = sample_pose_with_tracks(&skeleton, &[], &[], &[], |_| unreachable!())?;
    assert_eq!(pose.local(), skeleton.rest_pose()?.local());
    with_ik_layers(&empty, &[], |layers| {
        assert!(layers.is_empty());
        Ok(())
    })?;
    let samples = [
        sample(1, 0., 0., 0),
        sample(1, 0.25, 1., 0),
        sample(1, 1., 1., 0),
    ];
    let (pose, tracks) = sample_pose_with_tracks(&skeleton, &samples, &[], &[], |_| {
        Ok(Cow::Borrowed(&clip[..]))
    })?;
    assert_eq!(pose.local()[2].translation.y, 2.5);
    assert_eq!(tracks.len(), 3);
    assert!(with_ik_layers::<()>(&tracks, &[vec![]], |_| unreachable!()).is_err());
    let bindings = [
        vec![],
        vec![ik::Binding {
            chain: 0,
            index: 0,
            target: ik::Target::Joint(2),
        }],
        vec![],
    ];
    with_ik_layers(&tracks, &bindings, |layers| {
        assert_eq!(layers.len(), 1);
        assert_eq!(layers[0].mask, Some(&[1., 1., 1.][..]));
        assert_eq!(layers[0].tracks[0].weight, 0.);
        assert_eq!(layers[0].tracks[1].bindings[0].target, ik::Target::Joint(2));
        Ok(())
    })
}

/// The weight that a clip declares without keys is off, for the clips above it
/// too. Other bones with the same declaration keep the rest pose.
#[test]
fn a_target_that_a_lower_clip_switches_off_stays_off_above_it() -> Result<()> {
    const WEIGHT: usize = 2;
    const OFFSET: usize = 3;
    let skeleton = Skeleton::from_json(
        br#"{"version":1,"joints":[
            {"id":1,"name":"root"},
            {"id":3,"name":"anchor","parent":1},
            {"id":4,"name":"weight","parent":1,"rest":{"translation":[0,0,1]}},
            {"id":5,"name":"offset","parent":1,"rest":{"translation":[0,0.5,0]}}
        ]}"#,
    )?;
    let mut info = [None; 11];
    info[0] = Some(WEIGHT);
    let chain = IkChain {
        bones: vec![0],
        info,
        slot: Some(1),
        slot_offset: Some(OFFSET),
        pole: None,
        span: 0,
    };
    let plain = linear_clip()?.1;
    // The same clip with two channels that have no keys, before its last keys.
    let mut off = plain.clone();
    let keys = off.len() - 16;
    let mut rows = Vec::new();
    for joint in [4, 5] {
        for word in [0, joint, 0, 0, u32::from(ZERO_TRANSLATION) << 16] {
            rows.extend(word.to_le_bytes());
        }
    }
    off.splice(keys..keys, rows);
    let mut patch = |at: usize, word: u32| off[at..at + 4].copy_from_slice(&word.to_le_bytes());
    patch(8, (plain.len() - 56 + 40) as u32);
    for (at, word) in [(24, 3), (36, 116), (56, 116), (76, 116), (96, 116)] {
        patch(56 + at, word);
    }
    let read = |key: oh_dbpf::Tgi| {
        Ok(Cow::Borrowed(if key.instance == 2 {
            off.as_slice()
        } else {
            plain.as_slice()
        }))
    };
    let lower = SimSampleV1 {
        clip_instance: 2,
        ..sample(1, 0., 1., 0)
    };
    let chains = [chain];
    let sampled = |samples: &[SimSampleV1]| {
        let (pose, tracks) = sample_pose_with_tracks(&skeleton, samples, &[], &chains, read)?;
        // What is drawn does not change.
        assert_eq!(pose.local()[WEIGHT].translation.z, 1.);
        for track in &tracks {
            assert_eq!(track.local[OFFSET].translation.y, 0.5);
        }
        let weights = tracks.iter().map(|t| t.local[WEIGHT].translation.z);
        anyhow::Ok(weights.collect::<Vec<_>>())
    };
    let upper = sample(2, 0., 1., 0);
    assert_eq!(sampled(&[lower, upper])?, [0., 0.]);
    // Without the lower clip the rest pose gives the weight.
    assert_eq!(sampled(&[upper])?, [1.]);
    Ok(())
}
