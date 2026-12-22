//! Sound array natives over the active mixer.
//!
//! An array's ID is taken from the script sound pool and held by a sound
//! that never plays; each child is a voice of its own event, placed at its
//! object's position when the array starts it (the voice does not follow
//! the object) and scaled by the array's gain.

use std::collections::HashMap;

use super::{advance_sound_clock, error_detail, trace_silent_sound, Reader, READERS};
use crate::sound_arrays::{self, Change};

/// One script sound array.
pub(crate) struct SoundArray {
    gain: f32,
    /// The children the script asked for, as last applied.
    requested: Vec<(u64, String)>,
    /// The voices started for them that have not ended, with their child.
    voices: Vec<((u64, String), u32)>,
}

pub(crate) type SoundArrays = HashMap<u32, SoundArray>;

/// `Audio_StartSoundArrayImpl`: start the children together under a new
/// ID. Zero, with nothing started, for a set outside the limits or when
/// the pool is exhausted. Children whose object is unknown are left out.
pub(crate) fn start(label: &str, names: &str, objects: &[u64]) -> u32 {
    let Some(requested) = sound_arrays::children(names, objects) else {
        return 0;
    };
    let Ok(mut readers) = READERS.lock() else {
        return 0;
    };
    let Some(reader) = readers.active.as_mut() else {
        return 0;
    };
    advance_sound_clock(reader);
    let id = reader.sounds.reserve_global(label);
    if id == 0 {
        return 0;
    }
    let mut array = SoundArray {
        gain: 1.,
        requested: Vec::new(),
        voices: Vec::new(),
    };
    apply(reader, &mut array, requested);
    reader.sound_arrays.insert(id, array);
    id
}

/// `Audio_UpdateSoundArrayImpl`: move an array to a new set of children.
/// More children than before restart the whole set; otherwise children
/// with the same event on the same object keep playing, the others stop
/// and the new ones start. An unknown ID changes nothing.
pub(crate) fn update(id: u32, names: &str, objects: &[u64]) -> bool {
    let Some(requested) = sound_arrays::children(names, objects) else {
        return true;
    };
    let Ok(mut readers) = READERS.lock() else {
        return true;
    };
    let Some(reader) = readers.active.as_mut() else {
        return true;
    };
    let Some(mut array) = reader.sound_arrays.remove(&id) else {
        return true;
    };
    advance_sound_clock(reader);
    apply(reader, &mut array, requested);
    reader.sound_arrays.insert(id, array);
    true
}

/// Drop the voices that ended from their arrays.
pub(super) fn forget_finished(arrays: &mut SoundArrays, finished: &[(u32, Option<u64>)]) {
    if finished.is_empty() {
        return;
    }
    for array in arrays.values_mut() {
        array
            .voices
            .retain(|(_, voice)| finished.iter().all(|(handle, _)| handle != voice));
    }
}

/// `Audio_StopSoundArrayImpl`: stop every child and release the ID. The
/// original stops the array but never returns its ID to the pool. OpenHood
/// gives it out again once no other script sound ID is free, so that a long
/// session cannot run out of them.
pub(crate) fn stop(id: u32) -> i8 {
    if let Ok(mut readers) = READERS.lock() {
        if let Some(reader) = readers.active.as_mut() {
            if let Some(array) = reader.sound_arrays.remove(&id) {
                advance_sound_clock(reader);
                for (_, voice) in array.voices {
                    reader.sounds.stop_handle(voice);
                }
                reader.sounds.release_array(id);
            }
        }
    }
    1
}

/// `Audio_SetSoundArrayGainImpl`: the gain of the array's current and
/// later children.
pub(crate) fn set_gain(id: u32, gain: f32) -> i8 {
    if !gain.is_finite() {
        return 1;
    }
    if let Ok(mut readers) = READERS.lock() {
        if let Some(reader) = readers.active.as_mut() {
            if let Some(array) = reader.sound_arrays.get_mut(&id) {
                array.gain = gain;
                let voices: Vec<u32> = array.voices.iter().map(|(_, voice)| *voice).collect();
                advance_sound_clock(reader);
                for voice in voices {
                    reader
                        .sounds
                        .set_property(voice, oh_audio::property::GAIN, gain);
                }
            }
        }
    }
    1
}

fn apply(reader: &mut Reader, array: &mut SoundArray, requested: Vec<(u64, String)>) {
    let (keep, start) = match sound_arrays::change(&array.requested, requested.clone()) {
        Change::Rebuild => (Vec::new(), requested.clone()),
        Change::Edit { keep, start } => (keep, start),
    };
    let kept: Vec<(u64, String)> = keep.iter().map(|&i| array.requested[i].clone()).collect();
    let mut voices = Vec::new();
    for (child, voice) in std::mem::take(&mut array.voices) {
        if kept.contains(&child) {
            voices.push((child, voice));
        } else {
            reader.sounds.stop_handle(voice);
        }
    }
    for child in start {
        if let Some(voice) = start_child(reader, &child, array.gain) {
            voices.push((child, voice));
        }
    }
    array.voices = voices;
    array.requested = requested;
}

const ENTRY: &str = "SoundArray";

/// Start one child: its event at the object's current position, or
/// without position when the event has no distance response.
fn start_child(reader: &mut Reader, (object, name): &(u64, String), gain: f32) -> Option<u32> {
    let pose = reader.world.world_pose(*object)?;
    if name.is_empty() || !name.is_ascii() {
        return None;
    }
    let source = match reader.sound_sources.get(name) {
        Some(source) => source.clone(),
        None => {
            let resolved = crate::resources::player_vfs().and_then(|vfs| {
                crate::object_audio::resolve(vfs, name, crate::object_audio::mixer_quality())
            });
            match resolved {
                Ok(source) => reader.sound_sources.insert(name.clone(), source),
                // Not cached: a script that starts the event gets the error.
                Err(error) => {
                    trace_silent_sound(ENTRY, "resolve_error", name, &error_detail(&error));
                    return None;
                }
            }
        }
    };
    let crate::object_audio::Source::Resident(voice) = source else {
        return None;
    };
    let position = crate::object_audio::audio_position(pose.position);
    let handle = reader
        .sounds
        .reserve_internal(name, voice.spatial.as_ref().map(|_| position));
    if handle == 0 {
        return None;
    }
    voice.declare(&mut reader.sounds, None, handle);
    if gain != 1. {
        reader
            .sounds
            .set_property(handle, oh_audio::property::GAIN, gain);
    }
    let (clip, event_gain) = match voice.next_voice() {
        Ok(Some(next)) => next,
        silent => {
            if let Err(error) = silent {
                trace_silent_sound(ENTRY, "sample", name, &error_detail(&error));
            }
            reader.sounds.submit_positioned_unavailable(handle);
            return Some(handle);
        }
    };
    let started = match voice.spatial.clone() {
        Some(spatial) => reader
            .sounds
            .play_spatial(None, handle, clip, event_gain, spatial, None),
        None => reader.sounds.play_global(handle, clip, event_gain),
    };
    if !started {
        reader.sounds.stop_handle(handle);
    }
    Some(handle)
}
