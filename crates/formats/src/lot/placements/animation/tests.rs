use super::*;

fn push_words(bytes: &mut Vec<u8>, words: impl IntoIterator<Item = u32>) {
    for word in words {
        bytes.extend(word.to_le_bytes());
    }
}

fn typed_controller(bytes: &mut Vec<u8>, tag: u32) {
    push_words(bytes, [1, tag, 1, 0]);
    bytes.push(0);
}

fn actor(bytes: &mut Vec<u8>, version: u32, instance: u32, seconds: f32, mirrored: bool) {
    typed_controller(bytes, 0xb489_fc2c);
    push_words(bytes, [version, 0, types::CLIP, 7, instance, 1, 0, 0, 0, 0]);
    push_words(bytes, [0; 5]);
    push_words(bytes, [seconds.to_bits(), 88f32.to_bits(), 0, 0, 0, 0]);
    // Three flags, the second for a mirrored clip.
    bytes.extend([1, u8::from(mirrored), 1]);
    if version == 3 {
        bytes.push(1);
    }
}

/// Reads one component and checks that writing it returns the same bytes.
fn read<'a>(reader: &mut Reader<'a>) -> AnimationState<'a> {
    let start = reader.remaining();
    let state = AnimationState::read(reader).unwrap();
    let read = &start[..start.len() - reader.remaining().len()];
    assert_eq!(state.to_bytes(), read);
    state
}

/// Priority of each slot and whether it holds a controller.
fn tracks(state: &AnimationState<'_>) -> Vec<(u32, bool)> {
    let tracks = state.tracks.iter().flatten();
    tracks.map(|t| (t.priority, t.root.is_some())).collect()
}

#[test]
fn carries_the_current_clip_time_and_weights_but_not_the_queue() {
    let mut data = vec![1, 0, 1];
    push_words(&mut data, [1, 1, 10_000]);
    typed_controller(&mut data, 0x067c_5cab);
    push_words(&mut data, [1, 0, 1f32.to_bits(), 0.25f32.to_bits()]);
    typed_controller(&mut data, 0x07a1_1ba8);
    push_words(&mut data, [1]);
    actor(&mut data, 2, 4, 2., true);
    push_words(&mut data, [0; 4]);
    actor(&mut data, 3, 5, 0.5, false);
    push_words(&mut data, [0, 0, 0, 0, 1]);
    actor(&mut data, 3, 6, 0., false);
    push_words(&mut data, [0; 4]);

    for end in 0..data.len() {
        assert!(AnimationState::read(&mut Reader::new(&data[..end], "truncated")).is_err());
    }
    let samples = read(&mut Reader::new(&data, "blend")).samples();
    assert_eq!(samples.len(), 2);
    assert_eq!(samples[0].priority, 10_000);
    assert_eq!(
        samples[0].clip,
        Tgi {
            type_id: types::CLIP,
            group: 7,
            instance: 0x1_0000_0004
        }
    );
    assert_eq!(samples[0].seconds, 2.);
    assert_eq!(samples[0].weight, 0.75);
    assert!(samples[0].mirrored);
    assert!(!samples[1].mirrored);
    assert_eq!(samples[1].clip.instance, 0x1_0000_0005);
    assert_eq!(samples[1].seconds, 0.5);
    assert_eq!(samples[1].weight, 0.25);

    let factor = 3 + 12 + 17 + 12;
    data[factor..factor + 4].copy_from_slice(&(-1f32).to_le_bytes());
    let samples = read(&mut Reader::new(&data, "inactive")).samples();
    assert_eq!(samples.len(), 1);
    assert_eq!(
        (samples[0].clip.instance, samples[0].weight),
        (0x1_0000_0005, 1.)
    );
    // The game takes a share that is not a number for no transition.
    data[factor..factor + 4].copy_from_slice(&f32::NAN.to_le_bytes());
    let state = AnimationState::parse(&data).unwrap();
    assert_eq!(state.samples().len(), 1);
}

