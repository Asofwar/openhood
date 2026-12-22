//! Script name modifiers of object sounds (`Audio_SetEventModifiersImpl`).
//!
//! The scripts register modifier delegates once. Before an object sound's
//! event is looked up, the audio `modifiers` table gives the modifier keys
//! for its name (the complete name, else the prefix through the first
//! underscore). Each key in order rewrites the same name: `vox` calls the
//! sim modifier, `objectquality` the quality modifier, and the hash of a
//! listed skill name the skill modifier with that skill. Unknown keys are
//! skipped. The event is then the one named by the rewritten name; there
//! is no fallback to the original name.
//!
//! The delegates stay on the managed side: OpenHood's compat layer keeps
//! them and roots one managed sink here, which this module calls for each
//! key with the owner and a 128-byte ASCII name buffer.
//!
//! See `docs/scriptcore/Audio.md`, «Модификаторы имени события».

#![cfg_attr(not(native_stubs), allow(dead_code))]

use std::sync::OnceLock;

use oh_formats::audio_tuning::{self, Modifiers};

/// Size of the name buffer, terminator included.
pub(crate) const NAME_BUFFER: usize = 128;

/// Which delegate a modifier key selects.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub(crate) enum Kind {
    Sim = 1,
    Skill = 2,
    Quality = 3,
}

/// What the sim modifier reports about the sim's voice.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct SimVoice {
    /// Age class (people 0-6, animals 0-2).
    pub(crate) age: f32,
    /// The sim's voice pitch modifier.
    pub(crate) pitch: f32,
    /// Creature flags: [`MUMMY`], [`FRANKENSTEIN`], [`GHOST`], [`ALIEN`],
    /// [`ROBOT`].
    pub(crate) flags: u32,
}

pub(crate) const MUMMY: u32 = 1;
pub(crate) const FRANKENSTEIN: u32 = 2;
pub(crate) const GHOST: u32 = 4;
pub(crate) const ALIEN: u32 = 8;
pub(crate) const ROBOT: u32 = 16;

/// The managed sink: modifier kind, owner, name buffer of
/// [`NAME_BUFFER`] bytes rewritten in place, for a skill the NUL-terminated
/// ASCII skill name (null otherwise), and the sim modifier's age, voice
/// pitch and flags.
type ModifierSink =
    extern "system" fn(u32, u64, *mut u8, *const u8, *mut f32, *mut f32, *mut u32) -> i32;

/// What a modifier that OpenHood answers itself does to a name.
#[derive(Debug, PartialEq)]
pub(crate) enum Word {
    /// Follows the name after an underscore.
    Append(String),
    /// Nothing is heard.
    Silence,
}

static SINK: OnceLock<ModifierSink> = OnceLock::new();
static TABLE: OnceLock<Option<Modifiers>> = OnceLock::new();

/// Roots the managed modifier sink.
#[allow(unsafe_code)]
#[no_mangle]
pub extern "system" fn oh_audio_enable_modifiers(sink: Option<ModifierSink>) -> i32 {
    i32::from(sink.is_some_and(|sink| SINK.set(sink).is_ok()))
}

/// The object sound's name after the modifiers of its table entry, and
/// what the sim modifier reported when it ran.
#[cfg(native_stubs)]
pub(crate) fn apply(
    owner: u64,
    name: &str,
    word: impl FnMut(u32) -> Option<Word>,
) -> (String, Option<SimVoice>) {
    let table = TABLE.get_or_init(|| {
        crate::resources::player_vfs()
            .ok()
            .and_then(|vfs| crate::object_audio::modifiers_table(vfs).ok().flatten())
    });
    let mut voice = None;
    let name = match table {
        Some(table) => rewrite_with(table, name, word, |kind, skill, buffer| {
            if let Some(reported) = SINK
                .get()
                .and_then(|sink| call(*sink, kind, owner, skill, buffer))
            {
                voice = Some(reported);
            }
        }),
        None => name.to_owned(),
    };
    (name, voice)
}

/// Applies each modifier key of the name's entry, in order, to one buffer.
#[cfg(test)]
fn rewrite(
    table: &Modifiers,
    name: &str,
    modify: impl FnMut(Kind, Option<&str>, &mut [u8; NAME_BUFFER]),
) -> String {
    rewrite_with(table, name, |_| None, modify)
}

fn rewrite_with(
    table: &Modifiers,
    name: &str,
    mut word: impl FnMut(u32) -> Option<Word>,
    mut modify: impl FnMut(Kind, Option<&str>, &mut [u8; NAME_BUFFER]),
) -> String {
    let Some(keys) = table.keys(name) else {
        return name.to_owned();
    };
    let mut buffer = [0u8; NAME_BUFFER];
    let length = name.len().min(NAME_BUFFER - 1);
    buffer[..length].copy_from_slice(&name.as_bytes()[..length]);
    for &key in keys {
        if let Some(word) = word(key) {
            let Word::Append(value) = word else {
                return String::new();
            };
            let end = buffer
                .iter()
                .position(|&b| b == 0)
                .unwrap_or(NAME_BUFFER - 1);
            let mut used = end;
            for b in std::iter::once(b'_')
                .chain(value.bytes())
                .take(NAME_BUFFER - 1 - end)
            {
                buffer[used] = b;
                used += 1;
            }
            buffer[used] = 0;
            continue;
        }
        let (kind, skill) = match key {
            audio_tuning::SIM_MODIFIER => (Kind::Sim, None),
            audio_tuning::QUALITY_MODIFIER => (Kind::Quality, None),
            _ => match table.skill(key) {
                Some(skill) => (Kind::Skill, Some(skill)),
                None => continue,
            },
        };
        modify(kind, skill, &mut buffer);
        buffer[NAME_BUFFER - 1] = 0;
    }
    let end = buffer.iter().position(|&b| b == 0).unwrap_or(NAME_BUFFER);
    String::from_utf8_lossy(&buffer[..end]).into_owned()
}

