use std::f32::consts::{FRAC_PI_2, PI};

use glam::{Quat, Vec3};
use serde_json::json;

use super::{Parameters, State};
use crate::{Skeleton, Transform};

// Synthetic inputs. Durations and limits are independent so swapped fields show up.
const WORDS: [f32; 11] = [0.75, 1.6, 52., 42., 16., 39., 28., 19., 8., 0., 0.];
const EXTRA: [f32; 4] = [0.13, 0.061, 0.37, 0.17];

fn parameters() -> Parameters {
    Parameters::from_words(WORDS, EXTRA)
}

fn fixture(names: &[&str]) -> (Skeleton, Vec<Transform>) {
    let head = names.iter().position(|n| *n == "b__Head__");
    let joints: Vec<_> = names
        .iter()
        .enumerate()
        .map(|(i, name)| {
            let parent = if name.contains("Eye") {
                head
            } else {
                i.checked_sub(1)
            };
            json!({"id": i, "name": name, "parent": parent})
        })
        .collect();
    let skeleton = Skeleton::from_json(
        &serde_json::to_vec(&json!({
            "version": 1, "joints": joints
        }))
        .unwrap(),
    )
    .unwrap();
    let pose = skeleton.rest_pose().unwrap().local().to_vec();
    (skeleton, pose)
}

const HUMAN: &[&str] = &[
    "root",
    "b__Spine1__",
    "b__Neck__",
    "b__Head__",
    "b__EyeArea__",
    "b__LeftEye__",
    "b__RightEye__",
];

const ANIMAL: &[&str] = &[
    "b__Spine1__",
    "b__Neck0__",
    "b__Neck1__",
    "b__Neck2__",
    "b__Neck3__",
    "b__Head__",
    "b__LeftEye__",
    "b__RightEye__",
];

fn scalar(actual: f32, expected: f32) {
    assert!((actual - expected).abs() < 2e-5, "{actual} != {expected}");
}

fn rotation(actual: Quat, expected: Quat) {
    assert!(actual.is_normalized());
    assert!(
        actual.abs_diff_eq(expected, 2e-5) || actual.abs_diff_eq(-expected, 2e-5),
        "{actual:?} != {expected:?}"
    );
}

#[test]
fn ramp_and_turn_speed_are_independent_and_release_uses_the_previous_target() {
    let (skeleton, pose) = fixture(HUMAN);
    let mut state = State::default();
    let mut local = pose.clone();
    state
        .apply(
            &skeleton,
            &mut local,
            Vec3::X.to_array(),
            true,
            0.375,
            &parameters(),
        )
        .unwrap();
    let turn = 2. * WORDS[2].to_radians() * 0.375 / WORDS[1];
    scalar(state.weight, 0.5);
    scalar(state.yaw, turn);
    rotation(local[2].rotation, Quat::from_rotation_y(turn * 0.25));
    rotation(local[3].rotation, local[2].rotation);
    rotation(local[5].rotation, Quat::from_rotation_y(EXTRA[0] * 0.5));
    assert_eq!(local[..2], pose[..2]);
    assert_eq!(local[4], pose[4]);

    local.clone_from(&pose);
    state
        .apply(
            &skeleton,
            &mut local,
            Vec3::X.to_array(),
            false,
            0.1875,
            &parameters(),
        )
        .unwrap();
    scalar(state.weight, 0.25);
    scalar(state.yaw, turn * 1.5);
    rotation(local[2].rotation, Quat::from_rotation_y(turn * 1.5 * 0.125));

    local.clone_from(&pose);
    state
        .apply(
            &skeleton,
            &mut local,
            Vec3::X.to_array(),
            false,
            2.,
            &parameters(),
        )
        .unwrap();
    scalar(state.weight, 0.);
    scalar(state.yaw, WORDS[2].to_radians());
    assert_eq!(local, pose);
}

