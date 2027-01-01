//! The soft change from one clip of a track to the next.

use super::super::save::{Lost, Owner};
use super::restored::{clips, load, World, EMPTY};
use super::*;
use crate::saved_sacs::Change;

const WAITS: Turn = Turn::UnlessYielding;
const NOW: Turn = Turn::AtOnce;

fn ticket(change: Change) -> Arc<ActiveClip> {
    Arc::new(ActiveClip {
        change,
        ..ActiveClip::default()
    })
}

fn enter(seconds: f32) -> Change {
    Change {
        enter: seconds,
        ..Change::default()
    }
}

/// Clip `id` of half a second.
fn play(t: &mut AnimationTracks, id: u64, turn: Turn, change: Change) {
    let clip = Actor {
        paced: false,
        ..actor(id, 1., false)
    };
    t.queue_sacs(4, clip, turn, ticket(change));
}

/// What shows: clip, time and weight.
fn shown(t: &AnimationTracks) -> Vec<(u64, f32, f32)> {
    let samples = t.samples.iter().filter(|s| s.priority == 4);
    samples
        .map(|s| (s.clip_instance, s.seconds, s.weight))
        .collect()
}

#[test]
fn a_clip_with_a_length_takes_over_in_equal_steps_while_the_old_one_plays_on() {
    let mut t = AnimationTracks::default();
    play(&mut t, 11, NOW, Change::default());
    t.advance(0.125);
    play(&mut t, 12, NOW, enter(0.25));
    assert_eq!(shown(&t), [(12, 0., 0.), (11, 0.125, 1.)]);
    t.advance(0.0625);
    assert_eq!(shown(&t), [(12, 0.0625, 0.25), (11, 0.1875, 0.75)]);
    t.advance(0.125);
    assert_eq!(shown(&t), [(12, 0.1875, 0.75), (11, 0.3125, 0.25)]);
    t.advance(0.0625);
    assert_eq!(shown(&t), [(12, 0.25, 1.)]);
    assert!(t.playback.tracks[&4].fades.is_empty());
}

#[test]
fn a_clip_without_a_length_shows_at_once() {
    for flags in [NOW, WAITS] {
        let mut t = AnimationTracks::default();
        let yields = Change {
            yields: true,
            ..enter(0.25)
        };
        play(&mut t, 11, NOW, yields);
        // Nothing was there before the first clip.
        assert_eq!(shown(&t), [(11, 0., 1.)]);
        t.advance(0.125);
        play(&mut t, 12, flags, Change::default());
        assert_eq!(shown(&t), [(12, 0., 1.)]);
        // Nor does a script that plays a clip itself give one.
        play(&mut t, 13, NOW, enter(0.25));
        t.play(4, actor(14, 1., false));
        assert_eq!(shown(&t), [(14, 0., 1.)]);
    }
}

#[test]
fn a_change_during_a_change_goes_on_from_the_running_one() {
    let mut t = AnimationTracks::default();
    play(&mut t, 11, NOW, Change::default());
    play(&mut t, 12, NOW, enter(0.25));
    t.advance(0.125);
    play(&mut t, 13, NOW, enter(0.25));
    // The picture does not change with the request.
    assert_eq!(
        shown(&t),
        [(13, 0., 0.), (12, 0.125, 0.5), (11, 0.125, 0.5)]
    );
    t.advance(0.0625);
    assert_eq!(
        shown(&t),
        [
            (13, 0.0625, 0.25),
            (12, 0.1875, 0.5625),
            (11, 0.1875, 0.1875)
        ]
    );
    t.advance(0.0625);
    assert_eq!(shown(&t), [(13, 0.125, 0.5), (12, 0.25, 0.5)]);
    t.stop(4);
    assert_eq!(shown(&t), []);
}

