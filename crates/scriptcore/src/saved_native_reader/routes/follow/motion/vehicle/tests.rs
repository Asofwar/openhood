use super::*;
use oh_formats::rig::Bone;

fn bone(name: &'static str, parent: Option<usize>, translation: [f32; 3]) -> Bone<'static> {
    Bone {
        name: name.into(),
        hash: wheel_id(name),
        parent,
        opposite: None,
        flags: 0,
        translation,
        rotation: [0., 0., 0., 1.],
        scale: [1.; 3],
        scale_shear: None,
        inverse_bind: None,
    }
}

fn rig(bones: Vec<Bone<'static>>) -> Rig<'static> {
    Rig {
        major: 4,
        minor: 2,
        name: "test frame".into(),
        bones,
    }
}

#[test]
fn a_bicycle_uses_both_parent_chains_in_model_space() {
    let mut parent = bone("fork", None, [5., 3., -1.]);
    parent.rotation = [0., 1., 0., 0.];
    let skeleton = rig(vec![
        parent,
        bone("FRONT_wheel_position", Some(0), [1., 0., 1.]),
        bone("rear_wheel_position", None, [0., 0., -2.]),
    ]);
    assert_eq!(wheelbase(Body::Bicycle, &skeleton).unwrap(), 5.);
}

#[test]
fn missing_bones_and_a_malformed_transform_have_different_outcomes() {
    let mut skeleton = rig(vec![bone("front_wheel_position", None, [0.; 3])]);
    assert_eq!(wheelbase(Body::Bicycle, &skeleton).unwrap(), 1.);
    assert!(wheelbase(Body::Car, &skeleton).is_err());
    skeleton
        .bones
        .push(bone("rear_wheel_position", Some(1), [0.; 3]));
    assert!(wheelbase(Body::Bicycle, &skeleton).is_err());
}

#[test]
fn the_car_uses_wheels_on_the_same_side() {
    let skeleton = rig(vec![
        bone("front_L_wheelStructure", None, [-1., 0., 2.]),
        bone("rear_L_wheelStructure", None, [-1., 0., -1.5]),
        bone("front_R_wheelStructure", None, [1., 0., 2.]),
    ]);
    assert_eq!(wheelbase(Body::Car, &skeleton).unwrap(), 3.5);
}

#[test]
fn the_inclined_frame_keeps_its_unnormalized_side_axes() {
    let mut pose = Progress {
        distance: 0.,
        projected: None,
        stopped: false,
        finished: false,
        position: [0.; 3],
        rotation: [0., 0., 0., 1.],
    };
    place(&mut pose, [0., 0., 2.], [0., 3., 4.], 2.);
    let [x, y, z] = pose.position;
    assert_eq!(x, 0.);
    assert!((y - 1.8).abs() < 1e-6 && (z - 2.4).abs() < 1e-6);
    let [x, y, z, w] = pose.rotation;
    assert_eq!([y, z], [0., 0.]);
    assert!((x + 0.3).abs() < 1e-6 && (w - 0.9).abs() < 1e-6);
    let old = pose;
    place(&mut pose, [0., 3., 4.], [0., 3., 4.], 2.);
    assert_eq!(pose, old);
    place(&mut pose, [0.; 3], old.position, 2.);
    assert_eq!(pose, old);
}
