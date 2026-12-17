use super::*;
use glam::{Mat4, Quat, Vec3};
use std::f32::consts::{FRAC_PI_2, PI};

fn fixture() -> Result<(Skeleton, Vec<Transform>)> {
    let skeleton = Skeleton::from_json(
        br#"{"version":1,"joints":[
            {"id":1,"name":"origin"},
            {"id":2,"name":"shoulder","parent":1},
            {"id":3,"name":"elbow","parent":2,"rest":{"translation":[1,0,0]}},
            {"id":4,"name":"hand","parent":3,"rest":{"translation":[1,0,0]}},
            {"id":5,"name":"grip","parent":4,"rest":{"translation":[0,0,1]}},
            {"id":6,"name":"pole","parent":1,"rest":{"translation":[0,1,0]}},
            {"id":7,"name":"control","parent":1},
            {"id":8,"name":"a","parent":7,"rest":{"translation":[0,0,1]}},
            {"id":9,"name":"b","parent":7,"rest":{"translation":[0,0,1]}},
            {"id":10,"name":"offset","parent":1},
            {"id":11,"name":"world_offset","parent":1},
            {"id":12,"name":"rootWorld","parent":11},
            {"id":13,"name":"other","parent":1}
        ]}"#,
    )?;
    let local = skeleton.rest_pose()?.local().to_vec();
    Ok((skeleton, local))
}

fn root(joint: usize) -> IkChain {
    let mut info = [None; 11];
    info[0] = Some(7);
    info[4] = Some(8);
    IkChain {
        bones: vec![joint],
        info,
        pole: None,
        slot: Some(6),
        slot_offset: Some(9),
        span: 0,
    }
}

fn arm() -> IkChain {
    IkChain {
        bones: vec![1, 2, 3],
        pole: Some(5),
        span: 3,
        ..root(1)
    }
}

fn external(point: Vec3) -> Binding {
    Binding {
        chain: 0,
        index: 0,
        target: Target::External(Transform {
            translation: point,
            ..Default::default()
        }),
    }
}

fn track<'a>(local: &'a [Transform], bindings: &'a [Binding]) -> Track<'a> {
    Track {
        local,
        bindings,
        weight: 1.,
        mask: None,
    }
}

fn near(a: Vec3, b: Vec3) {
    assert!(a.abs_diff_eq(b, 2e-5), "{a:?} != {b:?}");
}

fn same_rotation(a: Quat, b: Quat) {
    assert!((1. - a.dot(b).abs()).abs() < 2e-5, "{a:?} != {b:?}");
}

#[test]
fn arm_places_the_grip_using_offset_and_wrist_orientation() -> Result<()> {
    let (skeleton, mut local) = fixture()?;
    let mut sample = local.clone();
    let quarter = Quat::from_rotation_y(FRAC_PI_2);
    sample[7].rotation = quarter;
    sample[9].translation = -Vec3::Z;
    let goal = Vec3::new(2., 1., 0.);
    apply(
        &skeleton,
        &mut local,
        &[arm()],
        &[track(&sample, &[external(goal)])],
        Options::default(),
    )?;
    let pose = skeleton.evaluate(&local)?;
    near(pose.world()[2].w_axis.truncate(), Vec3::Y);
    near(pose.world()[3].w_axis.truncate(), Vec3::X + Vec3::Y);
    near(pose.world()[4].w_axis.truncate(), goal);
    same_rotation(
        local[1].rotation * local[2].rotation * local[3].rotation,
        quarter,
    );
    for (i, joint) in local.iter().enumerate() {
        assert_eq!(joint.translation, skeleton.joints()[i].rest.translation);
    }
    Ok(())
}

#[test]
fn root_uses_a_scaled_rotated_parent_and_tracks_its_own_orientation() -> Result<()> {
    let (skeleton, mut local) = fixture()?;
    local[0].translation = Vec3::Y;
    local[0].rotation = Quat::from_rotation_y(FRAC_PI_2);
    local[0].scale = Vec3::splat(2.);
    let sample = local.clone();
    let goal = Vec3::new(0., 1., -4.);
    let bindings = [external(goal)];
    apply(
        &skeleton,
        &mut local,
        &[root(1)],
        &[track(&sample, &bindings)],
        Options {
            pass: Pass::Limbs,
            ..Default::default()
        },
    )?;
    assert_eq!(sample, local);
    apply(
        &skeleton,
        &mut local,
        &[root(1)],
        &[track(&sample, &bindings)],
        Options {
            pass: Pass::Root,
            ..Default::default()
        },
    )?;
    near(local[1].translation, Vec3::X * 2.);
    near(
        skeleton.evaluate(&local)?.world()[1].w_axis.truncate(),
        goal,
    );
    Ok(())
}