#[test]
fn eyes_converge_from_separate_origins_after_the_head_moves() {
    let (skeleton, mut local) = fixture(HUMAN);
    local[5].translation.x = -0.04;
    local[6].translation.x = 0.04;
    let target = [1., 0., 1.];
    State::default()
        .apply(&skeleton, &mut local, target, true, 2., &parameters())
        .unwrap();
    rotation(local[3].rotation, Quat::from_rotation_y(PI / 8.));
    let toe_in = (0.04f32 / 2f32.sqrt()).atan();
    rotation(local[5].rotation, Quat::from_rotation_y(toe_in));
    rotation(local[6].rotation, Quat::from_rotation_y(-toe_in));
    scalar(local[5].translation.x, -0.04);
}

#[test]
fn only_downward_pitch_is_reduced_by_sideways_turn() {
    let (skeleton, pose) = fixture(&HUMAN[..5]);
    for (y, multiplier) in [(1., -1.), (-1., EXTRA[2])] {
        let mut local = pose.clone();
        let mut state = State::default();
        state
            .apply(&skeleton, &mut local, [2., y, 1.], true, 2., &parameters())
            .unwrap();
        scalar(state.pitch, multiplier * WORDS[3].to_radians());
        scalar(state.yaw, WORDS[2].to_radians());
        rotation(
            local[2].rotation,
            Quat::from_rotation_y(state.yaw * 0.5) * Quat::from_rotation_x(state.pitch * 0.5),
        );
        let neck = local[2].rotation;
        let yaw = Quat::from_rotation_y(0.5 * state.yaw);
        let pitch = Quat::from_rotation_x(0.5 * state.pitch);
        rotation(local[3].rotation, neck.inverse() * yaw * neck * pitch);
    }
}

#[test]
fn yaw_to_roll_uses_the_unconverted_turn_limit_and_respects_authored_roll() {
    let (skeleton, mut local) = fixture(&HUMAN[..5]);
    let mut words = WORDS;
    words[9] = 12.;
    let p = Parameters::from_words(words, EXTRA);
    let mut state = State::default();
    state
        .apply(&skeleton, &mut local, Vec3::X.to_array(), true, 2., &p)
        .unwrap();
    scalar(
        state.roll,
        -(1. - 1f32.to_radians() * words[9]) * words[4].to_radians(),
    );
    local.fill(Transform::default());
    local[3].rotation = Quat::from_rotation_z(-0.48);
    state
        .apply(&skeleton, &mut local, Vec3::X.to_array(), true, 2., &p)
        .unwrap();
    scalar(state.roll, 0.);
}

#[test]
fn authored_head_turn_caps_the_blend_and_reduces_the_target_angles() {
    let (skeleton, mut local) = fixture(HUMAN);
    local[3].rotation = Quat::from_rotation_y(FRAC_PI_2);
    let mut words = WORDS;
    words[10] = 0.75;
    let p = Parameters::from_words(words, EXTRA);
    let mut state = State::default();
    state
        .apply(&skeleton, &mut local, Vec3::Z.to_array(), true, 2., &p)
        .unwrap();
    scalar(state.weight, 1.);
    scalar(state.yaw, -0.25 * WORDS[2].to_radians());
    rotation(local[2].rotation, Quat::from_rotation_y(state.yaw * 0.125));
}

#[test]
fn nonuniform_owner_scale_changes_head_direction_but_not_eye_target() {
    let (skeleton, mut local) = fixture(HUMAN);
    local[4].translation = Vec3::X;
    let p = parameters().with_head_target([2., 0., 1.], [2., 1., 1.]);
    let mut state = State::default();
    state
        .apply(&skeleton, &mut local, [1., 0., 4.], true, 2., &p)
        .unwrap();
    scalar(state.yaw, 0.);
    rotation(local[5].rotation, Quat::from_rotation_y(EXTRA[0]));
}

#[test]
fn four_neck_rig_splits_yaw_and_pitch_and_uses_positive_x_for_eyes() {
    let (skeleton, pose) = fixture(ANIMAL);
    for (target, expected) in [
        (
            [1., 2., 0.],
            Quat::from_rotation_z(WORDS[6].to_radians() * EXTRA[3]),
        ),
        (
            [1., -2., 0.],
            Quat::from_rotation_z(-WORDS[7].to_radians() * EXTRA[3]),
        ),
        (
            [1., 0., -2.],
            Quat::from_rotation_y(WORDS[5].to_radians() * EXTRA[3]),
        ),
    ] {
        let mut local = pose.clone();
        State::default()
            .apply(&skeleton, &mut local, target, true, 2., &parameters())
            .unwrap();
        for joint in &local[1..6] {
            rotation(joint.rotation, expected);
        }
        let (axis, _) = expected.to_axis_angle();
        rotation(local[6].rotation, Quat::from_axis_angle(axis, EXTRA[0]));
        rotation(local[7].rotation, local[6].rotation);
    }
}

