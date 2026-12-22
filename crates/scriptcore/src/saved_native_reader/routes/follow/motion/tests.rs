use super::*;
use crate::route_search::planner::path::PathNode;

const FORWARD: [f32; 4] = [0., 0., 0., 1.];

fn start_motion(body: Body, speed: f32, acceleration: f32) -> Motion {
    let mut animation = Animation::default();
    animation.speed = speed;
    animation.acceleration = acceleration;
    Motion::new(body, &animation, 0).unwrap()
}

fn straight(length: f32) -> RoutingPath {
    RoutingPath {
        nodes: vec![PathNode {
            direction: [0., 0., 1., 0.],
            length,
            ..Default::default()
        }],
        length,
        ..Default::default()
    }
}

#[test]
fn new_vehicle_projects_the_front_without_losing_prior_path_distance() {
    let path = straight(16.);
    for (prior, expected) in [(5., 5.), (1., 2.)] {
        let mut motion = start_motion(Body::Bicycle, 1., 3.);
        motion.resume_at(prior);
        assert_eq!(motion.distance(), prior);
        let step = motion.step(&path, 0.1, Some(0), [0.; 3], FORWARD).unwrap();
        assert_eq!(step.distance, expected);
    }
}

#[test]
fn front_is_projected_once_and_distance_uses_the_new_speed() {
    let path = straight(16.);
    let mut motion = start_motion(Body::Bicycle, 1., 3.);
    let first = motion.step(&path, 0.25, None, [0.; 3], FORWARD).unwrap();
    assert_eq!(first.distance, 2. + 0.75 * 0.25);
    assert!((motion.velocity()[2] - 0.75).abs() < 1e-6);
    assert!((first.position[2] - 0.1875).abs() < 1e-6);
    assert!(!first.finished && !first.stopped);

    // The updated external pose does not re-anchor the path cursor.
    let second = motion
        .step(&path, 0.25, None, [0., 0., 6.], FORWARD)
        .unwrap();
    assert_eq!(second.distance, first.distance + 0.25);
    assert!((second.position[2] - (second.distance + 2.)).abs() < 1e-6);
    assert!((second.rotation[1] - 1.).abs() < 1e-6);
    assert!((motion.velocity()[2] + 1.).abs() < 1e-6);
}

#[test]
fn the_controller_sees_the_preceding_distance_before_each_step() {
    let mut path = straight(8.);
    path.nodes[0].length = 1.;
    path.nodes.push(PathNode {
        point: [0., 0., 1., 0.],
        direction: [0., 0., 1., 0.],
        start_distance: 1.,
        length: 7.,
        ..Default::default()
    });
    let mut motion = start_motion(Body::Bicycle, 8., 4.);
    assert_eq!(motion.controller_index(&path).unwrap(), 0);
    let step = motion.step(&path, 0.25, None, [0.; 3], FORWARD).unwrap();
    assert_eq!(step.projected, None);
    assert_eq!(motion.controller_index(&path).unwrap(), 1);
}

#[test]
fn projection_uses_the_current_rotation_instead_of_the_path_tangent() {
    let mut motion = start_motion(Body::Bicycle, 8., 4.);
    let pose = motion
        .step(&straight(8.), 0.25, None, [0., 0., 4.], [0., 1., 0., 0.])
        .unwrap();
    assert_eq!(pose.distance, 2.25);
    assert!((pose.position[2] - 4.25).abs() < 1e-6);
}

#[test]
fn a_single_step_integrates_the_supplied_seconds_once() {
    let path = straight(16.);
    let mut motion = start_motion(Body::Car, 8., 6.);
    let dt = 10. * (1. / 30.);
    let first = motion.step(&path, dt, None, [0.; 3], FORWARD).unwrap();
    assert_eq!(first.distance, 2. + (dt * 6.) * dt);
    let mut braking = start_motion(Body::Car, 8., -6.);
    let held = braking.step(&path, dt, None, [0.; 3], FORWARD).unwrap();
    assert_eq!(held.distance, 2.);
    assert_eq!(held.position, [0.; 3]);
    assert_eq!(held.rotation, FORWARD);
}

