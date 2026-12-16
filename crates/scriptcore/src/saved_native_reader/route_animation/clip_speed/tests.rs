use super::*;
use oh_formats::clip::Channel;

fn key<T>(frame: u16, value: T) -> Key<T> {
    Key {
        frame,
        value,
        flags: 0,
    }
}

fn cycle(channels: Vec<Values>) -> Clip<'static> {
    Clip {
        name: "synthetic",
        frame_count: 5,
        seconds_per_frame: 0.125,
        channels: channels
            .into_iter()
            .map(|values| Channel {
                joint: 0x2af0_a8ae,
                values,
            })
            .collect(),
    }
}

fn yaw(degrees: f32) -> Rotation {
    let (sine, cosine) = (degrees.to_radians() * 0.5).sin_cos();
    [0., sine, 0., cosine]
}

#[test]
fn rejects_non_clip_keys_before_loading_resources() {
    let rig = Tgi {
        type_id: types::RIG,
        group: 0,
        instance: 1,
    };
    assert_eq!(motion(rig, false), Err(Unsupported));
}

#[test]
fn stationary_and_zero_duration_cycles_have_different_speeds() {
    let mut clip = cycle(vec![]);
    assert_eq!(evaluate(&clip, false).unwrap().speed, 0.);
    for count in [0, 1] {
        clip.frame_count = count;
        assert_eq!(evaluate(&clip, false).unwrap().speed, 1.);
    }
}

#[test]
fn measured_position_keeps_sign_vertical_motion_and_subcentimetre_detail() {
    let mut clip = cycle(vec![Values::Translation(vec![
        key(0, [4., 2., -3.]),
        key(2, [2., 40., 14.]),
        key(4, [1.125, 2.004, -1.]),
    ])]);
    let vector = displacement(&clip).unwrap();
    for (got, expected) in vector.into_iter().zip([-2.875, 0.004, 2.]) {
        assert!((got - expected).abs() < 1e-5);
    }
    clip.frame_count = 1;
    assert_eq!(displacement(&clip).unwrap(), [0.; 3]);
}

#[test]
fn speed_uses_the_whole_displacement_and_ignores_the_intermediate_path() {
    let clip = cycle(vec![Values::Translation(vec![
        key(0, [2., -4., 1.]),
        key(2, [0., 20., 0.]),
        key(4, [5., 0., -11.]),
    ])]);
    let result = evaluate(&clip, false).unwrap();
    assert_eq!(result.distance, 13.);
    assert!((result.speed - 26.).abs() <= 4e-6);
    assert_eq!(result.angle.to_bits(), 0);
    let mirror = evaluate(&clip, true).unwrap();
    assert_eq!(mirror.heading, -result.heading);
    assert_eq!(
        mirror,
        Motion {
            heading: mirror.heading,
            delta: mirror.delta,
            ..result
        }
    );
}

#[test]
fn interval_uses_the_orientation_at_its_start_and_the_clips_original_origin() {
    let clip = cycle(vec![
        Values::Translation(vec![
            key(0, [5., 0., 7.]),
            key(2, [9., 0., 7.]),
            key(3, [11., 0., 7.]),
            key(4, [13., 0., 7.]),
        ]),
        Values::Rotation(vec![key(0, yaw(40.)), key(2, yaw(90.)), key(4, yaw(115.))]),
    ]);
    let delta = interval(&clip, false, 0.25, 0.3125).unwrap();
    assert!((delta.position[2] - 1.).abs() < 1e-5);
    assert!(delta.position[0].abs() < 1e-5);
    let reflected = interval(&clip, true, 0.25, 0.5).unwrap();
    assert_eq!(turn(reflected.rotation), -25f32.to_radians());
    assert!(interval(&clip, false, 0.325, 0.25).is_err());
}

#[test]
fn opposite_movements_cancel_and_opposite_quaternion_signs_reinforce() {
    let first = Delta {
        seconds: 0.25,
        position: [1., 0., 0.],
        rotation: yaw(15.),
    };
    let second = Delta {
        seconds: 0.75,
        position: [-1., 0., 0.],
        rotation: yaw(15.).map(|x| -x),
    };
    let blended = first.blend(second, 0.5).unwrap();
    assert_eq!(blended.seconds, 0.5);
    assert_eq!(blended.position, [0.; 3]);
    assert_eq!(turn(blended.rotation), 15f32.to_radians());
    assert_eq!(blended.measure().unwrap().speed, 0.);
}

#[test]
fn only_the_controller_distance_is_rounded_to_centimetres() {
    let clip = cycle(vec![Values::Translation(vec![
        key(0, [0., 0., 3.]),
        key(3, [0., 0., 1.769]),
    ])]);
    let result = evaluate(&clip, false).unwrap();
    assert_eq!(result.distance, 1.23);
    assert!((result.speed - 2.462).abs() < 1e-6);
    assert_eq!(result.length / 0.5, result.speed);
}

