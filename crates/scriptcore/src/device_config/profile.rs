//! Read the installed profile once. Saving writes the next startup profile.
//! Applying publishes a snapshot for runtime consumers independently of save.
use std::{
    collections::BTreeMap,
    fs,
    io::{self, Write},
    path::PathBuf,
    sync::{Arc, OnceLock, RwLock},
};

pub(crate) mod telemetry;

pub(super) fn directory() -> Option<PathBuf> {
    Some(
        PathBuf::from(std::env::var_os("OPENHOOD_BOOT_SCRATCH").filter(|s| !s.is_empty())?)
            .join("device"),
    )
}

fn load() -> Option<Arc<str>> {
    let data = directory()
        .and_then(|d| fs::read(d.join("Options.ini")).ok())
        .or_else(|| {
            let root = std::env::var_os("OPENHOOD_USER_DIR").filter(|dir| !dir.is_empty())?;
            fs::read(PathBuf::from(root).join("Options.ini")).ok()
        })?;
    Some(Arc::from(String::from_utf8_lossy(&data).as_ref()))
}

fn active() -> &'static RwLock<Option<Arc<str>>> {
    static CURRENT: OnceLock<RwLock<Option<Arc<str>>>> = OnceLock::new();
    CURRENT.get_or_init(|| RwLock::new(load()))
}

pub(crate) fn read() -> Option<Arc<str>> {
    active().read().unwrap_or_else(|e| e.into_inner()).clone()
}

fn merged(profile: &str, updates: &BTreeMap<String, String>) -> String {
    let mut lines = Vec::new();
    let mut inside = false;
    let mut inserted = false;
    let append = |lines: &mut Vec<String>| {
        for (key, value) in updates {
            if !key.is_empty()
                && !key.contains(['\n', '\r', '[', ']', '=', '\0'])
                && !value.contains(['\n', '\r', '\0'])
            {
                lines.push(format!("{key} = {value}"));
            }
        }
    };
    for line in profile.trim_start_matches('\u{feff}').lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') {
            inside = trimmed.eq_ignore_ascii_case("[Options]");
            lines.push(line.to_owned());
            if inside && !inserted {
                append(&mut lines);
                inserted = true;
            }
        } else if !(inside
            && trimmed
                .split_once('=')
                .is_some_and(|(key, _)| updates.contains_key(&key.trim().to_ascii_lowercase())))
        {
            lines.push(line.to_owned());
        }
    }
    if !inserted {
        lines.push("[Options]".into());
        append(&mut lines);
    }
    lines.push(String::new());
    lines.join("\r\n")
}

pub(super) fn write(name: &str, data: &[u8]) -> io::Result<()> {
    let dir = directory()
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "missing scratch directory"))?;
    fs::create_dir_all(&dir)?;
    let temp = dir.join(format!(".{name}.{}.tmp", std::process::id()));
    let mut output = fs::File::create_new(&temp)?;
    let result = (|| {
        output.write_all(data)?;
        output.sync_all()?;
        drop(output);
        fs::rename(&temp, dir.join(name))
    })();
    if result.is_err() {
        let _ = fs::remove_file(temp);
    }
    result
}

pub(crate) fn commit(apply: bool) {
    {
        let state = super::state::state();
        let data = merged(
            read().as_deref().unwrap_or_default(),
            &state.profile_values(),
        );
        let name = if apply { "Applied.ini" } else { "Options.ini" };
        if let Err(e) = write(name, data.as_bytes()) {
            eprintln!("Cannot store OpenHood device profile {name}: {e}");
        }
        if !apply {
            return;
        }
        *active().write().unwrap_or_else(|e| e.into_inner()) = Some(Arc::from(data));
    }
    // Avoid holding the device lock when visiting scene services.
    crate::saved_native_reader::apply_device_profile();
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn replace_all_duplicates_in_options_and_keep_foreign_groups() {
        let input="\u{feff}[Other]\nmute = 5\n[OPTIONS]\nMute=0\nresolution=123 456 60\nmute=1\n[X]\nmute=3";
        let new = merged(
            input,
            &BTreeMap::from([
                ("mute".into(), "2".into()),
                ("extra\nunsafe".into(), "7".into()),
            ]),
        );
        assert_eq!(new,"[Other]\r\nmute = 5\r\n[OPTIONS]\r\nmute = 2\r\nresolution=123 456 60\r\n[X]\r\nmute=3\r\n");
        assert_eq!(merged("", &BTreeMap::new()), "[Options]\r\n");
    }
}
