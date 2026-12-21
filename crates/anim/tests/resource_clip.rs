use glam::{Quat, Vec3};
use oh_anim::{Clip, Playback, Skeleton};
use oh_formats::clip::{Channel, Clip as ResourceClip, Key, Values};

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
    let pose = clip.sample(&skeleton, 0.5, Playback::Clamp).unwrap();
    assert_eq!(pose.local()[0].translation, Vec3::new(2., 0., 3.));
    assert!(pose.local()[0].rotation.abs_diff_eq(Quat::IDENTITY, 0.0001));
    assert_eq!(pose.local()[1].translation, Vec3::Y);
}
