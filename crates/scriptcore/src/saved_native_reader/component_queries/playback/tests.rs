use super::super::{key_bytes, SavedComponents};
use super::*;

mod fades;
#[cfg(native_stubs)]
mod poses;
mod restored;

fn key(instance: u64) -> Tgi {
    Tgi {
        type_id: 0,
        group: 9,
        instance,
    }
}

pub(in crate::saved_native_reader) fn resource(frames: u16, step: f32) -> Vec<u8> {
    let mut body = Vec::from(*b"_pilC3S_");
    for word in [
        2,
        0,
        step.to_bits(),
        u32::from(frames),
        0,
        0,
        48,
        56,
        48,
        53,
    ] {
        body.extend(word.to_le_bytes());
    }
    body.extend(b"pose\0ma\0");
    let mut bytes = vec![0; 56];
    bytes[8..12].copy_from_slice(&(body.len() as u32).to_le_bytes());
    bytes[12..16].copy_from_slice(&44u32.to_le_bytes());
    bytes.extend(body);
    bytes
}

/// The same clip with script events, given as identifiers and times.
pub(in crate::saved_native_reader) fn resource_with_events(
    frames: u16,
    step: f32,
    events: &[(u32, f32)],
) -> Vec<u8> {
    let events: Vec<_> = events
        .iter()
        .map(|&(id, time)| (4, id, time, [].as_slice()))
        .collect();
    resource_with_table(frames, step, &events)
}

/// The same clip with events of any type, given as the number of the type,
/// identifier, time and data. Bits above the first byte of the type are flags.
pub(in crate::saved_native_reader) fn resource_with_table(
    frames: u16,
    step: f32,
    events: &[(u32, u32, f32, &[u32])],
) -> Vec<u8> {
    let mut bytes = resource(frames, step);
    bytes[..4].copy_from_slice(&oh_formats::types::CLIP.to_le_bytes());
    let table = bytes.len() as u32 - 24;
    bytes[24..28].copy_from_slice(&table.to_le_bytes());
    bytes.extend(b"=CE=");
    let count = events.len() as u32;
    let data: usize = events.iter().map(|(.., data)| data.len() * 4).sum();
    for word in [0x103, count, count * 32 + data as u32, 4] {
        bytes.extend(word.to_le_bytes());
    }
    for &(kind, id, time, data) in events {
        let [number, flags] = [kind & 0xff, 3 | kind >> 8];
        let record = [0xc1e4_0000 + number, id, time.to_bits(), 0, 0, flags, 0, 0];
        for word in record.iter().chain(data) {
            bytes.extend(word.to_le_bytes());
        }
    }
    bytes
}

/// A small puppy asks for such a pose after a reset. A sample of it would
/// fail every reader of the pose, and the first look-at would end the session.
#[test]
fn a_pose_without_a_clip_ends_the_old_one_and_contributes_nothing() {
    let mut tracks = AnimationTracks::default();
    tracks.hold(5, key(1));
    tracks.hold(10_000, key(2));
    tracks.play(10_000, actor(3, 1., false));
    tracks.hold_nothing(10_000);
    let shown = |t: &AnimationTracks| {
        t.samples
            .iter()
            .map(|s| s.clip_instance)
            .collect::<Vec<_>>()
    };
    assert_eq!(shown(&tracks), [1]);
    assert!(!tracks.has(10_000));
    tracks.advance(0.125);
    assert_eq!(shown(&tracks), [1]);
    // The next clip of the priority starts as on a free track.
    tracks.play(10_000, actor(4, 1., false));
    assert_eq!(shown(&tracks), [1, 4]);
}

/// The side belongs to the clip: a queued one brings its own, and the last
/// pose of a clip stays on it.
#[test]
fn a_clip_plays_on_the_side_its_driver_chose() {
    let ticket = |mirrored| {
        Arc::new(ActiveClip {
            mirrored,
            ..ActiveClip::default()
        })
    };
    let mut t = AnimationTracks::default();
    let shown = |t: &AnimationTracks| (t.samples[0].clip_instance, t.samples[0].mirror);
    t.queue_sacs(4, actor(11, 1., false), Turn::AtOnce, ticket(true));
    assert_eq!(shown(&t), (11, 1));
    for (instance, mirrored) in [(12, false), (13, true)] {
        let before = shown(&t);
        t.mark_interruptible(4, false);
        t.queue_sacs(
            4,
            actor(instance, 1., false),
            Turn::UnlessYielding,
            ticket(mirrored),
        );
        assert_eq!(shown(&t), before);
        t.advance(60.);
        t.advance(0.125);
        assert_eq!(shown(&t), (instance, u32::from(mirrored)));
    }
    t.advance(60.);
    t.advance(60.);
    assert_eq!(shown(&t), (13, 1));
    t.play(4, actor(14, 1., false));
    assert_eq!(shown(&t), (14, 0));
}

