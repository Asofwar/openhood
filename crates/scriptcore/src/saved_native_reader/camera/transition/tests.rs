use super::*;

fn tuning() -> CameraTuning {
    let mut values = vec![0.; 95];
    values[47] = 0.25;
    values[49..53].copy_from_slice(&[2., 6., 16., 80.]);
    values[53..57].fill(0.);
    values[57..61].fill(45.);
    values[61..65].fill(-80.);
    CameraTuning {
        values,
        flag: false,
    }
}

const FOCUS: [f32; 3] = [4., 7., -2.];

fn tilted(distance: f32, degrees: f32) -> SavedCameraView {
    let (sine, cosine) = degrees.to_radians().sin_cos();
    SavedCameraView {
        eye: [
            FOCUS[0] - distance * cosine,
            FOCUS[1] - distance * sine,
            FOCUS[2],
        ],
        target: FOCUS,
    }
}

fn close(actual: [f32; 3], expected: [f32; 3]) {
    for (a, b) in actual.into_iter().zip(expected) {
        assert!((a - b).abs() < 0.0001, "{actual:?} != {expected:?}");
    }
}

fn same_pose(actual: SavedCameraView, expected: SavedCameraView) {
    close(actual.eye, expected.eye);
    close(actual.target, expected.target);
}

#[test]
fn enter_saves_the_orbit_and_exit_restores_it_before_using_arguments() {
    let mut transition = Transition::default();
    let mut profile = tuning();
    profile.values[64] = -25.;
    let initial = tilted(8., -65.);
    assert!(!transition.active());
    assert!(transition.advance(initial, 1.).is_none());
    assert!(transition.enable(initial, &profile, 2.));
    assert!(transition.active());
    let middle = transition.advance(initial, 1.).unwrap();
    same_pose(middle, tilted(71., -30.));
    let map = transition.advance(middle, 1.).unwrap();
    same_pose(map, tilted(80., -25.));
    assert!(transition.active());
    same_pose(transition.advance(map, 0.1).unwrap(), map);
    assert!(!transition.active());

    assert!(transition.disable(map, &profile, 5., -10., 1.));
    let middle = transition.advance(map, 0.5).unwrap();
    same_pose(middle, tilted(17., -60.));
    let end = transition.advance(middle, 0.7).unwrap();
    same_pose(end, initial);
    assert!(transition.active());
    same_pose(transition.advance(end, 0.1).unwrap(), initial);
    assert!(!transition.active());
}

#[test]
fn no_return_cache_uses_independent_sentinels_and_clamps_to_the_regular_range() {
    let map = tilted(80., -42.);
    for (distance, pitch, expected) in [
        (-100., -100., tilted(16., -42.)),
        (5., -100., tilted(5., -42.)),
        (-100., -36., tilted(16., -36.)),
        (0., -89., tilted(2., -80.)),
    ] {
        let mut t = Transition::default();
        assert!(t.disable(map, &tuning(), distance, pitch, 1.));
        same_pose(t.advance(map, 1.).unwrap(), expected);
    }
}

#[test]
fn leaving_near_map_zoom_reenters_only_past_the_strict_threshold() {
    let mut t = Transition::default();
    let map = tilted(80., -45.);
    assert!(t.disable(map, &tuning(), 78., -45., 1.));
    assert!(!t.effective_map());
    assert!(t.disable(map, &tuning(), 78.25, -45., 1.));
    assert!(t.effective_map());
    let end = t.advance(map, 1.).unwrap();
    same_pose(end, tilted(78.25, -45.));
    same_pose(t.advance(end, 0.1).unwrap(), map);
}

#[test]
fn a_partly_zoomed_out_start_does_not_replace_the_ordinary_distance() {
    let mut t = Transition::default();
    let ordinary = tilted(10., -32.);
    assert!(t.enable(ordinary, &tuning(), 1.));
    let mid = t.advance(ordinary, 0.5).unwrap();
    assert!(t.disable(mid, &tuning(), -100., -100., 1.));
    let mid = t.advance(mid, 0.125).unwrap();
    assert!(t.enable(mid, &tuning(), 1.));
    let map = t.advance(mid, 1.).unwrap();
    assert!(t.disable(map, &tuning(), -100., -100., 1.));
    same_pose(t.advance(map, 1.).unwrap(), ordinary);
}

