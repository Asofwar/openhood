//! A developer request to keep the scripts' camera on one Sim.
//!
//! The scripts choose what a Sim does by whether their camera sees it, and in
//! an unattended session that camera keeps the pose of the save. The window
//! only passes the request on: the managed side calls the game's own follow.

use std::ffi::OsStr;

use anyhow::{ensure, Result};

pub(super) const VARIABLE: &str = "OPENHOOD_LIVE_FOLLOW";

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum LiveFollow {
    /// The Sim the player has selected, also after another one is selected.
    Played,
    Id(u64),
    /// A full name or a first name.
    Name(String),
}

/// Reads the value of `OPENHOOD_LIVE_FOLLOW` and a message about an ignored
/// value. A P01 measurement must keep the saved camera, so a valid request
/// stops it before it starts.
pub(crate) fn requested(
    value: Option<&OsStr>,
    measured: bool,
) -> Result<(Option<LiveFollow>, Option<String>)> {
    let Some(value) = value.filter(|value| !value.is_empty()) else {
        return Ok((None, None));
    };
    let Some(follow) = value.to_str().and_then(parse) else {
        let warning = format!(
            "{VARIABLE}={value:?} is ignored: expected 1 for the played Sim, 16 hexadecimal digits of an ID, or a name"
        );
        return Ok((None, Some(warning)));
    };
    ensure!(
        !measured,
        "{VARIABLE} cannot be combined with the P01 measurement, which keeps the saved camera"
    );
    Ok((Some(follow), None))
}

fn parse(value: &str) -> Option<LiveFollow> {
    if value == "1" {
        return Some(LiveFollow::Played);
    }
    let digits = value.strip_prefix("0x").unwrap_or(value);
    if digits.len() == 16 && digits.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        let id = u64::from_str_radix(digits, 16).ok()?;
        return (id != 0).then_some(LiveFollow::Id(id));
    }
    // A shorter or longer number is a mistyped ID, not a name. It can begin
    // with a letter, while a name such as Abe has no digit.
    let mistyped = value.bytes().all(|byte| byte.is_ascii_hexdigit())
        && value.bytes().any(|byte| byte.is_ascii_digit());
    (value.starts_with(char::is_alphabetic) && !mistyped)
        .then(|| LiveFollow::Name(value.to_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(value: &str, measured: bool) -> Result<(Option<LiveFollow>, Option<String>)> {
        requested(Some(OsStr::new(value)), measured)
    }

    #[test]
    fn a_request_names_the_played_sim_an_id_or_a_name() {
        let id = LiveFollow::Id(0x880f_00e0_8440_7590);
        for (value, expected) in [
            ("1", LiveFollow::Played),
            ("880F00E084407590", id.clone()),
            ("0x880f00e084407590", id),
            ("Кода", LiveFollow::Name("Кода".into())),
            ("Ada Lane", LiveFollow::Name("Ada Lane".into())),
            ("Abe", LiveFollow::Name("Abe".into())),
        ] {
            assert_eq!(read(value, false).unwrap(), (Some(expected), None));
            let error = read(value, true).unwrap_err().to_string();
            assert!(error.contains(VARIABLE), "{error}");
        }
    }

    #[test]
    fn another_value_is_reported_and_ignored() {
        for value in [
            "0",
            "2",
            "0x31",
            "880F00E08440759",
            "AE0F00E08440759",
            "0000000000000000",
            " Ada",
        ] {
            for measured in [false, true] {
                let (follow, warning) = read(value, measured).unwrap();
                assert_eq!(follow, None, "{value}");
                let warning = warning.expect("an invalid value is reported");
                assert!(warning.contains(VARIABLE) && warning.contains(value));
            }
        }
    }

    #[test]
    fn without_the_variable_nothing_is_requested() {
        for unset in [None, Some(OsStr::new(""))] {
            for measured in [false, true] {
                assert_eq!(requested(unset, measured).unwrap(), (None, None));
            }
        }
    }
}