#[test]
fn protection_is_local_to_current_and_latest_nodes_and_keeps_the_pending_ticket() {
    let mut t = AnimationTracks::default();
    t.mark_interruptible(4, false);
    t.play(4, actor(11, 1., false));
    assert!(t.playback.tracks[&4].current.as_ref().unwrap().yields);
    t.play(4, actor(12, 1., true));
    t.mark_interruptible(4, false);
    assert!(!t.playback.tracks[&4].queue[0].actor().unwrap().yields);
    let ticket = Arc::new(ActiveClip {
        mask: Some(key(42)),
        ..ActiveClip::default()
    });
    t.queue_sacs(
        4,
        actor(13, 1., false),
        Turn::UnlessYielding,
        Arc::clone(&ticket),
    );
    // It stands behind the clip that waits already and does not push it out.
    for (playing, finished) in [(11, 0), (12, 0), (13, 1)] {
        let track = &t.playback.tracks[&4];
        assert_eq!(track.current.as_ref().unwrap().key.instance, playing);
        assert_eq!(t.take_finished(), finished);
        t.advance(0.6);
        t.advance(0.1);
    }
    let track = &t.playback.tracks[&4];
    assert!(track.queue.is_empty() && track.sacs.is_none());
    assert_eq!(Arc::strong_count(&ticket), 1);
}

#[test]
fn only_a_clip_that_plays_to_its_end_is_marked_as_ended() {
    // The mark comes with the last half second of the clip.
    let play = |t: &mut AnimationTracks, duration| {
        let ticket = Arc::new(ActiveClip::default());
        let end = ticket.end.clone();
        let mut clip = actor(11, 1., false);
        clip.duration = Some(duration);
        t.queue_sacs(4, clip, Turn::AtOnce, ticket);
        end
    };
    let mut t = AnimationTracks::default();
    let end = play(&mut t, 2.);
    t.advance(1.);
    assert!(!end.reached());
    t.stop(4);
    assert!(!end.reached());
    let end = play(&mut t, 2.);
    t.advance(1.);
    let next = play(&mut t, 2.);
    assert!(!end.reached());
    t.advance(1.6);
    assert!(next.reached());
    assert!(t.playback.tracks[&4].sacs.is_some());
    let end = play(&mut t, 0.);
    t.advance(0.1);
    assert!(end.reached());
}

pub(super) fn fixture_actor(id: u64, speed: f32) -> Actor {
    actor(id, speed, false)
}

fn actor(id: u64, speed: f32, notify: bool) -> Actor {
    Actor {
        key: clip_key(key(id)),
        procedural: None,
        root: None,
        duration: Some(duration(&resource(5, 0.125)).unwrap()),
        speed,
        notify,
        yields: true,
        rounds: Rounds::default(),
        paced: true,
        sent: -1,
        seconds: 0.,
        events: None,
        grips: None,
        moves_owner: false,
    }
}

/// A clip of half a second for driver 7. Event 3 is dropped by a stop.
fn scripted(speed: f32) -> Actor {
    let listener = Listener::Live(7);
    let event = |id, time, survives_stop| PendingEvent {
        time,
        survives_stop,
        index: 0,
        action: ClipAction::Script { listener, id },
    };
    let pending = [
        event(1, 0., true),
        event(2, 0.25, true),
        event(3, 0.25, false),
        event(4, 0.5, true),
    ];
    Actor {
        events: Some(PendingEvents {
            queue: pending.into(),
            ..PendingEvents::default()
        }),
        ..actor(11, speed, false)
    }
}

fn fired(t: &mut AnimationTracks) -> Vec<u32> {
    t.take_clip_events(9)
        .into_iter()
        .map(|event| match event.action {
            ClipAction::Script { listener, id } => {
                assert_eq!((event.object, listener), (9, Listener::Live(7)));
                id
            }
            action => panic!("{action:?}"),
        })
        .collect()
}

