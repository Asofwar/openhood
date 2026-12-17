//! Media status for the supported installed Steam release.
//! No optical device is opened and no check is run during bootstrap.

use std::sync::atomic::{AtomicBool, Ordering};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(i32)]
enum MediaResult {
    Satisfied = 0,
    Failure = 1,
    NotFound = 2,
}

#[derive(Default)]
struct Status {
    failed: AtomicBool,
}

impl Status {
    fn query(&self, version_file: Option<&str>, registered: impl FnOnce() -> bool) -> MediaResult {
        let version = version_file.and_then(|text| {
            text.trim_start_matches('\u{feff}')
                .lines()
                .find_map(|line| {
                    let (k, v) = line.split_once('=')?;
                    k.trim()
                        .eq_ignore_ascii_case("GameVersion")
                        .then(|| v.trim())
                })
        });
        // The digital SKU has no optical media requirement. Its installation
        // check is the same one already exposed to GameUtils.
        let result = if version != Some("1.67.2.024037") {
            MediaResult::NotFound
        } else if registered() {
            MediaResult::Satisfied
        } else {
            MediaResult::Failure
        };
        self.failed
            .store(result == MediaResult::Failure, Ordering::Relaxed);
        result
    }

    fn failed(&self) -> bool {
        self.failed.load(Ordering::Relaxed)
    }
}

#[cfg(native_stubs)]
static CURRENT: Status = Status {
    failed: AtomicBool::new(false),
};

#[cfg(native_stubs)]
pub(crate) fn installed_media() -> i32 {
    let text = std::env::var_os("OPENHOOD_GAME_DIR")
        .filter(|root| !root.is_empty())
        .and_then(|root| {
            std::fs::read_to_string(std::path::PathBuf::from(root).join("Game/Bin/skuversion.txt"))
                .ok()
        });
    CURRENT.query(text.as_deref(), || {
        crate::game_locale::valid_installation() != 0
    }) as i32
}

#[cfg(native_stubs)]
pub(crate) fn failed() -> i32 {
    i32::from(CURRENT.failed())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn steam_uses_the_existing_installation_result_without_a_physical_drive() {
        let state = Status::default();
        let steam = Some("\u{feff}GameVersion = 1.67.2.024037 \r\nOther = ignored\r\n");
        assert!(!state.failed());
        assert_eq!(state.query(steam, || false), MediaResult::Failure);
        assert!(state.failed());
        assert_eq!(state.query(steam, || true), MediaResult::Satisfied);
        assert!(!state.failed());
    }

    #[test]
    fn an_unknown_or_missing_edition_cannot_be_assumed_to_be_steam() {
        for text in [
            None,
            Some(""),
            Some("GameVersion=1.67.2.0240370"),
            Some("Other=1.67.2.024037"),
        ] {
            let state = Status::default();
            assert_eq!(state.query(text, || unreachable!()), MediaResult::NotFound);
            assert!(!state.failed());
        }
    }
}
