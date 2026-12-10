use oh_audio::{Clip, ObjectSounds, ResidentMono, Spatial};
use std::sync::Arc;

#[test]
fn native_clock_preserves_subframe_phase_at_loops_and_after_headless_skips() {
    let source = ResidentMono::new(Arc::from([0., 0.75, 0.]), 32_000, Some(1)).unwrap();
    let make = || {
        let mut sounds = ObjectSounds::default();
        let id = sounds.reserve(1, "motor");
        assert!(sounds.play_resident(1, id, source.clone(), 0.5));
        sounds
    };
    let mut rendered = make();
    let mut frames = [[0.; 2]; 7];
    rendered.render(&mut frames);
    assert_eq!(
        frames,
        [[0.; 2], [0.25; 2], [0.25; 2], [0.; 2], [0.25; 2], [0.25; 2], [0.; 2]]
    );
    let mut skipped = make();
    skipped.advance_frames(7);
    // Above the initial intro, each three output frames span one two-frame loop.
    skipped.advance_frames(3_000_000_000);
    let mut a = [[0.; 2]; 8];
    let mut b = a;
    rendered.render(&mut a);
    skipped.render(&mut b);
    assert_eq!(a, b);
}

#[test]
fn native_one_shot_completes_after_all_fractional_frames() {
    assert!(ResidentMono::new(Arc::from([1.]), 0, None).is_none());
    assert!(ResidentMono::new(Arc::from([1.]), 32000, Some(1)).is_none());
    let source = ResidentMono::new(Arc::from([0.25; 3]), 32_000, None).unwrap();
    let mut sounds = ObjectSounds::default();
    let id = sounds.reserve(1, "shot");
    assert!(sounds.play_resident(1, id, source, 1.));
    sounds.advance_frames(4);
    let mut frames = [[0.; 2]; 2];
    sounds.render(&mut frames);
    assert_eq!(frames, [[0.25; 2], [0.; 2]]);
    assert!(!sounds.complete(id));
}

#[test]
fn motor_length_alternates_fractional_wrap_positions_without_drift() {
    let mut data = vec![0.; 57_567];
    data[0] = 0.75;
    let source = ResidentMono::new(data.into(), 32_000, Some(0)).unwrap();
    let mut sounds = ObjectSounds::default();
    let id = sounds.reserve(1, "motor");
    assert!(sounds.play_resident(1, id, source, 1.));
    // One authored cycle occupies 86350.5 output frames. Both adjacent
    // output frames straddle the first sample across the wrap.
    sounds.advance_frames(86_350);
    let mut near_wrap = [[0.; 2]; 2];
    sounds.render(&mut near_wrap);
    assert_eq!(near_wrap, [[0.5; 2]; 2]);
    sounds.advance_frames(86_349);
    let mut after_two_cycles = [[0.; 2]; 1];
    sounds.render(&mut after_two_cycles);
    assert_eq!(after_two_cycles, [[0.75; 2]]);
}

#[test]
fn missing_retained_event_occupies_owner_slot_until_explicit_owner_stop() {
    let mut mixer = ObjectSounds::default();
    let id = mixer.reserve_event(1, "retained", true);
    assert!(mixer.submit_unavailable(1, id));
    mixer.process_completions();
    assert!(mixer.stop_handle(id));
    mixer.deactivate(1);
    mixer.reactivate(1);
    assert_eq!(mixer.pending(1).collect::<Vec<_>>(), [(id, "retained")]);
    assert!(mixer.submit_unavailable(1, id));
    for _ in 1..8 {
        assert_ne!(mixer.reserve(1, "shot"), 0);
    }
    assert_eq!(mixer.reserve(1, "over limit"), 0);
    assert!(mixer.stop(1, id));
    mixer.process_completions();
    assert_ne!(mixer.reserve(1, "freed slot"), 0);
}

#[test]
fn native_pool_shares_a_fifo_across_owners_and_caps_each_owner_at_eight() {
    let mut mixer = ObjectSounds::default();
    for id in 1..=1000 {
        assert_eq!(mixer.reserve((id - 1) as u64 / 8, "event"), id);
        if id % 8 == 0 {
            assert_eq!(mixer.reserve((id - 1) as u64 / 8, "extra"), 0);
        }
    }
    assert_eq!(mixer.reserve(200, "full"), 0);
    assert!(!mixer.stop(100, 3));
    assert!(mixer.submit_unavailable(0, 3));
    assert!(mixer.submit_unavailable(0, 2));
    mixer.process_completions();
    assert!(!mixer.complete(3));
    mixer.remove_owner(0);
    for expected in [3, 2, 1, 4, 5, 6, 7, 8] {
        assert_eq!(mixer.reserve(200, "reused"), expected);
    }
}