#[test]
fn a_clip_that_waits_uses_no_more_than_the_rest_and_the_way_out_of_the_old_one() {
    // Where the old clip stands when the new one comes in, and for how long.
    let after = |old: Change, at: f32, turn| {
        let mut t = AnimationTracks::default();
        play(&mut t, 11, NOW, old);
        t.advance(at);
        play(&mut t, 12, turn, enter(0.25));
        for _ in 0..8 {
            if let Some(fade) = t.playback.tracks[&4].fades.first() {
                return Some((fade.clip.seconds, fade.seconds));
            }
            t.advance(0.);
            if t.playback.tracks[&4].fades.is_empty() {
                t.advance(0.125);
            }
        }
        None
    };
    let plain = Change::default();
    let leave = Change {
        leave: Some(0.125),
        ..plain
    };
    assert_eq!(after(plain, 0.125, WAITS), Some((0.25, 0.25)));
    assert_eq!(after(plain, 0.375, WAITS), Some((0.375, 0.125)));
    assert_eq!(after(leave, 0.125, WAITS), Some((0.375, 0.125)));
    assert_eq!(after(leave, 0.125, NOW), Some((0.125, 0.25)));
    // Nothing waits for a clip that yields, except in a round of a loop.
    let yields = Change {
        yields: true,
        ..leave
    };
    assert_eq!(after(yields, 0.125, WAITS), Some((0.125, 0.25)));
    assert_eq!(after(yields, 0.125, Turn::Last), Some((0.375, 0.125)));
}

#[test]
fn a_clip_no_package_has_does_not_hold_the_queue() {
    let mut t = AnimationTracks::default();
    let absent = Actor {
        duration: None,
        ..actor(11, 1., true)
    };
    let waiter = ticket(Change::default());
    let driver = Arc::downgrade(&waiter);
    t.queue_sacs(4, absent, NOW, waiter);
    t.advance(60.);
    assert_eq!((shown(&t), t.take_finished()), (vec![], 0));
    play(&mut t, 12, WAITS, Change::default());
    t.advance(0.125);
    assert_eq!((shown(&t), t.take_finished()), (vec![(12, 0.125, 1.)], 1));
    assert_eq!(driver.strong_count(), 0);
}

#[test]
fn a_held_pose_is_left_only_by_a_clip_that_does_not_wait() {
    for (turn, expected) in [
        (NOW, vec![(12, 0.125, 0.5), (11, 0.5, 0.5)]),
        (WAITS, vec![(12, 0.125, 1.)]),
    ] {
        let mut t = AnimationTracks::default();
        let holds = Arc::new(ActiveClip {
            holds_pose: true,
            ..ActiveClip::default()
        });
        t.queue_sacs(4, actor(11, 1., false), NOW, holds);
        t.advance(0.5);
        t.advance(0.125);
        assert!(t.playback.tracks[&4].ended.is_some());
        play(&mut t, 12, turn, enter(0.25));
        t.advance(0.125);
        assert_eq!(shown(&t), expected);
    }
}

#[test]
fn events_ends_and_counted_clips_do_not_know_of_a_change() {
    let run = |change: Change| {
        let mut t = AnimationTracks::default();
        t.queue_sacs(4, scripted(1.), NOW, ticket(Change::default()));
        t.advance(0.125);
        t.queue_sacs(4, scripted(1.), NOW, ticket(change));
        let mut seen = vec![(fired(&mut t), t.take_finished(), 1)];
        for _ in 0..12 {
            t.advance(0.0625);
            let mut settled = t.samples.to_vec();
            t.settle(&mut settled);
            assert!(settled.iter().all(|sample| sample.weight == 1.));
            seen.push((fired(&mut t), t.take_finished(), settled.len()));
        }
        seen
    };
    assert_eq!(run(enter(0.25)), run(Change::default()));
}

#[test]
fn a_play_node_gives_the_way_out_only_with_its_flag() {
    let blend = [0.25f32.to_bits(), 0.5f32.to_bits()];
    let both = Change {
        enter: 0.25,
        leave: Some(0.5),
        yields: false,
    };
    assert_eq!(Change::authored(0x101, blend), both);
    assert_eq!(Change::authored(1, blend), enter(0.25));
    let none = [(-1f32).to_bits(), 0];
    assert_eq!(Change::authored(0x100, none), Change::default());
    assert_eq!(
        Change::authored(0, [f32::NAN.to_bits(), 0]),
        Change::default()
    );
}

