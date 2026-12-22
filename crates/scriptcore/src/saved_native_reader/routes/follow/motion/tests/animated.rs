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

/// The answer needs a pose the object has, so the frame ends before it.
#[test]
fn a_question_within_a_long_frame_waits_for_the_next_one() {
    let mut motion = visible(3);
    motion.set_species(0x200);
    let mut path = straight(3.);
    path.rotation = [0., 1., 0., 0.];
    path.nodes[0].flags = 8;
    let (mut position, mut rotation) = ([0.; 3], FORWARD);
    let mut frames = 0;
    let mut step = |motion: &mut Motion| {
        let mut next = motion.clone();
        let step = next.step(&path, 1. / 3., None, position, rotation).unwrap();
        if next.question().is_some() {
            return Some((position, rotation));
        }
        assert!(!step.finished && frames < 20);
        (position, rotation) = (step.position, step.rotation);
        *motion = next;
        frames += 1;
        None
    };
    let (asked_at, facing) = loop {
        if let Some(pose) = step(&mut motion) {
            break pose;
        }
    };
    // The object is at the goal already, and has not turned yet.
    assert!((asked_at[2] - 3.).abs() < 0.05, "{asked_at:?}");
    assert_eq!(facing, FORWARD);
    motion.reply(Ask::Turn, true);
    assert!(step(&mut motion).is_none());
    assert_ne!(rotation, FORWARD);
}

/// The scripts are asked before the last turn. The tick that asks is played
/// again after the answer, within a frame or as a frame of its own.
#[test]
fn long_and_short_frames_send_the_same_events() {
    use crate::saved_native_reader::route_animation::use_test_events;
    use crate::saved_sacs::ClipAction;
    let _events = use_test_events(&[(1, 0.), (2, 0.25), (3, 0.75)]);
    let mut path = straight(3.);
    path.rotation = [0., 1., 0., 0.];
    path.nodes[0].flags = 8;
    let walk = |ticks: u8| {
        let mut motion = visible(3);
        motion.set_species(0x200);
        let (mut position, mut rotation) = ([0.; 3], FORWARD);
        let (mut heard, mut questions) = (Vec::new(), 0);
        for _ in 0..600 {
            let mut next = motion.clone();
            let seconds = f32::from(ticks) / 30.;
            let step = next.step(&path, seconds, None, position, rotation).unwrap();
            if next.question().is_some() {
                questions += 1;
                motion.reply(Ask::Turn, true);
                continue;
            }
            heard.extend(
                next.take_events()
                    .into_iter()
                    .map(|(_, action)| match action {
                        ClipAction::Script { id, .. } => id,
                        ClipAction::NextGait => 0,
                        _ => unreachable!(),
                    }),
            );
            if step.finished {
                break;
            }
            (position, rotation) = (step.position, step.rotation);
            motion = next;
        }
        (heard, questions)
    };
    let (short, questions) = walk(1);
    assert_eq!(questions, 1);
    assert_eq!(short[..2], [0, 1]);
    assert!(short.iter().filter(|&&id| id == 1).count() > 2, "{short:?}");
    for ticks in [3, 10] {
        assert_eq!(walk(ticks), (short.clone(), 1), "{ticks}");
    }
}

impl Motion {
    pub(in crate::saved_native_reader::routes::follow) fn synthetic(flags: u32) -> Self {
        visible(flags)
    }

    pub(in crate::saved_native_reader::routes::follow) fn set_species(&mut self, species: u32) {
        self.track().unwrap().timeline.set_species(species);
    }
}
