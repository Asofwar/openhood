//! World weather settings. The engine does not simulate weather: the season
//! scripts send a full set of 23 values every simulator tick through
//! `WeatherControl_SetSettings`, and the engine keeps them for the sky, the
//! renderer and the sound mixer. Until a script sends a set, the defaults
//! describe a dry summer world without seasons.

#![cfg_attr(not(native_stubs), allow(dead_code))]

use std::sync::Mutex;

use crate::ambient_world::Weather;

/// Values in one weather set.
pub(crate) const SETTINGS: usize = 23;

/// Meaning of each index of a weather set. The terrain, foliage and fog
/// values wait for the renderer.
#[allow(dead_code)]
pub(crate) mod index {
    /// Precipitation type; the integer part counts. 1 and 5 rain, 2 hail,
    /// 3 snow, 4 blizzard, 6 the drizzle of the reviving sprinkle.
    pub(crate) const PRECIPITATION_TYPE: usize = 0;
    pub(crate) const PRECIPITATION_INTENSITY: usize = 1;
    /// Season code: 2 autumn, 4 winter, 8 spring; other values summer.
    pub(crate) const SEASON: usize = 2;
    pub(crate) const SUNRISE_OFFSET: usize = 3;
    pub(crate) const SUNSET_OFFSET: usize = 4;
    /// Precipitation level 0..3 for the sound mixer.
    pub(crate) const PRECIPITATION_AUDIO: usize = 5;
    /// Wind level 0..3 for the sound mixer.
    pub(crate) const WIND_AUDIO: usize = 6;
    /// Ground cover class of the terrain shading (16-bit).
    pub(crate) const WEATHER_TERRAIN: usize = 7;
    pub(crate) const FROST: usize = 8;
    pub(crate) const SNOW: usize = 9;
    pub(crate) const TRACKS: usize = 10;
    pub(crate) const WETNESS: usize = 11;
    pub(crate) const LEAF_LOSS: usize = 12;
    /// Non-zero selects the autumn foliage set.
    pub(crate) const AUTUMN_FOLIAGE: usize = 13;
    pub(crate) const FOLIAGE_COLOR: usize = 14;
    /// Dims the distance while something falls, 0..1.
    pub(crate) const PRECIPITATION_FOG: usize = 15;
    /// Ice cover of ponds 0..1; the mixer's `isfrozen`.
    pub(crate) const POND_FREEZE: usize = 16;
    pub(crate) const HEAT_SHIMMER: usize = 17;
    pub(crate) const WORLD_LEAVES: usize = 18;
    /// Non-zero while snow is melting.
    pub(crate) const MELTING: usize = 19;
    /// Lowest sky cloudiness on the 0..4 scale.
    pub(crate) const CLOUDINESS_TARGET: usize = 20;
    pub(crate) const WIND_STRENGTH: usize = 21;
    /// Lets the sky and its fog look up to three states cloudier, 0..1.
    pub(crate) const FOG: usize = 22;
}

/// The settings of a world no script has sent a set to.
pub(crate) const DEFAULTS: [f32; SETTINGS] = {
    let mut values = [0.; SETTINGS];
    values[index::PRECIPITATION_INTENSITY] = 1.;
    values[index::HEAT_SHIMMER] = -1.;
    values
};

/// World mode: 1 and 2 are the dystopia and the utopia of Into the Future,
/// 4 is every world whose look no save and no script has changed.
pub(crate) const DYSTOPIA: u32 = 1;
pub(crate) const UTOPIA: u32 = 2;
pub(crate) const ORDINARY_WORLD: u32 = 4;

/// The weather the engine holds.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Settings {
    values: [f32; SETTINGS],
    /// A set arrived that the renderer has not taken yet.
    changed: bool,
    world_mode: u32,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            values: DEFAULTS,
            changed: false,
            world_mode: ORDINARY_WORLD,
        }
    }
}

impl Settings {
    /// `WeatherControl_SetSettings`: take a full set. A set of any other
    /// length, or none, is ignored. Values are kept as sent, unclamped, and
    /// readers see them at once.
    pub(crate) fn set(&mut self, values: &[f32]) -> bool {
        let Ok(values) = <[f32; SETTINGS]>::try_from(values) else {
            return false;
        };
        self.values = values;
        self.apply_world_mode();
        self.changed = true;
        true
    }

