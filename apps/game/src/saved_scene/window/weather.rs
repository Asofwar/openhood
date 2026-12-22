//! A developer request for weather or a season in a live session.
//!
//! The first rain of a save can be days away, so a session can ask for it at
//! once. The window only passes the request on: the managed side calls the
//! game's own season scripts, and the game decides what follows.

use std::ffi::OsStr;

use anyhow::{ensure, Result};

pub(super) const VARIABLE: &str = "OPENHOOD_LIVE_WEATHER";

/// One request in the game's own numbers; the other field is zero.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct LiveWeather {
    /// `Sims3.SimIFace.Enums.Season`.
    pub(crate) season: i32,
    /// `Sims3.SimIFace.Enums.Weather`.
    pub(crate) weather: i32,
}

const NAMES: [(&str, LiveWeather); 8] = [
    ("storm", weather(3)),
    ("snow", weather(4)),
    ("hail", weather(5)),
    ("fog", weather(2)),
    ("summer", season(1)),
    ("fall", season(2)),
    ("winter", season(4)),
    ("spring", season(8)),
];

const fn weather(weather: i32) -> LiveWeather {
    LiveWeather { season: 0, weather }
}

const fn season(season: i32) -> LiveWeather {
    LiveWeather { season, weather: 0 }
}

/// Reads the value of `OPENHOOD_LIVE_WEATHER` and a message about an ignored
/// value. A P01 measurement must run the saved weather, so a valid request
/// stops it before it starts.
pub(crate) fn requested(
    value: Option<&OsStr>,
    measured: bool,
) -> Result<(Option<LiveWeather>, Option<String>)> {
    let Some(value) = value.filter(|value| !value.is_empty()) else {
        return Ok((None, None));
    };
    let Some(&(_, request)) = NAMES.iter().find(|(name, _)| value == *name) else {
        let names = NAMES.map(|(name, _)| name).join(", ");
        let warning = format!("{VARIABLE}={value:?} is ignored: expected one of {names}");
        return Ok((None, Some(warning)));
    };
    ensure!(
        !measured,
        "{VARIABLE} cannot be combined with the P01 measurement, which runs the saved weather"
    );
    Ok((Some(request), None))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(value: &str, measured: bool) -> Result<(Option<LiveWeather>, Option<String>)> {
        requested(Some(OsStr::new(value)), measured)
    }

    #[test]
    fn a_name_asks_for_one_weather_or_one_season() {
        for (name, season, weather) in [
            ("storm", 0, 3),
            ("snow", 0, 4),
            ("hail", 0, 5),
            ("fog", 0, 2),
            ("summer", 1, 0),
            ("fall", 2, 0),
            ("winter", 4, 0),
            ("spring", 8, 0),
        ] {
            let expected = LiveWeather { season, weather };
            assert_eq!(read(name, false).unwrap(), (Some(expected), None));
            let error = read(name, true).unwrap_err().to_string();
            assert!(error.contains(VARIABLE), "{error}");
        }
    }

    #[test]
    fn another_value_is_reported_and_ignored() {
        for value in ["rain", "Storm", " storm", "1", "storm,winter"] {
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