#[test]
fn a_stopped_clip_sends_only_the_events_that_survive_a_stop() {
    let stops: [fn(&mut AnimationTracks); 4] = [
        |t| t.stop(4),
        AnimationTracks::stop_all,
        |t| t.hold(4, key(9)),
        |t| t.play(4, actor(12, 1., false)),
    ];
    for stop in stops {
        let mut t = AnimationTracks::default();
        t.queue_sacs(4, scripted(1.), Turn::AtOnce, Arc::default());
        assert_eq!(fired(&mut t), [1]);
        stop(&mut t);
        assert_eq!(fired(&mut t), [2, 4]);
        stop(&mut t);
        assert_eq!(fired(&mut t), [0; 0]);
    }
}

#[test]
fn event_times_follow_the_speed_of_the_clip() {
    let mut t = AnimationTracks::default();
    t.queue_sacs(4, scripted(0.5), Turn::AtOnce, Arc::default());
    fired(&mut t);
    t.advance(0.25);
    assert_eq!(fired(&mut t), [0; 0]);
    t.advance(0.25);
    assert_eq!(fired(&mut t), [2, 3]);
    // Exactly at the end, and nothing more when the track notices it.
    t.advance(0.5);
    assert_eq!(fired(&mut t), [4]);
    t.advance(0.5);
    assert_eq!(fired(&mut t), [0; 0]);
}

#[test]
fn a_driver_hears_how_near_the_end_of_its_clip_is_after_the_last_event() {
    let mut t = AnimationTracks::default();
    let clips = [scripted(1.), actor(12, 1., false)];
    let tickets = clips.map(|clip| {
        let ticket = Arc::new(ActiveClip::default());
        t.queue_sacs(4, clip, Turn::Last, Arc::clone(&ticket));
        ticket
    });
    let left = || tickets.each_ref().map(|ticket| ticket.end.left());
    assert_eq!(t.rest(4), 1.);
    t.advance(0.375);
    // The last event of the first clip is due at its very end.
    assert_eq!(left(), [f32::INFINITY; 2]);
    assert_eq!(t.rest(4), 0.625);
    t.advance(0.125);
    t.advance(0.125);
    assert_eq!(left()[1], 0.375);
    assert_eq!((t.rest(4), t.rest(5)), (0.375, 0.));

    // One without a resource has nothing left from its first step on.
    let ticket = Arc::new(ActiveClip::default());
    let mut absent = actor(13, 1., false);
    absent.duration = None;
    t.queue_sacs(5, absent, Turn::AtOnce, Arc::clone(&ticket));
    t.advance(0.);
    assert_eq!(ticket.end.left(), 0.);
}

#[test]
fn a_waiting_clip_sends_nothing_until_it_starts() {
    let mut t = AnimationTracks::default();
    t.queue_sacs(4, actor(10, 1., false), Turn::AtOnce, Arc::default());
    t.mark_interruptible(4, false);
    t.queue_sacs(4, scripted(1.), Turn::UnlessYielding, Arc::default());
    t.queue_sacs(4, scripted(1.), Turn::UnlessYielding, Arc::default());
    assert_eq!(fired(&mut t), [0; 0]);
    t.advance(0.6);
    assert_eq!(fired(&mut t), [0; 0]);
    t.advance(0.1);
    assert_eq!(fired(&mut t), [1]);
    t.mark_interruptible(4, false);
    t.queue_sacs(4, scripted(1.), Turn::UnlessYielding, Arc::default());
    t.stop(4);
    assert_eq!(fired(&mut t), [2, 4]);
}

#[test]
fn the_stop_of_one_clip_sends_its_rest_and_the_start_of_the_next() {
    let mut t = AnimationTracks::default();
    let [first, second] = [(); 2].map(|()| Arc::new(ActiveClip::default()));
    t.queue_sacs(4, scripted(1.), Turn::AtOnce, Arc::clone(&first));
    t.mark_interruptible(4, false);
    t.queue_sacs(4, scripted(1.), Turn::UnlessYielding, Arc::clone(&second));
    assert_eq!(fired(&mut t), [1]);
    t.stop_clip(4, &first);
    assert_eq!(fired(&mut t), [2, 4, 1]);
    t.mark_interruptible(4, false);
    t.queue_sacs(4, scripted(1.), Turn::UnlessYielding, Arc::clone(&first));
    t.stop_clip(4, &first);
    assert_eq!(fired(&mut t), [0; 0]);
    t.stop_clip(4, &second);
    assert_eq!(fired(&mut t), [2, 4]);
}