    /// Set the world mode the saved world state names.
    pub(crate) fn set_world_mode(&mut self, mode: u32) {
        self.world_mode = mode;
        self.apply_world_mode();
    }

    /// Lighting uses the same saved or script-selected variant as foliage.
    #[cfg(native_stubs)]
    pub(crate) fn world_mode(&self) -> u32 {
        self.world_mode
    }

    /// The future worlds keep their own foliage whatever the scripts send:
    /// the dystopia bare and discoloured, the utopia leafy and discoloured.
    /// Applied to each set and again every frame.
    pub(crate) fn apply_world_mode(&mut self) {
        let leaf_loss = match self.world_mode {
            DYSTOPIA => 1.,
            UTOPIA => 0.,
            _ => return,
        };
        self.values[index::LEAF_LOSS] = leaf_loss;
        self.values[index::FOLIAGE_COLOR] = 1.;
    }

    /// `WeatherControl_GetSettings`: the last set taken.
    pub(crate) fn values(&self) -> [f32; SETTINGS] {
        self.values
    }

    /// The renderer takes the settings once after each new set.
    #[allow(dead_code)]
    pub(crate) fn take_changed(&mut self) -> Option<[f32; SETTINGS]> {
        std::mem::take(&mut self.changed).then_some(self.values)
    }

    /// The snapshot the sound mixer copies before a layer update.
    pub(crate) fn audio(&self) -> Weather {
        let whole = |index: usize| {
            let value = self.values[index];
            // Float to unsigned conversion: negative and NaN become 0.
            value as u32
        };
        Weather {
            kind: self.values[index::PRECIPITATION_TYPE].floor() as u32,
            season: whole(index::SEASON),
            intensity: whole(index::PRECIPITATION_AUDIO),
            wind: whole(index::WIND_AUDIO),
            frozen: self.values[index::POND_FREEZE],
        }
    }
}

static SETTINGS_STATE: Mutex<Option<Settings>> = Mutex::new(None);

/// Run `f` on the engine's weather settings.
pub(crate) fn with<R>(f: impl FnOnce(&mut Settings) -> R) -> R {
    let mut state = SETTINGS_STATE
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    f(state.get_or_insert_with(Settings::default))
}

/// Return to the defaults when a world mounts; the season scripts send
/// their saved set again after loading. `world_mode` comes from the saved
/// world state.
pub(crate) fn reset(world_mode: u32) {
    with(|settings| {
        *settings = Settings::default();
        settings.set_world_mode(world_mode);
    });
}

/// One frame of the weather: the world mode's foliage, then the sky
/// cloudiness at game hour `hours`, `seconds` of real time after the last
/// frame. Returns the cloudiness the sky shows.
pub(crate) fn frame(hours: f32, seconds: f32, sunrise: f32, sunset: f32) -> f32 {
    let values = with(|settings| {
        settings.apply_world_mode();
        settings.values()
    });
    let sky = crate::clouds::sky_hours(
        hours,
        sunrise + values[index::SUNRISE_OFFSET],
        sunset + values[index::SUNSET_OFFSET],
    );
    crate::clouds::with(|clouds| clouds.update(sky, seconds, values[index::CLOUDINESS_TARGET]))
}

/// What the sky gives the scene at game hour `hour` of the mounted world.
#[cfg(native_stubs)]
pub(crate) fn sky(hour: f32, values: &[f32]) -> crate::clouds::Scene {
    let times =
        crate::save_resource_scope::sky_times().unwrap_or(crate::sky_time::SkyTimes::UNLOADED);
    crate::clouds::scene(crate::clouds::Moment {
        hour,
        sunrise: times.sunrise + values[index::SUNRISE_OFFSET],
        sunset: times.sunset + values[index::SUNSET_OFFSET],
        fog: values[index::FOG],
        falling: values[index::PRECIPITATION_FOG],
        phase: crate::lunar_cycle::shown(),
        seconds: crate::game_time::shader_seconds(),
    })
}