/// Saves on the main track of a Sim and loads the result.
fn reloaded(t: &AnimationTracks) -> (AnimationTracks, Lost) {
    let owner = Owner {
        guid: 77,
        sim: true,
        clock: false,
    };
    let mut lost = Lost::default();
    let record = t.written(owner, EMPTY, &mut lost).unwrap().unwrap();
    let mut loaded = load(&record);
    // Untouched, it is written back as it was.
    assert_eq!(
        loaded
            .written(owner, &record, &mut Lost::default())
            .unwrap(),
        None
    );
    loaded.resume_clips();
    assert_eq!(
        loaded
            .written(owner, &record, &mut Lost::default())
            .unwrap(),
        None
    );
    (loaded, lost)
}

#[test]
fn a_load_in_the_middle_of_a_change_plays_it_to_its_end() -> anyhow::Result<()> {
    let _world: World = clips()?;
    let load = |id| Actor::load(key(id), 1., false).unwrap();
    for held in [false, true] {
        let mut t = AnimationTracks::default();
        let first = ActiveClip {
            holds_pose: true,
            mirrored: true,
            ..ActiveClip::default()
        };
        let mut old = load(1);
        old.paced = false;
        t.queue_sacs(4, old, NOW, Arc::new(first));
        t.advance(0.125);
        if held {
            t.advance(0.5);
            t.advance(0.125);
        }
        let mut new = load(2);
        new.paced = false;
        t.queue_sacs(4, new, NOW, ticket(enter(0.25)));
        t.advance(0.0625);
        let (mut loaded, lost) = reloaded(&t);
        assert_eq!(lost, Lost::default());
        assert_eq!(shown(&loaded).len(), 2);
        for _ in 0..4 {
            assert_eq!(loaded.samples, t.samples);
            loaded.advance(0.0625);
            t.advance(0.0625);
        }
        assert_eq!(shown(&loaded), [(2, 0.3125, 1.)]);
    }
    Ok(())
}

#[test]
fn a_save_keeps_the_newest_of_two_changes_and_names_the_other() -> anyhow::Result<()> {
    let _world: World = clips()?;
    let mut t = AnimationTracks::default();
    for id in 1..=3 {
        let mut clip = Actor::load(key(id), 1., false)?;
        clip.paced = false;
        t.queue_sacs(4, clip, NOW, ticket(enter(0.25)));
        t.advance(0.0625);
    }
    let (loaded, lost) = reloaded(&t);
    assert_eq!(shown(&loaded), [(3, 0.0625, 0.25), (2, 0.125, 0.75)]);
    assert_eq!(lost, [("a transition out of another one", 1)].into());
    Ok(())
}

/// A walk of two clips has ended in this pose.
fn walked(ids: [u64; 2]) -> (AnimationTracks, [SimSampleV1; 2]) {
    let mut t = AnimationTracks::default();
    let pose = [(ids[0], 0.75), (ids[1], 0.25)].map(|(clip_instance, weight)| SimSampleV1 {
        priority: ROUTE_PRIORITY,
        clip_group: key(0).group,
        clip_instance,
        seconds: 0.375,
        weight,
        mirror: 1,
        ..SimSampleV1::default()
    });
    t.route_samples(1, &pose);
    t.release_route(1);
    (t, pose)
}

/// Clip `id` of a graph takes the track of the walk.
fn follow(t: &mut AnimationTracks, id: u64, turn: Turn, change: Change) {
    let clip = Actor {
        paced: false,
        ..actor(id, 1., false)
    };
    t.queue_sacs(ROUTE_PRIORITY, clip, turn, ticket(change));
}

