//! Starts of the sounds of objects, clips and scripts. The samples of an
//! event are read on another thread, and a sound started before that gets
//! its voice from the first pass of the sound clock that finds them read.

use oh_dbpf::Tgi;

use super::{error_detail, refuse_script_sound, Reader, SoundRequest};
use crate::object_audio::{
    audio_position, mixer_quality, resolve, resolve_later, Resident, Source,
};
#[cfg(not(test))]
use crate::resources::player_vfs as packages;

/// Tests may bring packages of their own.
#[cfg(test)]
fn packages() -> anyhow::Result<&'static oh_vfs::Vfs> {
    tests::PACKAGES
        .get()
        .map_or_else(crate::resources::player_vfs, Ok)
}

/// The check that refuses an event whose packages cannot be read.
pub(super) const UNREADABLE: &str = "resolve_error";

/// A sound to start on its reserved ID.
pub(super) struct Start {
    pub(super) handle: u32,
    pub(super) voice: Resident,
    pub(super) by: Starter,
}

pub(super) enum Starter {
    /// An object sound; the request that [`SoundRequest`] borrows.
    Object {
        entry: &'static str,
        owner: u64,
        target: Option<u64>,
        requested: String,
        flags: u32,
        clip: Option<Tgi>,
        event: String,
        /// Where the object was when the sound was asked for.
        place: Option<[f32; 3]>,
    },
    /// A script sound, by the native that started it.
    Script {
        entry: &'static str,
        event: String,
        position: Option<[f32; 3]>,
    },
}

impl Starter {
    fn event(&self) -> &str {
        match self {
            Self::Object { event, .. } | Self::Script { event, .. } => event,
        }
    }

    fn refuse(&self, reader: &mut Reader, check: &str, detail: &str) {
        match self {
            Self::Object {
                entry,
                owner,
                target,
                requested,
                flags,
                clip,
                event,
                ..
            } => SoundRequest {
                entry,
                owner: *owner,
                target: *target,
                name: requested,
                flags: *flags,
                clip: *clip,
            }
            .refuse(reader, check, || format!(" event={event:?}{detail}")),
            Self::Script {
                entry,
                event,
                position,
            } => {
                let place = place_detail(*position);
                refuse_script_sound(reader, entry, check, event, &(place + detail));
            }
        }
    }
}

/// The part of a trace line that carries the point of a positioned sound.
pub(super) fn place_detail(position: Option<[f32; 3]>) -> String {
    position.map_or_else(String::new, |position| format!(" position={position:?}"))
}

/// Starts a declared sound, or leaves it to [`start_read`] while the samples
/// of its event are still being read. Sounds of one event start in order.
pub(super) fn begin(reader: &mut Reader, start: Start) {
    if start.voice.is_reading() {
        if reader.sounds.await_samples(start.handle) {
            // A stopped sound may have left the ID with its own start.
            reader
                .unread_sounds
                .retain(|other| other.handle != start.handle);
            reader.unread_sounds.push(start);
        }
        return;
    }
    start_read(reader);
    play(reader, &start);
}

/// Starts the waiting sounds whose samples are read by now, in the order
/// they were asked for. One that was stopped meanwhile is dropped.
pub(super) fn start_read(reader: &mut Reader) {
    let mut index = 0;
    while let Some(start) = reader.unread_sounds.get(index) {
        if start.voice.is_reading() {
            index += 1;
            continue;
        }
        let start = reader.unread_sounds.remove(index);
        if reader.sounds.end_await(start.handle) {
            play(reader, &start);
        }
    }
}

fn play(reader: &mut Reader, start: &Start) {
    let Start { handle, voice, by } = start;
    if let Some(error) = voice.unreadable() {
        // The next start of the event reads it again.
        if reader.sound_sources.get(by.event()).is_some_and(is_failed) {
            reader.sound_sources.remove(by.event());
        }
        by.refuse(reader, UNREADABLE, &error_detail(error));
        return;
    }
    let (owner, clip) = match by {
        Starter::Object { owner, clip, .. } => (Some(*owner), *clip),
        Starter::Script { .. } => (None, None),
    };
    let Some((sample, gain)) = voice.next_voice_for(clip) else {
        // A play its probability refuses, or whose sample is absent,
        // completes without a voice.
        let submitted = match owner {
            Some(owner) => reader.sounds.submit_unavailable(owner, *handle),
            None => reader.sounds.submit_positioned_unavailable(*handle),
        };
        if !submitted && owner.is_some() {
            by.refuse(reader, "unavailable_completion", "");
        }
        return;
    };
    let started = match (voice.spatial.clone(), by) {
        (Some(spatial), Starter::Object { owner, place, .. }) => {
            let position = object_place(reader, *owner).or(*place);
            position.is_some()
                && reader.sounds.play_spatial(
                    Some(*owner),
                    *handle,
                    sample,
                    gain,
                    spatial,
                    position,
                )
        }
        (Some(spatial), Starter::Script { .. }) => reader
            .sounds
            .play_spatial(None, *handle, sample, gain, spatial, None),
        (None, Starter::Object { owner, .. }) => {
            reader.sounds.play_resident(*owner, *handle, sample, gain)
        }
        // TS3W posts the point for any event, but only a positional one
        // reads it.
        (None, Starter::Script { .. }) => reader.sounds.play_global(*handle, sample, gain),
    };
    if !started {
        by.refuse(reader, "voice", "");
    }
}

pub(super) fn object_place(reader: &Reader, owner: u64) -> Option<[f32; 3]> {
    let pose = reader.world.world_pose(owner)?;
    Some(audio_position(pose.position))
}

fn is_failed(source: &Source) -> bool {
    matches!(source, Source::Resident(voice) if voice.unreadable().is_some())
}

/// The event of a sound, from the reader's cache or the player's packages,
/// with the detail of a failed resolution for the trace line. Its samples may
/// still be being read: [`begin`] starts it.
pub(super) fn source(reader: &mut Reader, name: &str) -> (Source, String) {
    if let Some(source) = reader.sound_sources.get(name) {
        return (source.clone(), String::new());
    }
    let source = packages().and_then(|vfs| resolve_later(vfs, name, mixer_quality()));
    if let Ok(source) = &source {
        reader.sound_sources.insert(name.to_owned(), source.clone());
    }
    or_refusal(source)
}

/// [`source`] with its samples, for a voice that has to start at once.
pub(super) fn read_source(reader: &mut Reader, name: &str) -> (Source, String) {
    let is_reading =
        |source: &Source| matches!(source, Source::Resident(voice) if voice.is_reading());
    let known = reader.sound_sources.get(name);
    if let Some(source) = known.filter(|source| !is_reading(source) && !is_failed(source)) {
        return (source.clone(), String::new());
    }
    let source = packages().and_then(|vfs| resolve(vfs, name, mixer_quality()));
    if let Ok(source) = &source {
        // The sounds that wait for an event stay before its later ones.
        if !reader.sound_sources.get(name).is_some_and(is_reading) {
            reader.sound_sources.insert(name.to_owned(), source.clone());
        }
    }
    or_refusal(source)
}

/// A failure is not cached, so that every refusal carries the error.
fn or_refusal(source: anyhow::Result<Source>) -> (Source, String) {
    match source {
        Ok(source) => (source, String::new()),
        Err(error) => (Source::Unsupported(UNREADABLE), error_detail(&error)),
    }
}

#[cfg(test)]
mod tests;
