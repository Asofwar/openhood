use super::*;

fn human() -> Result<Skeleton> {
    Skeleton::from_json(
        br#"{"version":1, "joints":[
        {"id":1,"name":"b__Root__"},
        {"id":2,"name":"b__Neck__","parent":1},
        {"id":3,"name":"b__Head__","parent":2},
        {"id":4,"name":"b__LeftEye__","parent":3},
        {"id":5,"name":"b__RightEye__","parent":3}
    ]}"#,
    )
}

fn pet() -> Result<Skeleton> {
    Skeleton::from_json(
        br#"{"version":1, "joints":[
        {"id":1,"name":"b__Root__"},
        {"id":2,"name":"b__Neck0__","parent":1},
        {"id":3,"name":"b__Neck1__","parent":2},
        {"id":4,"name":"b__Neck2__","parent":3},
        {"id":5,"name":"b__Neck3__","parent":4},
        {"id":6,"name":"b__Head__","parent":5},
        {"id":7,"name":"b__LeftEye__","parent":6},
        {"id":8,"name":"b__RightEye__","parent":6}
    ]}"#,
    )
}

#[test]
fn human_turns_the_head_around_model_up_and_pitches_about_x() -> Result<()> {
    let rig = human()?;
    let mut local = rig.rest_pose()?.local().to_vec();
    local[1].rotation = Quat::from_rotation_z(0.31);
    local[2].rotation = Quat::from_rotation_y(0.22);
    let up = (local[1].rotation * local[2].rotation).inverse() * Vec3::Y;
    let expected = Quat::from_axis_angle(up, 0.4) * Quat::from_rotation_x(-0.1) * local[2].rotation;
    let pose = rig.apply_menu_aim(rig.evaluate(&local)?, [0.4, -0.1], [0., 0., 7.], 0.25)?;
    assert_eq!(pose.local()[..2], local[..2]);
    assert!(pose.local()[2].rotation.abs_diff_eq(expected, 1e-6));
    assert_ne!(pose.skinning()[2], rig.evaluate(&local)?.skinning()[2]);
    Ok(())
}

#[test]
fn pet_bends_the_whole_neck_chain_and_uses_the_x_eye_axis() -> Result<()> {
    let rig = pet()?;
    let pose = rig.apply_menu_aim(rig.rest_pose()?, [0., 0.1], [8., 0., 0.], 0.25)?;
    assert_eq!(pose.local()[0].rotation, Quat::IDENTITY);
    for joint in &pose.local()[1..=5] {
        assert!(joint.rotation.abs_diff_eq(Quat::from_rotation_z(0.1), 1e-6));
    }
    for eye in &pose.local()[6..] {
        assert!(eye.rotation.abs_diff_eq(Quat::from_rotation_z(-0.25), 1e-5));
    }
    Ok(())
}

#[test]
fn both_eyes_use_the_morphed_origin_and_limit_their_rotation() -> Result<()> {
    let rig = human()?;
    let mut local = rig.rest_pose()?.local().to_vec();
    local[3].translation.x = -1.;
    local[4].translation.x = 1.;
    let pose = rig.apply_menu_aim(rig.evaluate(&local)?, [0.; 2], [0., 0., 1.], 0.17)?;
    for (slot, angle) in [(3, 0.17), (4, -0.17)] {
        assert!(pose.local()[slot]
            .rotation
            .abs_diff_eq(Quat::from_rotation_y(angle), 1e-5));
        assert_eq!(pose.local()[slot].translation, local[slot].translation);
    }
    let straight = rig.apply_menu_aim(rig.rest_pose()?, [0.; 2], [0., 0., 1.], 0.17)?;
    assert_eq!(straight.local(), rig.rest_pose()?.local());
    Ok(())
}