#[test]
fn a_clip_takes_over_from_the_whole_pose_a_walk_has_left_behind() -> anyhow::Result<()> {
    let _world: World = clips()?;
    let (mut t, pose) = walked([1, 2]);
    follow(&mut t, 11, NOW, enter(0.25));
    // The picture does not change with the request.
    assert_eq!(t.samples[0].weight, 0.);
    assert_eq!(t.samples[1..], pose);
    t.advance(0.125);
    let weights = |t: &AnimationTracks| t.samples.iter().map(|s| s.weight).collect::<Vec<_>>();
    assert_eq!(weights(&t), [0.5, 0.375, 0.125]);
    assert_eq!(
        (t.samples[0].clip_instance, t.samples[0].seconds),
        (11, 0.125)
    );
    // The walk stands still, and carries its owner nowhere.
    assert!(t.samples[1..].iter().all(|s| s.seconds == 0.375));
    assert_eq!(t.playback.carried, None);
    t.advance(0.125);
    assert_eq!(weights(&t), [1.]);
    assert!(t.playback.tracks[&ROUTE_PRIORITY].fades.is_empty());
    Ok(())
}

#[test]
fn a_clip_that_waits_or_has_no_length_starts_at_once_after_a_walk() {
    for (turn, change) in [(WAITS, enter(0.25)), (NOW, Change::default())] {
        let (mut t, _) = walked([21, 22]);
        follow(&mut t, 11, turn, change);
        assert_eq!(t.samples.len(), 1);
        assert_eq!((t.samples[0].clip_instance, t.samples[0].weight), (11, 1.));
    }
}

/// A walk that begins again in the middle of the change takes the track.
#[test]
fn a_new_walk_ends_the_change_from_the_last_one() -> anyhow::Result<()> {
    let _world: World = clips()?;
    let (mut t, pose) = walked([1, 2]);
    follow(&mut t, 11, NOW, enter(0.25));
    t.advance(0.125);
    t.route_samples(2, &pose);
    t.advance(0.125);
    assert_eq!(t.samples[..], pose);
    Ok(())
}

/// A save has room for one clip that leaves: the one that shows most.
#[test]
fn a_load_in_the_middle_of_a_change_from_a_walk_plays_it_to_its_end() -> anyhow::Result<()> {
    let _world: World = clips()?;
    let (mut t, pose) = walked([1, 2]);
    let mut clip = Actor::load(key(3), 1., false)?;
    clip.paced = false;
    t.queue_sacs(ROUTE_PRIORITY, clip, NOW, ticket(enter(0.25)));
    t.advance(0.0625);
    let (mut loaded, lost) = reloaded(&t);
    assert_eq!(lost, Lost::default());
    let walk = SimSampleV1 {
        weight: 0.75,
        ..pose[0]
    };
    assert_eq!(loaded.samples[0], t.samples[0]);
    assert_eq!(loaded.samples[1..], [walk]);
    for tracks in [&mut t, &mut loaded] {
        tracks.advance(0.1875);
        assert_eq!(tracks.samples.len(), 1);
        assert_eq!(tracks.samples[0].seconds, 0.25);
    }
    Ok(())
}

/// Clip 11, which nothing may cut short, and `next` behind it.
fn queued(old: Change, next: Change) -> AnimationTracks {
    let mut t = AnimationTracks::default();
    play(&mut t, 11, NOW, old);
    t.mark_interruptible(4, false);
    play(&mut t, 12, WAITS, next);
    t
}

#[test]
fn a_queued_clip_comes_in_over_the_last_moments_of_the_one_before() {
    let mut t = queued(Change::default(), enter(0.25));
    t.advance(0.25);
    assert_eq!(shown(&t), [(11, 0.25, 1.)]);
    t.advance(0.125);
    assert_eq!(shown(&t), [(12, 0.125, 0.5), (11, 0.375, 0.5)]);
    t.advance(0.125);
    assert_eq!(shown(&t), [(12, 0.25, 1.)]);

    // The way out of the old clip and its rest are limits too.
    let leave = Change {
        leave: Some(0.125),
        ..Change::default()
    };
    for (old, next, at, seconds) in [
        (leave, enter(0.25), 0.375, Some(0.125)),
        (leave, enter(0.25), 0.25, None),
        (Change::default(), enter(0.25), 0.4375, Some(0.0625)),
        (leave, Change::default(), 0.4375, None),
    ] {
        let mut t = queued(old, next);
        t.advance(at);
        t.advance(0.03125);
        let fade = t.playback.tracks[&4].fades.first();
        assert_eq!(fade.map(|fade| fade.seconds), seconds, "{old:?} {next:?}");
    }

    // A clip a script plays itself takes the length of the one before.
    let mut t = AnimationTracks::default();
    play(&mut t, 11, NOW, leave);
    t.play(4, actor(12, 1., true));
    t.advance(0.375);
    t.advance(0.0625);
    assert_eq!(shown(&t), [(12, 0.0625, 0.5), (11, 0.4375, 0.5)]);
}

