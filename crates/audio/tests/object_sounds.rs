use oh_audio::property;
use oh_audio::{
    Clip, EarlyFade, Envelope, GainPrimitive, ObjectSounds, OutputMode, Pan2D1, PanParams,
    Polyphony, ResidentPcm, ResponseCurve, Spatial, GAIN_RAMP_FRAMES, MIX_FADE,
};
use std::sync::Arc;

#[test]
fn global_mute_leaves_other_mixes_untouched_and_does_not_pause_voices() {
    let source = ResidentPcm::new(Arc::from([0.125, 0.25, 0.5, 0.75]), 48_000, Some(0)).unwrap();
    let mut sounds = ObjectSounds::default();
    let id = sounds.reserve(1, "loop");
    assert!(sounds.play_resident(1, id, source, 1.));
    sounds.set_output_muted(true);
    let mut stereo = [[0.2; 2]; 1];
    sounds.render(&mut stereo);
    assert_eq!(stereo, [[0.2; 2]; 1]);
    let mut interleaved = [0.3; 2];
    sounds.render_interleaved(&mut interleaved);
    assert_eq!(interleaved, [0.3; 2]);
    sounds.set_output_muted(false);
    let mut output = [[0.; 2]; 2];
    sounds.render(&mut output);
    assert_dry(&output, &[0.5, 0.75]);
}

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

fn constant_loop() -> ResidentPcm {
    ResidentPcm::new(Arc::from([0.25, 0.25]), 48_000, Some(0)).unwrap()
}

#[test]
fn a_blocking_event_refuses_voices_past_its_limit_across_owners() {
    let mut sounds = ObjectSounds::default();
    let block = Polyphony::default();
    assert_eq!(
        (block.limit, block.steal, block.virtual_voice),
        (2, false, false)
    );
    let mut ids = Vec::new();
    for owner in 1..=3 {
        let id = sounds.reserve(owner, "Clock_Tick");
        assert!(sounds.limit_voices(Some(owner), id, block));
        assert!(sounds.play_resident(owner, id, constant_loop(), 1.));
        ids.push((owner, id));
    }
    let third = sounds.reserve(4, "clock_tick");
    assert!(sounds.limit_voices(Some(4), third, block));
    assert!(sounds.play_resident(4, third, constant_loop(), 1.));
    // The two first voices sound; the later ones complete with their IDs.
    sounds.process_completions();
    assert!(!sounds.complete(ids[2].1));
    assert!(!sounds.complete(third));
    // Two centred voices at a quarter each.
    let frame = settled(&mut sounds);
    assert!((frame[0] - 2. * 0.25 * 0.707).abs() < 1e-6, "{frame:?}");
    // Another event and a voice without a declared limit are not counted.
    let other = sounds.reserve(5, "door_open");
    assert!(sounds.limit_voices(Some(5), other, block));
    assert!(sounds.play_resident(5, other, constant_loop(), 1.));
    let free = sounds.reserve(6, "clock_tick");
    assert!(sounds.play_resident(6, free, constant_loop(), 1.));
    sounds.process_completions();
    assert!(sounds.stop_handle(other) && sounds.stop_handle(free));
    // Stopping one counted voice frees a place.
    assert!(sounds.stop(ids[0].0, ids[0].1));
    sounds.process_completions();
    let again = sounds.reserve(7, "clock_tick");
    assert!(sounds.limit_voices(Some(7), again, block));
    assert!(sounds.play_resident(7, again, constant_loop(), 1.));
    sounds.process_completions();
    assert!(sounds.stop_handle(again));
}

#[test]
fn a_stealing_event_stops_its_oldest_voice_of_no_higher_priority() {
    let steal = Polyphony {
        limit: 2,
        steal: true,
        virtual_voice: false,
        ..Polyphony::default()
    };
    let mut sounds = ObjectSounds::default();
    let first = sounds.reserve(1, "hit");
    assert!(sounds.limit_voices(Some(1), first, steal));
    assert!(sounds.play_resident(1, first, constant_loop(), 1.));
    sounds.advance_frames(10);
    let second = sounds.reserve(2, "hit");
    assert!(sounds.limit_voices(Some(2), second, steal));
    assert!(sounds.play_resident(2, second, constant_loop(), 1.));
    sounds.advance_frames(10);
    let third = sounds.reserve(3, "hit");
    assert!(sounds.limit_voices(Some(3), third, steal));
    assert!(sounds.play_resident(3, third, constant_loop(), 1.));
    // The oldest voice is stopped and completes; the new one sounds.
    sounds.process_completions();
    assert!(!sounds.complete(first));
    assert!(sounds.stop_handle(second) && sounds.stop_handle(third));
    sounds.process_completions();

    // A quieter start cannot replace louder voices, and is refused.
    let loud: Vec<_> = (10..12)
        .map(|owner| {
            let id = sounds.reserve(owner, "hit");
            assert!(sounds.limit_voices(Some(owner), id, steal));
            assert!(sounds.play_resident(owner, id, constant_loop(), 1.));
            id
        })
        .collect();
    let quiet = sounds.reserve(12, "hit");
    assert!(sounds.limit_voices(Some(12), quiet, steal));
    assert!(sounds.play_resident(12, quiet, constant_loop(), 0.5));
    sounds.process_completions();
    assert!(!sounds.complete(quiet));
    for id in loud {
        assert!(sounds.stop_handle(id));
    }
}