#[test]
fn reads_wrapped_and_linked_controllers_without_consuming_the_next_component() {
    let mut data = vec![0, 0, 1]; // Key and present flag.
    push_words(&mut data, [1, 1, 3]);
    typed_controller(&mut data, 0x067c_5cab);
    push_words(&mut data, [1, 0, 0, 0]);
    typed_controller(&mut data, 0x07a1_1ba8);
    push_words(&mut data, [1, 1, 0]); // Wrapper version and a null nested controller.
    push_words(&mut data, [0; 4]); // First link trailer.
    typed_controller(&mut data, 0x0664_fb68);
    push_words(&mut data, [1, 0, 0, 0, 0]);
    push_words(&mut data, [1]); // One additional link.
    typed_controller(&mut data, 0x060c_aeef);
    push_words(&mut data, [9, 1, 0, 0, 0, 0]); // The first word is free.

    for end in 0..data.len() {
        let mut truncated = Reader::new(&data[..end], "test truncated animation");
        assert!(
            AnimationState::read(&mut truncated).is_err(),
            "prefix {end}"
        );
    }
    data.push(0xff);
    let mut reader = Reader::new(&data, "test animation");
    assert_eq!(tracks(&read(&mut reader)), [(3, true)]);
    assert_eq!(reader.remaining(), [0xff]);
}

#[test]
fn reads_a_controller_played_at_another_speed() {
    let mut data = vec![0, 0, 1];
    push_words(&mut data, [1, 1, 10_000]);
    typed_controller(&mut data, 0x075e_3ecb);
    push_words(&mut data, [1]);
    let nested = data.len();
    actor(&mut data, 3, 4, 2., false);
    let tail = data.len();
    push_words(&mut data, [1.5f32.to_bits(), 3f32.to_bits()]); // Speed and scaled length.

    for end in 0..data.len() {
        assert!(AnimationState::read(&mut Reader::new(&data[..end], "truncated")).is_err());
    }
    data.push(0xff);
    let mut reader = Reader::new(&data, "test scaled animation");
    let component = read(&mut reader);
    assert_eq!(tracks(&component), [(10_000, true)]);
    // The nested controller keeps the time of the clip itself.
    assert_eq!(component.samples().len(), 1);
    assert_eq!(component.samples()[0].seconds, 2.);
    assert_eq!(reader.remaining(), [0xff]);

    // A held pose has speed zero, so its length is infinite.
    let mut held = data.clone();
    held[tail..tail + 4].copy_from_slice(&0f32.to_le_bytes());
    held[tail + 4..tail + 8].copy_from_slice(&f32::INFINITY.to_le_bytes());
    let mut reader = Reader::new(&held, "test held pose");
    assert_eq!(read(&mut reader).samples()[0].seconds, 2.);
    assert_eq!(reader.remaining(), [0xff]);

    // The game never saves a scaled controller without a nested one.
    data.splice(nested..tail, [1, 0, 0, 0, 0, 0, 0, 0]);
    assert!(AnimationState::read(&mut Reader::new(&data, "test empty scale")).is_err());
}

#[test]
fn consumes_counted_actor_data_and_flagged_parameter_records() {
    let mut data = vec![0, 0, 1];
    push_words(&mut data, [1, 1, 3]);
    typed_controller(&mut data, 0xb489_fc2c);
    push_words(&mut data, [3, 1]);
    data.extend([0; 32]); // Resource keys.
    push_words(&mut data, [0, 1, 1, 0, 0, 1]);
    data.extend([0; 20]); // One actor value.
    push_words(&mut data, [2, 0, 0, 0, 1]); // Two parameters, the first in mode zero.
    data.extend([0; 16]);
    push_words(&mut data, [1, 0, 0, 1, 0]); // Optional section with extended word.
    data.extend([0; 66 + 28]);
    data.push(0xff);

    let mut reader = Reader::new(&data, "test animation actor controller");
    assert_eq!(tracks(&read(&mut reader)), [(3, true)]);
    assert_eq!(reader.remaining(), [0xff]);
}

