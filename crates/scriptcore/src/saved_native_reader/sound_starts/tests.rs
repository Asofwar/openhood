use std::cell::Cell;
use std::sync::PoisonError;

use anyhow::Result;
use oh_vfs::Vfs;

use super::super::object_sound_tests::{mount, update, OWNER};
use super::super::{
    advance_sound_clock, create_sound, resume_object_sounds, start_clip_sound, start_object_sound,
    start_sound, start_sound_at_position, start_sound_by_id, stop_object_sound, stop_sound,
    TEST_WORLD,
};
use super::Tgi;
use crate::object_audio::tests::{held_reads, hold_reads, script_sounds};

const START: &str = "Audio_StartObjectSoundImpl";
const CLIP: Tgi = Tgi {
    type_id: oh_formats::types::CLIP,
    group: 0,
    instance: 5,
};

thread_local! {
    pub(super) static PACKAGES: Cell<Option<&'static Vfs>> = const { Cell::new(None) };
}

/// Lets every voice run out and returns the sounds that ended.
fn ended() -> Vec<u32> {
    let mut ended = Vec::new();
    update(|reader| {
        reader
            .sounds
            .advance_frames(u64::from(oh_audio::SAMPLE_RATE));
        reader.sounds.process_completions();
        ended.extend(reader.sounds.take_finished().iter().map(|(id, _)| *id));
    });
    ended
}

/// Runs the held readings, and the pass of the sound clock that sees them.
fn read() -> usize {
    let reads = held_reads();
    let count = reads.len();
    reads.into_iter().for_each(|read| read());
    update(advance_sound_clock);
    count
}

#[test]
fn a_start_answers_before_its_samples_are_read() -> Result<()> {
    let _guard = TEST_WORLD.lock().unwrap_or_else(PoisonError::into_inner);
    let _mounted = mount()?;
    PACKAGES.set(Some(script_sounds()?));
    hold_reads();
    let created = create_sound("plain");
    let sounds = [
        start_object_sound(OWNER, "placed", 1, START),
        start_sound("plain"),
        start_clip_sound(OWNER, None, "plain", CLIP),
        start_sound_at_position("placed", [1., 2., 3.]),
        created,
        start_object_sound(OWNER, "plain", 1, START),
    ];
    assert_eq!(start_sound_by_id(created), 1);
    assert!(sounds.iter().all(|&id| id != 0));
    // Nothing sounds yet, and every sound goes on for its script.
    assert!(ended().is_empty());
    update(|reader| {
        assert!(sounds.iter().all(|&id| reader.sounds.is_active(id)));
        assert_eq!(reader.sounds.pending(OWNER).count(), 0);
    });
    assert_eq!(read(), 2, "each event is read once");
    update(|reader| {
        assert!(reader.unread_sounds.is_empty());
        assert!(reader.sounds.effect_position(sounds[0]).is_some());
    });
    let mut heard = ended();
    heard.sort_unstable();
    let mut all = sounds;
    all.sort_unstable();
    assert_eq!(heard, all);
    update(|reader| assert!(reader.unimplemented.is_empty()));
    Ok(())
}

#[test]
fn sounds_of_one_event_start_in_order() -> Result<()> {
    let _guard = TEST_WORLD.lock().unwrap_or_else(PoisonError::into_inner);
    let _mounted = mount()?;
    PACKAGES.set(Some(script_sounds()?));
    hold_reads();
    let first = start_sound("plain");
    let second = start_sound("plain");
    held_reads().into_iter().for_each(|read| read());
    // The samples are read, but no pass of the clock has seen it yet.
    update(|reader| {
        let (source, _) = super::source(reader, "plain");
        let crate::object_audio::Source::Resident(voice) = source else {
            panic!("the event must be playable");
        };
        let handle = reader.sounds.reserve_global("plain");
        let by = super::Starter::Script {
            entry: "Audio_StartSoundImpl",
            event: "plain".into(),
            position: None,
        };
        super::begin(reader, super::Start { handle, voice, by });
        assert!(reader.unread_sounds.is_empty());
        assert_eq!([first, second, handle], [1001, 1002, 1003]);
    });
    assert_eq!(ended(), [1001, 1002, 1003]);
    Ok(())
}

#[test]
fn a_sound_stopped_before_it_is_read_ends_once_and_stays_silent() -> Result<()> {
    let _guard = TEST_WORLD.lock().unwrap_or_else(PoisonError::into_inner);
    let stops: [(bool, fn(u32)); 5] = [
        (true, |id| stop_object_sound(OWNER, Some(id))),
        (true, |_| stop_object_sound(OWNER, None)),
        (true, |_| {
            update(|reader| reader.sounds.deactivate(OWNER));
        }),
        (true, |_| {
            update(|reader| reader.sounds.remove_owner(OWNER));
        }),
        (false, |id| {
            stop_sound(id);
        }),
    ];
    for (index, (of_object, stop)) in stops.into_iter().enumerate() {
        let _mounted = mount()?;
        PACKAGES.set(Some(script_sounds()?));
        hold_reads();
        let id = if of_object {
            start_object_sound(OWNER, "plain", 1, START)
        } else {
            start_sound("plain")
        };
        stop(id);
        assert_eq!(ended(), [id], "stop {index}");
        assert_eq!(read(), 1);
        update(|reader| {
            assert!(reader.unread_sounds.is_empty());
            assert!(!reader.sounds.is_active(id), "stop {index}");
        });
        assert!(ended().is_empty(), "stop {index}");
    }
    Ok(())
}

#[test]
fn a_sound_started_anew_on_its_id_plays_once() -> Result<()> {
    let _guard = TEST_WORLD.lock().unwrap_or_else(PoisonError::into_inner);
    let mounted = mount()?;
    PACKAGES.set(Some(script_sounds()?));
    hold_reads();
    let id = start_object_sound(OWNER, "plain", 1, START);
    // The object leaves the scene and returns before the samples are read.
    update(|reader| reader.sounds.deactivate(OWNER));
    assert_eq!(ended(), [id]);
    let mut pending = Vec::new();
    update(|reader| {
        reader.sounds.reactivate(OWNER);
        let names = reader.sounds.pending(OWNER);
        pending.extend(names.map(|(id, name)| (id, name.to_owned())));
    });
    assert_eq!(pending, [(id, "plain".to_owned())]);
    resume_object_sounds(mounted.handle(), OWNER, pending);
    update(|reader| assert_eq!(reader.unread_sounds.len(), 1));
    read();
    assert_eq!(ended(), [id]);
    Ok(())
}

#[test]
fn unreadable_samples_refuse_each_start_once_and_are_read_again() -> Result<()> {
    let _guard = TEST_WORLD.lock().unwrap_or_else(PoisonError::into_inner);
    let _mounted = mount()?;
    PACKAGES.set(Some(script_sounds()?));
    for round in 1..=2 {
        hold_reads();
        assert_ne!(start_sound("cut"), 0);
        assert_ne!(start_object_sound(OWNER, "cut", 0, START), 0);
        update(|reader| {
            assert_eq!(
                reader.unimplemented.values().sum::<usize>(),
                2 * (round - 1)
            )
        });
        assert_eq!(read(), 1);
        update(|reader| {
            for entry in ["Audio_StartSoundImpl", START] {
                assert_eq!(reader.unimplemented.get(entry), Some(&round));
            }
            assert!(!reader.sound_sources.contains_key("cut"));
        });
        // As before, a refused sound keeps its ID and does not end.
        assert!(ended().is_empty());
    }
    Ok(())
}