#[test]
fn a_running_change_ends_before_a_queued_clip_comes_in() {
    let mut t = AnimationTracks::default();
    play(&mut t, 11, NOW, Change::default());
    play(&mut t, 12, NOW, enter(0.5));
    t.mark_interruptible(4, false);
    play(&mut t, 13, WAITS, enter(0.25));
    t.advance(0.375);
    t.advance(0.0625);
    assert_eq!(shown(&t), [(12, 0.4375, 0.875), (11, 0.4375, 0.125)]);
    t.advance(0.0625);
    assert_eq!(shown(&t), [(12, 0.5, 1.)]);
    t.advance(0.0625);
    assert_eq!(shown(&t), [(13, 0.0625, 1.)]);
}

/// The old clip sends what is left of it in its own time, wakes its script at
/// its end and holds its driver until then.
#[test]
fn a_clip_that_a_queued_one_overlaps_keeps_its_events_and_its_end() {
    let start = || {
        let mut t = AnimationTracks::default();
        let first = ticket(Change::default());
        let waiter = Arc::downgrade(&first);
        let mut old = scripted(1.);
        old.notify = true;
        t.queue_sacs(4, old, NOW, first);
        t.mark_interruptible(4, false);
        t.queue_sacs(4, actor(12, 1., false), WAITS, ticket(enter(0.375)));
        t.advance(0.1875);
        assert_eq!(fired(&mut t), [1]);
        t.advance(0.03125);
        assert_eq!(shown(&t).len(), 2);
        (t, waiter)
    };
    let (mut t, waiter) = start();
    let mut seen = Vec::new();
    for _ in 0..4 {
        t.advance(0.09375);
        let holds = waiter.strong_count() != 0;
        seen.push((fired(&mut t), t.take_finished(), holds));
    }
    assert_eq!(
        seen,
        [
            (vec![2, 3], 0, true),
            (vec![], 0, true),
            (vec![4], 1, false),
            (vec![], 0, false)
        ]
    );

    // Cut short, it owes them at once.
    for stop in [
        |t: &mut AnimationTracks, _: &Arc<ActiveClip>| t.stop(4),
        |t: &mut AnimationTracks, ticket: &Arc<ActiveClip>| t.stop_clip(4, ticket),
    ] {
        let (mut t, waiter) = start();
        let first = waiter.upgrade().unwrap();
        stop(&mut t, &first);
        assert_eq!((fired(&mut t), t.take_finished()), (vec![2, 4], 1));
        assert!(shown(&t).iter().all(|s| (s.0, s.2) == (12, 1.)));
        drop(first);
        assert_eq!(waiter.strong_count(), 0);
    }
}