#[test]
fn reports_a_null_root_controller_as_an_empty_track() {
    let mut data = vec![7, 0, 1];
    push_words(&mut data, [1, 2, 10_000, 1, 0, 5]);
    typed_controller(&mut data, 0x0664_fb68);
    push_words(&mut data, [1]);
    data.push(0xff);
    let mut reader = Reader::new(&data, "test null animation track");
    let state = read(&mut reader);
    assert_eq!((state.rig, state.samples().len()), (7, 0));
    assert_eq!(tracks(&state), [(10_000, false), (5, true)]);
    assert_eq!(reader.remaining(), [0xff]);
}

#[test]
fn reads_an_animator_without_saved_controller_slots() {
    let mut reader = Reader::new(&[0x34, 0x12, 0, 0xff], "test static animator");
    let state = read(&mut reader);
    assert_eq!((state.rig, state.tracks), (0x1234, None));
    assert_eq!(reader.remaining(), [0xff]);
}

/// A component with one track whose root is `body` of the type `tag`.
fn track(tag: u32, body: impl FnOnce(&mut Vec<u8>)) -> Vec<u8> {
    let mut data = vec![1, 0, 1];
    push_words(&mut data, [1, 1, 10_000]);
    typed_controller(&mut data, tag);
    body(&mut data);
    data
}

fn push_floats(bytes: &mut Vec<u8>, values: impl IntoIterator<Item = f32>) {
    push_words(bytes, values.into_iter().map(f32::to_bits));
}

/// Checks a hand-built record: it reads to its end and not beyond, writes
/// back equal, and no shorter prefix reads. Returns the clips it shows as
/// the clip instance and the weight.
fn check(data: &[u8], tag: u32) -> Vec<(u64, f32)> {
    for end in 0..data.len() {
        assert!(AnimationState::parse(&data[..end]).is_err(), "prefix {end}");
    }
    let mut longer = data.to_vec();
    longer.push(0xff);
    let mut reader = Reader::new(&longer, "test controller");
    let state = read(&mut reader);
    assert_eq!(reader.remaining(), [0xff]);
    let mut types = Vec::new();
    state.visit(&mut |controller| types.push(controller.type_id()));
    assert_eq!(types[0], tag);
    let samples = state.samples();
    samples
        .iter()
        .map(|sample| (sample.clip.instance & 0xffff_ffff, sample.weight))
        .collect()
}

#[test]
fn a_wrapper_shows_the_pose_of_its_nested_controller() {
    let clip = |data: &mut Vec<u8>| actor(data, 3, 4, 2., false);
    let shown = [(4, 1.)];

    let silent = track(0x075e_4c89, |data| {
        push_words(data, [1]);
        clip(data);
    });
    assert_eq!(check(&silent, 0x075e_4c89), shown);

    let jump = track(0x0ba1_85df, |data| {
        push_words(data, [1]);
        clip(data);
        push_floats(data, [1., 2., 3.]);
    });
    assert_eq!(check(&jump, 0x0ba1_85df), shown);

    let walk = track(0x073b_9d8c, |data| {
        push_words(data, [1]);
        clip(data);
    });
    assert_eq!(check(&walk, 0x073b_9d8c), shown);

    // The displacement comes before the nested controller.
    let motion = track(0x06b2_6363, |data| {
        push_words(data, [1]);
        push_floats(data, [0., 0., 0., 1., 5., 6., 7.]);
        clip(data);
    });
    assert_eq!(check(&motion, 0x06b2_6363), shown);
}

#[test]
fn a_wrapper_is_read_without_a_nested_controller_only_where_the_game_reads_it() {
    let empty = |tag, before: usize, after: usize| {
        track(tag, |data| {
            push_words(data, [1]);
            push_words(data, vec![0; before]);
            push_words(data, [1, 0]);
            push_words(data, vec![0; after]);
        })
    };
    assert_eq!(check(&empty(0x073b_9d8c, 0, 0), 0x073b_9d8c), []);
    assert_eq!(check(&empty(0x06b2_6363, 7, 0), 0x06b2_6363), []);
    assert!(AnimationState::parse(&empty(0x075e_4c89, 0, 0)).is_err());
    assert!(AnimationState::parse(&empty(0x0ba1_85df, 0, 3)).is_err());
}

