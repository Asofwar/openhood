use super::*;
use crate::route_search::planner::path::PathNode;

const ZERO: Point = [0.; 3];

fn forecast(front: f32, radius: f32) -> Prediction {
    Prediction {
        front,
        radius,
        ..Prediction::new(&Animation::default(), 0)
    }
}

#[test]
fn broad_phase_includes_rear_samples_but_only_active_samples_are_probed() {
    let mut field = forecast(0., 0.25);
    field.range(2.);
    assert!(field.bounds().is_none());
    field.push([-2., 0., 0.], false);
    field.push([2., 0., 0.], true);
    assert_eq!(field.bounds(), Some(([0.; 3], 2.5)));
    assert_eq!(field.active(), &[[2., 0., 0.]]);
    assert_eq!(field.points().len(), 2);
}

fn corner() -> RoutingPath {
    let mut path = RoutingPath {
        nodes: vec![
            PathNode {
                direction: [1., 0., 0., 1.],
                length: 0.25,
                ..Default::default()
            },
            PathNode {
                point: [0.25, 0., 0., 0.25],
                direction: [0., 0., 1., 0.],
                length: 4.,
                ..Default::default()
            },
        ],
        ..Default::default()
    };
    path.finalize();
    path
}

fn close(a: Point, b: Point) {
    assert!(
        a.iter().zip(b).all(|(a, b)| (*a - b).abs() < 1e-6),
        "{a:?} != {b:?}"
    );
}

#[test]
fn sampling_turns_in_equal_steps_and_interpolates_along_the_chord() {
    let mut forecast = forecast(0., 0.25);
    forecast
        .rebuild(&mut Cursor::default(), &corner(), 0., ZERO, ZERO)
        .unwrap();
    let d = 0.25 * std::f32::consts::FRAC_1_SQRT_2;
    assert_eq!(forecast.points.len(), 3);
    close(forecast.target(0.25).unwrap(), [d, 0., d]);
    close(forecast.points[1], [2. * d, 0., 2. * d]);
    let delta = std::array::from_fn(|i| forecast.points[2][i] - forecast.points[1][i]);
    assert!((squared(delta) - 0.25).abs() < 1e-6);
}

#[test]
fn aquatic_sampling_rescales_the_diameter_before_taking_the_first_step() {
    let mut forecast = forecast(0., 0.25);
    forecast.set_species(0xc00);
    forecast
        .rebuild(&mut Cursor::default(), &corner(), 0., ZERO, ZERO)
        .unwrap();
    assert_eq!(forecast.points.len(), 2);
    let d = 1.5 / (0.25f32 * 0.25 + 1.25 * 1.25).sqrt();
    close(forecast.points[1], [0.25 * d, 0., 1.25 * d]);
}

#[test]
fn very_short_strides_stop_after_the_initial_point_and_101_passes() {
    let mut forecast = forecast(3., 0.01);
    let here = [0.25, 0., 3.];
    forecast
        .rebuild(&mut Cursor::default(), &corner(), 3.25, here, here)
        .unwrap();
    assert_eq!(forecast.points.len(), 102);
    assert_eq!(forecast.target(0.25), None);
}

#[test]
fn the_route_option_suppresses_the_override_after_building_the_trace() {
    let mut forecast = Prediction::new(&Animation::default(), 1 << 53);
    forecast
        .rebuild(&mut Cursor::default(), &corner(), 0., ZERO, ZERO)
        .unwrap();
    assert!(forecast.points.len() >= 2);
    assert_eq!(forecast.target(0.5), None);
}

#[test]
fn points_behind_the_body_do_not_use_up_lookahead_distance() {
    let mut forecast = forecast(0.5, 0.125);
    let here = [0.25, 0., 1.];
    forecast
        .rebuild(&mut Cursor::default(), &corner(), 1.25, here, here)
        .unwrap();
    close(forecast.points[0], [0.25, 0., 0.5]);
    close(forecast.target(0.).unwrap(), here);
    close(forecast.target(0.5).unwrap(), [0.25, 0., 1.5]);
}

#[test]
fn a_short_final_span_uses_accumulated_length_for_extrapolation() {
    let mut forecast = forecast(0., 0.25);
    let here = [0.25, 0., 3.875];
    forecast
        .rebuild(&mut Cursor::default(), &corner(), 4.125, here, here)
        .unwrap();
    close(forecast.target(0.0625).unwrap(), [0.25, 0., 3.9375]);
    close(forecast.target(0.125).unwrap(), [0.25, 0., 4.125]);
    close(forecast.target(0.5).unwrap(), [0.25, 0., 4.125]);
    let at_end = [0.25, 0., 4.];
    forecast
        .rebuild(&mut Cursor::default(), &corner(), 4.25, at_end, at_end)
        .unwrap();
    assert_eq!(forecast.target(0.5), None);
}