#[test]
fn target_indices_select_info_before_the_two_distinct_averages() -> Result<()> {
    let (skeleton, mut local) = fixture()?;
    let mut a = local.clone();
    a[7].translation.z = 2.;
    a[8].translation.z = 6.;
    a[8].rotation = -Quat::IDENTITY;
    a[9].translation = Vec3::Y;
    let mut mask = vec![1.; local.len()];
    mask[8] = 0.5;
    let goals = [
        Binding {
            index: 4,
            ..external(Vec3::X * 5.)
        },
        external(Vec3::ZERO),
    ];
    let b = local.clone();
    let other = [external(Vec3::Z)];
    let tracks = [
        Track {
            weight: 0.25,
            mask: Some(&mask),
            ..track(&a, &goals)
        },
        Track {
            weight: 0.75,
            ..track(&b, &other)
        },
    ];
    apply(
        &skeleton,
        &mut local,
        &[root(1)],
        &tracks,
        Options::default(),
    )?;
    near(local[1].translation, Vec3::new(0.75, 0.25, 0.75));
    same_rotation(local[1].rotation, Quat::IDENTITY);
    Ok(())
}

#[test]
fn layer_weights_use_the_slot_and_individual_info_masks() -> Result<()> {
    let (skeleton, mut local) = fixture()?;
    let sample = local.clone();
    let mut coverage = vec![1.; local.len()];
    coverage[6] = 0.5;
    coverage[7] = 0.5;
    let mut remaining = vec![1.; local.len()];
    remaining[6] = 0.25;
    remaining[8] = 0.;
    let high = [
        external(Vec3::X),
        Binding {
            index: 4,
            ..external(Vec3::Y * 3.)
        },
    ];
    let low = [
        external(Vec3::Z * 2.),
        Binding {
            index: 4,
            ..external(Vec3::Y * 19.)
        },
    ];
    let layers = [
        Layer {
            tracks: &[track(&sample, &high)],
            weight: 0.5,
            remaining: None,
            mask: Some(&coverage),
        },
        Layer {
            tracks: &[track(&sample, &low)],
            weight: 1.,
            remaining: Some(&remaining),
            mask: None,
        },
    ];
    apply_layers(
        &skeleton,
        &mut local,
        &[root(1)],
        &layers,
        Options::default(),
    )?;
    near(local[1].translation, Vec3::new(1. / 6., 1., 1.));
    Ok(())
}

#[test]
fn self_target_reads_the_updated_pose_of_its_dependency() -> Result<()> {
    let (skeleton, mut local) = fixture()?;
    let sample = local.clone();
    let goals = [
        Binding {
            chain: 0,
            index: 0,
            target: Target::Joint(12),
        },
        Binding {
            chain: 1,
            ..external(Vec3::Z)
        },
    ];
    apply(
        &skeleton,
        &mut local,
        &[root(1), root(12)],
        &[track(&sample, &goals)],
        Options::default(),
    )?;
    near(local[12].translation, Vec3::Z);
    near(local[1].translation, Vec3::Z);
    Ok(())
}

#[test]
fn special_self_targets_use_the_leaf_world_offset_without_info_rotation() -> Result<()> {
    let (skeleton, mut local) = fixture()?;
    let mut sample = local.clone();
    sample[7].rotation = Quat::from_rotation_x(PI);
    sample[10].translation = 2. * Vec3::X;
    sample[10].rotation = Quat::from_rotation_z(FRAC_PI_2);
    sample[11].translation = Vec3::X;
    let goals = [Binding {
        chain: 0,
        index: 0,
        target: Target::Joint(11),
    }];
    apply(
        &skeleton,
        &mut local,
        &[root(1)],
        &[track(&sample, &goals)],
        Options::default(),
    )?;
    near(local[1].translation, Vec3::new(2., 1., 0.));
    same_rotation(local[1].rotation, sample[10].rotation);
    Ok(())
}

#[test]
fn invalid_links_are_atomic_and_missing_controls_do_not_create_targets() -> Result<()> {
    let (skeleton, mut local) = fixture()?;
    let sample = local.clone();
    for index in [1, 2, 10] {
        let bindings = [Binding {
            index,
            ..external(Vec3::X)
        }];
        apply(
            &skeleton,
            &mut local,
            &[arm()],
            &[track(&sample, &bindings)],
            Options::default(),
        )?;
        assert_eq!(local, sample);
    }
    let shapes = [root(1), root(12)];
    let goals = [
        external(Vec3::Y),
        Binding {
            chain: 1,
            index: 0,
            target: Target::Joint(99),
        },
    ];
    assert!(apply(
        &skeleton,
        &mut local,
        &shapes,
        &[track(&sample, &goals)],
        Options::default()
    )
    .is_err());
    assert_eq!(local, sample);
    Ok(())
}