#[test]
fn a_missing_eye_skips_both_eyes_and_a_missing_neck_skips_the_entire_chain() {
    let (skeleton, mut local) = fixture(&HUMAN[..6]);
    State::default()
        .apply(
            &skeleton,
            &mut local,
            Vec3::X.to_array(),
            true,
            2.,
            &parameters(),
        )
        .unwrap();
    assert_ne!(local[2].rotation, Quat::IDENTITY);
    assert_eq!(local[5], Transform::default());
    let (sk, mut local) = fixture(&["root", "b__Spine1__", "b__Head__", "b__EyeArea__"]);
    let mut state = State::default();
    let start = local.clone();
    state
        .apply(&sk, &mut local, Vec3::X.to_array(), true, 2., &parameters())
        .unwrap();
    scalar(state.weight, 1.);
    assert_eq!(local, start);
}

#[test]
fn malformed_input_preserves_pose_and_state() {
    let (skeleton, pose) = fixture(HUMAN);
    let mut local = pose.clone();
    let mut state = State::default();
    let mut words = WORDS;
    words[1] = 0.;
    for (target, elapsed, p) in [
        ([0.; 3], f32::NAN, parameters()),
        (
            [0.; 3],
            0.2,
            parameters().with_head_target([0.; 3], [1., 0., 1.]),
        ),
        ([0.; 3], -0.1, parameters()),
        ([0.; 3], 0.2, Parameters::from_words(words, EXTRA)),
    ] {
        assert!(state
            .apply(&skeleton, &mut local, target, true, elapsed, &p)
            .is_err());
    }
    assert!(state
        .apply(
            &skeleton,
            &mut local[..5],
            [0.; 3],
            true,
            0.2,
            &parameters()
        )
        .is_err());
    assert_eq!(local, pose);
    assert_eq!(state, State::default());
}

#[test]
fn rest_direction_uses_cross_product_magnitude_and_hierarchy_order() {
    let head_rotation = Quat::from_rotation_y(PI / 6.);
    let doc = json!({"version":1,"joints":[
        {"id":4, "parent":3,"name":"b__EyeArea__"},
        {"id":1,"name":"b__Spine1__"},
        {"id":3,"parent":2,"name":"b__HEAD__", "rest":{"rotation":head_rotation.to_array()}},
        {"id":2,"parent":1,"name":"b__Neck__"}
    ]});
    let sk = Skeleton::from_json(&serde_json::to_vec(&doc).unwrap()).unwrap();
    let mut pose = sk.rest_pose().unwrap().local().to_vec();
    let mut state = State::default();
    state
        .apply(&sk, &mut pose, Vec3::Z.to_array(), true, 2., &parameters())
        .unwrap();
    let reference_angle = 0.25f32.atan2(1. - 0.5 * (PI / 12.).sin().powi(2));
    scalar(state.opposition, (PI / 6. - reference_angle) / FRAC_PI_2);
    scalar(state.yaw, -PI / 6.);
    rotation(pose[2].rotation, Quat::from_rotation_y(PI / 12.));
    rotation(pose[3].rotation, Quat::from_rotation_y(-PI / 12.));
}

#[test]
fn an_existing_turn_on_the_spine_is_removed_from_the_neck_limit() {
    let (sk, base) = fixture(ANIMAL);
    let mut state = State::default();
    for (turn, remaining) in [(0.55, WORDS[5].to_radians() - 0.55), (0.8, 0.)] {
        let mut pose = base.clone();
        pose[0].rotation = Quat::from_rotation_y(0.6);
        pose[5].rotation = Quat::from_rotation_y(turn);
        let target = Quat::from_rotation_y(1.8) * Vec3::X;
        state
            .apply(&sk, &mut pose, target.to_array(), true, 2., &parameters())
            .unwrap();
        scalar(state.yaw, remaining);
        rotation(pose[0].rotation, Quat::from_rotation_y(0.6));
    }
}

