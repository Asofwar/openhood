//! A developer request for events of the game in a live session.
//!
//! Most events are rare or tied to a season, so a session can start them by
//! name at its own game minutes. Only the form is checked here, before the
//! long load. The managed side knows the names, calls the game's own entry
//! points and reports an event the game refuses.

use std::ffi::OsStr;

use anyhow::{ensure, Result};

pub(super) const VARIABLE: &str = "OPENHOOD_LIVE_EVENT";

/// A game week: longer than any session that somebody watches.
const MAX_MINUTES: u32 = 10_080;

/// Reads the value of `OPENHOOD_LIVE_EVENT` and a message about an ignored
/// value. A P01 measurement must run the saved household undisturbed, so a
/// valid request stops it before it starts.
pub(crate) fn requested(
    value: Option<&OsStr>,
    measured: bool,
) -> Result<(Option<String>, Option<String>)> {
    let Some(value) = value.filter(|value| !value.is_empty()) else {
        return Ok((None, None));
    };
    let Some(events) = value
        .to_str()
        .filter(|value| value.split(',').all(is_event))
    else {
        let warning = format!(
            "{VARIABLE}={value:?} is ignored: expected name[:argument][@minute], \
             separated by commas, with minutes from 1 to {MAX_MINUTES}"
        );
        return Ok((None, Some(warning)));
    };
    ensure!(
        !measured,
        "{VARIABLE} cannot be combined with the P01 measurement, which must not change the household"
    );
    Ok((Some(events.to_owned()), None))
}

fn is_event(request: &str) -> bool {
    let (event, minute) = match request.split_once('@') {
        Some((event, minute)) => (event, Some(minute)),
        None => (request, None),
    };
    let (name, argument) = match event.split_once(':') {
        Some((name, argument)) => (name, Some(argument)),
        None => (event, None),
    };
    let word = |text: &str| {
        !text.is_empty()
            && text
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
    };
    word(name)
        && argument.map_or(true, word)
        && minute.map_or(true, |minute| {
            minute.bytes().all(|byte| byte.is_ascii_digit())
                && minute
                    .parse()
                    .is_ok_and(|minute| (1..=MAX_MINUTES).contains(&minute))
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(value: &str, measured: bool) -> Result<(Option<String>, Option<String>)> {
        requested(Some(OsStr::new(value)), measured)
    }

    #[test]
    fn a_list_of_events_is_passed_on_as_it_is() {
        for value in [
            "burglar",
            "burglar@30",
            "death:old-age",
            "story:GetJobAdult@10080",
            "buff:On_Fire@1,ghost,stray:cat@5",
        ] {
            assert_eq!(read(value, false).unwrap(), (Some(value.into()), None));
            let error = read(value, true).unwrap_err().to_string();
            assert!(error.contains(VARIABLE), "{error}");
        }
    }

    #[test]
    fn another_form_is_reported_and_ignored() {
        for value in [
            "burglar@",
            "burglar@0",
            "burglar@+5",
            "burglar@10081",
            "burglar@99999999999",
            "burglar@soon",
            "burglar@1@2",
            ":cat",
            "stray:",
            "stray:cat:dog",
            "death:Ada Lane",
            "burglar,",
            ",burglar",
            "burglar, ghost",
            "фея",
        ] {
            for measured in [false, true] {
                let (events, warning) = read(value, measured).unwrap();
                assert_eq!(events, None, "{value}");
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