#[test]
fn a_blend_divides_the_pose_between_two_controllers() {
    let walks = track(0x34f4_9f94, |data| {
        push_words(data, [1]);
        actor(data, 3, 4, 2., false);
        actor(data, 3, 5, 1., false);
        push_floats(data, [0.25, 1.5]);
    });
    assert_eq!(check(&walks, 0x34f4_9f94), [(4, 0.75), (5, 0.25)]);

    // Here the length comes first.
    let transition = track(0x0681_c688, |data| {
        push_words(data, [1]);
        actor(data, 3, 4, 2., false);
        actor(data, 3, 5, 1., false);
        push_floats(data, [2., 0.25]);
    });
    assert_eq!(check(&transition, 0x0681_c688), [(4, 0.75), (5, 0.25)]);

    // A finished transition keeps the second controller alone.
    let finished = track(0x0681_c688, |data| {
        push_words(data, [1, 1, 0]);
        actor(data, 3, 5, 1., false);
        push_floats(data, [2., 1.]);
    });
    assert_eq!(check(&finished, 0x0681_c688), [(5, 1.)]);
}

#[test]
fn a_random_clip_controller_keeps_its_choice_but_shows_no_clip() {
    let idle = track(0x06c1_2d61, |data| {
        push_words(data, [1]);
        data.push(1);
        data.extend(2u16.to_le_bytes());
        for instance in [8, 9] {
            push_words(data, [instance, 0, types::CLIP, 7]);
        }
        push_floats(data, [0.5, 1.]);
        push_floats(data, [0., 0.25]);
    });
    assert_eq!(check(&idle, 0x06c1_2d61), []);
    let state = AnimationState::parse(&idle).unwrap();
    let key = |instance| Tgi {
        type_id: types::CLIP,
        group: 7,
        instance,
    };
    let mut bodies = Vec::new();
    state.visit(&mut |controller| {
        if let ControllerBody::RandomClip { stopping, clips } = &controller.body {
            bodies.push((*stopping, clips.clone()));
        }
    });
    assert_eq!(
        bodies,
        [(true, vec![(key(8), 0.5, 0.), (key(9), 1., 0.25)])]
    );
}

#[test]
fn a_transform_controller_has_bones_in_every_version_but_the_first() {
    for version in [0, 2] {
        let bones = track(0x0664_ed68, |data| {
            push_words(data, [version, 2]);
            push_words(data, 0..26);
        });
        assert_eq!(check(&bones, 0x0664_ed68), []);
    }
    let unsaved = track(0x0664_ed68, |data| push_words(data, [1]));
    assert_eq!(check(&unsaved, 0x0664_ed68), []);
    let newer = track(0x0664_ed68, |data| push_words(data, [3, 0]));
    assert!(AnimationState::parse(&newer).is_err());
}

#[test]
fn a_controller_without_fields_shows_nothing() {
    assert_eq!(check(&track(0x074a_5f9d, |_| {}), 0x074a_5f9d), []);
    let unused = track(0x060d_99b1, |data| push_words(data, [1]));
    assert_eq!(check(&unused, 0x060d_99b1), []);
}

#[test]
fn names_what_was_moving_but_not_a_held_clip() {
    let mut data = vec![1, 0, 1];
    push_words(&mut data, [1, 3, 10_000]);
    typed_controller(&mut data, 0x075e_3ecb);
    push_words(&mut data, [1]);
    actor(&mut data, 3, 4, 2., false);
    push_floats(&mut data, [1., 1.]);
    push_words(&mut data, [5]);
    typed_controller(&mut data, 0x07a1_1ba8);
    push_words(&mut data, [1]);
    actor(&mut data, 3, 5, 2., false);
    push_words(&mut data, [6]);
    typed_controller(&mut data, 0x0664_fb68);
    push_words(&mut data, [1]);
    assert_eq!(
        AnimationState::parse(&data).unwrap().standing(),
        ["Clip", "Time"]
    );
}