#[allow(unsafe_code)]
fn call(
    sink: ModifierSink,
    kind: Kind,
    owner: u64,
    skill: Option<&str>,
    buffer: &mut [u8; NAME_BUFFER],
) -> Option<SimVoice> {
    let skill = skill.map(|skill| {
        let mut bytes = skill.as_bytes().to_vec();
        bytes.push(0);
        bytes
    });
    let skill = skill
        .as_ref()
        .map_or(std::ptr::null(), |bytes| bytes.as_ptr());
    let mut voice = SimVoice::default();
    let ran = sink(
        kind as u32,
        owner,
        buffer.as_mut_ptr(),
        skill,
        &mut voice.age,
        &mut voice.pitch,
        &mut voice.flags,
    );
    (ran != 0 && kind == Kind::Sim).then_some(voice)
}

/// The effects the sim's creature flags give a voice, applied in the
/// original's order so a later flag wins. The ring modulator and the delay
/// exist only in the voice template of `vox` events.
pub(crate) fn creature_effects(
    flags: u32,
    vox: bool,
    mummy_lowpass: Option<f32>,
) -> oh_audio::VoiceEffects {
    let mut effects = oh_audio::VoiceEffects::default();
    if flags & MUMMY != 0 {
        effects.lowpass = mummy_lowpass;
    }
    if !vox {
        if flags & GHOST != 0 {
            effects.wet = 0.8;
            effects.send = 0.42;
        }
        return effects;
    }
    if flags & FRANKENSTEIN != 0 {
        effects.ring_frequency = 200.;
    }
    if flags & ALIEN != 0 {
        effects.delay = 0.03;
        effects.feedback = 0.5;
        effects.wet = 0.4;
        effects.send = 0.42;
    }
    if flags & ROBOT != 0 {
        effects.ring_frequency = 75.;
    }
    if flags & GHOST != 0 {
        effects.delay = 0.2;
        effects.feedback = 0.2;
        effects.wet = 0.8;
        effects.send = 0.42;
    }
    effects
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table() -> Modifiers {
        let mut table = Modifiers::default();
        table.lists.insert(
            audio_tuning::name_hash("vo_"),
            vec![
                audio_tuning::SIM_MODIFIER,
                0x1234_5678,
                audio_tuning::name_hash("guitar"),
            ],
        );
        table.skills.push("guitar".into());
        table
    }

    fn append(buffer: &mut [u8; NAME_BUFFER], suffix: &str) {
        let end = buffer.iter().position(|&b| b == 0).unwrap();
        for (i, byte) in suffix.bytes().enumerate() {
            if end + i < NAME_BUFFER {
                buffer[end + i] = byte;
            }
        }
    }

    #[test]
    fn keys_rewrite_one_name_in_order_and_unknown_keys_are_skipped() {
        let mut seen = Vec::new();
        let name = rewrite(&table(), "vo_laugh", |kind, skill, buffer| {
            seen.push((kind, skill.map(str::to_owned)));
            match kind {
                Kind::Sim => append(buffer, "_m_a"),
                _ => append(buffer, "_c"),
            }
        });
        assert_eq!(name, "vo_laugh_m_a_c");
        assert_eq!(
            seen,
            vec![(Kind::Sim, None), (Kind::Skill, Some("guitar".to_owned()))]
        );
    }

    #[test]
    fn a_silenced_name_is_empty_whatever_follows() {
        let table = table();
        let name = |silence| {
            let word = |key| match key {
                0x1234_5678 if silence => Some(Word::Silence),
                0x1234_5678 => Some(Word::Append("wood".into())),
                _ => None,
            };
            rewrite_with(&table, "vo_laugh", word, |_, _, buffer| append(buffer, "x"))
        };
        assert_eq!(name(false), "vo_laughx_woodx");
        assert_eq!(name(true), "");
    }

    #[test]
    fn creature_flags_pick_the_voice_effects() {
        let robot = creature_effects(ROBOT | FRANKENSTEIN, true, Some(1500.));
        assert_eq!(robot.ring_frequency, 75.);
        assert_eq!(robot.lowpass, None);
        let ghost = creature_effects(GHOST | MUMMY, true, Some(1500.));
        assert_eq!((ghost.delay, ghost.feedback), (0.2, 0.2));
        assert_eq!((ghost.wet, ghost.send), (0.8, 0.42));
        assert_eq!(ghost.lowpass, Some(1500.));
        let alien = creature_effects(ALIEN, true, None);
        assert_eq!((alien.delay, alien.feedback, alien.wet), (0.03, 0.5, 0.4));
        // Without the vox template only the sends and the cutoff apply.
        let plain = creature_effects(GHOST | ROBOT, false, None);
        assert_eq!((plain.ring_frequency, plain.delay), (0., 0.));
        assert_eq!(plain.send, 0.42);
        assert_eq!(
            creature_effects(0, true, None),
            oh_audio::VoiceEffects::default()
        );
    }

    #[test]
    fn names_without_an_entry_are_kept_and_long_names_are_cut() {
        let name = rewrite(&table(), "obj_door", |_, _, _| unreachable!());
        assert_eq!(name, "obj_door");
        let name = rewrite(&table(), "vo_x", |_, _, buffer| {
            append(buffer, &"y".repeat(200))
        });
        assert_eq!(name.len(), NAME_BUFFER - 1);
    }
}