#[test]
fn a_clip_without_a_readable_table_still_plays() {
    let bytes = resource_with_events(5, 0.125, &[(1, 0.)]);
    let clip = ActiveClip::default();
    let read = |bytes: &[u8]| PendingEvents::read(key(1), bytes, Some((Listener::Live(7), &clip)));
    assert_eq!(read(&bytes).unwrap().queue.len(), 1);
    let table = resource(5, 0.125).len();
    let mut damaged = bytes.clone();
    damaged[table] = 0;
    assert_eq!(read(&damaged), None);
    let mut unknown = bytes;
    unknown[table + 20] = 7;
    assert_eq!(read(&unknown), None);
    assert_eq!(duration(&unknown).unwrap(), 0.5);
}

#[test]
fn uses_the_clip_type_and_preserves_the_group_and_the_full_instance() {
    let key = key(0xfedc_ba98_7654_3210);
    let request = clip_key(key_from_bytes(key_bytes(Some(key))));
    assert_eq!(
        request,
        Tgi {
            type_id: oh_formats::types::CLIP,
            ..key
        }
    );
    assert_eq!(duration(&resource(5, 0.125)).unwrap(), 0.5);
    assert_eq!(duration(&resource(1, 0.125)).unwrap(), 0.);
    assert!(duration(&resource(2, 0.)).is_err());
    assert!(duration(&resource(3, 0.1)[..64]).is_err());
}

#[test]
fn a_restored_track_keeps_its_pose_and_owes_its_end_once() {
    let sample = SimSampleV1 {
        priority: 10_000,
        clip_instance: 5,
        seconds: 1.5,
        weight: 1.,
        ..Default::default()
    };
    let restored = || AnimationTracks::restored([10_000].into(), [sample].into(), &[]);

    let mut waiting = restored();
    // A paused world wakes nobody.
    assert!(!waiting.advance_frame(0., 0.1));
    assert!(waiting.advance_frame(0.1, 0.1));
    assert_eq!(waiting.take_finished(), 1);
    assert!(waiting.advance_frame(5., 5.));
    assert_eq!(waiting.take_finished(), 0);
    assert!(waiting.has(10_000));
    assert_eq!(*waiting.samples, [sample]);

    // A clip that starts first must not take the old notice for its own end.
    let mut replaced = restored();
    replaced.play(10_000, actor(7, 1., true));
    assert_eq!(replaced.take_finished(), 1);
    replaced.advance(0.125);
    assert_eq!(replaced.take_finished(), 0);

    let mut empty = AnimationTracks::restored(BTreeSet::new(), Arc::default(), &[]);
    empty.advance(0.1);
    assert_eq!(empty.take_finished(), 0);
}

#[test]
fn realtime_and_ordinary_tracks_choose_different_clocks_on_pause_and_fast_forward() {
    for realtime in [false, true] {
        for poses in [false, true] {
            let mut owner = SavedComponents::created_object(true);
            owner.apply_animation_options(realtime, poses);
            let flags = owner.animation_flags().unwrap();
            assert_eq!(flags & (1 << 31) != 0, realtime);
            assert_eq!(flags & (1 << 10) != 0, poses);
            assert_eq!(flags & 8, 8);
            let tracks = owner.animation_mut().unwrap();
            tracks.play(1, actor(22, 1., true));
            tracks.advance_frame(0., 0.125);
            assert_eq!(tracks.samples[0].seconds, if realtime { 0.125 } else { 0. });
            tracks.advance_frame(0.375, 0.0625);
            assert_eq!(
                tracks.samples[0].seconds,
                if realtime { 0.1875 } else { 0.375 }
            );
            tracks.advance_frame(0.25, 0.);
            assert_eq!(tracks.take_finished(), usize::from(!realtime));
        }
    }
    let mut missing = SavedComponents::created_object(false);
    missing.apply_animation_options(true, true);
    assert_eq!(missing.animation_flags(), None);
}

