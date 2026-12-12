use oh_anim::{Clip, Playback, Skeleton};
use proptest::prelude::*;

proptest! {
    #[test]
    fn malformed_animation_json_does_not_panic(input in proptest::collection::vec(any::<u8>(), 0..512)) {
        let _ = Skeleton::from_json(&input);
        let rig = Skeleton::from_json(RIG).unwrap();
        let _ = Clip::from_json(&input, &rig);
    }
}

#[test]
fn authored_demo_cycles_close_and_sit_changes_the_pose() -> anyhow::Result<()> {
    use oh_anim::demo::{self, Motion};
    let skeleton = demo::skeleton()?;
    for motion in [Motion::Idle, Motion::Walk] {
        let clip = demo::clip(&skeleton, motion)?;
        assert_eq!(
            clip.sample(&skeleton, 0., Playback::Clamp)?.world(),
            clip.sample(&skeleton, clip.duration(), Playback::Clamp)?
                .world()
        );
    }
    let sit = demo::clip(&skeleton, Motion::Sit)?;
    let pelvis = skeleton.slot(10).unwrap();
    assert!(
        sit.sample(&skeleton, sit.duration(), Playback::Clamp)?
            .world()[pelvis]
            .w_axis
            .y
            < 0.5
    );
    Ok(())
}

const RIG: &[u8] = br#"{"version":1,"joints":[
    {"id":30,"name":"tip","parent":20,"rest":{"translation":[0,1,0]}},
    {"id":10,"name":"base","rest":{"translation":[1,0,0]}},
    {"id":20,"name":"arm","parent":10,"rest":{"translation":[0,2,0]}}
]}"#;

const CLIP: &[u8] = br#"{"version":1,"duration":2,"tracks":[
    {"joint":10,"translation":[{"time":0,"value":[1,0,0]},{"time":2,"value":[3,0,0]}]},
    {"joint":20,"rotation":[{"time":0,"value":[0,0,0,1]},{"time":2,"value":[0,0,1,0]}],
                "scale":[{"time":0,"value":[1,1,1]},{"time":2,"value":[3,3,3]}]}
]}"#;

#[test]
fn keyed_channels_layer_over_a_pose_before_local_bone_adjustments() -> anyhow::Result<()> {
    use oh_formats::morphs::BoneDelta;
    let rig = Skeleton::from_json(RIG)?;
    let clip = Clip::from_json(CLIP, &rig)?;
    let mut local = rig.rest_pose()?.local().to_vec();
    let base = rig.slot(10).unwrap();
    let arm = rig.slot(20).unwrap();
    let tip = rig.slot(30).unwrap();
    local[arm].translation.x = 4.;
    local[tip].translation.y = 8.;
    assert!(clip
        .sample_onto(&rig, 1., Playback::Clamp, &mut local[..2])
        .is_err());
    clip.sample_onto(&rig, 1., Playback::Clamp, &mut local)?;
    assert_eq!(local[arm].translation.x, 4.);
    assert_eq!(local[tip].translation.y, 8.);
    assert_eq!(local[base].translation.x, 2.);
    let delta = BoneDelta {
        hash: 10,
        translation: [3., 0., 0.],
        rotation: [0.; 4],
        scale: [0.; 3],
    };
    let pose = rig.apply_bone_morphs(local, [(&delta, 0.5)])?;
    assert_eq!(pose.local()[base].translation.x, 3.5);
    assert_eq!(pose.local()[arm].translation.x, 4.);
    assert_eq!(pose.local()[tip].translation.y, 8.);
    assert!(rig.apply_bone_morphs(Vec::new(), [(&delta, 1.)]).is_err());
    Ok(())
}

#[test]
fn local_world_and_inverse_bind_matrices_follow_the_parent_chain() -> anyhow::Result<()> {
    let rig = Skeleton::from_json(RIG)?;
    let tip = rig.slot(30).unwrap();
    let rest = rig.rest_pose()?;
    assert_eq!(rest.world()[tip].w_axis.to_array(), [1., 3., 0., 1.]);
    assert_eq!(
        rig.inverse_bind()[tip].w_axis.to_array(),
        [-1., -3., 0., 1.]
    );
    let clip = Clip::from_json(CLIP, &rig)?;
    let pose = clip.sample(&rig, 1., Playback::Clamp)?;
    assert_eq!(pose.local()[tip].translation.to_array(), [0., 1., 0.]);
    assert!((pose.world()[tip].w_axis.x - 0.).abs() < 1e-5);
    assert!((pose.world()[tip].w_axis.y - 2.).abs() < 1e-5);
    assert!((pose.skinning()[tip].x_axis.y - 2.).abs() < 1e-5);
    Ok(())
}

#[test]
fn clamps_or_wraps_at_the_exact_clip_boundaries() -> anyhow::Result<()> {
    let rig = Skeleton::from_json(RIG)?;
    let clip = Clip::from_json(CLIP, &rig)?;
    let base = rig.slot(10).unwrap();
    let x = |time, mode| {
        clip.sample(&rig, time, mode)
            .map(|pose| pose.world()[base].w_axis.x)
    };
    assert_eq!(x(-0.25, Playback::Clamp)?, 1.);
    assert_eq!(x(2., Playback::Clamp)?, 3.);
    assert_eq!(x(2., Playback::Loop)?, 1.);
    assert_eq!(x(5., Playback::Loop)?, 2.);
    assert_eq!(x(-1., Playback::Loop)?, 2.);
    assert!(x(f32::NAN, Playback::Loop).is_err());
    Ok(())
}

#[test]
fn rejects_missing_parents_cycles_zero_quaternions_and_invalid_keys() -> anyhow::Result<()> {
    for malformed in [
        r#"{"version":1,"joints":[{"id":1,"name":"root"},{"id":2,"name":"a","parent":3},{"id":3,"name":"b","parent":2}]}"#,
        r#"{"version":1,"joints":[{"id":1,"name":"root"},{"id":2,"name":"a","parent":99}]}"#,
        r#"{"version":1,"joints":[{"id":1,"name":"root","rest":{"rotation":[0,0,0,0]}}]}"#,
        r#"{"version":1,"joints":[{"id":1,"name":"root","rest":{"scale":[1,0,1]}}]}"#,
        r#"{"version":2,"joints":[]}"#,
    ] {
        assert!(
            Skeleton::from_json(malformed.as_bytes()).is_err(),
            "{malformed}"
        );
    }
    let rig = Skeleton::from_json(RIG)?;
    for malformed in [
        r#"{"version":1,"duration":1,"tracks":[{"joint":999}]}"#,
        r#"{"version":1,"duration":1,"tracks":[{"joint":10,"rotation":[{"time":0,"value":[0,0,0,0]}]}]}"#,
        r#"{"version":1,"duration":1,"tracks":[{"joint":10,"scale":[{"time":0,"value":[1,1,1]},{"time":0,"value":[1,1,1]}]}]}"#,
        r#"{"version":1,"duration":1,"tracks":[{"joint":10,"translation":[{"time":2,"value":[1,1,1]}]}]}"#,
    ] {
        assert!(
            Clip::from_json(malformed.as_bytes(), &rig).is_err(),
            "{malformed}"
        );
    }
    assert!(rig.evaluate(&[]).is_err());
    Ok(())
}
