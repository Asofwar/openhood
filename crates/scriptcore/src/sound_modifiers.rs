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

/// The managed sink: modifier kind, owner, name buffer of
/// [`NAME_BUFFER`] bytes rewritten in place, and for a skill the
/// NUL-terminated ASCII skill name (null otherwise).
type ModifierSink = extern "system" fn(u32, u64, *mut u8, *const u8) -> i32;

static SINK: OnceLock<ModifierSink> = OnceLock::new();
static TABLE: OnceLock<Option<Modifiers>> = OnceLock::new();

/// Roots the managed modifier sink.
#[allow(unsafe_code)]
#[no_mangle]
pub extern "system" fn oh_audio_enable_modifiers(sink: Option<ModifierSink>) -> i32 {
    i32::from(sink.is_some_and(|sink| SINK.set(sink).is_ok()))
}

/// The object sound's name after the modifiers of its table entry.
#[cfg(native_stubs)]
pub(crate) fn apply(owner: u64, name: &str) -> String {
    let table = TABLE.get_or_init(|| {
        crate::resources::player_vfs()
            .ok()
            .and_then(|vfs| crate::object_audio::modifiers_table(vfs).ok().flatten())
    });
    match (table, SINK.get()) {
        (Some(table), Some(sink)) => rewrite(table, name, |kind, skill, buffer| {
            call(*sink, kind, owner, skill, buffer)
        }),
        _ => name.to_owned(),
    }
}

/// Applies each modifier key of the name's entry, in order, to one buffer.
fn rewrite(
    table: &Modifiers,
    name: &str,
    mut modify: impl FnMut(Kind, Option<&str>, &mut [u8; NAME_BUFFER]),
) -> String {
    let Some(keys) = table.keys(name) else {
        return name.to_owned();
    };
    let mut buffer = [0u8; NAME_BUFFER];
    let length = name.len().min(NAME_BUFFER - 1);
    buffer[..length].copy_from_slice(&name.as_bytes()[..length]);
    for &key in keys {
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
) {
    let skill = skill.map(|skill| {
        let mut bytes = skill.as_bytes().to_vec();
        bytes.push(0);
        bytes
    });
    let skill = skill
        .as_ref()
        .map_or(std::ptr::null(), |bytes| bytes.as_ptr());
    sink(kind as u32, owner, buffer.as_mut_ptr(), skill);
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
    fn names_without_an_entry_are_kept_and_long_names_are_cut() {
        let name = rewrite(&table(), "obj_door", |_, _, _| unreachable!());
        assert_eq!(name, "obj_door");
        let name = rewrite(&table(), "vo_x", |_, _, buffer| {
            append(buffer, &"y".repeat(200))
        });
        assert_eq!(name.len(), NAME_BUFFER - 1);
    }
}
