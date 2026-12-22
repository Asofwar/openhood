use super::*;
use crate::saved_native_reader::route_animation::Timeline;

fn visible(flags: u32) -> Motion {
    let prediction = prediction::Prediction::new(&Animation::default(), 0);
    Motion {
        cursor: Cursor::default(),
        drive: Drive::Animated(Box::new(super::super::animated::Animated::new(
            Timeline::synthetic(flags),
            0.,
            0,
            prediction,
        ))),
        retained: None,
    }
}

#[test]
fn movement_uses_the_root_window_and_stops_only_after_the_last_pose() {
    let mut motion = visible(3);
    let path = straight(3.);
    let mut position = [0.; 3];
    for frame in 1..=12 {
        assert_eq!(motion.controller_index(&path).unwrap(), 0);
        let step = motion.step(&path, 0.125, None, position, FORWARD).unwrap();
        assert!(!step.finished && !step.stopped);
        assert!((step.distance - frame as f32 * 0.25).abs() < 0.0001);
        assert!((step.position[2] - step.distance).abs() < 0.0001);
        let samples = motion.take_samples().unwrap();
        assert_eq!(samples.len(), 1);
        assert_eq!(samples[0].seconds, ((frame - 1) % 4 + 1) as f32 * 0.125);
        position = step.position;
    }
    let arrival = motion.step(&path, 0.125, None, position, FORWARD).unwrap();
    assert!(arrival.finished && !arrival.stopped);
    assert_eq!(arrival.position, [0., 0., 3.]);
}

#[test]
fn movement_backwards_keeps_distance_positive_and_inverts_facing() {
    let mut motion = visible(4);
    let step = motion
        .step(&straight(2.), 0.125, None, [0.; 3], FORWARD)
        .unwrap();
    assert_eq!(&step.position[..2], &[0., 0.]);
    assert!((step.position[2] - 0.25).abs() <= f32::EPSILON);
    assert!((step.rotation[1].abs() - 1.).abs() < 1e-5);
}

#[test]
fn stop_before_first_pose_does_not_move_the_actor_or_emit_an_arrival() {
    let mut motion = visible(3);
    let step = motion
        .step(&straight(2.), 0.125, Some(0), [0.; 3], FORWARD)
        .unwrap();
    assert!(step.stopped && !step.finished);
    assert_eq!(step.position, [0.; 3]);
    assert!(motion.take_samples().is_none());
}

#[test]
fn hidden_motion_keeps_the_same_track_and_reprojects_only_after_it_finishes() {
    let mut motion = visible(3);
    let path = straight(6.);
    let first = motion.step(&path, 0.125, None, [0.; 3], FORWARD).unwrap();
    let clip = motion.take_samples().unwrap()[0].clip_instance;
    let mut simple = motion.hide(&Animation::default(), 0, true);
    simple
        .step(&path, 0.125, None, first.position, first.rotation)
        .unwrap();
    assert_eq!(simple.take_samples().unwrap()[0].seconds, 0.25);
    let mut motion = simple
        .show(&Animation::default(), 0, &path, [0., 0., 1.5])
        .unwrap();
    let resumed = motion
        .step(&path, 0.125, None, [0., 0., 1.5], FORWARD)
        .unwrap();
    let sample = motion.take_samples().unwrap()[0];
    assert_eq!(sample.clip_instance, clip);
    assert_eq!(sample.seconds, 0.375);
    let mut simple = motion.hide(&Animation::default(), 0, true);
    simple
        .step(&path, 0.25, None, resumed.position, resumed.rotation)
        .unwrap();
    let mut motion = simple
        .show(&Animation::default(), 0, &path, [0., 0., 4.])
        .unwrap();
    assert!((motion.distance() - 4.).abs() < 1e-5);
    motion
        .step(&path, 0.125, None, [0., 0., 4.], FORWARD)
        .unwrap();
    let sample = motion.take_samples().unwrap()[0];
    assert_ne!(sample.clip_instance, clip);
    assert_eq!(sample.seconds, 0.125);
}

impl Motion {
    pub(in crate::saved_native_reader::routes::follow) fn synthetic(flags: u32) -> Self {
        visible(flags)
    }

    pub(in crate::saved_native_reader::routes::follow) fn set_species(&mut self, species: u32) {
        self.track().unwrap().timeline.set_species(species);
    }
}
