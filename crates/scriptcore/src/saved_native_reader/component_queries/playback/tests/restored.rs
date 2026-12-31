//! A save in the middle of an animation: what it says of the tracks, and how
//! they play on after loading it.

use super::super::save::{Lost, Owner};
use super::*;
use crate::save_resource_scope::{mount_saved_world, SavedWorldMount};
use crate::saved_native_reader::component_queries::transform;
use crate::saved_native_reader::TEST_WORLD;
use crate::saved_sacs::{EventNames, RestoredClip};
use oh_formats::lot::{animation::AnimationState, ANIMATION_COMPONENT};
use std::sync::MutexGuard;

const OWNER: Owner = Owner {
    guid: 77,
    sim: false,
    clock: false,
};
/// A component without a rig and without tracks.
pub(super) const EMPTY: &[u8] = &[1, 0, 0];

pub(super) type World = (SavedWorldMount, MutexGuard<'static, ()>);

/// Clips 1 to 8 of half a second with events 10, 11 and 12. Clip 9 has no
/// frames.
pub(super) fn clips() -> anyhow::Result<World> {
    use oh_dbpf::{Package, PackageWriter};
    let guard = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut writer = PackageWriter::new();
    let bytes = resource_with_events(5, 0.125, &[(10, 0.), (11, 0.25), (12, 0.5)]);
    for instance in 1..=8 {
        writer.add(clip_key(key(instance)), &bytes, true)?;
    }
    writer.add(clip_key(key(9)), &resource(0, 0.125), true)?;
    let moving = root::tests::onto_the_bed();
    writer.add(clip_key(key(10)), &moving, true)?;
    let package = Arc::new(Package::from_bytes(writer.finish()?)?);
    Ok((mount_saved_world(package, None, None)?, guard))
}

fn save(tracks: &AnimationTracks, record: &[u8]) -> (Vec<u8>, Lost) {
    let mut lost = Lost::default();
    let written = tracks.written(OWNER, record, &mut lost).unwrap();
    (written.unwrap_or_else(|| record.to_vec()), lost)
}

pub(super) fn load(record: &[u8]) -> AnimationTracks {
    let saved = crate::saved_world_objects::tests::recorded(&[(ANIMATION_COMPONENT, 7, record)]);
    let mut components = SavedComponents::from_saved(&saved.unwrap());
    std::mem::take(components.animation_mut().unwrap())
}

/// Clips wait behind one another, and a stop after them: a load plays all in
/// the same order.
#[test]
fn a_save_keeps_everything_that_waits() -> anyhow::Result<()> {
    let _world: World = clips()?;
    let mut t = AnimationTracks::default();
    t.play(4, Actor::load(key(1), 1., false)?);
    t.mark_interruptible(4, false);
    for id in [2, 3, 5] {
        let mut waiting = Actor::load(key(id), 1., false)?;
        waiting.paced = false;
        t.queue_sacs(4, waiting, Turn::UnlessYielding, Arc::default());
    }
    t.stop_in_turn(4, Turn::Last);
    t.advance(0.125);
    let (record, mut loaded) = reloaded(&t);
    assert_eq!(save(&load(&record), &record).0, record);
    loaded.resume_clips();
    let mut seen = Vec::new();
    for _ in 0..20 {
        for t in [&mut t, &mut loaded] {
            t.advance(0.125);
            seen.push(t.samples.first().map(|sample| sample.clip_instance));
        }
        let again = save(&loaded, &record).0;
        assert_eq!(load(&again).samples.len(), loaded.samples.len());
    }
    assert!(seen.chunks(2).all(|both| both[0] == both[1]), "{seen:?}");
    seen.dedup();
    assert_eq!(seen, [Some(1), Some(2), Some(3), Some(5), None]);
    assert!(!t.has(4) && !loaded.has(4));
    Ok(())
}

/// Saves without losses and loads the result.
fn reloaded(tracks: &AnimationTracks) -> (Vec<u8>, AnimationTracks) {
    let (record, lost) = save(tracks, EMPTY);
    assert_eq!(lost, Lost::default());
    let tracks = load(&record);
    (record, tracks)
}

fn shown(tracks: &AnimationTracks) -> Vec<(u32, u64, f32)> {
    let samples = tracks.samples.iter();
    samples
        .map(|s| (s.priority, s.clip_instance, s.seconds))
        .collect()
}

fn heard(tracks: &mut AnimationTracks) -> Vec<u32> {
    let events = tracks.take_clip_events(9).into_iter();
    events
        .filter_map(|event| match event.action {
            ClipAction::Script { id, .. } => Some(id),
            _ => None,
        })
        .collect()
}

fn driven(ticket: &Arc<ActiveClip>, instance: u64) -> Actor {
    let driver = Some((Listener::Live(7), &**ticket));
    Actor::load_for(driver, key(instance), 1., false).unwrap()
}

#[test]
fn a_yielding_clip_plays_on_and_wakes_its_script_at_its_own_end() -> anyhow::Result<()> {
    let _world = clips()?;
    let mut tracks = AnimationTracks::default();
    tracks.play(10_000, Actor::load(key(1), 0.5, true)?);
    tracks.advance(0.5);
    let (_, mut tracks) = reloaded(&tracks);
    assert_eq!(shown(&tracks), [(10_000, 1, 0.25)]);
    tracks.resume_clips();
    assert_eq!(shown(&tracks), [(10_000, 1, 0.25)]);
    tracks.advance(0.25);
    assert_eq!(shown(&tracks), [(10_000, 1, 0.375)]);
    assert_eq!(tracks.take_finished(), 0);
    tracks.advance(0.5);
    assert_eq!(tracks.take_finished(), 1);
    // One more save, before the track has noticed the end: nobody sleeps now.
    let mut ended = reloaded(&tracks).1;
    assert_eq!(shown(&ended), [(10_000, 1, 0.5)]);
    ended.resume_clips();
    assert!(ended.playback.tracks.is_empty());
    tracks.advance(5.);
    assert_eq!(tracks.take_finished(), 0);
    Ok(())
}

#[test]
fn a_queued_clip_starts_after_the_restored_one() -> anyhow::Result<()> {
    let _world = clips()?;
    let mut tracks = AnimationTracks::default();
    for instance in [1, 2] {
        tracks.play(5, Actor::load(key(instance), 1., true)?);
    }
    tracks.advance(0.25);
    let (_, mut tracks) = reloaded(&tracks);
    tracks.resume_clips();
    tracks.advance(0.25);
    assert_eq!(shown(&tracks), [(5, 1, 0.5)]);
    tracks.advance(0.125);
    assert_eq!(shown(&tracks), [(5, 2, 0.125)]);
    assert_eq!(tracks.take_finished(), 1);
    // The held pose of the first clip gives way as well.
    let mut tracks = AnimationTracks::default();
    tracks.hold(5, key(3));
    tracks.play(5, Actor::load(key(4), 1., true)?);
    let (_, mut tracks) = reloaded(&tracks);
    tracks.resume_clips();
    assert_eq!(shown(&tracks), [(5, 3, 0.)]);
    tracks.advance(0.125);
    assert_eq!(shown(&tracks), [(5, 4, 0.125)]);
    Ok(())
}

/// The game repeats a clip by a count, where zero has no end.
#[test]
fn a_repeated_clip_goes_through_its_rounds_and_sends_their_events() -> anyhow::Result<()> {
    let _world = clips()?;
    let play = |asked: u32| -> anyhow::Result<AnimationTracks> {
        let ticket = Arc::new(ActiveClip::default());
        let mut clip = driven(&ticket, 1);
        clip.rounds.asked = asked;
        clip.rounds.played = 1;
        clip.rounds.before = 0.5;
        let mut tracks = AnimationTracks::default();
        tracks.queue_sacs(4, clip, Turn::AtOnce, Arc::clone(&ticket));
        tracks.advance(0.25);
        let mut tracks = reloaded(&tracks).1;
        let clip = RestoredClip {
            object: 77,
            serial: ticket.serial(),
            awaited: false,
            names: EventNames::default(),
        };
        assert!(tracks.adopt_clip(clip, Listener::Live(7)).is_some());
        Ok(tracks)
    };
    let mut twice = play(3)?;
    twice.advance(0.125);
    assert_eq!(heard(&mut twice), [0; 0]);
    twice.advance(0.25);
    assert_eq!(heard(&mut twice), [12, 10]);
    assert_eq!(shown(&twice), [(4, 1, 0.125)]);
    twice.advance(0.5);
    assert_eq!(heard(&mut twice), [11, 12]);
    twice.advance(0.5);
    assert_eq!(shown(&twice), [(4, 1, 0.625)]);
    assert_eq!(heard(&mut twice), [0; 0]);

    let mut endless = play(0)?;
    for _ in 0..40 {
        endless.advance(0.125);
    }
    assert_eq!(shown(&endless), [(4, 1, 0.25)]);
    Ok(())
}

/// A script sleeps for a clip that nobody can play any more. Its record goes
/// back into the next save untouched.
#[test]
fn a_clip_whose_resource_is_gone_wakes_its_script_and_keeps_its_record() -> anyhow::Result<()> {
    let _world = clips()?;
    let mut tracks = AnimationTracks::default();
    tracks.play(5, actor(99, 1., true));
    tracks.advance(0.125);
    let (record, mut tracks) = reloaded(&tracks);
    tracks.resume_clips();
    tracks.advance(0.125);
    assert_eq!(tracks.take_finished(), 1);
    assert_eq!(shown(&tracks), [(5, 99, 0.125)]);
    assert_eq!(save(&tracks, &record), (record, Lost::default()));
    Ok(())
}

/// A held pose has no motion, so only its sample names the missing clip.
/// Without the clip there is nothing to evaluate, but the record stays.
#[test]
fn a_saved_pose_whose_clip_is_gone_shows_nothing_and_keeps_its_record() -> anyhow::Result<()> {
    let _world = clips()?;
    let mut tracks = AnimationTracks::default();
    tracks.hold(5, key(1));
    tracks.hold(10_000, key(99));
    let (record, mut tracks) = reloaded(&tracks);
    tracks.resume_clips();
    assert_eq!(shown(&tracks), [(5, 1, 0.), (10_000, 99, 0.)]);
    tracks.drop_absent_poses(|clip| clip.instance == 99);
    assert_eq!(shown(&tracks), [(5, 1, 0.)]);
    assert_eq!(save(&tracks, &record), (record, Lost::default()));
    Ok(())
}

/// A mod can put a clip without frames in place of the saved one.
#[test]
fn a_saved_clip_that_has_lost_its_frames_ends_at_once() -> anyhow::Result<()> {
    let _world = clips()?;
    let mut tracks = AnimationTracks::default();
    tracks.play(5, actor(9, 1., true));
    tracks.advance(0.25);
    let (record, mut tracks) = reloaded(&tracks);
    tracks.resume_clips();
    assert_eq!(save(&tracks, &record).1, Lost::default());
    tracks.advance(0.125);
    assert_eq!(tracks.take_finished(), 1);
    // The ended clip goes into the next save as a pose.
    let (record, mut tracks) = reloaded(&tracks);
    assert!(AnimationState::parse(&record)?.motions().is_empty());
    tracks.resume_clips();
    tracks.advance(0.125);
    assert!(tracks.playback.tracks.is_empty());
    Ok(())
}

/// A clip that a call replaces before the first frame ends for its script.
#[test]
fn a_saved_clip_replaced_at_once_wakes_its_script_once() -> anyhow::Result<()> {
    let _world = clips()?;
    let mut tracks = AnimationTracks::default();
    tracks.play(5, Actor::load(key(1), 1., true)?);
    let saved = reloaded(&tracks).0;
    let replace: [fn(&mut AnimationTracks); 3] = [
        |t| t.hold(5, key(2)),
        |t| t.stop(5),
        AnimationTracks::stop_all,
    ];
    for replace in replace {
        let mut tracks = load(&saved);
        replace(&mut tracks);
        assert_eq!(tracks.take_finished(), 1);
        tracks.resume_clips();
        tracks.advance(5.);
        assert_eq!(tracks.take_finished(), 0);
    }
    Ok(())
}

#[test]
fn a_driver_gets_its_saved_clip_back_with_the_rest_of_its_events() -> anyhow::Result<()> {
    let _world = clips()?;
    let ticket = Arc::new(ActiveClip {
        mask: Some(Tgi {
            type_id: oh_formats::types::TRACK_MASK,
            ..key(42)
        }),
        mirrored: true,
        holds_pose: true,
        ..ActiveClip::default()
    });
    let mut tracks = AnimationTracks::default();
    tracks.queue_sacs(4, driven(&ticket, 1), Turn::AtOnce, Arc::clone(&ticket));
    tracks.advance(0.25);
    assert_eq!(heard(&mut tracks), [10, 11]);
    let (_, mut tracks) = reloaded(&tracks);
    let clip = |serial| RestoredClip {
        object: 77,
        serial,
        awaited: true,
        names: EventNames::default(),
    };
    assert!(tracks
        .adopt_clip(clip(ticket.serial() + 1000), Listener::Live(7))
        .is_none());
    let (priority, adopted) = tracks
        .adopt_clip(clip(ticket.serial()), Listener::Live(7))
        .unwrap();
    assert_eq!(priority, 4);
    assert_eq!(adopted.serial(), ticket.serial());
    assert_eq!(
        (adopted.mask, adopted.mirrored, adopted.holds_pose),
        (ticket.mask, true, true)
    );
    assert!(adopted.started());
    assert_eq!(tracks.samples[0].mask.key(), ticket.mask);
    assert_eq!(tracks.samples[0].mirror, 1);
    assert_eq!(heard(&mut tracks), [0; 0]);
    tracks.advance(0.25);
    assert_eq!(heard(&mut tracks), [12]);
    assert!(adopted.end.reached());
    // New controllers never take the number of a restored one.
    assert!(ActiveClip::default().serial() > ticket.serial());
    Ok(())
}

/// Here a looping state starts its clip anew, so the driver has to hear the
/// end of a round that the game would repeat for ever.
#[test]
fn an_endless_clip_ends_for_the_driver_that_waits_for_it() -> anyhow::Result<()> {
    let _world = clips()?;
    let ticket = Arc::new(ActiveClip::default());
    let mut clip = driven(&ticket, 1);
    clip.rounds.asked = 0;
    let mut tracks = AnimationTracks::default();
    tracks.queue_sacs(4, clip, Turn::AtOnce, Arc::clone(&ticket));
    let mut tracks = reloaded(&tracks).1;
    let clip = RestoredClip {
        object: 77,
        serial: ticket.serial(),
        awaited: true,
        names: EventNames::default(),
    };
    let (_, adopted) = tracks.adopt_clip(clip, Listener::Live(7)).unwrap();
    tracks.advance(0.5);
    assert!(adopted.end.reached());
    Ok(())
}

/// A script stops the controller by the number it got before the save.
#[test]
fn random_clips_keep_their_number_and_their_choices() -> anyhow::Result<()> {
    let _world = clips()?;
    let choices = [(clip_key(key(1)), 0.5, 0.), (clip_key(key(2)), 1., 0.25)];
    let sequence = random::Sequence::restored(4321, false, &choices);
    let mut tracks = AnimationTracks::default();
    let track = Track {
        random: Some(Box::new(sequence)),
        ..Track::default()
    };
    tracks.playback.install(17_500, track);
    tracks.occupied.insert(17_500);
    tracks.advance(0.125);
    let (record, mut tracks) = reloaded(&tracks);
    tracks.resume_clips();
    let random = tracks.playback.tracks[&17_500].random.as_ref().unwrap();
    assert_eq!((random.id, random.stopping), (4321, false));
    assert_eq!(random.clips(), choices);
    assert!(!shown(&tracks).is_empty());
    tracks.advance(0.125);
    // Nothing in the record depends on the clip that plays.
    assert_eq!(save(&tracks, &record), (record.clone(), Lost::default()));
    let track = tracks.playback.tracks.get_mut(&17_500).unwrap();
    track.random.as_mut().unwrap().stopping = true;
    let stopped = save(&tracks, &record).0;
    assert_ne!(stopped, record);
    let motions = AnimationState::parse(&stopped)?.motions();
    assert!(matches!(
        &motions[0].motion,
        TrackMotion::RandomClip {
            serial: 4321,
            stopping: true,
            ..
        }
    ));
    Ok(())
}

/// `IdleManager` stops its controller and forgets the number. A stop that
/// comes before the first frame must not get lost.
#[test]
fn a_saved_random_controller_can_be_stopped_before_the_first_frame() -> anyhow::Result<()> {
    let _world = clips()?;
    let mut tracks = AnimationTracks::default();
    let track = Track {
        random: Some(Box::new(random::Sequence::restored(
            4323,
            false,
            &[(clip_key(key(1)), 1., 0.)],
        ))),
        ..Track::default()
    };
    tracks.playback.install(17_500, track);
    tracks.occupied.insert(17_500);
    tracks.advance(0.125);
    let saved = reloaded(&tracks).0;
    for (number, stops) in [(4323, true), (4324, false)] {
        let mut tracks = load(&saved);
        tracks.stop_random(17_500, number);
        for _ in 0..8 {
            tracks.advance(0.25);
        }
        assert_eq!(tracks.occupied.contains(&17_500), !stops);
        assert_eq!(shown(&tracks).is_empty(), stops);
    }
    Ok(())
}

/// The record of the old clip says nothing about a new one that happens to
/// have its number.
#[test]
fn a_new_clip_with_the_number_of_a_saved_one_gets_its_own_record() -> anyhow::Result<()> {
    let _world = clips()?;
    let clip = |instance| {
        let ticket = Arc::new(ActiveClip::restored(4400, None, false, false));
        let mut tracks = AnimationTracks::default();
        tracks.queue_sacs(4, driven(&ticket, instance), Turn::AtOnce, ticket);
        tracks.advance(0.25);
        tracks
    };
    let old = save(&clip(1), EMPTY).0;
    let new = save(&clip(2), &old).0;
    let mut loaded = load(&new);
    loaded.resume_clips();
    assert_eq!(shown(&loaded), [(4, 2, 0.25)]);
    Ok(())
}

/// Drivers and scripts know a controller by its number, so a new one must not
/// get the number of a saved one that stands still.
#[test]
fn the_numbers_of_saved_clips_that_stand_still_are_not_given_again() -> anyhow::Result<()> {
    use oh_formats::lot::animation::{AnimationTrack, Link, LinkSettings};
    let _world = clips()?;
    let ticket = Arc::new(ActiveClip::default());
    let mut tracks = AnimationTracks::default();
    tracks.queue_sacs(4, driven(&ticket, 1), Turn::AtOnce, Arc::clone(&ticket));
    let record = save(&tracks, EMPTY).0;
    let high = ticket.serial() + 1_000_000;
    let mut state = AnimationState::parse(&record)?;
    let root = state.tracks.as_ref().unwrap()[0].root.as_ref().unwrap();
    let link = root.link(ticket.serial(), clip_key(key(1))).unwrap();
    let mut clip = *link.controller.clone().unwrap();
    clip.serial = high;
    // At speed zero the clip stays in its record and is not taken up.
    let still = Link::new(clip.scaled(1, 0., 1.), LinkSettings::default());
    state.tracks = Some(vec![AnimationTrack::new(4, 2, None, Some(still), None)]);
    assert!(state.motions().is_empty());
    load(&state.to_bytes());
    assert!(ActiveClip::default().serial() > high);
    Ok(())
}

/// The record of a save is touched only where something moved.
#[test]
fn untouched_tracks_are_written_back_byte_for_byte() -> anyhow::Result<()> {
    let _world = clips()?;
    let ticket = Arc::new(ActiveClip::default());
    let mut tracks = AnimationTracks::default();
    tracks.queue_sacs(4, driven(&ticket, 1), Turn::AtOnce, Arc::clone(&ticket));
    tracks.hold(5, key(2));
    tracks.play(6, Actor::load(key(3), 2., false)?);
    tracks.play(7, Actor::load(key(4), 1., false)?);
    tracks.advance(0.125);
    // The clip on track 6 is over and holds its pose.
    tracks.advance(0.25);
    tracks.advance(0.0625);
    let (record, mut tracks) = reloaded(&tracks);
    assert_eq!(tracks.written(OWNER, &record, &mut Lost::default())?, None);
    tracks.resume_clips();
    assert_eq!(tracks.written(OWNER, &record, &mut Lost::default())?, None);

    tracks.advance(0.03125);
    let after = save(&tracks, &record).0;
    assert_eq!(after.len(), record.len());
    let [before, after] = [&record, &after].map(|bytes| AnimationState::parse(bytes).unwrap());
    let [before, after] = [before.tracks.unwrap(), after.tracks.unwrap()];
    let changed: Vec<_> = before
        .iter()
        .zip(&after)
        .filter_map(|(old, new)| (old != new).then_some(new.priority))
        .collect();
    assert_eq!(changed, [4, 7]);

    // A stopped track leaves its place, a new one does not touch the rest.
    tracks.stop(5);
    tracks.play(8, Actor::load(key(5), 1., false)?);
    let last = save(&tracks, &record).0;
    let last = AnimationState::parse(&last)?.tracks.unwrap();
    assert_eq!(
        last.iter()
            .map(|t| (t.priority, t.root.is_some()))
            .collect::<Vec<_>>(),
        [(4, true), (5, false), (6, true), (7, true), (8, true)]
    );
    assert_eq!(last[2], before[2]);
    Ok(())
}

/// The game reads the clip of a wait that has ended as a pose it can hold.
#[test]
fn an_ended_clip_and_a_pose_are_saved_as_poses() -> anyhow::Result<()> {
    let _world = clips()?;
    let mut tracks = AnimationTracks::default();
    tracks.hold(5, key(2));
    tracks.play(6, Actor::load(key(3), 1., false)?);
    tracks.advance(0.6);
    let (record, tracks) = reloaded(&tracks);
    assert_eq!(shown(&tracks), [(5, 2, 0.), (6, 3, 0.5)]);
    assert!(AnimationState::parse(&record)?.motions().is_empty());
    Ok(())
}

/// Nothing of a walk or a jump may stop a save. The pose goes in, and the
/// log names the rest.
#[test]
fn what_a_record_cannot_hold_leaves_its_pose_and_is_named() -> anyhow::Result<()> {
    let _world = clips()?;
    let mut tracks = AnimationTracks::default();
    tracks.route_samples(6, &walk_samples(0.1));
    tracks.play(3, Actor::load(key(1), 1., false)?);
    let (record, lost) = save(&tracks, EMPTY);
    assert_eq!(
        lost.into_iter().collect::<Vec<_>>(),
        [("a walk along a route", 1)]
    );
    let tracks = load(&record);
    let mut priorities: Vec<_> = tracks.occupied.iter().copied().collect();
    priorities.sort_unstable();
    assert_eq!(priorities, [3, ROUTE_PRIORITY]);
    assert_eq!(shown(&tracks)[1].2, 0.1);
    Ok(())
}

#[test]
fn clock_hands_and_moving_bones_are_saved() -> anyhow::Result<()> {
    let _world = clips()?;
    let clock = Owner {
        clock: true,
        ..OWNER
    };
    let tracks = AnimationTracks::default();
    let record = tracks.written(clock, EMPTY, &mut Lost::default())?.unwrap();
    assert_eq!(AnimationState::parse(&record)?.standing(), ["Time"]);
    assert_eq!(
        load(&record).written(clock, &record, &mut Lost::default())?,
        None
    );

    let tracks = AnimationTracks {
        occupied: [transform::PRIORITY].into(),
        transform: Some(Box::new(transform::moving(7, [1., 2., 3.]))),
        ..AnimationTracks::default()
    };
    let (record, mut loaded) = reloaded(&tracks);
    // Without the rig the bones stay in the record.
    loaded.resume_transform(None);
    assert!(loaded.transform.is_none());
    assert_eq!(loaded.written(OWNER, &record, &mut Lost::default())?, None);
    let moves = load(&record).playback.saved_transform(transform::PRIORITY);
    assert_eq!(moves.unwrap(), tracks.transform.as_ref().unwrap().moves());
    Ok(())
}

/// Every Animation record of a save of the game, taken up by its tracks and
/// written again before anything moved. All clips are found, but they are
/// stand-ins: the test needs no installed game.
#[test]
#[ignore = "requires the .nhd files of any saves in OPENHOOD_TEST_NHD, separated like PATH"]
fn records_of_the_game_are_written_back_byte_for_byte() -> anyhow::Result<()> {
    use oh_dbpf::{Package, PackageWriter};
    use oh_formats::{lot, types};
    let _guard = TEST_WORLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let paths = std::env::var_os("OPENHOOD_TEST_NHD").expect("OPENHOOD_TEST_NHD");
    let mut records = Vec::new();
    for path in std::env::split_paths(&paths) {
        let package = Package::open(&path)?;
        let objects = package.entries().iter();
        for entry in objects.filter(|e| (e.tgi.type_id, e.tgi.group) == (types::LOT_OBJECTS, 0)) {
            let key = Tgi {
                type_id: types::LOT_KEYS,
                group: 0x00f0_b54d,
                instance: entry.tgi.instance,
            };
            let keys = package.entries().iter().find(|e| e.tgi == key).unwrap();
            let keys = package.read(keys)?;
            let bytes = package.read(entry)?;
            let keys = lot::parse_key_table(&keys)?;
            lot::parse_placements(&bytes)?.read_record_parts(&keys, |row, parts| {
                let parts = row.prefix.components.iter().zip(parts);
                let parts = parts.filter(|(&kind, _)| kind == ANIMATION_COMPONENT);
                records.extend(parts.map(|(_, part)| part.to_vec()));
            })?;
        }
    }
    records.retain(|record| !AnimationState::parse(record).unwrap().motions().is_empty());
    let mut keys = BTreeSet::new();
    for record in &records {
        AnimationState::parse(record)?.visit(&mut |controller| match &controller.body {
            oh_formats::lot::animation::ControllerBody::Clip(clip) => {
                keys.insert(clip_key(clip.clip));
            }
            oh_formats::lot::animation::ControllerBody::RandomClip { clips, .. } => {
                keys.extend(clips.iter().map(|&(clip, ..)| clip_key(clip)));
            }
            _ => {}
        });
    }
    let mut writer = PackageWriter::new();
    for &key in &keys {
        writer.add(key, &resource_with_events(60_000, 0.125, &[(10, 0.)]), true)?;
    }
    let package = Arc::new(Package::from_bytes(writer.finish()?)?);
    let _resources = mount_saved_world(package, None, None)?;
    let mut changed = 0;
    let mut playing = 0;
    for record in &records {
        // The rig is a key of the lot, which the fixture does not have.
        let mut tracks = load(&[&EMPTY[..2], &record[2..]].concat());
        for resumed in [false, true] {
            if resumed {
                tracks.resume_clips();
                playing += tracks.playback.tracks.len();
            }
            let written = tracks.written(OWNER, record, &mut Lost::default())?;
            if let Some(written) = written {
                changed += 1;
                let [old, new] = [record, &written].map(|r| AnimationState::parse(r).unwrap());
                println!("{old:?}\n  became {new:?}");
            }
        }
    }
    println!(
        "{} records, {playing} moving tracks, {changed} changed",
        records.len()
    );
    assert!(playing > 0);
    assert_eq!(changed, 0);
    Ok(())
}