#[test]
fn a_younger_voice_of_lower_priority_replaces_an_older_pick() {
    let steal = Polyphony {
        limit: 2,
        steal: true,
        virtual_voice: false,
        ..Polyphony::default()
    };
    let mut sounds = ObjectSounds::default();
    let older_loud = sounds.reserve(1, "hit");
    assert!(sounds.limit_voices(Some(1), older_loud, steal));
    assert!(sounds.play_resident(1, older_loud, constant_loop(), 1.));
    sounds.advance_frames(5);
    let id = sounds.reserve(2, "hit");
    assert!(sounds.limit_voices(Some(2), id, steal));
    assert!(sounds.play_resident(2, id, constant_loop(), 0.25));
    let younger_quiet = id;
    let id = sounds.reserve(3, "hit");
    assert!(sounds.limit_voices(Some(3), id, steal));
    assert!(sounds.play_resident(3, id, constant_loop(), 1.));
    sounds.process_completions();
    // The older voice is picked first; the younger one replaces the pick
    // only through its lower priority.
    assert!(!sounds.complete(younger_quiet));
    assert!(sounds.stop_handle(older_loud) && sounds.stop_handle(id));
}

#[test]
fn virtual_voices_pass_every_limit_and_are_never_replaced() {
    let virtual_voice = Polyphony {
        limit: 1,
        steal: true,
        virtual_voice: true,
        ..Polyphony::default()
    };
    let mut sounds = ObjectSounds::default();
    let ids: Vec<_> = (1..=3)
        .map(|owner| {
            let id = sounds.reserve(owner, "ambience");
            assert!(sounds.limit_voices(Some(owner), id, virtual_voice));
            assert!(sounds.play_resident(owner, id, constant_loop(), 1.));
            id
        })
        .collect();
    sounds.process_completions();
    let real = Polyphony {
        virtual_voice: false,
        ..virtual_voice
    };
    let id = sounds.reserve(4, "ambience");
    assert!(sounds.limit_voices(Some(4), id, real));
    assert!(sounds.play_resident(4, id, constant_loop(), 1.));
    sounds.process_completions();
    // Three virtual voices fill the limit and none of them can be stolen.
    assert!(!sounds.complete(id));
    for id in ids {
        assert!(sounds.stop_handle(id));
    }
}

#[test]
fn a_positional_voice_allowed_out_of_range_starts_past_the_limit() {
    let block = Polyphony {
        limit: 1,
        ..Polyphony::default()
    };
    let mut sounds = ObjectSounds::default();
    sounds.set_listener([0.; 3], [1., 0., 0.], [0., 0., 1.]);
    let mut play = |spatial: Spatial| {
        let id = sounds.reserve_positioned("rain", [1., 0., 0.]);
        assert!(sounds.limit_voices(None, id, block));
        assert!(sounds.play_spatial(None, id, constant_loop(), 1., spatial, None));
        id
    };
    let first = play(Spatial::new(2., 40., 1., false));
    let blocked = play(Spatial::new(2., 40., 1., false));
    let kept = play(Spatial::new(2., 40., 1., true));
    sounds.process_completions();
    assert!(!sounds.complete(blocked));
    assert!(sounds.stop_handle(first) && sounds.stop_handle(kept));
}

#[test]
fn a_full_voice_type_refuses_or_steals_across_events() {
    let footstep = |steal| Polyphony {
        limit: 8,
        steal,
        sound_type: 2,
        type_limit: 2,
        ..Polyphony::default()
    };
    let mut sounds = ObjectSounds::default();
    let play = |sounds: &mut ObjectSounds, owner: u64, event: &str, polyphony| {
        let id = sounds.reserve(owner, event);
        assert!(sounds.limit_voices(Some(owner), id, polyphony));
        assert!(sounds.play_resident(owner, id, constant_loop(), 1.));
        sounds.advance_frames(1);
        id
    };
    let walk = play(&mut sounds, 1, "step_walk", footstep(false));
    let run = play(&mut sounds, 2, "step_run", footstep(false));
    // Another type is counted on its own.
    let music = play(
        &mut sounds,
        3,
        "music_radio",
        Polyphony {
            sound_type: 3,
            type_limit: 1,
            ..footstep(false)
        },
    );
    // The type is full: a blocking event is refused even with room left
    // in its own event.
    let refused = play(&mut sounds, 4, "step_jump", footstep(false));
    assert!(!sounds.complete(refused));
    // A stealing event takes the oldest voice of the type from another event.
    let stealer = play(&mut sounds, 5, "step_land", footstep(true));
    assert!(!sounds.complete(walk));
    for id in [run, music, stealer] {
        assert!(sounds.stop_handle(id));
    }
}

#[test]
fn global_voices_need_no_owner_or_position_and_report_when_they_end() {
    let mut mixer = ObjectSounds::default();
    let handle = mixer.reserve_global("ambient");
    assert!(handle != 0 && mixer.is_active(handle));
    // A handle reserved for an owner is not a global voice.
    let owned = mixer.reserve(5, "owned");
    let clip = ResidentPcm::new(Arc::from([0.5f32; 480]), 48_000, None).unwrap();
    assert!(!mixer.play_global(owned, clip.clone(), 1.));
    assert!(mixer.play_global(handle, clip, 1.));
    let mut frames = vec![[0f32; 2]; 600];
    mixer.render(&mut frames);
    assert!(frames[0][0] != 0. && frames[0][1] != 0.);
    assert!(frames[500..].iter().all(|f| *f == [0., 0.]));
    mixer.advance_frames(1);
    assert!(!mixer.is_active(handle));
    assert!(mixer.is_active(owned));
}

