//! A developer request for one death in an unattended live session.
//!
//! Natural deaths are rare, so a session can ask for one by its own game
//! clock. The window only passes the request on: the managed side calls the
//! game's own entry points and the game decides what follows.

use std::ffi::OsStr;

use anyhow::{ensure, Result};

const VARIABLE: &str = "OPENHOOD_LIVE_METEOR";

/// A day is enough to wait for in a session that somebody watches.
const MAX_MINUTES: i32 = 1440;

/// One requested event, `minutes` of game time after the first live frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct LiveDeath {
    pub(crate) minutes: i32,
    /// Ask the game to kill a household Sim instead of dropping a meteor.
    pub(crate) direct: bool,
}

/// Reads the value of `OPENHOOD_LIVE_METEOR` and a message about an ignored
/// value. A P01 measurement must run the saved household undisturbed, so a
/// valid request stops it before it starts.
pub(crate) fn requested(
    value: Option<&OsStr>,
    measured: bool,
) -> Result<(Option<LiveDeath>, Option<String>)> {
    let Some(value) = value.filter(|value| !value.is_empty()) else {
        return Ok((None, None));
    };
    let Some(death) = value.to_str().and_then(parse) else {
        let warning = format!(
            "{VARIABLE}={value:?} is ignored: expected 1 to {MAX_MINUTES} game minutes, or kill: and the minutes"
        );
        return Ok((None, Some(warning)));
    };
    ensure!(
        !measured,
        "{VARIABLE} cannot be combined with the P01 measurement, which must not change the household"
    );
    Ok((Some(death), None))
}

fn parse(value: &str) -> Option<LiveDeath> {
    let (minutes, direct) = match value.strip_prefix("kill:") {
        Some(minutes) => (minutes, true),
        None => (value, false),
    };
    if minutes.starts_with('+') {
        return None;
    }
    let minutes = minutes.parse().ok()?;
    (1..=MAX_MINUTES)
        .contains(&minutes)
        .then_some(LiveDeath { minutes, direct })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(value: &str, measured: bool) -> Result<(Option<LiveDeath>, Option<String>)> {
        requested(Some(OsStr::new(value)), measured)
    }

    #[test]
    fn a_request_names_the_minute_and_the_kind() {
        for (value, minutes, direct) in [
            ("1", 1, false),
            ("30", 30, false),
            ("1440", 1440, false),
            ("kill:5", 5, true),
        ] {
            let expected = LiveDeath { minutes, direct };
            assert_eq!(read(value, false).unwrap(), (Some(expected), None));
            let error = read(value, true).unwrap_err().to_string();
            assert!(error.contains(VARIABLE), "{error}");
        }
    }

    #[test]
    fn another_value_is_reported_and_ignored() {
        for value in [
            "0", "-5", "+5", "1441", "soon", " 5", "kill", "kill:", "kill:0",
        ] {
            for measured in [false, true] {
                let (death, warning) = read(value, measured).unwrap();
                assert_eq!(death, None, "{value}");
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
