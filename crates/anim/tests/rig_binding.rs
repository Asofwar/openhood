use glam::{Mat4, Vec3};
use oh_anim::Skeleton;
use oh_formats::morphs::BoneDelta;
use oh_formats::rig::{Bone, Rig};

#[test]
fn resolves_forward_parent_by_hash_and_evaluates_the_rest_pose() {
    let root = Bone {
        name: "base",
        hash: 0xf123_0001,
        parent: None,
        translation: [0., 2., 0.],
        rotation: [0., 0., 0.5, 0.5],
        scale: [1., 1., 1.],
    };
    let tip = Bone {
        name: "tip",
        hash: 0x8123_abcd,
        parent: Some(1),
        translation: [1., 0., 0.],
        rotation: [0., 0., 0., 1.],
        scale: [1., 2., 1.],
    };
    let mut rig = Rig {
        major: 4,
        minor: 2,
        name: "example",
        bones: vec![tip, root],
    };
    let skeleton = Skeleton::from_rig(&rig).unwrap();
    let pose = skeleton.rest_pose().unwrap();
    assert_eq!(skeleton.slot(0x8123_abcd), Some(0));
    assert_eq!(skeleton.joints()[0].parent, Some(0xf123_0001));
    assert!(pose.world()[0]
        .transform_point3(Vec3::ZERO)
        .abs_diff_eq(Vec3::new(0., 3., 0.), 0.0001));
    assert!(pose
        .skinning()
        .iter()
        .all(|matrix| matrix.abs_diff_eq(Mat4::IDENTITY, 0.0001)));

    rig.bones[0].hash = rig.bones[1].hash;
    assert!(Skeleton::from_rig(&rig).is_err());
}

#[test]
fn weighted_bone_morph_preserves_bind_and_moves_descendants() {
    let skeleton = Skeleton::from_json(
        br#"{"version":1,"joints":[{"id":1,"name":"root"},{"id":2,"name":"tip","parent":1,"rest":{"translation":[1,0,0]}}]}"#,
    )
    .unwrap();
    let adjustment = BoneDelta {
        hash: 1,
        translation: [2., 0., 0.],
        scale: [0.5, 0., 0.],
        rotation: [
            0.,
            0.,
            std::f32::consts::FRAC_1_SQRT_2,
            std::f32::consts::FRAC_1_SQRT_2 - 1.,
        ],
    };
    let tip = skeleton.slot(2).unwrap();
    let pose = skeleton.bone_morph_pose([(&adjustment, 0.5)]).unwrap();
    let point = Vec3::X;
    assert!(pose.skinning()[tip].transform_point3(point).abs_diff_eq(
        Vec3::new(
            1. + 1.25 * std::f32::consts::FRAC_1_SQRT_2,
            1.25 * std::f32::consts::FRAC_1_SQRT_2,
            0.
        ),
        0.0001
    ));
    assert!(skeleton.rest_pose().unwrap().skinning()[tip]
        .transform_point3(point)
        .abs_diff_eq(point, 0.0001));
    let translation_only = BoneDelta {
        rotation: [0.; 4],
        ..adjustment
    };
    let pose = skeleton
        .bone_morph_pose([(&translation_only, 0.5)])
        .unwrap();
    assert!(pose.skinning()[tip]
        .transform_point3(point)
        .abs_diff_eq(Vec3::new(2.25, 0., 0.), 0.0001));
}
