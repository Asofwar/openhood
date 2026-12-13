use super::*;
use crate::saved_camera::SavedCameraFrame;
use crate::saved_native_reader::{
    camera, can_post_load, process_sound_completions, SavedNativeReader, TEST_WORLD,
};
use oh_world::native_objects::NativeObjects;
use std::f32::consts::{PI, TAU};
use std::time::{Duration, Instant};

fn curve(values: &[f32]) -> Array {
    Some(Some(values.to_vec()))
}

#[test]
fn frequency_is_sampled_at_the_current_time_and_phase_is_not_integrated() {
    let mut shake = Shake {
        active: Motion::new(
            1.,
            [
                curve(&[0., 4. * PI]),
                curve(&[TAU, TAU]),
                curve(&[1., 3., 8.]),
                curve(&[2., -3., 4.]),
            ],
        ),
        ..Shake::default()
    };
    assert!(shake.advance(0.25));
    assert_eq!(shake.offset, [0.; 2]);
    assert!(shake.advance(0.25));
    assert!((shake.offset[0] - 2_f32.sqrt()).abs() < 1e-6);
    assert_eq!(shake.offset[1], -0.5);
    assert!(shake.advance(0.5));
    assert!(shake.offset.into_iter().all(|axis| axis.abs() < 1e-6));
    assert!(shake.active.is_some());
    assert!(shake.advance(0.01));
    assert_eq!(shake.offset, [0.; 2]);
    assert!(shake.active.is_none());
}

#[test]
fn one_key_is_constant_and_a_length_mismatch_zeroes_only_its_pair() {
    assert_eq!(
        Curve::pair(curve(&[5.]), curve(&[-1.]))
            .unwrap()
            .sample(0.5),
        [5., -1.]
    );
    let motion = Motion::new(
        1.,
        [curve(&[1., 2.]), curve(&[3.]), curve(&[2.]), curve(&[4.])],
    )
    .unwrap();
    assert_eq!(motion.frequency.sample(0.2), [0.; 2]);
    assert_eq!(motion.amplitude.sample(0.2), [2., 4.]);
    assert_eq!(
        Curve::pair(Some(None), curve(&[])).unwrap().sample(0.),
        [0.; 2]
    );
    let values = [curve(&[1.]), curve(&[2.]), curve(&[3.]), curve(&[4.])];
    assert!(Motion::new(f32::NAN, values.clone()).is_none());
    let [a, b, c, _] = values;
    assert!(Motion::new(1., [a.clone(), b.clone(), c.clone(), None]).is_none());
    assert!(Motion::new(1., [a, b, c, curve(&[f32::INFINITY])]).is_none());
}

#[test]
fn tiny_steps_accumulate_and_nonpositive_lifetimes_clear_on_update() {
    let mut shake = Shake {
        active: Motion::new(0., std::array::from_fn(|_| curve(&[1.]))),
        offset: [0.125, 0.25],
        ..Shake::default()
    };
    assert!(!shake.advance(f32::INFINITY));
    assert!(shake.advance(0.00005));
    assert_eq!(shake.offset, [0.125, 0.25]);
    assert!(shake.advance(0.00005));
    assert_eq!(shake.offset, [0.; 2]);
    assert!(shake.active.is_none());
}

#[allow(unsafe_code)]
fn frame() -> Option<SavedCameraFrame> {
    let mut out = SavedCameraFrame::default();
    // SAFETY: the getter synchronously writes to caller-owned storage.
    (unsafe { camera::openhood_get_saved_camera_v2(&mut out) } == 1).then_some(out)
}

fn long_frame() {
    READERS.lock().unwrap().active.as_mut().unwrap().scene_clock =
        Instant::now() - Duration::from_secs(1);
    process_sound_completions();
}

#[test]
fn paused_scene_replaces_the_shake_and_clears_its_projection_at_the_next_boundary() {
    let _serial = TEST_WORLD.lock().unwrap_or_else(|e| e.into_inner());
    let world = NativeObjects::from_saved([]).unwrap();
    let mount =
        SavedNativeReader::mount(world, [], vec![], 13, vec![], Default::default(), None).unwrap();
    assert_eq!(frame(), None);
    camera::set_position_and_target([2., 3., 10.], [2., 3., 0.]);
    let initial = frame().unwrap();
    let curves = [curve(&[PI]), curve(&[-PI]), curve(&[0.125]), curve(&[0.25])];
    request(1., curves.clone());
    let was_paused = crate::game_time::paused() != 0;
    crate::game_time::set_paused(true);
    long_frame();
    let first = frame().unwrap();
    long_frame();
    let peak = frame().unwrap();
    crate::game_time::set_paused(was_paused);
    assert_eq!(first, initial);
    assert_eq!(peak.pose, initial.pose);
    assert_eq!(peak.projection_offset, [0.125, -0.25]);
    assert_eq!(frame(), Some(peak));
    assert_eq!(camera::target(), initial.pose.target);
    assert_eq!(camera::position(), initial.pose.eye);
    request(1., curves.clone());
    assert_eq!(frame(), Some(peak));
    long_frame();
    assert_eq!(frame(), Some(initial));
    long_frame();
    assert_eq!(frame(), Some(peak));
    long_frame();
    assert_eq!(frame(), Some(initial));
    assert!(can_post_load(mount.handle()));
    request(1., curves);
    long_frame();
    long_frame();
    drop(mount);
    assert_eq!(frame(), None);
}