#[test]
fn non_yielding_replaces_the_track_and_keeps_its_final_pose() {
    let mut owner = SavedComponents::created_sim(key(2), true);
    let tracks = owner.animation_mut().unwrap();
    tracks.hold(3, key(9));
    tracks.hold(10_000, key(7));
    tracks.play(10_000, actor(8, 2., false));
    let first_frame = Arc::clone(&tracks.samples);
    tracks.advance(0.125);
    assert!(tracks.has(10_000));
    assert_eq!(tracks.samples[1].seconds, 0.25);
    assert_eq!(tracks.samples[1].clip_instance, 8);
    assert_eq!(tracks.samples[1].weight, 1.);
    assert_eq!(first_frame[1].seconds, 0.);
    tracks.advance(0.125);
    tracks.advance(0.5);
    assert_eq!(tracks.samples[1].seconds, 0.5);
    assert_eq!(tracks.take_finished(), 0);
    assert!(tracks.has(10_000));
    tracks.stop(10_000);
    assert_eq!(tracks.samples.as_ref(), &first_frame[..1]);
    assert!(owner.has_pose());
    owner.animation_mut().unwrap().stop(3);
    assert!(!owner.has_pose());
}

/// A mermaid puts on her tail with a clip above the clips of her body. She
/// dived with that clip's last pose, which kept her at the surface.
#[test]
fn a_clip_above_the_others_leaves_with_its_last_pose_unless_it_holds_it() {
    let shown = |holds_pose, below: bool| {
        let mut tracks = AnimationTracks::default();
        if below {
            tracks.hold(10_000, key(7));
        }
        let ticket = ActiveClip {
            holds_pose,
            ..ActiveClip::default()
        };
        let mut clip = actor(8, 1., false);
        clip.paced = false;
        tracks.queue_sacs(20_000, clip, Turn::UnlessYielding, Arc::new(ticket));
        // The clip is over on this update and its pose is still drawn.
        tracks.advance(0.6);
        assert!(tracks.has(20_000));
        tracks.advance(0.1);
        assert_eq!(
            tracks.has(20_000),
            tracks.playback.tracks.contains_key(&20_000)
        );
        let shown = tracks.samples.iter().map(|sample| sample.priority);
        shown.collect::<Vec<_>>()
    };
    assert_eq!(shown(false, true), [10_000]);
    assert_eq!(shown(true, true), [10_000, 20_000]);
    // Nothing else to show: the pose waits for another track.
    assert_eq!(shown(false, false), [20_000]);
}

#[test]
fn yielding_queues_one_successor_and_reports_replaced_waiters_once() {
    let mut tracks = AnimationTracks::default();
    tracks.play(5, actor(1, 1., true));
    tracks.play(5, actor(2, 1., true));
    tracks.play(5, actor(3, 2., true));
    assert_eq!(tracks.take_finished(), 1);
    assert_eq!(tracks.samples[0].clip_instance, 1);
    tracks.advance(0.5);
    assert_eq!(tracks.take_finished(), 0);
    tracks.advance(0.125);
    assert_eq!(tracks.take_finished(), 1);
    assert_eq!(tracks.samples[0].clip_instance, 3);
    assert_eq!(tracks.samples[0].seconds, 0.25);
    tracks.advance(0.25);
    assert_eq!(tracks.take_finished(), 1);
    tracks.advance(1.);
    assert_eq!(tracks.take_finished(), 0);
    tracks.hold(5, key(4));
    assert_eq!(tracks.take_finished(), 0);
    assert_eq!(tracks.samples[0].seconds, 0.);
}

#[test]
fn pose_and_stop_cancel_both_running_and_queued_controllers() {
    let mut tracks = AnimationTracks::default();
    tracks.play(5, actor(1, 1., true));
    tracks.play(5, actor(2, 1., true));
    tracks.hold(5, key(4));
    assert_eq!(tracks.take_finished(), 2);
    tracks.play(5, actor(6, 1., true));
    assert_eq!(tracks.samples[0].clip_instance, 4);
    tracks.advance(0.125);
    assert_eq!(tracks.samples[0].clip_instance, 6);
    tracks.play(8, actor(8, 1., true));
    tracks.cancel_playback();
    assert_eq!(tracks.take_finished(), 2);
    assert_eq!(tracks.take_finished(), 0);
}

#[test]
fn missing_clip_cannot_contribute_an_evaluation_node() {
    let mut tracks = AnimationTracks::default();
    tracks.hold(5, key(8));
    let mut missing = actor(1, 1., true);
    missing.duration = None;
    tracks.play(5, missing);
    tracks.advance(0.);
    assert!(!tracks.has(5));
    assert!(tracks.samples.is_empty());
    tracks.advance(1.);
    assert_eq!(tracks.take_finished(), 0);
    tracks.stop(5);
    assert_eq!(tracks.take_finished(), 1);
}