#[test]
fn a_short_reversal_uses_the_last_two_spans_for_the_exit_direction() {
    let mut forecast = forecast(0., 0.5);
    forecast.points = vec![ZERO, [1., 0., 0.], [0.875, 0., 0.]];
    forecast.first = 0;
    close(forecast.target(2.).unwrap(), [2., 0., 0.]);
    forecast.radius = 0.25;
    close(forecast.target(2.).unwrap(), [-0.25, 0., 0.]);
}

#[test]
fn the_retained_track_uses_the_most_recent_points_and_the_distance_threshold() {
    let mut forecast = forecast(1., 0.25);
    forecast.set_species(0x200);
    for i in 0..12 {
        forecast.remember([i as f32, 0., 0.]);
    }
    forecast.remember([11.24, 0., 0.]);
    assert_eq!(forecast.history.len(), 10);
    close(forecast.behind([11., 0., 0.], 0.75), [10.25, 0., 0.]);
    close(forecast.behind([11., 0., 0.], 10.), [1., 0., 0.]);
    forecast.set_species(0x100);
    forecast.remember([9., 0., 0.]);
    assert!(forecast.history.is_empty());
}

#[test]
fn activity_changes_resize_history_from_the_oldest_end() {
    let mut p = forecast(0., 0.15);
    let mut shape = oh_world::native_objects::vehicle::Clearance {
        offsets: [1.5, 3.],
        radius: 0.25,
        sides: [1.; 4],
        separation: 0.,
        extended: true,
        history: 15,
    };
    p.clearance(shape);
    assert_eq!([p.front, p.radius], [1.5, 0.25]);
    for i in 0..18 {
        p.remember([i as f32, 0., 0.]);
    }
    assert_eq!(p.history.len(), 15);
    shape.history = 10;
    p.clearance(shape);
    assert_eq!(p.history[0][0], 8.);
    assert_eq!(p.history.last().unwrap()[0], 17.);
    shape.extended = false;
    p.clearance(shape);
    assert!(p.history.is_empty());
    shape.extended = true;
    shape.history = 0;
    p.clearance(shape);
    p.remember(ZERO);
    assert!(p.history.is_empty());
}

#[test]
fn the_simple_follower_turns_toward_the_predicted_target_unless_disabled() {
    let step = |bypass| {
        let mut predictor = forecast(0., 0.25);
        predictor.bypass = bypass;
        let mut body = super::super::simple::Simple::new(1., 0., Some(predictor));
        body.step(
            &mut Cursor::default(),
            &corner(),
            0.1,
            None,
            ZERO,
            [0., 0., 0., 1.],
        )
        .unwrap()
    };
    let predicted = step(false);
    let direct = step(true);
    let d = 0.1 * std::f32::consts::FRAC_1_SQRT_2;
    close(predicted.position, [d, 0., d]);
    assert!(direct.position[0] < predicted.position[0]);
    assert!(direct.position[2] > predicted.position[2]);
    assert_eq!(direct.distance, predicted.distance);
}

#[test]
fn only_the_paddleboat_steers_its_front_with_the_prediction() {
    use super::super::{Body, Motion};
    use oh_world::native_objects::rotate_vector;

    let step = |body, options| {
        let mut animation = Animation::default();
        animation.speed = 1.;
        animation.acceleration = 4.;
        let mut motion = Motion::new(body, &animation, options).unwrap();
        assert_eq!(motion.distance(), 0.);
        let progress = motion
            .step(&corner(), 0.25, None, [0., 0., -2.], [0., 0., 0., 1.])
            .unwrap();
        assert_eq!(motion.distance(), 0.25);
        let offset = rotate_vector(progress.rotation, [0., 0., 2.]);
        std::array::from_fn(|i| progress.position[i] + offset[i])
    };
    let direct = [0.25, 0., 0.];
    close(step(Body::Bicycle, 0), direct);
    close(step(Body::Car, 0), direct);
    close(step(Body::Paddleboat, 1 << 53), direct);
    let d = 0.25 / (0.25f32 * 0.25 + 0.05 * 0.05).sqrt();
    close(step(Body::Paddleboat, 0), [0.25 * d, 0., 0.05 * d]);
}

#[test]
fn animated_motion_uses_the_last_valid_span_at_a_corner_and_never_extrapolates() {
    let mut p = Prediction::new(&Animation::default(), 0);
    p.points = vec![[0., 0., -3.], [0.; 3], [0., 0., 1.], [2., 0., 1.]];
    p.first = 1;
    assert_eq!(p.travel(1.), Some(([0., 0., 1.], [0., 0., 1.])));
    assert_eq!(p.travel(1.5), Some(([0.5, 0., 1.], [1., 0., 0.])));
    assert_eq!(p.travel(3.), Some(([2., 0., 1.], [1., 0., 0.])));
    assert_eq!(p.travel(3.01), None);
    p.bypass = true;
    assert_eq!(p.travel(1.), None);
}