fn virtual_event() -> Polyphony {
    Polyphony {
        virtual_voice: true,
        ..Polyphony::default()
    }
}

fn start_virtual(sounds: &mut ObjectSounds, owner: u64, clip: ResidentPcm) -> u32 {
    let id = sounds.reserve(owner, "fire_lp");
    assert!(sounds.limit_voices(Some(owner), id, virtual_event()));
    assert!(sounds.play_resident(owner, id, clip, 1.));
    id
}

#[test]
fn later_instances_of_a_virtual_event_join_the_first_voice() {
    let mut sounds = ObjectSounds::default();
    let first = start_virtual(&mut sounds, 1, constant_loop());
    let second = start_virtual(&mut sounds, 2, constant_loop());
    let third = start_virtual(&mut sounds, 3, constant_loop());
    assert!(sounds.is_active(second) && sounds.is_active(third));
    // One voice sounds for the three instances.
    let mut frames = [[0.; 2]; 2];
    sounds.render(&mut frames);
    assert_dry(&frames, &[0.25, 0.25]);
    // A stopped first instance hands the voice to the latest one, which
    // keeps the other instance; only the stopped one completes.
    assert!(sounds.stop_handle(first));
    sounds.process_completions();
    assert!(!sounds.is_active(first));
    assert!(sounds.is_active(second) && sounds.is_active(third));
    let mut frames = [[0.; 2]; 2];
    sounds.render(&mut frames);
    assert_dry(&frames, &[0.25, 0.25]);
    // A stopped joined instance ends alone.
    assert!(sounds.stop_handle(second));
    sounds.process_completions();
    assert!(!sounds.is_active(second) && sounds.is_active(third));
}

#[test]
fn a_group_voice_that_ends_ends_its_joined_instances() {
    let shot = ResidentPcm::new(Arc::from([0.25; 4]), 48_000, None).unwrap();
    let mut sounds = ObjectSounds::default();
    let first = start_virtual(&mut sounds, 1, shot.clone());
    let joined = start_virtual(&mut sounds, 2, shot);
    // Another event and a non-virtual instance stay apart.
    let other = sounds.reserve(3, "fire_lp");
    assert!(sounds.play_resident(3, other, constant_loop(), 1.));
    sounds.advance_frames(10);
    sounds.process_completions();
    assert!(!sounds.is_active(first) && !sounds.is_active(joined));
    assert!(sounds.is_active(other));
}

#[test]
fn removing_the_owner_of_a_group_voice_keeps_the_group_sounding() {
    let mut sounds = ObjectSounds::default();
    start_virtual(&mut sounds, 1, constant_loop());
    let joined = start_virtual(&mut sounds, 2, constant_loop());
    sounds.remove_owner(1);
    sounds.process_completions();
    assert!(sounds.is_active(joined));
    let mut frames = [[0.; 2]; 1];
    sounds.render(&mut frames);
    assert_dry(&frames, &[0.25]);
}

#[test]
fn a_voice_out_of_range_waits_five_seconds_for_the_listener() {
    let spatial = Spatial::new(2., 40., 1., false);
    let mut sounds = ObjectSounds::default();
    sounds.set_listener([0.; 3], [1., 0., 0.], [0., 0., 1.]);
    let late = sounds.reserve_positioned("bird", [50., 0., 0.]);
    assert!(sounds.play_spatial(None, late, constant_loop(), 1., spatial.clone(), None));
    let near = sounds.reserve_positioned("bird", [50., 0., 0.]);
    assert!(sounds.play_spatial(None, near, constant_loop(), 1., spatial, None));
    sounds.advance_frames(4 * 48_000);
    assert!(sounds.is_active(late) && sounds.is_active(near));
    // The listener comes close: the waiting voices start.
    sounds.set_listener([45., 0., 0.], [1., 0., 0.], [0., 0., 1.]);
    let mut frames = [[0.; 2]; 2];
    sounds.render(&mut frames);
    assert!(frames.iter().all(|f| f[0] + f[1] > 0.));
    // Without the listener coming close the wait ends after five seconds.
    sounds.set_listener([0.; 3], [1., 0., 0.], [0., 0., 1.]);
    let lost = sounds.reserve_positioned("bird", [500., 0., 0.]);
    assert!(sounds.play_spatial(
        None,
        lost,
        constant_loop(),
        1.,
        Spatial::new(2., 40., 1., false),
        None
    ));
    sounds.advance_frames(5 * 48_000);
    sounds.process_completions();
    assert!(!sounds.is_active(lost));
}

#[test]
fn a_record_keeps_the_requested_name_apart_from_the_event_it_plays() {
    let mut sounds = ObjectSounds::default();
    let id = sounds.reserve_event(1, "vo_song", true);
    sounds.set_event(1, id, "vo_song_f");
    assert!(sounds.set_playlist(Some(1), id));
    let clip = ResidentPcm::new(vec![0.; 16].into(), 48_000, None).unwrap();
    assert!(sounds.play_resident(1, id, clip, 1.));
    sounds.advance_frames(100);
    // The next sample comes from the event that plays.
    assert_eq!(sounds.take_restarts(), [(id, "vo_song_f".to_owned())]);
    assert!(sounds.end_restart(id));
    sounds.process_completions();
    sounds.deactivate(1);
    sounds.reactivate(1);
    // The object's return starts the name the script asked for.
    assert_eq!(sounds.pending(1).collect::<Vec<_>>(), [(id, "vo_song")]);
}