#[test]
fn non_positive_scale_does_not_advance_and_explicit_loops_keep_the_endpoint() {
    for speed in [0., -1.] {
        let mut tracks = AnimationTracks::default();
        tracks.play(4, actor(3, speed, true));
        tracks.advance(0.25);
        assert_eq!(tracks.samples[0].seconds, 0.);
        assert_eq!(tracks.take_finished(), 1);
    }
    let mut tracks = AnimationTracks::default();
    let mut looping = actor(1, 1., false);
    looping.rounds.asked = 0;
    tracks.play(4, looping);
    tracks.advance(0.5);
    assert_eq!(tracks.samples[0].seconds, 0.5);
    tracks.advance(0.25);
    assert_eq!(tracks.samples[0].seconds, 0.25);
    tracks.stop(4);
    assert!(!tracks.has(4));
    assert!(tracks.samples.is_empty());
}

#[test]
fn mounted_clip_advances_and_notifies_managed_code_outside_the_world_lock() -> anyhow::Result<()> {
    use crate::saved_native_reader::{SavedNativeReader, TEST_WORLD};
    use oh_dbpf::{Package, PackageWriter};
    use oh_world::native_objects::{NativeObjectState, NativeObjects};
    use std::sync::atomic::{AtomicI32, AtomicU64, Ordering};

    static FINISHED: AtomicU64 = AtomicU64::new(0);
    static ANSWER: AtomicI32 = AtomicI32::new(1);
    extern "system" fn register(_: *mut c_void) -> i32 {
        1
    }
    extern "system" fn finish(guid: u64) -> i32 {
        if READERS.try_lock().is_err() {
            return 0;
        }
        FINISHED.store(guid, Ordering::Release);
        ANSWER.load(Ordering::Acquire)
    }

    let _guard = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let guid = 0xfedc_ba98_7654_3210;
    let clip = key(0x1111_2222_3333_4444);
    let named = Tgi {
        type_id: oh_formats::types::CLIP,
        group: 1 << 27,
        instance: crate::clip_ids::clip_instance_from_name("a_fixture_x").unwrap(),
    };
    let mut writer = PackageWriter::new();
    writer.add(clip_key(clip), &resource(5, 0.125), true)?;
    writer.add(named, &resource(5, 0.125), true)?;
    let data = Arc::new(Package::from_bytes(writer.finish()?)?);
    let _overlay = crate::save_resource_scope::mount_saved_world(data, None, None)?;
    let resolved = crate::clip_ids::named_instance(Some("a_fixture_x".into()));
    assert_eq!(resolved, named.instance);
    assert_eq!(crate::clip_ids::clip_exists(resolved, named.group), 1);
    assert_eq!(crate::clip_ids::clip_exists(resolved, 0), 0);
    assert_eq!(
        crate::clip_ids::clip_exists(resolved ^ (1 << 63), named.group),
        0
    );
    let world = NativeObjects::from_saved([NativeObjectState {
        guid,
        group: 13,
        group_origin: [0.; 3],
        group_heading: 0.,
        destination_frame: None,
        spatial: Default::default(),
        sacs: false,
        audio: false,
        lighting_dimmer: None,
        catalog: None,
        preset: None,
        visual: None,
        slot_resource: None,
        managed_record: None,
        location: None,
        transform: None,
    }])?;
    let _mount = SavedNativeReader::mount(world, [], vec![], 13, vec![], Default::default(), None)?;
    let replace_owner = |animation| {
        READERS
            .lock()
            .unwrap()
            .active
            .as_mut()
            .unwrap()
            .components
            .insert(guid, SavedComponents::created_sim(key(12), animation));
    };
    let bytes = key_bytes(Some(clip));
    replace_owner(false);
    play_animation(guid, 10_000, bytes, 1., false);
    assert_eq!(super::super::has_animation(guid, 10_000), 0);
    replace_owner(true);
    assert_eq!(
        oh_animation_enable_finished(Some(register), Some(finish)),
        1
    );
    set_finished_callback(std::ptr::null_mut());
    play_animation(guid, 10_000, bytes, 2., true);
    assert_eq!(super::super::has_animation(guid, 10_000), 1);
    assert!(advance(0.125, 0.));
    let samples = || {
        READERS.lock().unwrap().active.as_ref().unwrap().components[&guid]
            .samples()
            .unwrap()
    };
    let before = samples();
    assert_eq!(before[0].seconds, 0.25);
    assert_eq!(before[0].clip_group, clip.group);
    assert_eq!(before[0].clip_instance, clip.instance);
    assert_eq!(FINISHED.load(Ordering::Acquire), 0);
    assert!(advance(0.25, 0.));
    assert_eq!(FINISHED.swap(0, Ordering::AcqRel), guid);
    assert_eq!(before[0].seconds, 0.25);
    assert_eq!(samples()[0].seconds, 0.75);
    assert!(advance(0.1, 0.));
    assert_eq!(FINISHED.load(Ordering::Acquire), 0);
    play_animation(guid, 10_000, bytes, 1., true);
    super::super::play_pose(guid, 10_000, bytes);
    assert_eq!(FINISHED.load(Ordering::Acquire), guid);
    assert!(matches!(
        with_components(guid, |components| {
            components.animation_mut().unwrap().start(clip, 7, 1., true)
        }),
        Known::Saved(true)
    ));
    assert!(advance(0.75, 0.));
    assert_eq!(samples()[0].seconds, 0.25);
    assert_eq!(samples()[1].seconds, 0.);

    // Stopping the entire object must wake a yielding request exactly once
    // even if both active and queued tracks refer to the same resource.
    FINISHED.store(0, Ordering::Release);
    play_animation(guid, 7, bytes, 1., true);
    super::super::stop_all_animation(guid);
    assert_eq!(FINISHED.swap(0, Ordering::AcqRel), guid);
    assert!(samples().is_empty());
    super::super::stop_all_animation(guid);
    assert_eq!(FINISHED.load(Ordering::Acquire), 0);
    // A handler that threw has run: the frame and the session go on. Only a
    // handler that was never reached is an unsupported call.
    for (answer, unsupported) in [(crate::callback::SCRIPT_FAULT, 0), (0, 1)] {
        ANSWER.store(answer, Ordering::Release);
        play_animation(guid, 7, bytes, 1., true);
        assert_eq!(advance(9., 0.), unsupported == 0);
        play_animation(guid, 7, bytes, 1., true);
        super::super::stop_all_animation(guid);
        let calls = READERS
            .lock()
            .unwrap()
            .active
            .as_ref()
            .unwrap()
            .unimplemented
            .len();
        assert_eq!(calls, unsupported);
    }
    ANSWER.store(1, Ordering::Release);
    READERS
        .lock()
        .unwrap()
        .active
        .as_mut()
        .unwrap()
        .unimplemented
        .clear();
    drive_jazz(guid, named)?;
    Ok(())
}