#[test]
fn submission_consumes_reservation_once_and_loop_survives_until_stop() {
    let mut mixer = ObjectSounds::default();
    let first = mixer.reserve(80, "loop");
    let second = mixer.reserve(80, "shot");
    let unavailable = mixer.reserve(80, "deleted");
    assert_eq!(
        mixer.pending(80).collect::<Vec<_>>(),
        [(first, "loop"), (second, "shot"), (unavailable, "deleted")]
    );
    let clip = Clip::from_pcm(vec![16384, -8192]).unwrap();
    assert!(!mixer.play_reserved(81, first, clip.clone(), true));
    assert!(mixer.play_reserved(80, first, clip.clone(), true));
    assert!(mixer.play_reserved(80, second, clip, false));
    assert!(mixer.submit_unavailable(80, unavailable));
    assert!(!mixer.submit_unavailable(80, unavailable));
    assert_eq!(mixer.pending(80).count(), 0);
    let mut frames = [[0.125; 2]; 5];
    mixer.render(&mut frames);
    assert_eq!(
        frames,
        [[1.125; 2], [-0.375; 2], [0.625; 2], [-0.125; 2], [0.625; 2]]
    );
    assert!(!mixer.complete(second));
    assert!(!mixer.complete(unavailable));
    assert!(mixer.stop_handle(first));
    let mut frames = [[0.; 2]; 3];
    mixer.render(&mut frames);
    assert_eq!(frames, [[0.; 2]; 3]);
}

#[test]
fn positional_voice_follows_the_inverse_distance_response_and_pans_by_the_right_axis() {
    let spatial = Spatial {
        min_distance: 2.,
        max_distance: 40.,
        rolloff: 1.,
        out_of_range: false,
    };
    assert_eq!(spatial.attenuation(1.), 1.);
    assert_eq!(spatial.attenuation(2.), 1.);
    assert_eq!(spatial.attenuation(8.), 0.25);
    assert_eq!(
        Spatial {
            rolloff: 0.,
            ..spatial
        }
        .attenuation(100.),
        1.
    );
    assert_eq!(
        Spatial {
            rolloff: 2.,
            ..spatial
        }
        .attenuation(4.),
        1. / 3.
    );

    let constant = ResidentMono::new(Arc::from([1., 1.]), 48_000, Some(0)).unwrap();
    let mut sounds = ObjectSounds::default();
    assert!(!sounds.set_listener([0.; 3], [0.; 3]));
    assert!(sounds.set_listener([0.; 3], [2., 0., 0.]));
    // Straight to the right at four metres: half level, all in the right channel.
    let right = sounds.reserve_positioned("right", [4., 0., 0.]);
    assert!(sounds.play_spatial(None, right, constant.clone(), 1., spatial, None));
    let mut frames = [[0.; 2]; 1];
    sounds.render(&mut frames);
    assert!(frames[0][0].abs() < 1e-6 && (frames[0][1] - 0.5).abs() < 1e-6);
    sounds.stop_handle(right);

    // Ahead, inside the near limit: full level split by equal power.
    let ahead = sounds.reserve(9, "object");
    assert!(sounds.play_spatial(
        Some(9),
        ahead,
        constant.clone(),
        1.,
        spatial,
        Some([0., 0., 1.])
    ));
    let mut frames = [[0.; 2]; 1];
    sounds.render(&mut frames);
    let half = 0.5f32.sqrt();
    assert!(frames[0].iter().all(|x| (x - half).abs() < 1e-6));
    // Moving the object moves its voice.
    sounds.place_owner(9, [-8., 0., 0.]);
    let mut frames = [[0.; 2]; 1];
    sounds.render(&mut frames);
    assert!((frames[0][0] - 0.25).abs() < 1e-6 && frames[0][1].abs() < 1e-6);
}

#[test]
fn a_voice_beyond_its_far_limit_completes_unless_it_may_start_out_of_range() {
    let spatial = Spatial {
        min_distance: 2.,
        max_distance: 40.,
        rolloff: 1.,
        out_of_range: false,
    };
    let clip = ResidentMono::new(Arc::from([1., 1.]), 48_000, Some(0)).unwrap();
    let mut sounds = ObjectSounds::default();
    // Without a listener nothing is culled.
    assert!(!sounds.culls(spatial, [100., 0., 0.]));
    sounds.set_listener([0.; 3], [1., 0., 0.]);
    assert!(sounds.culls(spatial, [41., 0., 0.]));
    assert!(!sounds.culls(spatial, [40., 0., 0.]));
    let far = sounds.reserve_positioned("far", [41., 0., 0.]);
    assert!(sounds.play_spatial(None, far, clip.clone(), 1., spatial, None));
    let mut frames = [[0.; 2]; 4];
    sounds.render(&mut frames);
    assert_eq!(frames, [[0.; 2]; 4]);
    let kept = Spatial {
        out_of_range: true,
        ..spatial
    };
    assert!(!sounds.culls(kept, [41., 0., 0.]));
    let audible = sounds.reserve_positioned("kept", [41., 0., 0.]);
    assert!(sounds.play_spatial(None, audible, clip, 1., kept, None));
    let mut frames = [[0.; 2]; 4];
    sounds.render(&mut frames);
    assert!(frames.iter().all(|f| f[1] > 0.));
}