#[test]
fn a_playlist_continues_on_the_same_id_until_stopped() {
    let shot = ResidentPcm::new(Arc::from([0.25; 4]), 48_000, None).unwrap();
    let mut sounds = ObjectSounds::default();
    let id = sounds.reserve(1, "stereo_jazz");
    assert!(sounds.set_playlist(Some(1), id));
    assert!(sounds.play_resident(1, id, shot.clone(), 1.));
    sounds.advance_frames(10);
    assert!(sounds.is_active(id));
    assert_eq!(sounds.take_restarts(), [(id, "stereo_jazz".to_owned())]);
    assert!(sounds.take_restarts().is_empty());
    assert!(sounds.restart(id, shot.clone(), 1.));
    let mut frames = [[0.; 2]; 1];
    sounds.render(&mut frames);
    assert_dry(&frames, &[0.25]);
    sounds.advance_frames(10);
    assert_eq!(sounds.take_restarts().len(), 1);
    assert!(sounds.end_restart(id));
    sounds.process_completions();
    assert!(!sounds.is_active(id));
}

#[test]
fn an_inaudible_voice_is_held_when_it_may_sound_out_of_range_and_cut_otherwise() {
    let mut sounds = ObjectSounds::default();
    sounds.set_listener([0.; 3], [1., 0., 0.], [0., 0., 1.]);
    let silent = |out_of_range| Spatial::new(2., 40., 1., out_of_range);
    let cut = sounds.reserve_positioned("quiet", [1., 0., 0.]);
    assert!(sounds.play_spatial(None, cut, constant_loop(), 0., silent(false), None));
    let held = sounds.reserve_positioned("quiet", [1., 0., 0.]);
    assert!(sounds.play_spatial(None, held, constant_loop(), 0., silent(true), None));
    let mut frames = [[0.; 2]; 2];
    sounds.render(&mut frames);
    sounds.process_completions();
    assert!(!sounds.is_active(cut));
    assert!(sounds.is_active(held));
}

#[test]
fn a_cut_inaudible_voice_with_a_fade_out_completes_when_the_fade_ends() {
    let mut sounds = ObjectSounds::default();
    sounds.set_listener([0.; 3], [1., 0., 0.], [0., 0., 1.]);
    let id = sounds.reserve_positioned("quiet_fade", [1., 0., 0.]);
    let envelope = Envelope {
        attack: 0,
        release: Some(200),
    };
    assert!(sounds.set_envelope(None, id, envelope));
    let spatial = Spatial::new(2., 40., 1., false);
    assert!(sounds.play_spatial(None, id, constant_loop(), 0., spatial, None));
    let mut frames = [[0.; 2]; 2];
    sounds.render(&mut frames);
    sounds.process_completions();
    // Fading unheard: the ID stays busy until the fade-out ends.
    assert!(sounds.is_active(id));
    let mut frames = vec![[0.; 2]; 300];
    sounds.render(&mut frames);
    sounds.process_completions();
    assert!(!sounds.is_active(id));
}

#[test]
fn gain_primitives_multiply_the_voice_gain_by_their_curves_each_update() {
    let mut sounds = ObjectSounds::default();
    let handle = sounds.reserve_global("zoomed");
    let curve = |points: &[f32]| Some(ResponseCurve::new(points).unwrap());
    assert!(sounds.set_primitives(
        None,
        handle,
        vec![
            GainPrimitive {
                input: "zoomlevel".into(),
                curve: curve(&[0., 0., 1., 1.]),
            },
            GainPrimitive {
                input: "outside".into(),
                curve: curve(&[0., 1., 1., 0.5]),
            },
        ],
    ));
    assert!(sounds.play_global(handle, constant_loop(), 1.));
    // Inputs never set read zero: the zoom curve silences the voice.
    assert_eq!(settled(&mut sounds), [0., 0.]);
    sounds.set_input("ZoomLevel", 0.5);
    let half = settled(&mut sounds);
    sounds.set_input("outside", 1.);
    let quarter = settled(&mut sounds);
    assert!(half[0] > 0.);
    assert!((quarter[0] - half[0] * 0.5).abs() < 1e-6);
    // Primitives are declared on a reserved sound only.
    assert!(!sounds.set_primitives(None, handle, Vec::new()));
}

#[test]
fn a_crossfading_playlist_starts_its_next_sample_one_release_before_the_end() {
    let shot = ResidentPcm::new(Arc::from([0.5; 400]), 48_000, None).unwrap();
    let mut sounds = ObjectSounds::default();
    let id = sounds.reserve(1, "music_fade");
    assert!(sounds.set_playlist(Some(1), id));
    let fade = EarlyFade {
        attack: 100,
        release: 100,
    };
    assert!(sounds.set_early_fade(Some(1), id, fade));
    assert!(sounds.play_resident(1, id, shot.clone(), 1.));
    // Not yet due: 400 frames remain.
    let mut frames = vec![[0f32; 2]; 300];
    sounds.render(&mut frames);
    assert!(sounds.take_restarts().is_empty());
    // The next update finds 100 frames left: the ID moves on at once.
    let mut frames = vec![[0f32; 2]; 1];
    sounds.render(&mut frames);
    assert_eq!(sounds.take_restarts(), [(id, "music_fade".to_owned())]);
    assert!(sounds.restart(id, shot.clone(), 1.));
    let mut frames = vec![[0f32; 2]; 100];
    sounds.render(&mut frames);
    // The old sample fades out while the new one fades in: the sum of two
    // linear ramps stays at the full level.
    let level = |frame: [f32; 2]| frame[0] + frame[1];
    let full = level(frames[50]);
    assert!(full > 0.);
    assert!(frames[1..99]
        .iter()
        .all(|f| (level(*f) - full).abs() < 0.02 * full));
    sounds.process_completions();
    assert!(sounds.is_active(id));
}