#[test]
fn a_save_keeps_who_may_cut_a_clip_short() -> anyhow::Result<()> {
    use oh_formats::lot::animation::{AnimationState, LinkSettings};
    let _world: World = clips()?;
    // What the clip says, what a script says, and what the game reads.
    for (yields, pinned, game) in [
        (false, None, false),
        (true, None, true),
        (true, Some(false), false),
        (false, Some(true), true),
    ] {
        let mut t = AnimationTracks::default();
        let mut old = Actor::load(key(1), 1., false)?;
        old.paced = false;
        let change = Change {
            yields,
            leave: Some(0.125),
            ..Change::default()
        };
        t.queue_sacs(4, old, NOW, ticket(change));
        if let Some(enabled) = pinned {
            t.mark_interruptible(4, enabled);
        }
        t.advance(0.125);
        let owner = Owner {
            guid: 77,
            sim: true,
            clock: false,
        };
        let record = t.written(owner, EMPTY, &mut Lost::default())?.unwrap();
        let state = AnimationState::parse(&record)?;
        let TrackMotion::Clips { current, .. } = &state.motions()[0].motion else {
            panic!("the track plays a clip");
        };
        let flags = current.as_ref().unwrap().settings.flags;
        assert_eq!(flags & LinkSettings::INTERRUPTIBLE != 0, game);
        // The next change is the same with and without the load.
        let mut loaded = reloaded(&t).0;
        for t in [&mut t, &mut loaded] {
            let mut new = Actor::load(key(2), 1., false)?;
            new.paced = false;
            t.queue_sacs(4, new, WAITS, ticket(enter(0.25)));
        }
        assert_eq!(shown(&loaded), shown(&t), "{yields} {pinned:?}");
        let waits = |t: &AnimationTracks| t.playback.tracks[&4].queue.len() == 1;
        assert_eq!((waits(&loaded), waits(&t)), (!game, !game));
    }
    Ok(())
}

/// A script sleeps until the clip on its way out ends, also after a load.
#[test]
fn a_load_keeps_what_a_clip_on_its_way_out_still_owes() -> anyhow::Result<()> {
    let _world: World = clips()?;
    let mut t = AnimationTracks::default();
    t.play(4, Actor::load(key(1), 1., true)?);
    t.mark_interruptible(4, false);
    let mut new = Actor::load(key(2), 1., false)?;
    new.paced = false;
    t.queue_sacs(4, new, WAITS, ticket(enter(0.25)));
    t.advance(0.25);
    t.advance(0.0625);
    assert_eq!(shown(&t).len(), 2);
    let (mut loaded, _) = reloaded(&t);
    for t in [&mut t, &mut loaded] {
        assert_eq!(t.take_finished(), 0);
        t.advance(0.125);
        assert_eq!(t.take_finished(), 0);
        t.advance(0.125);
        assert_eq!(t.take_finished(), 1);
        assert_eq!(shown(t), [(2, 0.3125, 1.)]);
    }
    Ok(())
}

/// A clip that was cut short does not lead its owner, wake a script or send
/// events again after a load, nor after the next one.
#[test]
fn a_load_gives_a_clip_that_was_cut_short_nothing_back() -> anyhow::Result<()> {
    use oh_formats::lot::animation::AnimationState;
    let _world: World = clips()?;
    for id in [1, 10] {
        let mut t = AnimationTracks::default();
        t.play(4, Actor::load(key(id), 1., false)?);
        t.advance(0.125);
        t.playback.carried = None;
        let mut new = Actor::load(key(2), 1., false)?;
        new.paced = false;
        t.queue_sacs(4, new, NOW, ticket(enter(0.25)));
        for _ in 0..3 {
            t.advance(0.0625);
            let owner = Owner {
                guid: 77,
                sim: true,
                clock: false,
            };
            let record = t.written(owner, EMPTY, &mut Lost::default())?.unwrap();
            let state = AnimationState::parse(&record)?;
            let TrackMotion::Clips { fade, .. } = &state.motions()[0].motion else {
                panic!("the track plays a clip");
            };
            let last = if id == 1 { 2 } else { -1 };
            assert_eq!(fade.as_ref().unwrap().from.playback.event, last);
            t = reloaded(&t).0;
            assert_eq!(shown(&t).len(), 2);
        }
        // Nobody slept, so the load itself has sent one notice.
        t.take_finished();
        for _ in 0..2 {
            t.advance(0.0625);
        }
        assert_eq!(shown(&t).len(), 1);
        assert_eq!((t.take_finished(), t.playback.carried), (0, None));
    }
    Ok(())
}

