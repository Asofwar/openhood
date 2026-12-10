use oh_audio::{Clip, ObjectSounds};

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