#[test]
fn an_early_fade_without_a_playlist_releases_before_the_end_and_completes() {
    let shot = ResidentPcm::new(Arc::from([0.5; 400]), 48_000, None).unwrap();
    let mut sounds = ObjectSounds::default();
    let id = sounds.reserve(1, "fade_out");
    assert!(sounds.set_early_fade(
        Some(1),
        id,
        EarlyFade {
            attack: 0,
            release: 200,
        }
    ));
    assert!(sounds.play_resident(1, id, shot, 1.));
    let mut frames = vec![[0f32; 2]; 250];
    sounds.render(&mut frames);
    let mut frames = vec![[0f32; 2]; 160];
    sounds.render(&mut frames);
    // The release ran from the second render: the level falls.
    assert!(frames[100][0] < frames[0][0] && frames[0][0] < 0.5);
    assert!(frames[159][0] == 0.);
    sounds.process_completions();
    assert!(!sounds.is_active(id));
}

#[test]
fn voices_fade_in_and_a_script_stop_fades_out_before_completing() {
    let mut sounds = ObjectSounds::default();
    let id = sounds.reserve(1, "faded");
    let envelope = Envelope {
        attack: 100,
        release: Some(200),
    };
    assert!(sounds.set_envelope(Some(1), id, envelope));
    assert!(sounds.play_resident(1, id, constant_loop(), 1.));
    let mut frames = vec![[0f32; 2]; 150];
    sounds.render(&mut frames);
    // Linear fade-in over 100 frames, then the full level.
    assert_eq!(frames[0][0], 0.);
    assert!(frames[50][0] > 0. && frames[50][0] < frames[120][0]);
    let full = frames[120][0];
    assert!(sounds.stop(1, id));
    // Still fading: the ID stays busy and a second stop does nothing.
    sounds.process_completions();
    assert!(sounds.is_active(id));
    let mut frames = vec![[0f32; 2]; 100];
    sounds.render(&mut frames);
    assert!(frames[99][0] < full && frames[99][0] > 0.);
    let mut frames = vec![[0f32; 2]; 101];
    sounds.render(&mut frames);
    assert_eq!(frames[100][0], 0.);
    sounds.process_completions();
    assert!(!sounds.is_active(id));
}

#[test]
fn a_voice_without_a_fade_out_or_on_pause_stops_at_once() {
    let mut sounds = ObjectSounds::default();
    let id = sounds.reserve(1, "plain");
    assert!(sounds.set_envelope(
        Some(1),
        id,
        Envelope {
            attack: 0,
            release: None,
        }
    ));
    assert!(sounds.play_resident(1, id, constant_loop(), 1.));
    assert!(sounds.stop(1, id));
    sounds.process_completions();
    assert!(!sounds.is_active(id));
}

#[test]
fn a_stolen_voice_stops_at_once_despite_its_fade_out() {
    let mut sounds = ObjectSounds::default();
    let limit = Polyphony {
        limit: 1,
        steal: true,
        ..Polyphony::default()
    };
    let first = sounds.reserve(1, "stolen");
    assert!(sounds.limit_voices(Some(1), first, limit));
    assert!(sounds.set_envelope(
        Some(1),
        first,
        Envelope {
            attack: 0,
            release: Some(48_000),
        }
    ));
    assert!(sounds.play_resident(1, first, constant_loop(), 1.));
    sounds.advance_frames(10);
    let second = sounds.reserve(2, "stolen");
    assert!(sounds.limit_voices(Some(2), second, limit));
    assert!(sounds.play_resident(2, second, constant_loop(), 1.));
    sounds.process_completions();
    assert!(!sounds.is_active(first));
    assert!(sounds.is_active(second));
}

#[test]
fn a_fading_group_voice_passes_on_at_full_level_when_its_fade_ends() {
    let mut sounds = ObjectSounds::default();
    let envelope = Envelope {
        attack: 0,
        release: Some(100),
    };
    let start = |sounds: &mut ObjectSounds, owner: u64| {
        let id = sounds.reserve(owner, "fire_lp");
        assert!(sounds.limit_voices(Some(owner), id, virtual_event()));
        assert!(sounds.set_envelope(Some(owner), id, envelope));
        assert!(sounds.play_resident(owner, id, constant_loop(), 1.));
        id
    };
    let first = start(&mut sounds, 1);
    let second = start(&mut sounds, 2);
    assert!(sounds.stop_handle(first));
    let mut frames = vec![[0f32; 2]; 50];
    sounds.render(&mut frames);
    assert!(frames[49][0] < frames[0][0]);
    sounds.process_completions();
    assert!(sounds.is_active(first));
    let mut frames = vec![[0f32; 2]; 60];
    sounds.render(&mut frames);
    sounds.process_completions();
    assert!(!sounds.is_active(first) && sounds.is_active(second));
    // The voice the second instance took over sounds at full level.
    let mut frames = [[0.; 2]; 2];
    sounds.render(&mut frames);
    assert_dry(&frames, &[0.25, 0.25]);
}