/// `WeatherControl_SetSettings` with the buffer the compat layer builds
/// from the managed `float[]`.
#[cfg(native_stubs)]
pub(crate) fn set_settings(values: Option<Option<Vec<f32>>>) {
    if let Some(Some(values)) = values {
        with(|settings| settings.set(&values));
    }
}

/// `WeatherControl_GetSettings`: a count-prefixed buffer the compat layer
/// copies into a managed `float[]` and frees.
#[cfg(native_stubs)]
pub(crate) fn settings_result() -> *mut std::ffi::c_void {
    let bits = with(|settings| settings.values()).map(f32::to_bits);
    crate::slots::allocate_words(&bits).unwrap_or(std::ptr::null_mut())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_world_without_season_scripts_is_dry_and_summer() {
        let settings = Settings::default();
        assert_eq!(settings.values()[index::PRECIPITATION_INTENSITY], 1.);
        assert_eq!(settings.values()[index::HEAT_SHIMMER], -1.);
        assert_eq!(settings.audio(), Weather::default());
    }

    #[test]
    fn only_full_sets_are_taken_and_kept_as_sent() {
        let mut settings = Settings::default();
        assert!(!settings.set(&[1.; 22]));
        assert!(!settings.set(&[1.; 24]));
        assert_eq!(settings.take_changed(), None);
        let mut values = [0.; SETTINGS];
        values[index::WETNESS] = 1.5;
        values[index::SUNRISE_OFFSET] = -0.75;
        assert!(settings.set(&values));
        assert_eq!(settings.values(), values);
        assert_eq!(settings.take_changed(), Some(values));
        assert_eq!(settings.take_changed(), None);
    }

    #[test]
    fn the_mixer_snapshot_reads_type_season_levels_and_pond_ice() {
        let mut settings = Settings::default();
        let mut values = DEFAULTS;
        values[index::PRECIPITATION_TYPE] = 5.7;
        values[index::PRECIPITATION_INTENSITY] = 0.4;
        values[index::SEASON] = 4.;
        values[index::PRECIPITATION_AUDIO] = 3.;
        values[index::WIND_AUDIO] = 2.;
        values[index::POND_FREEZE] = 0.25;
        settings.set(&values);
        assert_eq!(
            settings.audio(),
            Weather {
                kind: 5,
                season: 4,
                intensity: 3,
                wind: 2,
                frozen: 0.25,
            }
        );
        let inputs = crate::ambient_world::inputs(settings.audio(), 0.);
        assert_eq!(
            &inputs[..6],
            &[
                ("israin", 3.),
                ("issnow", 0.),
                ("ishail", 0.),
                ("iswind", 2.),
                ("isfrozen", 0.25),
                ("isseason", 2.),
            ]
        );
    }

    #[test]
    fn future_worlds_overwrite_their_foliage() {
        let mut settings = Settings::default();
        settings.set_world_mode(DYSTOPIA);
        let mut values = DEFAULTS;
        values[index::LEAF_LOSS] = 0.3;
        values[index::AUTUMN_FOLIAGE] = 1.;
        values[index::FOLIAGE_COLOR] = 0.2;
        settings.set(&values);
        let kept = settings.values();
        assert_eq!(
            (
                kept[index::LEAF_LOSS],
                kept[index::AUTUMN_FOLIAGE],
                kept[index::FOLIAGE_COLOR]
            ),
            (1., 1., 1.)
        );
        settings.set_world_mode(UTOPIA);
        assert_eq!(settings.values()[index::LEAF_LOSS], 0.);
        let mut plain = Settings::default();
        plain.set(&values);
        assert_eq!(plain.values(), values);
    }

    #[test]
    fn negative_levels_read_as_zero() {
        let mut settings = Settings::default();
        let mut values = DEFAULTS;
        values[index::WIND_AUDIO] = -1.;
        values[index::PRECIPITATION_TYPE] = 3.;
        settings.set(&values);
        assert_eq!(settings.audio().wind, 0);
        assert_eq!(settings.audio().kind, 3);
    }
}
