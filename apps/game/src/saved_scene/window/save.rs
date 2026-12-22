//! A developer request for one save in an unattended live session.
//!
//! Nobody presses the game's Save command in such a session. The window only
//! passes the request on: the managed side runs that command, and the save
//! goes into the session's own output.

use std::ffi::OsStr;

use anyhow::{ensure, Result};

pub(super) const VARIABLE: &str = "OPENHOOD_LIVE_SAVE";

/// The length of the P01 goal: a save can close the longest session.
const MAX_MINUTES: i32 = 50 * 60;

/// Reads the value of `OPENHOOD_LIVE_SAVE`, in game minutes after the first
/// live frame, and a message about an ignored value. A save pauses the game,
/// so a valid request stops a P01 measurement before it starts.
pub(crate) fn requested(
    value: Option<&OsStr>,
    measured: bool,
) -> Result<(Option<i32>, Option<String>)> {
    let Some(value) = value.filter(|value| !value.is_empty()) else {
        return Ok((None, None));
    };
    let minutes = value.to_str().and_then(|text| text.parse().ok());
    let Some(minutes) = minutes.filter(|minutes| (1..=MAX_MINUTES).contains(minutes)) else {
        let warning =
            format!("{VARIABLE}={value:?} is ignored: expected 1 to {MAX_MINUTES} game minutes");
        return Ok((None, Some(warning)));
    };
    ensure!(
        !measured,
        "{VARIABLE} cannot be combined with the P01 measurement, which must not pause"
    );
    Ok((Some(minutes), None))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(value: &str, measured: bool) -> Result<(Option<i32>, Option<String>)> {
        requested(Some(OsStr::new(value)), measured)
    }

    #[test]
    fn a_number_asks_for_one_save() {
        for (value, minutes) in [("1", 1), ("60", 60), ("3000", 3000)] {
            assert_eq!(read(value, false).unwrap(), (Some(minutes), None));
            let error = read(value, true).unwrap_err().to_string();
            assert!(error.contains(VARIABLE), "{error}");
        }
    }

    #[test]
    fn another_value_is_reported_and_ignored() {
        for value in ["0", "-1", "3001", "1.5", " 5", "soon"] {
            for measured in [false, true] {
                let (request, warning) = read(value, measured).unwrap();
                assert_eq!(request, None, "{value}");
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