#[test]
fn completed_sounds_are_reported_once_with_their_owner() {
    let shot = ResidentPcm::new(Arc::from([0.5; 64]), 48_000, None).unwrap();
    let mut sounds = ObjectSounds::default();
    let global = sounds.reserve_global("ui_click");
    assert!(sounds.play_global(global, shot, 1.));
    let owned = sounds.reserve(7, "loop");
    assert!(sounds.play_resident(7, owned, constant_loop(), 1.));
    let mut frames = vec![[0f32; 2]; 128];
    sounds.render(&mut frames);
    // The one-shot ended on its own; the loop still plays.
    assert_eq!(sounds.take_finished(), vec![(global, None)]);
    assert!(sounds.stop(7, owned));
    sounds.process_completions();
    assert_eq!(sounds.take_finished(), vec![(owned, Some(7))]);
    assert!(sounds.take_finished().is_empty());
}

const SFX: u32 = 0x1770_5D3E;

fn grouped(sounds: &mut ObjectSounds, name: &str) -> u32 {
    let id = sounds.reserve_global(name);
    assert!(sounds.set_groups(None, id, vec![SFX]));
    assert!(sounds.play_global(id, constant_loop(), 1.));
    id
}

#[test]
fn group_and_script_gains_multiply_into_the_voice() {
    let mut sounds = ObjectSounds::default();
    let id = grouped(&mut sounds, "fx");
    let full = settled(&mut sounds)[0];
    sounds.set_property(SFX, property::GAIN, 0.5);
    let half = settled(&mut sounds)[0];
    sounds.set_property(id, property::GAIN, 0.5);
    // A second script value replaces the first.
    sounds.set_property(id, property::GAIN, 0.5);
    let quarter = settled(&mut sounds)[0];
    assert!((half - full * 0.5).abs() < 1e-6);
    assert!((quarter - full * 0.25).abs() < 1e-6);
    // Unknown targets and non-finite group values change nothing.
    sounds.set_property(0xDEAD, property::GAIN, 0.);
    sounds.set_property(SFX, property::GAIN, f32::NAN);
    assert!((settled(&mut sounds)[0] - quarter).abs() < 1e-6);
}

#[test]
fn a_paused_group_fades_its_voices_out_and_holds_new_ones() {
    let mut sounds = ObjectSounds::default();
    let id = grouped(&mut sounds, "fx");
    let full = settled(&mut sounds)[0];
    sounds.pause_group(SFX, true);
    let mut frames = vec![[0f32; 2]; MIX_FADE as usize / 2];
    sounds.render(&mut frames);
    let middle = frames.last().unwrap()[0];
    assert!(middle > 0. && middle < full);
    let mut frames = vec![[0f32; 2]; MIX_FADE as usize];
    sounds.render(&mut frames);
    assert_eq!(frames.last().unwrap()[0], 0.);
    let late = grouped(&mut sounds, "late");
    assert_eq!(settled(&mut sounds)[0], 0.);
    sounds.pause_group(SFX, false);
    let mut frames = vec![[0f32; 2]; MIX_FADE as usize + 64];
    sounds.render(&mut frames);
    assert!(frames.last().unwrap()[0] > full);
    assert!(sounds.is_active(id) && sounds.is_active(late));
}

#[test]
fn muting_fades_a_voice_and_stopping_a_group_completes_its_voices() {
    let mut sounds = ObjectSounds::default();
    let id = grouped(&mut sounds, "fx");
    settled(&mut sounds);
    sounds.set_property(id, property::MUTED, 1.);
    let mut frames = vec![[0f32; 2]; MIX_FADE as usize + 1];
    sounds.render(&mut frames);
    assert_eq!(frames.last().unwrap()[0], 0.);
    assert!(sounds.is_active(id));
    sounds.stop_group(SFX, true);
    sounds.process_completions();
    assert!(!sounds.is_active(id));
    assert_eq!(sounds.take_finished(), vec![(id, None)]);
}

#[test]
fn a_muted_object_silences_its_sounds_and_starts_new_ones_silent() {
    let mut sounds = ObjectSounds::default();
    let first = sounds.reserve(7, "hum");
    assert!(sounds.play_resident(7, first, constant_loop(), 1.));
    assert!(settled(&mut sounds)[0] > 0.);
    sounds.mute_owner(7, true);
    let mut frames = vec![[0f32; 2]; MIX_FADE as usize + 1];
    sounds.render(&mut frames);
    assert_eq!(frames.last().unwrap()[0], 0.);

    let second = sounds.reserve(7, "buzz");
    assert!(sounds.start_muted(7, second));
    assert!(sounds.play_resident(7, second, constant_loop(), 1.));
    let mut frames = vec![[0f32; 2]; 4];
    sounds.render(&mut frames);
    assert_eq!(frames[0][0], 0.);

    // Other objects are not affected; unmuting brings both voices back.
    let other = sounds.reserve(8, "hum");
    assert!(!sounds.start_muted(8, other));
    sounds.mute_owner(7, false);
    let third = sounds.reserve(7, "late");
    assert!(!sounds.start_muted(7, third));
    let mut frames = vec![[0f32; 2]; MIX_FADE as usize + 1];
    sounds.render(&mut frames);
    assert!(frames.last().unwrap()[0] > 0.);
}

