use oh_audio::{
    Clip, ObjectSounds, OutputMode, Pan2D1, PanParams, ResidentPcm, ResponseCurve, Spatial,
    GAIN_RAMP_FRAMES,
};
use std::sync::Arc;

#[test]
fn native_clock_preserves_subframe_phase_at_loops_and_after_headless_skips() {
    let source = ResidentPcm::new(Arc::from([0., 0.75, 0.]), 32_000, Some(1)).unwrap();
    let make = || {
        let mut sounds = ObjectSounds::default();
        let id = sounds.reserve(1, "motor");
        assert!(sounds.play_resident(1, id, source.clone(), 0.5));
        sounds
    };
    let mut rendered = make();
    let mut frames = [[0.; 2]; 7];
    rendered.render(&mut frames);
    assert_dry(&frames, &[0., 0.25, 0.25, 0., 0.25, 0.25, 0.]);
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
    assert!(ResidentPcm::new(Arc::from([1.]), 0, None).is_none());
    assert!(ResidentPcm::new(Arc::from([1.]), 32000, Some(1)).is_none());
    let source = ResidentPcm::new(Arc::from([0.25; 3]), 32_000, None).unwrap();
    let mut sounds = ObjectSounds::default();
    let id = sounds.reserve(1, "shot");
    assert!(sounds.play_resident(1, id, source, 1.));
    sounds.advance_frames(4);
    let mut frames = [[0.; 2]; 2];
    sounds.render(&mut frames);
    assert_dry(&frames, &[0.25, 0.]);
    assert!(!sounds.complete(id));
}

#[test]
fn motor_length_alternates_fractional_wrap_positions_without_drift() {
    let mut data = vec![0.; 57_567];
    data[0] = 0.75;
    let source = ResidentPcm::new(data.into(), 32_000, Some(0)).unwrap();
    let mut sounds = ObjectSounds::default();
    let id = sounds.reserve(1, "motor");
    assert!(sounds.play_resident(1, id, source, 1.));
    // One authored cycle occupies 86350.5 output frames. Both adjacent
    // output frames straddle the first sample across the wrap.
    sounds.advance_frames(86_350);
    let mut near_wrap = [[0.; 2]; 2];
    sounds.render(&mut near_wrap);
    assert_dry(&near_wrap, &[0.5, 0.5]);
    sounds.advance_frames(86_349);
    let mut after_two_cycles = [[0.; 2]; 1];
    sounds.render(&mut after_two_cycles);
    assert_dry(&after_two_cycles, &[0.75]);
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
    let mut frames = [[0.; 2]; 5];
    mixer.render(&mut frames);
    assert_dry(&frames, &[1., -0.5, 0.5, -0.25, 0.5]);
    assert!(!mixer.complete(second));
    assert!(!mixer.complete(unavailable));
    assert!(mixer.stop_handle(first));
    let mut frames = [[0.; 2]; 3];
    mixer.render(&mut frames);
    assert_eq!(frames, [[0.; 2]; 3]);
}

#[test]
fn positional_voice_follows_the_inverse_distance_response_and_pans_by_the_right_axis() {
    let spatial = Spatial::new(2., 40., 1., false);
    assert_eq!(spatial.attenuation(1.), 1.);
    assert_eq!(spatial.attenuation(2.), 1.);
    assert_eq!(spatial.attenuation(8.), 0.25);
    assert_eq!(Spatial::new(2., 40., 0., false).attenuation(100.), 1.);
    assert_eq!(Spatial::new(2., 40., 2., false).attenuation(4.), 1. / 3.);

    let constant = ResidentPcm::new(Arc::from([1., 1.]), 48_000, Some(0)).unwrap();
    let mut sounds = ObjectSounds::default();
    assert!(!sounds.set_listener([0.; 3], [0.; 3], [0., 0., 1.]));
    assert!(!sounds.set_listener([0.; 3], [1., 0., 0.], [0.; 3]));
    assert!(sounds.set_listener([0.; 3], [2., 0., 0.], [0., 0., 3.]));
    // Straight to the right at four metres: half level, all in the right channel.
    let right = sounds.reserve_positioned("right", [4., 0., 0.]);
    assert!(sounds.play_spatial(None, right, constant.clone(), 1., spatial.clone(), None));
    let mut frames = [[0.; 2]; 1];
    sounds.render(&mut frames);
    assert!(frames[0][0].abs() < 1e-6 && (frames[0][1] - 0.5).abs() < 1e-6);
    sounds.stop_handle(right);

    // Ahead, inside the near limit: full level, equal channels.
    let ahead = sounds.reserve(9, "object");
    assert!(sounds.play_spatial(
        Some(9),
        ahead,
        constant.clone(),
        1.,
        spatial.clone(),
        Some([0., 0., 1.])
    ));
    let mut frames = [[0.; 2]; 1];
    sounds.render(&mut frames);
    let half = 0.5f32.sqrt();
    assert!(frames[0].iter().all(|x| (x - half).abs() < 1e-6));
    // Moving the object moves its voice once the gain ramp settles.
    sounds.place_owner(9, [-8., 0., 0.]);
    let frames = [settled(&mut sounds)];
    assert!((frames[0][0] - 0.25).abs() < 1e-6 && frames[0][1].abs() < 1e-6);
    // 45 degrees ahead-right at the far side of the near limit: the
    // lateral share is linear before the unit-power scaling.
    sounds.place_owner(9, [2f32.sqrt(), 0., 2f32.sqrt()]);
    let frames = [settled(&mut sounds)];
    let pan = half;
    let (l, r) = ((1. - pan) / 2., (1. + pan) / 2.);
    let norm = l.hypot(r);
    assert!((frames[0][0] - l / norm).abs() < 1e-5 && (frames[0][1] - r / norm).abs() < 1e-5);
    // Inside the near limit the offset is taken over the limit, not the
    // distance: one metre to the right of a two-metre limit is a half pan.
    sounds.place_owner(9, [1., 0., 0.]);
    let frames = [settled(&mut sounds)];
    let norm = 0.25f32.hypot(0.75);
    assert!((frames[0][0] - 0.25 / norm).abs() < 1e-5 && (frames[0][1] - 0.75 / norm).abs() < 1e-5);
    // Height along the unused third axis does not move the pan.
    sounds.place_owner(9, [4., 30., 0.]);
    let frames = [settled(&mut sounds)];
    assert!(frames[0][0].abs() < 1e-6 && frames[0][1] > 0.);
}