#[test]
fn explicit_stop_follows_projection_and_precedes_end_correction() {
    for mode in [-1, 0, 1, 2] {
        let mut motion = start_motion(Body::Bicycle, 10., 4.);
        let stopped = motion
            .step(&straight(1.), 0.1, Some(mode), [0.; 3], FORWARD)
            .unwrap();
        assert_eq!(
            stopped,
            Progress {
                distance: 1.,
                projected: None,
                stopped: true,
                finished: false,
                position: [0.; 3],
                rotation: FORWARD,
            }
        );
    }
}

#[test]
fn the_front_reaches_the_goal_before_the_center() {
    let path = straight(3.);
    let mut motion = start_motion(Body::Bicycle, 10., 40.);
    let mut step = motion.step(&path, 0.25, None, [0.; 3], FORWARD).unwrap();
    assert_eq!(step.distance, 3.);
    assert!((step.position[2] - 1.).abs() < 1e-6);
    assert!(!step.finished && !step.stopped);
    let rotation = step.rotation;
    for _ in 0..11 {
        let before = step.position[2];
        step = motion
            .step(&path, 1. / 30., None, step.position, rotation)
            .unwrap();
        assert_eq!(step.position[2], before + 0.5 * (3. - before));
        assert_eq!(step.rotation, rotation);
        assert!(!step.finished && !step.stopped);
    }
    let final_step = motion
        .step(&path, 0.2, None, step.position, rotation)
        .unwrap();
    assert!(final_step.finished && !final_step.stopped);
    assert_eq!(final_step.position, step.position);
    assert_ne!(final_step.position[2], 3.);
}

#[test]
fn the_final_millimeter_is_inclusive_and_independent_of_time() {
    for (z, finished) in [(0.001, true), (0.00101, false)] {
        let mut motion = start_motion(Body::Bicycle, 10., 4.);
        let step = motion
            .step(&straight(0.), 0.25, None, [0., 0., z], FORWARD)
            .unwrap();
        assert_eq!(step.finished, finished);
        assert_eq!(step.position[2], if finished { z } else { 0.5 * z });
    }
}

#[test]
fn a_missing_path_does_not_consume_the_initial_projection() {
    let mut motion = start_motion(Body::Bicycle, 10., 4.);
    assert!(motion
        .step(&RoutingPath::default(), 0.25, None, [0.; 3], FORWARD)
        .is_err());
    let step = motion
        .step(&straight(16.), 0.25, None, [0.; 3], FORWARD)
        .unwrap();
    assert_eq!(step.distance, 2.25);
}

mod animated;

/// Walk a synthetic Sim in frames of `ticks` thirtieths of a second.
fn walk(length: f32, ticks: usize, seconds: usize) -> (Progress, usize) {
    let path = straight(length);
    let mut motion = Motion::synthetic(3);
    let mut at = motion.step(&path, 0., None, [0.; 3], FORWARD).unwrap();
    for frame in 1..=seconds * 30 / ticks {
        at = motion
            .step(&path, ticks as f32 / 30., None, at.position, at.rotation)
            .unwrap();
        if at.finished {
            return (at, frame * ticks);
        }
    }
    (at, seconds * 30)
}

#[test]
fn a_visible_sim_covers_the_same_ground_in_long_and_short_frames() {
    let short = walk(500., 1, 60).0;
    for ticks in [3, 10] {
        let long = walk(500., ticks, 60).0;
        assert!(
            (long.position[2] - short.position[2]).abs() < short.position[2] * 0.001,
            "{ticks}: {long:?} {short:?}"
        );
        assert!((long.distance - short.distance).abs() < short.distance * 0.001);
    }
    // The end of the path is found within the frame it is reached in.
    let (at, end) = walk(16., 1, 60);
    let (later, long_end) = walk(16., 10, 60);
    assert_eq!(at.position, later.position);
    assert!(at.finished && later.finished && (end..end + 10).contains(&long_end));
}