#[test]
fn event_script_and_group_pitch_multiply_into_the_playback_rate() {
    let mut mixer = ObjectSounds::default();
    let handle = mixer.reserve_global("chirp");
    assert!(mixer.set_event_pitch(None, handle, 2.));
    let clip = ResidentPcm::new(Arc::from([0.5f32; 960]), 48_000, None).unwrap();
    assert!(mixer.play_global(handle, clip.clone(), 1.));
    let mut frames = vec![[0f32; 2]; 600];
    mixer.render(&mut frames);
    assert!(frames[400] != [0., 0.]);
    assert!(frames[490..].iter().all(|f| *f == [0., 0.]));

    // Script 0.5 cancels the event's 2; a group at 2 doubles it again.
    let handle = mixer.reserve_global("chirp");
    assert!(mixer.set_event_pitch(None, handle, 2.));
    assert!(mixer.set_groups(None, handle, vec![SFX]));
    assert!(mixer.play_global(handle, clip, 1.));
    mixer.set_property(handle, property::PITCH, 0.5);
    mixer.set_property(SFX, property::PITCH, 2.);
    let mut frames = vec![[0f32; 2]; 100];
    mixer.render(&mut frames);
    // An out-of-range product keeps the last pitch.
    mixer.set_property(handle, property::PITCH, 20.);
    let mut frames = vec![[0f32; 2]; 500];
    mixer.render(&mut frames);
    assert!(frames[300] != [0., 0.]);
    assert!(frames[390..].iter().all(|f| *f == [0., 0.]));
}

#[test]
fn voice_effects_shape_the_sound_before_the_panner() {
    let mut mixer = ObjectSounds::default();
    let plain = mixer.reserve_global("hum");
    assert!(mixer.play_global(plain, constant_loop(), 1.));
    let reference = settled(&mut mixer)[0];
    mixer.stop_handle(plain);
    mixer.advance_frames(1);

    let ghost = mixer.reserve_global("hum");
    assert!(mixer.set_effects(
        None,
        ghost,
        oh_audio::VoiceEffects {
            wet: 0.8,
            send: 0.42,
            ..Default::default()
        }
    ));
    assert!(mixer.play_global(ghost, constant_loop(), 1.));
    let level = settled(&mut mixer)[0];
    assert!((level - reference * 0.42 * 1.8).abs() < 1e-5);
}

#[test]
fn a_shifted_voice_keeps_its_length() {
    let mut mixer = ObjectSounds::default();
    let tone: Vec<f32> = (0..4_800)
        .map(|i| (i as f32 * 200. * std::f32::consts::TAU / 48_000.).sin() * 0.5)
        .collect();
    let clip = ResidentPcm::new(Arc::from(tone), 48_000, None).unwrap();
    let handle = mixer.reserve_global("voice");
    assert!(mixer.set_shift(None, handle, 1.2));
    assert!(mixer.play_global(handle, clip, 1.));
    let mut frames = vec![[0f32; 2]; 6_000];
    mixer.render(&mut frames);
    let last = frames.iter().rposition(|f| *f != [0., 0.]).unwrap();
    assert!((4_300..5_300).contains(&last), "{last}");
    // The pitch rises by the shift: count rising zero crossings mid-way.
    let crossings = frames[1_000..3_400]
        .windows(2)
        .filter(|w| w[0][0] < 0. && w[1][0] >= 0.)
        .count();
    assert!((11..=13).contains(&crossings), "{crossings}");
    mixer.advance_frames(1);
    assert!(!mixer.is_active(handle));
}

#[test]
fn object_and_script_sounds_are_numbered_from_separate_pools() {
    let mut sounds = ObjectSounds::default();
    assert_eq!(sounds.reserve(1, "object"), 1);
    assert_eq!(sounds.reserve_global("script"), 1001);
    assert_eq!(sounds.reserve_positioned("script", [0.; 3]), 1002);
    // A full object pool leaves the script pool open, and the reverse.
    for id in 2..=1000 {
        assert_eq!(sounds.reserve(u64::from(id), "object"), id);
    }
    assert_eq!(sounds.reserve(2000, "full"), 0);
    for id in 1003..=2000 {
        assert_eq!(sounds.reserve_global("script"), id);
    }
    assert_eq!(sounds.reserve_global("full"), 0);
    // An ID returns to the end of its own pool.
    assert!(sounds.complete(7) && sounds.complete(1005));
    assert_eq!(sounds.reserve_global("reused"), 1005);
    assert_eq!(sounds.reserve(2000, "reused"), 7);
}

#[test]
fn a_stop_ends_a_script_sound_that_has_not_started() {
    let mut sounds = ObjectSounds::default();
    let created = sounds.reserve_global("created");
    let kept = sounds.reserve(1, "inactive");
    assert!(sounds.stop_handle(created) && sounds.stop_handle(kept));
    sounds.process_completions();
    assert_eq!(sounds.take_finished(), [(created, None)]);
    assert!(!sounds.is_active(created));
    // An object's reserved event waits for its component instead.
    assert!(sounds.is_active(kept));
}

#[test]
fn a_stop_ends_a_voice_that_waits_for_the_listener() {
    let mut sounds = ObjectSounds::default();
    sounds.set_listener([0.; 3], [1., 0., 0.], [0., 0., 1.]);
    let id = sounds.reserve_positioned("far_loop", [50., 0., 0.]);
    let spatial = Spatial::new(2., 40., 1., false);
    assert!(sounds.play_spatial(None, id, constant_loop(), 1., spatial, None));
    assert!(sounds.stop_handle(id));
    // The listener comes within range after the stop: nothing starts.
    sounds.set_listener([45., 0., 0.], [1., 0., 0.], [0., 0., 1.]);
    sounds.advance_frames(1);
    assert!(!sounds.is_active(id));
    assert_eq!(sounds.take_finished(), [(id, None)]);
}