#[test]
fn relative_target_converts_actor_slot_before_owner_rotation() -> Result<()> {
    let turn = Quat::from_rotation_y(FRAC_PI_2);
    let owner = Mat4::from_rotation_translation(turn, Vec3::Z);
    let actor = Mat4::from_rotation_translation(turn, Vec3::X + Vec3::Z);
    let slot = Mat4::from_rotation_translation(turn, Vec3::X);
    let Target::External(target) = Target::relative(owner, actor, slot)? else {
        panic!()
    };
    near(target.translation, Vec3::X + Vec3::Z);
    same_rotation(target.rotation, turn);
    Ok(())
}

#[test]
fn scale_restricts_the_requested_stride_before_and_after_slewing() -> Result<()> {
    let mut scale = MotionScale {
        visual: [0.3, 1.6],
        limit: [0.6, 1.5],
        rate: 0.25,
        override_value: None,
    };
    assert_eq!(scale.advance(1., 3., 1.)?, 1.25);
    assert_eq!(scale.advance(1., 3., 8.)?, 1.5);
    assert_eq!(scale.advance(1., 0., 8.)?, 0.6);
    assert_eq!(scale.advance(1., 0., 0.)?, 1.);
    scale.override_value = Some(0.75);
    assert_eq!(scale.advance(1., 3., 1.)?, 0.75);
    scale.limit = [1., 0.];
    assert!(scale.advance(1., 0., 1.).is_err());
    Ok(())
}

#[test]
fn stride_only_shortens_root_z_and_drops_scaled_foot_targets() -> Result<()> {
    let (skeleton, mut local) = fixture()?;
    let sample = local.clone();
    let point = Vec3::new(1., 0., 1.);
    let options = Options {
        motion_scale: 0.5,
        foot_drop: 0.25,
        ..Default::default()
    };
    apply(
        &skeleton,
        &mut local,
        &[root(1)],
        &[track(&sample, &[external(point)])],
        options,
    )?;
    near(local[1].translation, Vec3::new(1., 0., 0.5));
    local.clone_from(&sample);
    let foot = [Binding {
        chain: 2,
        ..external(point)
    }];
    apply(
        &skeleton,
        &mut local,
        &[root(1), root(12), arm()],
        &[track(&sample, &foot)],
        options,
    )?;
    let pose = skeleton.evaluate(&local)?;
    near(pose.world()[3].w_axis.truncate(), Vec3::new(1., -0.25, 0.5));
    Ok(())
}

#[test]
fn extension_softens_near_the_limit_and_handles_half_turns() -> Result<()> {
    let (skeleton, sample) = fixture()?;
    let solve = |x: f32| -> Result<_> {
        let mut local = sample.clone();
        apply(
            &skeleton,
            &mut local,
            &[arm()],
            &[track(&sample, &[external(Vec3::X * x)])],
            Options::default(),
        )?;
        skeleton.evaluate(&local)
    };
    let full = solve(2.)?;
    let elbow = full.world()[2].w_axis.truncate();
    near(elbow, Vec3::new(1., 0.00099f32.sqrt(), 0.).normalize());
    for distance in [-4., 4.] {
        let extended = solve(distance)?;
        near(
            extended.world()[3].w_axis.truncate(),
            Vec3::X * distance.signum() * 2.,
        );
        near(
            extended.world()[4].w_axis.truncate(),
            Vec3::X * distance.signum() * 2. + Vec3::Z,
        );
    }
    let folded = solve(0.)?;
    near(folded.world()[3].w_axis.truncate(), Vec3::ZERO);
    Ok(())
}

#[test]
fn absent_pole_offset_or_active_mask_keeps_the_input_pose() -> Result<()> {
    let (skeleton, sample) = fixture()?;
    let mut local = sample.clone();
    let goals = [external(Vec3::Z)];
    let leaf = track(&sample, &goals);
    for chain in [
        IkChain {
            pole: None,
            ..arm()
        },
        IkChain {
            slot_offset: None,
            ..arm()
        },
    ] {
        apply(&skeleton, &mut local, &[chain], &[leaf], Options::default())?;
        assert_eq!(local, sample);
    }
    let mut mask = vec![1.; sample.len()];
    for inactive in [0., 1. / 65536., -1.] {
        mask[7] = inactive;
        apply(
            &skeleton,
            &mut local,
            &[arm()],
            &[Track {
                mask: Some(&mask),
                ..leaf
            }],
            Options::default(),
        )?;
        assert_eq!(local, sample);
    }
    Ok(())
}