#[test]
fn response_curve_is_constant_outside_and_linear_between_points() {
    assert!(ResponseCurve::new(&[0., 1.]).is_none());
    assert!(ResponseCurve::new(&[0., 1., 2.]).is_none());
    assert!(ResponseCurve::new(&[1., 0., 0., 1.]).is_none());
    assert!(ResponseCurve::new(&[0., f32::NAN, 1., 1.]).is_none());
    let curve = ResponseCurve::new(&[0., 1., 0.123, 0.538, 0.339, 0.231, 1., 0.]).unwrap();
    assert_eq!(curve.evaluate(-1.), 1.);
    assert_eq!(curve.evaluate(0.), 1.);
    assert!((curve.evaluate(0.231) - (0.538 + (0.231 - 0.538) * 0.5)).abs() < 1e-6);
    assert_eq!(curve.evaluate(1.), 0.);
    assert_eq!(curve.evaluate(5.), 0.);
    // A repeated x is a step: the later point holds from that x on.
    let step = ResponseCurve::new(&[0., 0., 1., 0., 1., 10., 2., 10.]).unwrap();
    assert_eq!(step.evaluate(0.5), 0.);
    assert_eq!(step.evaluate(1.), 10.);
}

#[test]
fn priority_weights_the_gain_by_the_curve_between_the_limits() {
    let mut spatial = Spatial::new(2., 42., 1., false);
    assert_eq!(spatial.priority(0.5, 1.), 0.5);
    assert_eq!(spatial.priority(0.5, 43.), 0.);
    // Without a curve the weight is the normalized distance itself.
    assert_eq!(spatial.priority(0.5, 12.), 0.125);
    spatial.priority = ResponseCurve::new(&[0., 1., 1., 0.]);
    assert_eq!(spatial.priority(0.5, 12.), 0.375);
    spatial.rolloff = 0.;
    assert_eq!(spatial.priority(0.5, 100.), 0.5);
}

#[test]
fn distance_filters_follow_their_curves_and_bypass_outside_the_band() {
    // A 1 kHz tone through a low-pass that closes with distance.
    let tone: Arc<[f32]> = (0..4800)
        .map(|i| (i as f32 * std::f32::consts::TAU * 1000. / 48_000.).sin())
        .collect();
    let clip = ResidentPcm::new(tone, 48_000, Some(0)).unwrap();
    let level = |spatial: Spatial, position: [f32; 3]| {
        let mut sounds = ObjectSounds::default();
        sounds.set_listener([0.; 3], [1., 0., 0.], [0., 0., 1.]);
        let handle = sounds.reserve_positioned("tone", position);
        assert!(sounds.play_spatial(None, handle, clip.clone(), 1., spatial, None));
        let mut frames = vec![[0.; 2]; 4800];
        sounds.render(&mut frames);
        frames[2400..].iter().map(|f| f[0].abs()).fold(0., f32::max)
    };
    let open = level(Spatial::new(100., 1000., 1., false), [0., 0., 1.]);
    assert!((open - 0.5f32.sqrt()).abs() < 1e-3);
    let mut lowpass = Spatial::new(100., 1000., 1., false);
    // 96 kHz at the listener is above Nyquist: the stage is bypassed.
    lowpass.lowpass = ResponseCurve::new(&[0., 96_000., 10., 100.]);
    assert!((level(lowpass.clone(), [0., 0., 0.]) - open).abs() < 1e-3);
    // At ten metres the 100 Hz cutoff takes 1 kHz down by about 40 dB
    // (unit Q, 12 dB per octave).
    let far = level(lowpass, [0., 0., 10.]);
    assert!(far < open * 0.02, "{far}");
    let mut highpass = Spatial::new(100., 1000., 1., false);
    highpass.highpass = ResponseCurve::new(&[0., 0., 10., 10_000.]);
    assert!((level(highpass.clone(), [0., 0., 0.]) - open).abs() < 1e-3);
    assert!(level(highpass, [0., 0., 10.]) < open * 0.02);
}

