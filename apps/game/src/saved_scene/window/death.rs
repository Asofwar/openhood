//! A developer request for one death in an unattended live session.
//!
//! Natural deaths are rare, so a session can ask for one by its own game
//! clock. The window only passes the request on: the managed side calls the
//! game's own entry points and the game decides what follows.

use std::ffi::{OsStr, OsString};

use anyhow::{ensure, Result};

pub(super) const VARIABLE: &str = "OPENHOOD_LIVE_METEOR";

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

/// The valid requests that change the household, its world or its camera, or
/// pause it for a save, as
/// `variable=value`. The records of such a session name them, so nobody takes
/// it for an undisturbed one.
pub(crate) fn interventions(variable: impl Fn(&str) -> Option<OsString>) -> Vec<String> {
    let value = |name| variable(name).unwrap_or_default();
    let (death, weather) = (value(VARIABLE), value(super::weather::VARIABLE));
    let follow = value(super::follow::VARIABLE);
    let mut found = Vec::new();
    if let Ok((Some(_), _)) = requested(Some(&death), false) {
        found.push(format!("{VARIABLE}={}", death.to_string_lossy()));
    }
    if let Ok((Some(_), _)) = super::weather::requested(Some(&weather), false) {
        let name = super::weather::VARIABLE;
        found.push(format!("{name}={}", weather.to_string_lossy()));
    }
    if let Ok((Some(request), _)) = super::follow::requested(Some(&follow), false) {
        let name = super::follow::VARIABLE;
        // The records are passed on more often than the log. Keep Sims' names out.
        let value = match request {
            super::LiveFollow::Name(_) => "<name>".into(),
            _ => follow.to_string_lossy(),
        };
        found.push(format!("{name}={value}"));
    }
    let save = value(super::save::VARIABLE);
    if let Ok((Some(_), _)) = super::save::requested(Some(&save), false) {
        let name = super::save::VARIABLE;
        found.push(format!("{name}={}", save.to_string_lossy()));
    }
    let events = value(super::event::VARIABLE);
    if let Ok((Some(events), _)) = super::event::requested(Some(&events), false) {
        found.push(format!("{}={events}", super::event::VARIABLE));
    }
    let input = value(super::input::VARIABLE);
    if let Ok((Some(_), _)) = super::input::requested(Some(&input), false) {
        // The folder can name the user.
        let file = std::path::Path::new(&input).file_name().unwrap_or_default();
        found.push(format!(
            "{}={}",
            super::input::VARIABLE,
            file.to_string_lossy()
        ));
    }
    found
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

    #[test]
    fn the_records_name_only_requests_that_take_effect() {
        let named = |death: &str, weather: &str, follow: &str, save: &str, events: &str| {
            interventions(|name| {
                Some(match name {
                    VARIABLE => death.into(),
                    super::super::weather::VARIABLE => weather.into(),
                    super::super::save::VARIABLE => save.into(),
                    super::super::event::VARIABLE => events.into(),
                    super::super::input::VARIABLE => return None,
                    _ => follow.into(),
                })
            })
        };
        assert_eq!(
            named("kill:5", "storm", "1", "60", "burglar@5,ghost"),
            [
                "OPENHOOD_LIVE_METEOR=kill:5",
                "OPENHOOD_LIVE_WEATHER=storm",
                "OPENHOOD_LIVE_FOLLOW=1",
                "OPENHOOD_LIVE_SAVE=60",
                "OPENHOOD_LIVE_EVENT=burglar@5,ghost"
            ]
        );
        assert_eq!(
            named("", "", "Ada Lane", "", ""),
            ["OPENHOOD_LIVE_FOLLOW=<name>"]
        );
        assert_eq!(named("0", "rain", "0", "0", "ghost@0"), [""; 0]);
        assert_eq!(interventions(|_| None), [""; 0]);

        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("input.txt");
        std::fs::write(&path, "0 close").unwrap();
        let input =
            |name: &str| (name == super::super::input::VARIABLE).then(|| path.clone().into());
        assert_eq!(interventions(input), ["OPENHOOD_LIVE_INPUT=input.txt"]);
    }
}
