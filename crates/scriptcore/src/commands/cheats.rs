//! The native testing command set is independent of managed registrations.
//! A script may shadow a name. Disabling testing never removes script handlers.
use super::{id, registry, Definition, Registry};
use crate::installed_image::{installed_file, section, word, ImageSection, Section};
use anyhow::{Context, Result};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Mutex, PoisonError,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Kind {
    PlaySounds,
    RecordVideo,
}

static MUTED: AtomicBool = AtomicBool::new(false);
pub(crate) fn output_muted() -> bool {
    MUTED.load(Ordering::Acquire)
}

impl Kind {
    fn name(self) -> &'static str {
        match self {
            Self::PlaySounds => "playsounds",
            Self::RecordVideo => "recordvideo",
        }
    }

    pub(super) fn invoke(self, args: &[u8]) {
        match self {
            Self::PlaySounds => {
                let mute = match args.first().copied() {
                    Some(6) => true,
                    Some(1..=4) => args.get(1..5) == Some(&[0; 4]),
                    _ => false,
                };
                MUTED.store(mute, Ordering::Release);
                crate::saved_native_reader::mute_sound_output(mute);
            }
            Self::RecordVideo => {
                let options = Video::parse(args);
                crate::recording::quick_clip(
                    options.quality,
                    options.size,
                    options.flv,
                    options.with_ui,
                    options.seconds,
                    options.audio,
                    options.virtual_time,
                );
            }
        }
    }
}

#[derive(Debug, PartialEq)]
struct Video {
    size: u32,
    quality: u32,
    seconds: u32,
    with_ui: bool,
    flv: bool,
    audio: bool,
    virtual_time: bool,
}

impl Video {
    // The console command has its own defaults, independent of Options.ini.
    fn parse(mut args: &[u8]) -> Self {
        let mut video = Self {
            size: 1,
            quality: 1,
            seconds: 10,
            with_ui: true,
            flv: false,
            audio: false,
            virtual_time: false,
        };
        while let Some((&kind, tail)) = args.split_first() {
            let length = match kind {
                1 | 2 => 8,
                3 | 4 => 4,
                5 | 6 => 0,
                7 if tail.len() >= 4 => 4 + 2 * word(tail, 0) as usize,
                _ => break,
            };
            let Some(value) = tail.get(..length) else {
                break;
            };
            args = &tail[length..];
            if kind == 4 {
                let seconds = word(value, 0);
                if seconds as i32 > 0 {
                    video.seconds = seconds;
                }
            }
            if kind != 7 {
                continue;
            }
            let text = value[4..]
                .chunks_exact(2)
                .map(|v| u16::from_le_bytes([v[0], v[1]]))
                .collect::<Vec<_>>();
            match String::from_utf16_lossy(&text)
                .to_ascii_lowercase()
                .as_str()
            {
                "small" => video.size = 0,
                "medium" => video.size = 1,
                "large" => video.size = 2,
                "low" => video.quality = 0,
                "moderate" => video.quality = 1,
                "high" => video.quality = 2,
                "max" => video.quality = 3,
                "virtualtime" => video.virtual_time = true,
                "noui" => video.with_ui = false,
                "flv" => video.flv = true,
                "audio" => video.audio = true,
                _ => {}
            }
        }
        video
    }
}

fn text_at(section: &ImageSection, address: u32) -> Option<Vec<u16>> {
    let offset = address.checked_sub(section.address)? as usize;
    if offset % 2 != 0 {
        return None;
    }
    let mut text = Vec::new();
    for pair in section.bytes.get(offset..)?.chunks_exact(2).take(4096) {
        let ch = u16::from_le_bytes([pair[0], pair[1]]);
        if ch == 0 {
            return (!text.is_empty() && String::from_utf16(&text).is_ok()).then_some(text);
        }
        text.push(ch);
    }
    None
}

// The installed command descriptors hold the public name and display text.
// Read only data sections. Never invoke or retain an address from the image.
fn definition(kind: Kind, data: &[u8], strings: &ImageSection) -> Option<Definition> {
    let name: Vec<u16> = kind.name().encode_utf16().collect();
    let mut unique = None;
    for record in data.windows(16).step_by(4) {
        let name_address = word(record, 4);
        let Some(start) = name_address.checked_sub(strings.address) else {
            continue;
        };
        let Some(candidate) = strings
            .bytes
            .get(start as usize..)
            .and_then(|b| b.get(..(name.len() + 1) * 2))
        else {
            continue;
        };
        if !candidate
            .chunks_exact(2)
            .map(|p| u16::from_le_bytes([p[0], p[1]]))
            .eq(name.iter().copied().chain(std::iter::once(0)))
        {
            continue;
        }
        let Some(help) = text_at(strings, word(record, 8)) else {
            continue;
        };
        if unique.is_some() {
            return None;
        }
        unique = Some(Definition {
            name: name.clone(),
            help,
            hidden: record[12] != 0,
        });
    }
    unique
}

