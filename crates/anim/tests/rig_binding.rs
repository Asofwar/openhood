use glam::{Mat4, Vec3};
use oh_anim::Skeleton;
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