#[test]
fn a_voice_beyond_its_far_limit_completes_unless_it_may_start_out_of_range() {
    let spatial = Spatial::new(2., 40., 1., false);
    let clip = ResidentPcm::new(Arc::from([1., 1.]), 48_000, Some(0)).unwrap();
    let mut sounds = ObjectSounds::default();
    // Without a listener nothing is culled.
    assert!(!sounds.culls(&spatial, [100., 0., 0.]));
    sounds.set_listener([0.; 3], [1., 0., 0.], [0., 0., 1.]);
    assert!(sounds.culls(&spatial, [41., 0., 0.]));
    assert!(!sounds.culls(&spatial, [40., 0., 0.]));
    let far = sounds.reserve_positioned("far", [41., 0., 0.]);
    assert!(sounds.play_spatial(None, far, clip.clone(), 1., spatial.clone(), None));
    let mut frames = [[0.; 2]; 4];
    sounds.render(&mut frames);
    assert_eq!(frames, [[0.; 2]; 4]);
    let kept = Spatial {
        out_of_range: true,
        ..spatial
    };
    assert!(!sounds.culls(&kept, [41., 0., 0.]));
    let audible = sounds.reserve_positioned("kept", [41., 0., 0.]);
    assert!(sounds.play_spatial(None, audible, clip, 1., kept, None));
    let mut frames = [[0.; 2]; 4];
    sounds.render(&mut frames);
    assert!(frames.iter().all(|f| f[1] > 0.));
}

/// The last frame after the mixer's gain ramp has run its course.
fn settled(sounds: &mut ObjectSounds) -> [f32; 2] {
    let mut frames = vec![[0.; 2]; GAIN_RAMP_FRAMES as usize + 1];
    sounds.render(&mut frames);
    frames[GAIN_RAMP_FRAMES as usize]
}

#[test]
fn moved_voice_ramps_its_gains_over_64_frames() {
    let constant = ResidentPcm::new(Arc::from([1., 1.]), 48_000, Some(0)).unwrap();
    let spatial = Spatial::new(2., 40., 1., false);
    let mut sounds = ObjectSounds::default();
    assert!(sounds.set_listener([0.; 3], [1., 0., 0.], [0., 0., 1.]));
    let id = sounds.reserve(1, "object");
    assert!(sounds.play_spatial(Some(1), id, constant, 1., spatial, Some([-4., 0., 0.])));
    // The first gains apply at once: hard left at half level.
    let mut frames = [[0.; 2]; 1];
    sounds.render(&mut frames);
    assert!((frames[0][0] - 0.5).abs() < 1e-6 && frames[0][1].abs() < 1e-6);
    sounds.place_owner(1, [4., 0., 0.]);
    let mut frames = vec![[0.; 2]; 66];
    sounds.render(&mut frames);
    for (k, frame) in frames.iter().enumerate() {
        let t = (k.min(64)) as f32 / 64.;
        assert!((frame[0] - 0.5 * (1. - t)).abs() < 1e-6, "{k}: {frame:?}");
        assert!((frame[1] - 0.5 * t).abs() < 1e-6, "{k}: {frame:?}");
    }
}