fn installed() -> Result<[(Kind, Definition); 2]> {
    let mut file = installed_file()?;
    let names = section(&mut file, Section::ReadOnly)?;
    let descriptors = section(&mut file, Section::Data)?;
    let get = |kind| {
        definition(kind, &descriptors.bytes, &names)
            .map(|d| (kind, d))
            .with_context(|| format!("missing {} command descriptor", kind.name()))
    };
    Ok([get(Kind::PlaySounds)?, get(Kind::RecordVideo)?])
}

impl Registry {
    fn enable(&mut self, commands: impl IntoIterator<Item = (Kind, Definition)>) {
        for (kind, definition) in commands {
            self.native.insert(id(&definition.name), (definition, kind));
        }
    }
    fn disable(&mut self) {
        self.native.clear();
        self.pending.retain(|(_, native, _)| native.is_none());
    }
}

pub(crate) fn register(enabled: bool) {
    static HOOK: Mutex<Option<u32>> = Mutex::new(None);
    let mut hook = HOOK.lock().unwrap_or_else(PoisonError::into_inner);
    if !enabled {
        registry().disable();
        if let Some(handle) = hook.take() {
            crate::windows::remove_trigger_hook(handle);
        }
        return;
    }
    if hook.is_none() {
        // The global cheat map is active immediately, below ordinary UI bindings.
        *hook =
            crate::windows::add_trigger_hook(crate::windows::main_window(), "cheat", 0, -1, false)
                .filter(|&v| v != 0);
    }
    if !registry().native.is_empty() {
        return;
    }
    match installed() {
        Ok(commands) => registry().enable(commands),
        Err(error) => {
            eprintln!("Cannot load native testing commands: {error:#}");
            crate::saved_native_reader::record_unimplemented("GameUtils_RegisterCheats");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn units(s: &str) -> Vec<u16> {
        s.encode_utf16().collect()
    }

    #[test]
    fn parsing_keeps_the_last_positive_duration_and_named_options() {
        let mut line = units("Large 3 NoUi flv Max 0 14 audio VirtualTime -1");
        let end = line.len();
        line.push(0);
        let mut cursor = 0;
        let mut args = Vec::new();
        while let Some(range) = super::super::word(&line[..end], &mut cursor) {
            super::super::encode(&line, range, &mut args);
        }
        assert_eq!(
            Video::parse(&args),
            Video {
                size: 2,
                quality: 3,
                seconds: 14,
                with_ui: false,
                flv: true,
                audio: true,
                virtual_time: true
            }
        );
    }

    #[test]
    fn registration_uses_local_help_and_preserves_script_commands() {
        let address = 128u32;
        let kind = Kind::PlaySounds;
        let name = units(kind.name());
        let mut contents = name.clone();
        contents.push(0);
        let help = address + (contents.len() * 2) as u32;
        contents.extend(units("test help"));
        contents.push(0);
        let strings = ImageSection {
            address,
            bytes: contents.into_iter().flat_map(u16::to_le_bytes).collect(),
        };
        let data = [7, address, help, 0]
            .into_iter()
            .flat_map(u32::to_le_bytes)
            .collect::<Vec<_>>();
        let mut table = Registry::default();
        let load = || definition(kind, &data, &strings).unwrap();
        table.enable([(kind, load())]);
        table.enable([(kind, load())]);
        assert_eq!(table.list(), units("playsounds - test help\n"));
        let key = id(&name);
        table.definitions.insert(
            key,
            Definition {
                name: name.clone(),
                help: units("script"),
                hidden: false,
            },
        );
        table.pending.push_back((key, None, Vec::new()));
        table.pending.push_back((key, Some(kind), Vec::new()));
        table.disable();
        assert_eq!(table.find(&name).unwrap().help, units("script"));
        assert_eq!(table.pending.len(), 1);
        assert!(table.native.is_empty());
    }
}
