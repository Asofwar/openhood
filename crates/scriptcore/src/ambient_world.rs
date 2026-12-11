//! Game inputs of the world ambient layers: the world clock and the
//! weather snapshot the mixer reads before each layer update.

use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};

/// Simulation ticks in one game day.
const TICKS_PER_DAY: i64 = 54_000;
/// Game seconds in one simulation tick.
const SECONDS_PER_TICK: f32 = 1.6;

static START_TICKS: AtomicI64 = AtomicI64::new(0);
static ADVANCED_TICKS: AtomicI64 = AtomicI64::new(0);
static CUSTOM_LIGHT_RIGGING: AtomicBool = AtomicBool::new(false);

/// `World_EnableCustomLightRiggingImpl` (`0x786C70` -> `0x6AFDA0`): the
/// lighting manager keeps the flag at `+0xDD` and rereads
/// `CustomLightRigging.ini` (`0x6AFC70`). Only the renderer reads either.
#[cfg_attr(not(native_stubs), allow(dead_code))]
pub(crate) fn enable_custom_light_rigging(enabled: bool) {
    CUSTOM_LIGHT_RIGGING.store(enabled, Ordering::Relaxed);
}

#[cfg(test)]
fn custom_light_rigging() -> bool {
    CUSTOM_LIGHT_RIGGING.load(Ordering::Relaxed)
}

/// `World_SetStartTime`: the calendar start of the world in ticks.
#[cfg_attr(not(native_stubs), allow(dead_code))]
pub(crate) fn set_start_time(ticks: i64) {
    START_TICKS.store(ticks, Ordering::Relaxed);
}

/// `World_SetAdvancedTime`: ticks the calendar was moved forward.
#[cfg_attr(not(native_stubs), allow(dead_code))]
pub(crate) fn set_advanced_time(ticks: i64) {
    ADVANCED_TICKS.store(ticks, Ordering::Relaxed);
}

/// Game seconds since midnight at simulation tick `tick`: the tick plus the
/// stored start and advance, taken modulo one day, at 1.6 s per tick.
#[cfg_attr(not(native_stubs), allow(dead_code))]
pub(crate) fn seconds_of_day(tick: i64) -> f32 {
    seconds_of_day_from(
        tick,
        START_TICKS.load(Ordering::Relaxed),
        ADVANCED_TICKS.load(Ordering::Relaxed),
    )
}

fn seconds_of_day_from(tick: i64, start: i64, advanced: i64) -> f32 {
    let total = tick.wrapping_add(advanced).wrapping_add(start);
    // A signed remainder, as the native clock takes it.
    (total % TICKS_PER_DAY) as f32 * SECONDS_PER_TICK
}

/// The world weather as the mixer copies it for the layer inputs. The
/// default is a world without a weather system: no precipitation, no wind
/// and no season.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Weather {
    /// 1 and 5 rain, 2 hail, 3 snow; anything else is dry.
    pub(crate) kind: u32,
    /// Season code: 2, 4 and 8 map to 1, 2 and 3; others to 0.
    pub(crate) season: u32,
    pub(crate) intensity: u32,
    pub(crate) wind: u32,
    pub(crate) frozen: f32,
}

/// Input values for one layer update: the weather inputs and `timeofday`
/// in hours.
pub(crate) fn inputs(weather: Weather, seconds_of_day: f32) -> [(&'static str, f32); 7] {
    let rain = matches!(weather.kind, 1 | 5);
    let season = match weather.season {
        2 => 1.,
        4 => 2.,
        8 => 3.,
        _ => 0.,
    };
    [
        ("israin", if rain { weather.intensity as f32 } else { 0. }),
        (
            "issnow",
            if weather.kind == 3 {
                weather.intensity as f32
            } else {
                0.
            },
        ),
        ("ishail", if weather.kind == 2 { 1. } else { 0. }),
        ("iswind", weather.wind as f32),
        ("isfrozen", weather.frozen),
        ("isseason", season),
        ("timeofday", seconds_of_day * (1. / 3600.)),
    ]
}

/// `isfullmoon`: one while the moon phase is full (phase 0). Without the
/// pack that adds the lunar cycle the phase query answers 0, so the input
/// stays at one.
pub(crate) fn full_moon(phase: i32) -> f32 {
    if phase == 0 {
        1.
    } else {
        0.
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn custom_light_rigging_keeps_the_last_flag() {
        enable_custom_light_rigging(true);
        assert!(custom_light_rigging());
        enable_custom_light_rigging(false);
        assert!(!custom_light_rigging());
    }

    #[test]
    fn the_clock_wraps_at_one_day_and_counts_start_and_advance() {
        assert_eq!(seconds_of_day_from(0, 0, 0), 0.);
        // 06:00 is 13,500 ticks.
        assert_eq!(seconds_of_day_from(13_500, 0, 0), 21_600.);
        assert_eq!(seconds_of_day_from(500, 54_000 * 3 + 13_000, 0), 21_600.);
        assert_eq!(seconds_of_day_from(10, 20, 54_000 - 30), 0.);
        let hours = inputs(Weather::default(), seconds_of_day_from(2_250 * 18, 0, 0));
        assert_eq!(hours[6], ("timeofday", 18.));
    }

    #[test]
    fn only_a_full_moon_sets_isfullmoon() {
        assert_eq!(full_moon(0), 1.);
        assert_eq!(full_moon(4), 0.);
    }

    #[test]
    fn weather_maps_onto_the_layer_inputs() {
        let dry = inputs(Weather::default(), 0.);
        assert!(dry.iter().all(|(_, value)| *value == 0.));
        let rain = inputs(
            Weather {
                kind: 5,
                season: 4,
                intensity: 2,
                wind: 3,
                frozen: 0.5,
            },
            0.,
        );
        assert_eq!(
            &rain[..6],
            &[
                ("israin", 2.),
                ("issnow", 0.),
                ("ishail", 0.),
                ("iswind", 3.),
                ("isfrozen", 0.5),
                ("isseason", 2.),
            ]
        );
        let snow = inputs(
            Weather {
                kind: 3,
                intensity: 1,
                season: 8,
                ..Weather::default()
            },
            0.,
        );
        assert_eq!((snow[1].1, snow[5].1), (1., 3.));
        let hail = inputs(
            Weather {
                kind: 2,
                season: 1,
                ..Weather::default()
            },
            0.,
        );
        assert_eq!((hail[0].1, hail[2].1, hail[5].1), (0., 1., 0.));
    }
}