#[test]
fn orbit_tracks_a_moving_target_and_preserves_negative_heading() {
    let mut t = Transition::default();
    let view = SavedCameraView {
        eye: [6., 0., -8.],
        target: [0.; 3],
    };
    assert!(t.enable(view, &tuning(), 2.));
    let mut moving = t.advance(view, 0.25).unwrap();
    for (i, offset) in FOCUS.into_iter().enumerate() {
        moving.target[i] += offset;
        moving.eye[i] += offset;
    }
    let actual = t.advance(moving, 1.75).unwrap();
    close(actual.target, FOCUS);
    close(actual.eye, [52., 7., -66.]);
}

#[test]
fn the_first_control_is_repeated_and_the_last_control_extrapolated() {
    let mut profile = tuning();
    profile.values[53..57].copy_from_slice(&[0., -8., -16., -40.]);
    let limits = Limits::read(&profile).unwrap();
    for (distance, expected) in [
        (2., 0.),
        (4., -3.5),
        (6., -8.),
        (11., -11.),
        (16., -16.),
        (48., -27.),
        (80., -40.),
    ] {
        let angle = limits.at(distance).horizon;
        assert!(
            (angle.to_degrees() - expected).abs() < 0.0001,
            "at {distance}: {angle}"
        );
    }
}

#[test]
fn sky_look_offsets_the_target_without_moving_the_orbit_centre() {
    let mut profile = tuning();
    profile.values[56] = -50.;
    let mut t = Transition::default();
    let initial = tilted(8., -20.);
    assert!(t.enable(initial, &profile, 1.));
    let ordinary = t.advance(initial, 1.).unwrap();
    same_pose(ordinary, tilted(80., -50.));

    profile.flag = true;
    let mut t = Transition::default();
    assert!(t.enable(initial, &profile, 1.));
    let sky = t.advance(initial, 1.).unwrap();
    close(sky.eye, ordinary.eye);
    let desired = tilted(80., -20.);
    close(
        sky.target,
        std::array::from_fn(|i| sky.eye[i] + FOCUS[i] - desired.eye[i]),
    );
    assert!(t.disable(sky, &profile, -100., -100., 1.));
    same_pose(t.advance(sky, 1.).unwrap(), initial);
}

#[test]
fn zoom_measures_the_physical_centre_when_the_sky_focus_is_separate() {
    let mut profile = tuning();
    profile.flag = true;
    profile.values[56] = -50.;
    let mut t = Transition::default();
    let initial = SavedCameraView {
        eye: [4096., 0., 4088.],
        target: [4096., 0., 4096.],
    };
    assert!(t.enable(initial, &profile, 1.));
    let projected = t.advance(initial, 1.).unwrap();
    assert_ne!(initial.target, projected.target);
    let radius = separation(projected.eye, initial.target);
    assert_ne!(radius, separation(projected.eye, projected.target));
    assert_eq!(t.zoom(projected), radius);
}

#[test]
fn durations_inside_the_controller_epsilon_have_no_sample() {
    let mut t = Transition::default();
    let initial = tilted(8., -20.);
    assert!(t.enable(initial, &tuning(), f32::EPSILON));
    let map = t.advance(initial, 0.1).unwrap();
    same_pose(map, tilted(80., -20.));
    assert!(!t.active());
    assert!(t.disable(map, &tuning(), -100., -100., 0.));
    same_pose(t.advance(map, 0.1).unwrap(), tilted(16., -20.));
    assert!(!t.active());
}

#[test]
fn bad_input_cannot_replace_a_live_curve() {
    let mut t = Transition::default();
    let initial = tilted(8., -20.);
    assert!(t.enable(initial, &tuning(), 1.));
    let mut bad = tuning();
    bad.values.pop();
    assert!(!t.disable(initial, &bad, 8., -20., 1.));
    let mut bad = tuning();
    bad.values[61] = f32::NAN;
    assert!(!t.enable(initial, &bad, 1.));
    assert!(!t.enable(
        SavedCameraView {
            eye: FOCUS,
            target: FOCUS
        },
        &tuning(),
        1.
    ));
    assert!(!t.enable(initial, &tuning(), f32::NAN));
    assert!(t.advance(initial, f32::NAN).is_none());
    same_pose(t.advance(initial, 1.).unwrap(), tilted(80., -20.));
}