fn playback(seconds: f32) -> Playback {
    Playback {
        seconds,
        total: 2.5,
        since_pose: 0.25,
        rounds: 3,
        played: 1,
        event: 4,
        started: true,
        mirrored: true,
        interruptible: true,
        backwards: false,
    }
}

fn clip_key(instance: u64) -> Tgi {
    Tgi {
        type_id: types::CLIP,
        group: 7,
        instance,
    }
}

fn new_clip(serial: u32, seconds: f32) -> Controller<'static> {
    let chains = [vec![([0, 5, 6], 77), ([1, 8, 9], 0)], Vec::new()];
    let clip = Clip::new(
        clip_key(4),
        Some(Tgi {
            type_id: types::TRACK_MASK,
            ..clip_key(9)
        }),
        77,
        &chains,
        &[(5, 77), (8, 0)],
        playback(seconds),
    );
    Controller::new(serial, ControllerBody::Clip(clip))
}

/// Writes one track, checks that it reads back equal and gives its motion.
fn motion_of(track: AnimationTrack<'_>) -> Option<TrackMotion> {
    let state = AnimationState {
        rig: 1,
        tracks: Some(vec![track]),
    };
    let bytes = state.to_bytes();
    let read = AnimationState::parse(&bytes).unwrap();
    assert_eq!(read, state);
    read.motions().pop().map(|saved| {
        assert_eq!(saved.priority, 10_000);
        saved.motion
    })
}

#[test]
fn a_new_track_reads_back_with_its_playing_and_its_queued_clip() {
    let settings = LinkSettings {
        flags: LinkSettings::HOLDS_POSE,
        blend_out: -1.,
        ..LinkSettings::default()
    };
    let moving = |serial, speed, seconds| MovingClip {
        serial,
        clip: clip_key(4),
        mask: Some(Tgi {
            type_id: types::TRACK_MASK,
            ..clip_key(9)
        }),
        speed,
        settings,
        playback: playback(seconds),
    };
    let link = |controller| Some(Link::new(controller, settings));
    let playing = || link(new_clip(3, 0.5));
    let paced = || link(new_clip(5, 0.75).scaled(6, 2., 3.));

    let both = AnimationTrack::new(10_000, 1, None, playing(), paced());
    assert_eq!(
        motion_of(both),
        Some(TrackMotion::Clips {
            current: Some(moving(3, None, 0.5)),
            queue: vec![Waiting::Clip(moving(5, Some(2.), 0.75))],
            fade: None,
        })
    );
    // A stop may wait between the clips.
    let stop = Link::new(Controller::new(7, ControllerBody::Null), settings);
    let waiting = playing().into_iter().chain([stop]).chain(paced());
    let many = AnimationTrack::new(10_000, 1, None, playing(), waiting);
    let Some(TrackMotion::Clips { queue, .. }) = motion_of(many) else {
        panic!("the queue is lost");
    };
    let expected = [
        Waiting::Clip(moving(3, None, 0.5)),
        Waiting::Stop {
            serial: 7,
            settings,
        },
        Waiting::Clip(moving(5, Some(2.), 0.75)),
    ];
    assert_eq!(queue, expected);
    // A transition from a clip, or from the last pose of one.
    for held in [false, true] {
        let old = Link::new(new_clip(8, 0.25), settings);
        let old = if held { old.held(9) } else { old };
        let track = AnimationTrack::new(10_000, 1, None, playing(), []).fading(old, 0.5, 0.25);
        let Some(TrackMotion::Clips {
            fade: Some(fade), ..
        }) = motion_of(track)
        else {
            panic!("the transition is lost");
        };
        assert_eq!((fade.seconds, fade.share), (0.5, 0.25));
        assert_eq!((fade.held, fade.from.serial), (held, 8));
    }
    // A held pose does not move, but what waits behind it starts.
    let held = || playing().map(|link| link.held(2));
    let waiting = AnimationTrack::new(10_000, 1, held(), None, paced());
    assert_eq!(
        motion_of(waiting),
        Some(TrackMotion::Clips {
            current: None,
            queue: vec![Waiting::Clip(moving(5, Some(2.), 0.75))],
            fade: None,
        })
    );
    assert_eq!(
        motion_of(AnimationTrack::new(10_000, 1, held(), None, [])),
        None
    );
    // A pose of speed zero never ends and has nothing to play.
    let pose = link(new_clip(5, 0.).scaled(6, 0., 3.));
    assert_eq!(
        motion_of(AnimationTrack::new(10_000, 1, None, pose, [])),
        None
    );
}