#[test]
fn the_id_of_a_stopped_array_is_given_out_only_when_no_other_is_free() {
    let mut sounds = ObjectSounds::default();
    let array = sounds.reserve_global("array");
    assert!(sounds.release_array(array));
    for id in array + 1..=2000 {
        assert_eq!(sounds.reserve_global("script"), id);
    }
    // An ID returned later still goes first.
    assert!(sounds.complete(1500));
    assert_eq!(sounds.reserve_global("script"), 1500);
    assert_eq!(sounds.reserve_global("script"), array);
    assert_eq!(sounds.reserve_global("full"), 0);
}

#[test]
fn removing_an_owner_completes_each_of_its_sounds_once_in_start_order() {
    let mut sounds = ObjectSounds::default();
    let waiting = sounds.reserve_event(1, "waiting", true);
    let fading = sounds.reserve_event(1, "fading", true);
    let other = sounds.reserve(2, "other");
    let cut = sounds.reserve(1, "cut");
    let failed = sounds.reserve(1, "failed");
    let ended = sounds.reserve_event(1, "ended", true);
    let envelope = Envelope {
        attack: 0,
        release: Some(200),
    };
    assert!(sounds.set_envelope(Some(1), fading, envelope));
    assert!(sounds.play_resident(1, fading, constant_loop(), 1.));
    assert!(sounds.play_resident(1, cut, constant_loop(), 1.));
    assert!(sounds.play_resident(2, other, constant_loop(), 1.));
    // The voice of `ended` is over; its record stays with the object.
    assert!(sounds.complete(ended));
    assert_eq!(sounds.take_finished(), [(ended, Some(1))]);
    // The completion of `failed` is still on its way.
    assert!(sounds.submit_unavailable(1, failed));

    sounds.remove_owner(1);
    let removed = [waiting, fading, cut, failed, ended].map(|id| (id, Some(1)));
    assert_eq!(sounds.take_finished(), removed);

    // Neither the end of the fade nor the queue completes any of them again.
    sounds.advance_frames(1000);
    sounds.process_completions();
    sounds.remove_owner(1);
    assert!(sounds.take_finished().is_empty());
    assert!(sounds.is_active(other));
    // Each ID went back once.
    let ids: std::collections::HashSet<_> = (0..999)
        .map(|n| sounds.reserve(100 + n / 8, "next"))
        .collect();
    assert_eq!(ids.len(), 999);
    assert!(!ids.contains(&0) && !ids.contains(&other));
}

#[test]
fn a_loop_whose_object_returns_during_its_fade_sounds_again_only_after_the_next_exit() {
    let mut sounds = ObjectSounds::default();
    let id = sounds.reserve_event(1, "loop", true);
    let envelope = Envelope {
        attack: 0,
        release: Some(200),
    };
    assert!(sounds.set_envelope(Some(1), id, envelope));
    assert!(sounds.play_resident(1, id, constant_loop(), 1.));
    sounds.deactivate(1);
    sounds.advance_frames(100);
    // The start under the ID of a loop that still sounds changes nothing.
    sounds.reactivate(1);
    assert_eq!(sounds.pending(1).count(), 0);
    assert!(sounds.take_finished().is_empty());
    sounds.advance_frames(100);
    sounds.process_completions();
    assert_eq!(sounds.take_finished(), [(id, Some(1))]);
    assert_eq!(sounds.pending(1).count(), 0);
    sounds.deactivate(1);
    sounds.reactivate(1);
    assert_eq!(sounds.pending(1).collect::<Vec<_>>(), [(id, "loop")]);
}

#[test]
fn a_sound_waiting_for_its_samples_is_active_and_ends_with_any_stop() {
    let clip = ResidentPcm::new(Arc::from([0.5; 4]), 48_000, None).unwrap();
    for stop in 0..4 {
        let mut sounds = ObjectSounds::default();
        let id = sounds.reserve_event(7, "slow", true);
        sounds.set_groups(Some(7), id, vec![77]);
        assert!(sounds.await_samples(id));
        // It is neither asked for again nor played before the samples came.
        assert!(sounds.is_active(id) && sounds.pending(7).next().is_none());
        assert!(!sounds.play_resident(7, id, clip.clone(), 1.));
        sounds.advance_frames(48_000);
        sounds.process_completions();
        assert!(sounds.take_finished().is_empty());
        match stop {
            0 => assert!(sounds.stop(7, id)),
            1 => sounds.stop_all(7),
            2 => sounds.stop_group(77, false),
            _ => sounds.stop_group(77, true),
        }
        sounds.process_completions();
        assert_eq!(sounds.take_finished(), [(id, Some(7))]);
        assert!(!sounds.is_active(id) && !sounds.end_await(id));
    }
    let mut sounds = ObjectSounds::default();
    let id = sounds.reserve_global("slow");
    assert!(!sounds.end_await(id));
    assert!(sounds.await_samples(id) && !sounds.await_samples(id));
    assert!(sounds.end_await(id) && sounds.play_global(id, clip, 1.));
    sounds.advance_frames(4);
    sounds.process_completions();
    assert_eq!(sounds.take_finished(), [(id, None)]);
}