#[test]
fn last_self_reference_controls_insertion_order_inclusive_of_span_end() -> Result<()> {
    let (skeleton, local) = fixture()?;
    let mut branches = [root(1), root(5), root(7)];
    branches[2].span = 3;
    let bindings = [
        Binding {
            chain: 0,
            index: 0,
            target: Target::Joint(5),
        },
        Binding {
            chain: 0,
            index: 4,
            target: Target::Joint(10),
        },
        Binding {
            chain: 1,
            index: 0,
            target: Target::Joint(1),
        },
    ];
    let tracks = [track(&local, &bindings)];
    let groups = mix::collect(&skeleton, &branches, [(&tracks[..], None)], None)?;
    // The last target of chain zero is the inclusive end of the third
    // chain. It breaks the two-way dependency with the second chain.
    assert_eq!(mix::order(&branches, &groups), [2, 0, 1]);
    Ok(())
}

#[test]
fn world_slot_morphs_precede_the_world_offset_and_are_not_applied_twice() -> Result<()> {
    let (skeleton, mut local) = fixture()?;
    let mut sample = local.clone();
    sample[10].rotation = Quat::from_rotation_y(FRAC_PI_2);
    sample[10].scale = Vec3::new(2., 1., 1.);
    sample[11].translation = Vec3::X;
    let mut deltas = vec![
        Transform {
            translation: Vec3::ZERO,
            scale: Vec3::ZERO,
            rotation: Quat::from_xyzw(0., 0., 0., 0.)
        };
        sample.len()
    ];
    deltas[11].translation = Vec3::X;
    let turn = Quat::from_rotation_x(FRAC_PI_2);
    deltas[11].rotation = turn - Quat::IDENTITY;
    let binding = [Binding {
        chain: 0,
        index: 0,
        target: Target::Joint(11),
    }];
    apply(
        &skeleton,
        &mut local,
        &[root(1)],
        &[track(&sample, &binding)],
        Options {
            world_deltas: Some(&deltas),
            ..Default::default()
        },
    )?;
    near(local[1].translation, Vec3::NEG_Z * 4.);
    same_rotation(local[1].rotation, sample[10].rotation * turn);
    assert_eq!(local[11].translation, Vec3::ZERO);
    Ok(())
}

#[test]
fn slot_information_then_grip_offset_rotate_in_distinct_frames() -> Result<()> {
    let (skeleton, mut local) = fixture()?;
    let mut sample = local.clone();
    let slot = Quat::from_rotation_y(PI);
    let info = Quat::from_rotation_x(FRAC_PI_2);
    let grip = Quat::from_rotation_z(PI * 0.75);
    sample[7].rotation = info;
    sample[9].rotation = grip;
    sample[9].translation = Vec3::Y;
    let binding = [Binding {
        chain: 0,
        index: 0,
        target: Target::relative(Mat4::IDENTITY, Mat4::IDENTITY, Mat4::from_quat(slot))?,
    }];
    apply(
        &skeleton,
        &mut local,
        &[root(1)],
        &[track(&sample, &binding)],
        Options::default(),
    )?;
    near(local[1].translation, slot * info * Vec3::Y);
    same_rotation(local[1].rotation, slot * info * grip);
    for axis in [Vec3::X, Vec3::Y, Vec3::Z] {
        let half = Quat::from_axis_angle(axis, PI);
        same_rotation(solve::matrix_rotation(Mat4::from_quat(half))?, half);
    }
    Ok(())
}

#[test]
fn non_finite_world_delta_and_degenerate_parent_do_not_escape_validation() -> Result<()> {
    let (skeleton, mut local) = fixture()?;
    let sample = local.clone();
    let mut deltas = vec![Transform::default(); local.len()];
    deltas[11].rotation.x = f32::NAN;
    let binding = [Binding {
        chain: 0,
        index: 0,
        target: Target::Joint(11),
    }];
    let leaf = track(&sample, &binding);
    assert!(apply(
        &skeleton,
        &mut local,
        &[root(1)],
        &[leaf],
        Options {
            world_deltas: Some(&deltas),
            ..Default::default()
        }
    )
    .is_err());
    assert_eq!(local, sample);
    local[0].rotation = Quat::from_xyzw(0., 0., 0., 0.);
    let old = local.clone();
    assert!(apply(
        &skeleton,
        &mut local,
        &[root(1)],
        &[leaf],
        Options::default()
    )
    .is_err());
    assert_eq!(local, old);
    Ok(())
}