fn drive_jazz(guid: u64, clip: Tgi) -> anyhow::Result<()> {
    use crate::saved_native_reader::{
        enter_sacs_state, has_pending_sacs, sacs::request_state, update_sacs,
    };
    use crate::saved_sacs::SavedDriver;
    use oh_formats::save_native::sacs::{Action, ClipSource, GraphDefinitions, State};
    let mask = Tgi {
        type_id: oh_formats::types::TRACK_MASK,
        group: 6,
        instance: 765,
    };
    let enter = State {
        flags: 3,
        successors: vec![2],
        overlay: 6,
        roots: Vec::new(),
        nodes: Default::default(),
    };
    let play = State {
        flags: 1,
        successors: vec![1],
        overlay: 6,
        roots: vec![8],
        nodes: [(
            8,
            Action::Animate {
                ik: Default::default(),
                actor: Some(4),
                clip: Some(ClipSource::Template("a_{AnimClipName}_x".into())),
                mask: Some(mask),
                flags: 5,
                priority: 11,
                blend: [0; 2],
                speed: 2f32.to_bits(),
                links: vec![],
            },
        )]
        .into(),
    };
    let graph = GraphDefinitions {
        flags: 0,
        clip_names: Default::default(),
        name: 1,
        actors: [4].into(),
        parameters: [(0x5e51_f1a1, 0), (0xa4b4_7a06, 2)].into(),
        states: [1, 2].into(),
        transitions: [(1, enter), (2, play)].into(),
        priority: 10000,
        overlay: 2,
        empty_states: [1].into(),
        play_states: Default::default(),
    };
    let mut driver = SavedDriver::new_runtime(key(1), Arc::new(graph), -2);
    driver.set_actor(4, guid);
    let handle = 0x2000_0001;
    READERS
        .lock()
        .unwrap()
        .active
        .as_mut()
        .unwrap()
        .runtime_drivers
        .insert(handle, driver);
    crate::saved_native_reader::sacs::set_text(
        handle,
        0x5e51_f1a1,
        Some("fixture".encode_utf16().collect()),
    );
    enter_sacs_state(handle, 4, 1);
    assert_eq!(update_sacs(), 1);
    assert!(!has_pending_sacs());
    assert_eq!(request_state(handle, 4, 2, 0x40, 0, 0, 0), 0);
    assert_eq!(super::super::has_animation(guid, 11), 0);
    assert_eq!(update_sacs(), 1);
    assert_eq!(super::super::has_animation(guid, 11), 1);
    assert!(advance(0.125, 0.));
    assert!(has_pending_sacs());
    let sample = || {
        READERS.lock().unwrap().active.as_ref().unwrap().components[&guid]
            .samples()
            .unwrap()[0]
    };
    assert_eq!(sample().seconds, 0.25);
    assert_eq!(sample().clip_group, clip.group);
    assert_eq!(sample().clip_instance, clip.instance);
    assert_eq!(sample().mask.key(), Some(mask));
    assert!(advance(0.25, 0.));
    assert_eq!(update_sacs(), 1);
    assert!(!has_pending_sacs());
    assert_eq!(request_state(handle, 4, 1, 0x200, 0, 0, 0), 0);
    assert_eq!(request_state(handle, 4, 2, 0x200, 0, 0, 0), 0);
    // The new clip follows the last instant of the one before it.
    assert_eq!(sample().seconds, 0.75);
    assert!(advance(0.125, 0.));
    assert_eq!(sample().seconds, 0.25);
    assert!(has_pending_sacs());
    play_animation(guid, 11, key_bytes(Some(clip)), 1., false);
    assert_eq!(update_sacs(), 1);
    assert!(!has_pending_sacs());
    assert!(advance(0.125, 0.));
    assert_eq!(sample().seconds, 0.125);
    assert_eq!(sample().mask.key(), None);
    assert!(READERS
        .lock()
        .unwrap()
        .active
        .as_ref()
        .unwrap()
        .unimplemented
        .is_empty());
    Ok(())
}

