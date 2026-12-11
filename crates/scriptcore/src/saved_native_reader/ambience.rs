//! World ambient layers of the mounted save: built when the world mounts,
//! updated with the sound clock from the world clock, the weather and the
//! script camera.

use std::collections::HashMap;

use oh_audio::{
    ambience::{Ambience, AmbienceHost},
    ObjectSounds,
};

use super::{Reader, READERS};
use crate::object_audio::{audio_position, mixer_quality, resolve_instance, Source};

/// Product bits of the packs whose list variants the mixer tries.
const PETS: u32 = 0x200;
const SEASONS: u32 = 0x8000;

/// Build the layers of the active world. `world` is the stem of the world
/// file. Missing content leaves the world without layers.
pub(crate) fn start(world: Option<&str>) {
    let flags = crate::resources::installed_product_flags();
    let suffixes: Vec<&str> = [(PETS, "_pets"), (SEASONS, "_seasons")]
        .into_iter()
        .filter(|(bit, _)| flags & bit != 0)
        .map(|(_, suffix)| suffix)
        .collect();
    let name = world.map(oh_formats::audio_layers::layer_world_name);
    let layers = crate::resources::player_vfs()
        .and_then(|vfs| crate::object_audio::ambient_layers(vfs, name.as_deref(), &suffixes))
        .unwrap_or_default();
    if let Ok(mut readers) = READERS.lock() {
        if let Some(reader) = readers.active.as_mut() {
            reader.ambient_sources.clear();
            reader.ambience = Some(Ambience::new(layers, 1));
        }
    }
}

/// One layer update of `seconds` after the sound clock advanced.
pub(super) fn update(reader: &mut Reader, seconds: f32) {
    let Some(ambience) = reader.ambience.as_mut() else {
        return;
    };
    let sounds = &mut reader.sounds;
    ambience.release_finished(|handle| sounds.is_active(handle));
    // Without a world weather system the snapshot is dry and seasonless.
    let tick = i64::try_from(crate::tasks::oh_task_now()).unwrap_or(0);
    let seconds_of_day = crate::ambient_world::seconds_of_day(tick);
    for (name, value) in crate::ambient_world::inputs(Default::default(), seconds_of_day) {
        ambience.set_input(name, value);
    }
    let listener = reader.applied_camera.map_or([0.; 3], |camera| camera.eye);
    let mut host = Voices {
        sounds,
        sources: &mut reader.ambient_sources,
    };
    // World emitters (tree points) are not registered yet.
    ambience.update(seconds, listener, &[], &mut host);
}

struct Voices<'a> {
    sounds: &'a mut ObjectSounds,
    sources: &'a mut HashMap<u64, Source>,
}

impl AmbienceHost for Voices<'_> {
    fn start(&mut self, event: u64, position: Option<[f32; 3]>) -> Option<u32> {
        let source = self
            .sources
            .entry(event)
            .or_insert_with(|| {
                crate::resources::player_vfs()
                    .and_then(|vfs| resolve_instance(vfs, event, mixer_quality()))
                    .unwrap_or(Source::Unsupported)
            })
            .clone();
        let Source::Resident(voice) = source else {
            return None;
        };
        let name = format!("{event:016X}");
        let handle = match position {
            Some(position) => {
                let spatial = voice.spatial.clone()?;
                let handle = self
                    .sounds
                    .reserve_positioned(&name, audio_position(position));
                if handle == 0 {
                    return None;
                }
                self.sounds.limit_voices(None, handle, voice.polyphony);
                self.sounds.play_spatial(
                    None,
                    handle,
                    voice.next_clip(),
                    voice.gain,
                    spatial,
                    None,
                );
                handle
            }
            None => {
                let handle = self.sounds.reserve_global(&name);
                if handle == 0 {
                    return None;
                }
                self.sounds.limit_voices(None, handle, voice.polyphony);
                self.sounds
                    .play_global(handle, voice.next_clip(), voice.gain);
                handle
            }
        };
        Some(handle)
    }

    fn stop(&mut self, handle: u32) {
        self.sounds.stop_handle(handle);
    }
}