#[test]
fn chain_roll_is_shared_only_by_the_last_neck_joint_and_head() {
    let (sk, mut pose) = fixture(ANIMAL);
    let mut words = WORDS;
    words[5..=7].fill(0.);
    let mut state = State::default();
    state
        .apply(
            &sk,
            &mut pose,
            [1., 1., -1.],
            true,
            2.,
            &Parameters::from_words(words, EXTRA),
        )
        .unwrap();
    scalar(state.roll, -WORDS[8].to_radians());
    for joint in &pose[..4] {
        rotation(joint.rotation, Quat::IDENTITY);
    }
    for joint in &pose[4..=5] {
        rotation(joint.rotation, Quat::from_rotation_z(0.5 * state.roll));
    }
}

#[test]
fn cutoff_uses_normalized_linear_blend_and_otherwise_uses_the_short_arc() {
    let a = Quat::IDENTITY;
    let b = Quat::from_rotation_y(1.2);
    rotation(
        super::blend(a, b, 0.25, 0.9f32.cos()),
        (a * 0.75 + b * 0.25).normalize(),
    );
    rotation(
        super::blend(a, -b, 0.25, 0.4f32.cos()),
        Quat::from_rotation_y(0.3),
    );
}

#[test]
fn coincident_and_opposite_targets_do_not_produce_an_invalid_rotation() {
    for names in [HUMAN, ANIMAL] {
        let (sk, base) = fixture(names);
        for target in [Vec3::ZERO, Vec3::NEG_X, Vec3::Y, Vec3::NEG_Z] {
            let mut local = base.clone();
            let mut state = State::default();
            state
                .apply(&sk, &mut local, target.to_array(), true, 1., &parameters())
                .unwrap();
            sk.evaluate(&local).unwrap();
            if target == Vec3::ZERO {
                assert_eq!(local, base);
            }
        }
    }
}

// Overflow counts too: the squared length is what stops being finite.
const LOST: [[f32; 3]; 4] = [
    [3., f32::NEG_INFINITY, -3.],
    [f32::INFINITY, -100., f32::INFINITY],
    [f32::NAN; 3],
    [0., f32::MAX, 1.],
];

#[test]
fn a_lost_direction_returns_a_single_neck_to_the_animation_and_leaves_the_eyes() {
    let (skeleton, pose) = fixture(HUMAN);
    for lost in LOST {
        let mut state = State::default();
        let mut step = |target, elapsed| {
            let mut local = pose.clone();
            state
                .apply(&skeleton, &mut local, target, true, elapsed, &parameters())
                .unwrap();
            (state, local)
        };
        let (aimed, _) = step([1., -1., 0.2], 2.);
        assert!(aimed.yaw > 0.4 && aimed.pitch > 0.1);
        // The angles close at the usual speed while the weight keeps its ramp.
        let (closing, local) = step(lost, 0.1);
        let turn = 2. * WORDS[2].to_radians() * 0.1 / WORDS[1];
        scalar(closing.yaw, aimed.yaw - turn);
        scalar(closing.weight, 1.);
        assert_ne!(local[2], pose[2]);
        assert_eq!(local[5..], pose[5..]);
        let (closed, local) = step(lost, 4.);
        assert_eq!((closed.yaw, closed.pitch), (0., 0.));
        assert_eq!(local, pose);
    }
}