/// The share of the transition and the time of the clip round differently.
#[test]
fn the_last_events_of_an_overlapped_clip_do_not_depend_on_rounding() {
    let mut lost = Vec::new();
    for rate in [30u16, 60] {
        for frames in 10..60u16 {
            for shared in 2..10u16 {
                let seconds = |frames| f32::from(frames) / f32::from(rate);
                let mut t = AnimationTracks::default();
                let mut old = scripted(1.);
                old.duration = Some(seconds(frames));
                let events = &mut old.events.as_mut().unwrap().queue;
                events.retain(|event| !event.survives_stop);
                events[0].time = seconds(frames);
                t.queue_sacs(4, old, NOW, ticket(Change::default()));
                t.mark_interruptible(4, false);
                let mut new = actor(12, 1., false);
                new.duration = Some(10.);
                t.queue_sacs(4, new, WAITS, ticket(enter(seconds(shared))));
                for _ in 0..frames + 3 {
                    t.advance(seconds(1));
                }
                if fired(&mut t) != [3] {
                    lost.push((rate, frames, shared));
                }
            }
        }
    }
    assert_eq!(lost, []);
}

/// The track of the face and the lengths of its graph, 0xF145720134D0738E.
const FACE: u32 = 17_500;
const FACIAL: f32 = 4. / 15.;
const FACIAL_CHANGE: Change = Change {
    enter: FACIAL,
    leave: Some(FACIAL),
    yields: false,
};

/// Of a clip that shows in full from its start.
const FACIAL_LEAVE: Change = Change {
    enter: 0.,
    ..FACIAL_CHANGE
};

fn holding(change: Change) -> Arc<ActiveClip> {
    Arc::new(ActiveClip {
        change,
        holds_pose: true,
        ..ActiveClip::default()
    })
}

/// A Sim whose body holds a pose of clip 1.
fn standing() -> AnimationTracks {
    let mut t = AnimationTracks::default();
    t.hold(ROUTE_PRIORITY, clip_key(key(1)));
    t
}

/// Clip `id` of half a second on the track of `priority`.
fn start(t: &mut AnimationTracks, priority: u32, id: u64, turn: Turn, ticket: Arc<ActiveClip>) {
    let clip = Actor {
        paced: false,
        ..actor(id, 1., false)
    };
    t.queue_sacs(priority, clip, turn, ticket);
}

/// The clips on a track with their weights.
#[track_caller]
fn weighs(t: &AnimationTracks, priority: u32, expected: &[(u64, f32)]) {
    let samples = t.samples.iter().filter(|s| s.priority == priority);
    let found = Vec::from_iter(samples.map(|s| (s.clip_instance, s.weight)));
    let same = |(a, b): (&(u64, f32), &(u64, f32))| a.0 == b.0 && (a.1 - b.1).abs() < 1e-4;
    let all = found.len() == expected.len() && found.iter().zip(expected).all(same);
    assert!(all, "{found:?} instead of {expected:?}");
}

#[test]
fn a_clip_on_an_empty_track_comes_in_over_the_tracks_below() {
    for turn in [NOW, WAITS] {
        let mut t = standing();
        start(&mut t, FACE, 11, turn, ticket(FACIAL_CHANGE));
        weighs(&t, FACE, &[(11, 0.)]);
        t.advance(FACIAL / 2.);
        weighs(&t, FACE, &[(11, 0.5)]);
        weighs(&t, ROUTE_PRIORITY, &[(1, 1.)]);
        t.advance(FACIAL / 2.);
        weighs(&t, FACE, &[(11, 1.)]);
    }
}

#[test]
fn a_clip_that_nothing_follows_dies_away_before_its_end() {
    for ticket in [ticket, holding] {
        let mut t = standing();
        start(&mut t, FACE, 11, NOW, ticket(FACIAL_LEAVE));
        t.advance(0.5 - FACIAL);
        weighs(&t, FACE, &[(11, 1.)]);
        t.advance(FACIAL / 2.);
        weighs(&t, FACE, &[(11, 0.5)]);
        t.advance(FACIAL / 4.);
        weighs(&t, FACE, &[(11, 0.25)]);
        weighs(&t, ROUTE_PRIORITY, &[(1, 1.)]);
        t.advance(FACIAL / 2.);
        t.advance(0.01);
        weighs(&t, FACE, &[]);
        weighs(&t, ROUTE_PRIORITY, &[(1, 1.)]);
    }
}