#[test]
fn surround_layout_centres_a_voice_ahead_and_folds_down_for_stereo() {
    let constant = ResidentPcm::new(Arc::from([1., 1.]), 48_000, Some(0)).unwrap();
    let spatial = Spatial::new(2., 40., 1., false);
    let mut sounds = ObjectSounds::default();
    sounds.set_output_mode(OutputMode::Surround);
    assert!(sounds.set_listener([0.; 3], [1., 0., 0.], [0., 0., 1.]));
    let id = sounds.reserve(1, "object");
    // Ahead on the near limit: the whole front pair moves to the centre.
    assert!(sounds.play_spatial(Some(1), id, constant, 1., spatial, Some([0., 0., 2.])));
    let mut frame = [0.; 6];
    sounds.render_interleaved(&mut frame);
    let expected = [0., 1., 0., 0., 0., 0.];
    for (got, want) in frame.iter().zip(expected) {
        assert!((got - want).abs() < 1e-6, "{frame:?}");
    }
    // Folded to stereo the centre is shared at −3 dB.
    let mut stereo = [[0.; 2]; 1];
    sounds.render(&mut stereo);
    assert_dry(&stereo, &[1.]);
    let half = 0.5f32.sqrt();
    // Straight behind lands between the rear pair; quad drops the centre.
    sounds.place_owner(1, [0., 0., -4.]);
    sounds.set_output_mode(OutputMode::Quad);
    let mut frame = [0.; 4];
    sounds.render_interleaved(&mut frame);
    let rear = 0.5 * half;
    let expected = [0., 0., rear, rear];
    for (got, want) in frame.iter().zip(expected) {
        assert!((got - want).abs() < 1e-6, "{frame:?}");
    }
}

/// Voices without the panner reach a stereo mix at the mixer's −3 dB
/// mono share on both channels.
fn assert_dry(frames: &[[f32; 2]], mono: &[f32]) {
    assert_eq!(frames.len(), mono.len());
    for (frame, m) in frames.iter().zip(mono) {
        for channel in frame {
            assert!((channel - m * 0.707).abs() < 1e-6, "{frames:?} vs {mono:?}");
        }
    }
}

#[test]
fn dry_voices_follow_the_mixer_channel_conversion() {
    let constant = ResidentPcm::new(Arc::from([1., 1.]), 48_000, Some(0)).unwrap();
    for (mode, expected) in [
        (OutputMode::Mono, &[1.][..]),
        (OutputMode::Stereo, &[0.707, 0.707]),
        (OutputMode::Quad, &[0.707, 0.707, 0., 0.]),
        (OutputMode::Surround, &[0., 1., 0., 0., 0., 0.]),
    ] {
        let mut sounds = ObjectSounds::default();
        sounds.set_output_mode(mode);
        let id = sounds.reserve(1, "dry");
        assert!(sounds.play_resident(1, id, constant.clone(), 1.));
        let mut frame = vec![0.; mode.channels()];
        sounds.render_interleaved(&mut frame);
        assert_eq!(frame, expected, "{mode:?}");
    }
}

#[test]
fn stereo_voices_feed_both_channels_to_the_panner_or_the_conversion() {
    // Left channel 1, right channel 0.5, constant.
    let stereo =
        ResidentPcm::interleaved(Arc::from([1., 0.5, 1., 0.5]), 2, 48_000, Some(0)).unwrap();
    assert_eq!(stereo.channels(), 2);
    let spatial = Spatial::new(2., 40., 1., false);
    for mode in [OutputMode::Stereo, OutputMode::Quad, OutputMode::Surround] {
        let mut sounds = ObjectSounds::default();
        sounds.set_output_mode(mode);
        assert!(sounds.set_listener([0.; 3], [1., 0., 0.], [0., 0., 1.]));
        let id = sounds.reserve(1, "object");
        // Ahead on the near limit: angle 0, full distance and size, level 1.
        assert!(sounds.play_spatial(
            Some(1),
            id,
            stereo.clone(),
            1.,
            spatial.clone(),
            Some([0., 0., 2.])
        ));
        let mut frame = vec![0.; mode.channels()];
        sounds.render_interleaved(&mut frame);
        let gains = Pan2D1::new(2, mode).unwrap().gains(&PanParams::default());
        for (j, got) in frame.iter().enumerate() {
            let want = gains[0][j] + 0.5 * gains[1][j];
            assert!((got - want).abs() < 1e-6, "{mode:?} {frame:?}");
        }
        assert!(
            frame[0] > frame[1] || mode == OutputMode::Surround,
            "{mode:?} {frame:?}"
        );

        // Without a position each channel keeps its side.
        let dry = sounds.reserve(2, "dry");
        sounds.stop_all(1);
        assert!(sounds.play_resident(2, dry, stereo.clone(), 1.));
        let mut frame = vec![0.; mode.channels()];
        sounds.render_interleaved(&mut frame);
        let expected: &[f32] = match mode {
            OutputMode::Surround => &[1., 0., 0.5, 0., 0., 0.],
            OutputMode::Quad => &[1., 0.5, 0., 0.],
            _ => &[1., 0.5],
        };
        assert_eq!(frame, expected, "{mode:?}");
    }
    // Interleaved data must hold whole frames.
    assert!(ResidentPcm::interleaved(Arc::from([1., 0.5, 1.]), 2, 48_000, None).is_none());
    assert!(ResidentPcm::interleaved(Arc::from([0.; 7]), 7, 48_000, None).is_none());
}
