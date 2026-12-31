//! The soft change from one clip of a track to the next.

use super::super::save::{Lost, Owner};
use super::restored::{clips, load, World, EMPTY};
use super::*;
use crate::saved_sacs::Change;

const WAITS: u32 = 1;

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
fn play(t: &mut AnimationTracks, id: u64, flags: u32, change: Change) {
    t.queue_sacs(4, actor(id, 1., false), flags, ticket(change));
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
    play(&mut t, 11, 0, Change::default());
    t.advance(0.125);
    play(&mut t, 12, 0, enter(0.25));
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
    for flags in [0, WAITS] {
        let mut t = AnimationTracks::default();
        play(&mut t, 11, 0, enter(0.25));
        // Nothing was there before the first clip.
        assert_eq!(shown(&t), [(11, 0., 1.)]);
        t.advance(0.125);
        play(&mut t, 12, flags, Change::default());
        assert_eq!(shown(&t), [(12, 0., 1.)]);
        // Nor does a script that plays a clip itself give one.
        play(&mut t, 13, 0, enter(0.25));
        t.play(4, actor(14, 1., false));
        assert_eq!(shown(&t), [(14, 0., 1.)]);
    }
}

#[test]
fn a_change_during_a_change_goes_on_from_the_running_one() {
    let mut t = AnimationTracks::default();
    play(&mut t, 11, 0, Change::default());
    play(&mut t, 12, 0, enter(0.25));
    t.advance(0.125);
    play(&mut t, 13, 0, enter(0.25));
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
    let after = |old: Change, at: f32, flags| {
        let mut t = AnimationTracks::default();
        play(&mut t, 11, 0, old);
        t.advance(at);
        play(&mut t, 12, flags, enter(0.25));
        let fades = &t.playback.tracks[&4].fades;
        fades.first().map(|fade| fade.seconds)
    };
    let plain = Change::default();
    let leave = Change {
        leave: Some(0.125),
        ..plain
    };
    assert_eq!(after(plain, 0.125, WAITS), Some(0.25));
    assert_eq!(after(plain, 0.375, WAITS), Some(0.125));
    assert_eq!(after(leave, 0.125, WAITS), Some(0.125));
    assert_eq!(after(leave, 0.125, 0), Some(0.25));
    // Whether the original waits for a clip that yields is not known here.
    let yields = Change {
        yields: true,
        ..leave
    };
    assert_eq!(after(yields, 0.125, WAITS), None);
    assert_eq!(after(yields, 0.125, 0), Some(0.25));
}

#[test]
fn a_held_pose_is_left_only_by_a_clip_that_does_not_wait() {
    for (flags, expected) in [
        (0, vec![(12, 0.125, 0.5), (11, 0.5, 0.5)]),
        (WAITS, vec![(12, 0.125, 1.)]),
    ] {
        let mut t = AnimationTracks::default();
        let holds = Arc::new(ActiveClip {
            holds_pose: true,
            ..ActiveClip::default()
        });
        t.queue_sacs(4, actor(11, 1., false), 0, holds);
        t.advance(0.5);
        t.advance(0.125);
        assert!(t.playback.tracks[&4].ended.is_some());
        play(&mut t, 12, flags, enter(0.25));
        t.advance(0.125);
        assert_eq!(shown(&t), expected);
    }
}

#[test]
fn events_ends_and_counted_clips_do_not_know_of_a_change() {
    let run = |change: Change| {
        let mut t = AnimationTracks::default();
        t.queue_sacs(4, scripted(1.), 0, ticket(Change::default()));
        t.advance(0.125);
        t.queue_sacs(4, scripted(1.), 0, ticket(change));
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
        t.queue_sacs(4, old, 0, Arc::new(first));
        t.advance(0.125);
        if held {
            t.advance(0.5);
            t.advance(0.125);
        }
        let mut new = load(2);
        new.paced = false;
        t.queue_sacs(4, new, 0, ticket(enter(0.25)));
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
        t.queue_sacs(4, clip, 0, ticket(enter(0.25)));
        t.advance(0.0625);
    }
    let (loaded, lost) = reloaded(&t);
    assert_eq!(shown(&loaded), [(3, 0.0625, 0.25), (2, 0.125, 0.75)]);
    assert_eq!(lost, [("a transition out of another one", 1)].into());
    Ok(())
}