#[test]
fn events_and_ends_do_not_know_of_a_change_to_or_from_nothing() {
    let run = |change: Change| {
        let mut t = standing();
        t.queue_sacs(FACE, scripted(1.), NOW, ticket(change));
        let mut seen = Vec::new();
        for _ in 0..12 {
            t.advance(0.0625);
            seen.push((fired(&mut t), t.take_finished(), t.has(FACE)));
        }
        seen
    };
    assert_eq!(run(FACIAL_CHANGE), run(Change::default()));
}

#[test]
fn only_a_length_and_a_track_below_let_a_clip_change_with_nothing() {
    let whole = |mut t: AnimationTracks, priority, ticket| {
        start(&mut t, priority, 11, NOW, ticket);
        for _ in 0..8 {
            weighs(&t, priority, &[(11, 1.)]);
            t.advance(0.0625);
        }
    };
    whole(standing(), FACE, ticket(Change::default()));
    whole(AnimationTracks::default(), FACE, holding(FACIAL_CHANGE));
    // The body of an object with a state machine.
    let mut object = AnimationTracks::default();
    object.hold(4, clip_key(key(1)));
    whole(object, ROUTE_PRIORITY, holding(FACIAL_CHANGE));
}

#[test]
fn a_clip_that_comes_while_another_dies_away_does_not_bring_it_back() {
    let dying = || {
        let mut t = standing();
        start(&mut t, FACE, 11, NOW, ticket(FACIAL_LEAVE));
        t.advance(0.5 - FACIAL);
        t.advance(FACIAL / 2.);
        weighs(&t, FACE, &[(11, 0.5)]);
        t
    };
    // At once it takes over from the whole way out.
    let mut t = dying();
    start(&mut t, FACE, 12, NOW, ticket(FACIAL_CHANGE));
    weighs(&t, FACE, &[(12, 0.), (11, 0.5)]);
    t.advance(FACIAL / 4.);
    weighs(&t, FACE, &[(12, 0.25), (11, 0.1875)]);
    t.advance(FACIAL);
    weighs(&t, FACE, &[(12, 1.)]);

    // In its turn it waits for the end and comes in from nothing.
    let mut t = dying();
    start(&mut t, FACE, 12, WAITS, ticket(FACIAL_CHANGE));
    t.advance(FACIAL / 4.);
    weighs(&t, FACE, &[(11, 0.25)]);
    t.advance(FACIAL / 4. + 1e-5);
    weighs(&t, FACE, &[(11, 0.)]);
    t.advance(FACIAL / 4.);
    weighs(&t, FACE, &[(12, 0.25)]);
    weighs(&t, ROUTE_PRIORITY, &[(1, 1.)]);
}

#[test]
fn a_clip_is_left_alone_with_its_pose_once_the_tracks_below_are_gone() {
    let mut t = standing();
    start(&mut t, FACE, 11, NOW, ticket(FACIAL_LEAVE));
    t.advance(0.5 - FACIAL);
    t.advance(FACIAL + 1e-5);
    weighs(&t, FACE, &[(11, 0.)]);
    t.stop(ROUTE_PRIORITY);
    t.advance(0.125);
    weighs(&t, FACE, &[(11, 1.)]);
}

#[test]
fn a_clip_that_comes_in_from_nothing_is_saved_whole() -> anyhow::Result<()> {
    let _world: World = clips()?;
    let mut t = AnimationTracks::default();
    for (priority, id, change) in [(4, 1, Change::default()), (FACE, 2, FACIAL_CHANGE)] {
        let mut clip = Actor::load(key(id), 1., false)?;
        clip.paced = false;
        t.queue_sacs(priority, clip, NOW, ticket(change));
    }
    t.advance(0.125);
    weighs(&t, FACE, &[(clip_key(key(2)).instance, 0.46875)]);
    let (loaded, lost) = reloaded(&t);
    assert!(lost.is_empty(), "{lost:?}");
    weighs(&loaded, FACE, &[(clip_key(key(2)).instance, 1.)]);
    let sample = loaded.samples.iter().find(|s| s.priority == FACE);
    assert_eq!(sample.map(|s| s.seconds), Some(0.125));
    Ok(())
}