fn walk_samples(t: f32) -> [SimSampleV1; 2] {
    [2, 3].map(|id| SimSampleV1 {
        priority: ROUTE_PRIORITY,
        clip_instance: id,
        seconds: t,
        weight: 0.5,
        ..Default::default()
    })
}

#[test]
fn root_motion_publishes_one_clock_and_preserves_the_other_tracks() {
    let mut tracks = AnimationTracks::default();
    tracks.hold(3, key(1));
    tracks.play(ROUTE_PRIORITY, actor(4, 1., true));
    tracks.hold(ROUTE_PRIORITY + 1, key(5));
    tracks.route_samples(6, &walk_samples(0.1));
    assert_eq!(tracks.take_finished(), 1);
    let initial = Arc::clone(&tracks.samples);
    assert_eq!(&initial[1..3], &walk_samples(0.1));
    tracks.play(ROUTE_PRIORITY, actor(9, 1., true));
    tracks.advance(0.125);
    tracks.route_samples(6, &walk_samples(0.2));
    tracks.advance(0.125);
    assert_eq!(tracks.take_finished(), 0);
    assert_eq!(tracks.samples.len(), 4);
    assert_eq!(tracks.samples[0].clip_instance, 1);
    assert_eq!(tracks.samples[3].clip_instance, 5);
    assert_eq!(&tracks.samples[1..3], &walk_samples(0.2));
    assert_eq!(&initial[1..3], &walk_samples(0.1));
    tracks.release_route(6);
    tracks.advance(0.125);
    assert_eq!(tracks.samples.len(), 3);
    assert_eq!(tracks.samples[1].clip_instance, 9);
    assert_eq!(tracks.samples[1].seconds, 0.125);
}

#[test]
fn cancellation_removes_the_route_token_and_late_release_does_not_hit_a_replacement() {
    let mut tracks = AnimationTracks::default();
    tracks.route_samples(1, &walk_samples(0.1));
    tracks.route_samples(2, &walk_samples(0.2));
    tracks.release_route(1);
    assert!(tracks.owns_route(2));
    tracks.hold(ROUTE_PRIORITY, key(7));
    assert!(!tracks.owns_route(2));
    tracks.release_route(2);
    assert_eq!(tracks.samples[0].clip_instance, 7);
    tracks.route_samples(3, &walk_samples(0.3));
    tracks.stop_all();
    assert!(!tracks.owns_route(3));
    assert!(tracks.samples.is_empty());
}