#[test]
fn a_lost_direction_drives_four_necks_to_the_lower_limits() {
    let (skeleton, pose) = fixture(ANIMAL);
    let [turn, _, down, roll] = [5, 6, 7, 8].map(|i| WORDS[i].to_radians());
    for lost in LOST {
        for (authored, yaw, pitch) in [
            (Quat::IDENTITY, -turn, -down),
            (Quat::from_rotation_y(0.3), -turn - 0.3, -down),
            (Quat::from_rotation_z(0.2), -turn, -down - 0.2),
            // The clip is already past the limit: no correction beyond it.
            (Quat::from_rotation_z(-down - 0.2), -turn, 0.),
        ] {
            let mut local = pose.clone();
            local[5].rotation = authored;
            let mut state = State::default();
            state
                .apply(&skeleton, &mut local, lost, true, 4., &parameters())
                .unwrap();
            scalar(state.yaw, yaw);
            scalar(state.pitch, pitch);
            scalar(state.roll, -roll);
            assert_ne!(local[1], pose[1]);
            assert_eq!(local[6..], pose[6..]);
        }
    }
}

#[test]
fn a_lost_head_direction_is_judged_on_the_unscaled_displacement() {
    let (skeleton, pose) = fixture(HUMAN);
    let mut local = pose.clone();
    let mut state = State::default();
    let p = parameters().with_head_target(LOST[0], [2.; 3]);
    state
        .apply(&skeleton, &mut local, LOST[0], true, 2., &p)
        .unwrap();
    assert_eq!((state.yaw, state.pitch, state.weight), (0., 0., 1.));
    assert_eq!(local, pose);
}

#[test]
fn a_found_direction_continues_from_the_angles_of_the_lost_one() {
    for (names, target) in [(HUMAN, [1., -1., 0.2]), (ANIMAL, [1., 0.5, -2.])] {
        let (skeleton, pose) = fixture(names);
        let step = |state: &mut State, target, elapsed| {
            let mut local = pose.clone();
            state
                .apply(&skeleton, &mut local, target, true, elapsed, &parameters())
                .unwrap();
            local
        };
        let mut never_lost = State::default();
        let expected = step(&mut never_lost, target, 9.);
        for lost in LOST {
            let mut state = State::default();
            step(&mut state, lost, 0.5);
            // The same history written by hand holds nothing of the lost point.
            let mut finite = State {
                weight: state.weight,
                yaw: state.yaw,
                pitch: state.pitch,
                roll: state.roll,
                opposition: 0.,
            };
            assert_eq!(
                step(&mut state, target, 0.1),
                step(&mut finite, target, 0.1)
            );
            assert_eq!(state, finite);
            assert_ne!(state.yaw, never_lost.yaw);
            for (joint, expected) in step(&mut state, target, 9.).iter().zip(&expected) {
                rotation(joint.rotation, expected.rotation);
            }
            scalar(state.yaw, never_lost.yaw);
            scalar(state.pitch, never_lost.pitch);
            scalar(state.roll, never_lost.roll);
        }
    }
}

#[test]
fn a_look_depends_on_the_joints_it_names_and_on_no_other() {
    for names in [HUMAN, ANIMAL] {
        let names: Vec<_> = names.iter().copied().chain(["arm", "hand"]).collect();
        let (skeleton, mut whole) = fixture(&names);
        for (i, joint) in whole.iter_mut().enumerate() {
            let i = i as f32;
            joint.rotation = Quat::from_euler(glam::EulerRot::XYZ, 0.1 * i, -0.05 * i, 0.03);
            joint.translation = Vec3::new(0.02 * i, 0.3, 0.01);
        }
        let used = super::joints(&skeleton);
        assert_eq!(used.iter().filter(|used| !**used).count(), 2);
        let rest = skeleton.rest_pose().unwrap();
        let mut part: Vec<_> = (whole.iter().zip(rest.local()).zip(&used))
            .map(|((posed, rest), used)| if *used { *posed } else { *rest })
            .collect();
        let (before, resting) = (whole.clone(), part.clone());
        let mut states = [State::default(); 2];
        for (state, local) in states.iter_mut().zip([&mut whole, &mut part]) {
            let target = [2., 1., 3.];
            (state.apply(&skeleton, local, target, true, 0.2, &parameters())).unwrap();
        }
        assert_eq!(states[0], states[1]);
        assert_ne!(whole, before);
        for (i, used) in used.into_iter().enumerate() {
            let wanted = if used { whole[i] } else { resting[i] };
            assert_eq!(part[i], wanted);
            assert!(used || whole[i] == before[i]);
        }
    }
}