#[test]
fn movement_heading_includes_vertical_displacement_before_side_selection() {
    let moving = |position, mirror| {
        evaluate(
            &cycle(vec![Values::Translation(vec![
                key(0, [0.; 3]),
                key(4, position),
            ])]),
            mirror,
        )
        .unwrap()
    };
    let side = moving([1., 0., 0.], false);
    assert_eq!(side.angle, 0.);
    assert_eq!(side.heading, 90f32.to_radians());
    assert_eq!(moving([1., 0., 0.], true).heading, -side.heading);
    assert_eq!(moving([0., 1., 1.], false).heading, 45f32.to_radians());
    assert_eq!(moving([-0.004, 0., 0.], false).heading.to_bits(), 0);
}

#[test]
fn the_turn_is_relative_to_the_first_orientation_and_mirrored_about_z() {
    let clip = cycle(vec![
        Values::Rotation(vec![key(0, yaw(37.)), key(4, yaw(82.3))]),
        Values::Unkeyed(0x010b),
    ]);
    let result = evaluate(&clip, false).unwrap();
    assert_eq!(result.distance, 0.);
    assert_eq!(result.angle, 45f32.to_radians());
    assert_eq!(evaluate(&clip, true).unwrap().angle, -result.angle);
    assert_eq!(turn(yaw(-0.1)).to_bits(), 0);
}

#[test]
fn sparse_and_discontinuous_keys_hold_the_current_sample() {
    let mut frames = [key(0, [2.; 3]), key(4, [8.; 3])];
    let mut selection = Frame {
        index: 2,
        fraction: 0.5,
    };
    assert_eq!(selection.translation(&frames), Ok([2.; 3]));
    selection.index = 3;
    assert_eq!(selection.translation(&frames), Ok([5.; 3]));
    frames[1].flags = 0x80;
    assert_eq!(selection.translation(&frames), Ok([2.; 3]));
    selection.index = 4;
    assert_eq!(selection.translation(&frames), Ok([8.; 3]));
}

#[test]
fn close_and_wide_rotations_use_the_short_arc() {
    let selection = Frame {
        index: 0,
        fraction: 0.5,
    };
    for degree in [6., 90.] {
        let rotation = selection
            .rotation(&[key(0, IDENTITY), key(1, yaw(degree).map(|v| -v))])
            .unwrap();
        assert_eq!(turn(rotation), (degree * 0.5).to_radians());
    }
}

#[test]
fn malformed_motion_is_not_a_stationary_cycle() {
    for values in [
        Values::Translation(Vec::new()),
        Values::Rotation(vec![key(0, [0.; 4])]),
    ] {
        assert_eq!(evaluate(&cycle(vec![values]), false), Err(Unsupported));
    }
}

#[test]
#[ignore = "requires OPENHOOD_GAME_DIR pointing to an installed game"]
fn installed_motion_channels_produce_finite_speeds_and_turns() -> anyhow::Result<()> {
    use oh_vfs::{GameInstall, Vfs};
    let root = std::path::PathBuf::from(std::env::var_os("OPENHOOD_GAME_DIR").unwrap());
    let install = GameInstall::discover(&root)?;
    let vfs = Vfs::new(install.sources().to_vec())?;
    let mut active = 0;
    let mut moving = 0;
    let mut turning = 0;
    let mut no_stream = 0;
    for entry in vfs.iter_type(types::CLIP) {
        let bytes = match vfs.read(&entry) {
            Ok(bytes) => bytes,
            Err(error)
                if matches!(
                    error.downcast_ref::<oh_dbpf::DbpfError>(),
                    Some(oh_dbpf::DbpfError::NoResourceStream(_))
                ) =>
            {
                no_stream += 1;
                continue;
            }
            Err(error) => return Err(error),
        };
        if !bytes.get(28).is_some_and(|flags| flags & 2 != 0) {
            continue;
        }
        let result = motion_from_bytes(&bytes, false)
            .unwrap_or_else(|_| panic!("invalid cycle {}", entry.tgi()));
        let reflected = motion_from_bytes(&bytes, true)
            .unwrap_or_else(|_| panic!("invalid mirror {}", entry.tgi()));
        assert!(result.angle.abs() <= PI && result.speed >= 0.);
        assert!(result.heading.abs() <= PI);
        assert_eq!(result.speed, reflected.speed);
        assert_eq!(result.length, reflected.length);
        assert_eq!(result.distance, reflected.distance);
        active += 1;
        moving += usize::from(result.distance > 0.);
        turning += usize::from(result.angle != 0.);
    }
    println!("motion {active}, displaced {moving}, turned {turning}, no stream {no_stream}");
    assert!(active >= moving && moving > 0 && turning > 0);
    Ok(())
}