#[test]
fn random_clips_and_moving_bones_read_back_with_their_state() {
    let track = |controller| {
        let link = Link::new(controller, LinkSettings::default());
        AnimationTrack::new(10_000, 1, None, Some(link), [])
    };
    let clips = vec![(clip_key(8), 0.5, 0.), (clip_key(9), 1., 0.25)];
    assert_eq!(
        motion_of(track(Controller::random_clip(4, true, clips.clone()))),
        Some(TrackMotion::RandomClip {
            serial: 4,
            stopping: true,
            clips,
        })
    );
    let bones = vec![BoneMove {
        bone: 5,
        from: [1., 2., 3.],
        to: [4., 5., 6.],
        current: [7., 8., 9.],
        duration: 10.,
        elapsed: 11.,
        last: 12.,
    }];
    assert_eq!(
        motion_of(track(Controller::transform(4, &bones))),
        Some(TrackMotion::Transform { serial: 4, bones })
    );
}

/// Everything the session does not know about a saved clip must survive.
#[test]
fn moving_a_saved_clip_on_changes_only_its_playback_fields() {
    let link = Link::new(new_clip(5, 0.75).scaled(6, 2., 3.), LinkSettings::default());
    let track = AnimationTrack::new(10_000, 1, None, Some(link), []);
    let mut state = AnimationState {
        rig: 1,
        tracks: Some(vec![track]),
    };
    let before = state.to_bytes();
    let root = state.tracks.as_ref().unwrap()[0].root.as_ref().unwrap();
    assert!(root.link(6, clip_key(4)).is_none());
    // A new clip can have the number of an old one.
    assert!(root.link(5, clip_key(3)).is_none());
    let mut link = root.link(5, clip_key(4)).unwrap().clone();
    let controller = link.controller.as_mut().unwrap();
    controller.set_playback(playback(0.75), false);
    assert_eq!(Some(&link), root.link(5, clip_key(4)));
    let controller = link.controller.as_mut().unwrap();
    controller.set_playback(playback(1.), false);
    state.tracks = Some(vec![AnimationTrack::new(10_000, 1, None, Some(link), [])]);
    let after = state.to_bytes();
    assert_eq!(before.len(), after.len());
    let changed = before.iter().zip(&after).filter(|(a, b)| a != b).count();
    // 0.75 and 1.0 differ in two bytes at most; nothing else moved.
    assert!((1..=2).contains(&changed), "{changed}");
}

#[test]
fn new_moves_keep_the_bones_that_have_none() {
    let moved = |bone, x| BoneMove {
        bone,
        to: [x, 0., 0.],
        ..BoneMove::default()
    };
    let transform = Controller::transform(4, &[moved(5, 1.), moved(6, 2.)]);
    let link = Link::new(transform, LinkSettings::default());
    let mut root = AnimationTrack::new(10_000, 1, None, Some(link), []).root;
    let playing = root.as_mut().and_then(Controller::playing).unwrap();
    assert!(playing.set_moves(&[moved(6, 3.), moved(7, 4.)]));
    let expected = [moved(5, 1.), moved(6, 3.), moved(7, 4.)];
    assert_eq!(*playing, Controller::transform(4, &expected));
    assert!(!new_clip(3, 0.).set_moves(&[]));

    let held = || Some(Link::new(new_clip(3, 0.), LinkSettings::default()).held(2));
    let waiting = AnimationTrack::new(10_000, 1, held(), None, [])
        .root
        .unwrap();
    assert_eq!(waiting.waiting_pose(), held().as_ref());
    assert_eq!(root.unwrap().waiting_pose(), None);
}
