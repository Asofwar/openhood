//! The sky of a world through the day: its colors, the fog, the way of the sun
//! and the moon, and the light they give. The clouds blend five such skies.
//!
//! A world with environment maps keeps its colors in those pictures and only
//! the distances of the fog in the settings files. All others share the loose
//! files.

use std::f32::consts::PI;

use oh_formats::environment_map::{EnvironmentMap, Row};
use oh_world::lot_weather::{Haze, SkyLight, WaterLight};

use super::{ini_number, sky_hours, StateFiles};

/// The sky reads no more keys than this from one track.
const KEYS: u32 = 24;
/// The brightest color the scene takes.
const BRIGHTEST: f32 = 8.;
/// The outdoor reflection is taken for the hour at which the sky towards the
/// sun differs this much from now, all channels together.
const REFLECTION_CHANGE: f32 = 0.15;
/// The hours ahead that are looked at for it: the first, the step, the end.
const REFLECTION_HOURS: [f32; 3] = [0.5, 0.25, 4.];

/// Values by the hour, in order.
type Track = Vec<(f32, [f32; 3])>;
/// Tracks that are only of use together, or the file or track that is missing.
type Tracks<const N: usize> = Result<[Track; N], String>;

/// One of the five skies.
struct State {
    /// Fog distances, then the horizon away from the sun and towards it.
    haze: Tracks<3>,
    /// The water, the reflection of the sun in it, and the horizon as above.
    water: Tracks<4>,
    /// The light of the sun and the moon, the zenith away from the sun and
    /// towards it, the ambient light from above and from below.
    light: Tracks<5>,
    /// How much the sky blooms by day.
    bloom: f32,
}

pub(super) struct Sky {
    states: [State; 5],
    orbit: Result<Orbit, String>,
}

/// What the scripts and the clock ask of the sky.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Moment {
    /// Game hour, and those of sunrise and sunset in this season.
    pub(crate) hour: f32,
    pub(crate) sunrise: f32,
    pub(crate) sunset: f32,
    /// The `FOG` and `PRECIPITATION_FOG` values of the scripts.
    pub(crate) fog: f32,
    pub(crate) falling: f32,
}

/// The sky at one moment. What the world does not tell stays unknown.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Scene {
    pub(crate) haze: Haze,
    pub(crate) water: WaterLight,
    /// Now, and at the hour the next outdoor reflection is for.
    pub(crate) sky: [SkyLight; 2],
}

/// How the sun and the moon go round the world. Angles are in radians.
#[derive(Clone, Copy, Debug)]
struct Orbit {
    /// How far the circle lies off the zenith.
    tilt: f32,
    /// The light, not the sun, moves in steps and blends into the next one over
    /// the last part of each.
    step: f32,
    blend: f32,
    /// The light comes lower than the sun, but never below this height.
    skew: f32,
    minimum: f32,
    /// Hours before sunrise and after sunset in which the sun gives the light.
    dominance: f32,
}

impl Sky {
    /// Reads the skies of a world. `map` reads an environment map and `ini` a
    /// settings file, both by name.
    pub(super) fn read(
        files: &[StateFiles; 5],
        map: impl Fn(&str) -> Option<Vec<u8>>,
        ini: impl Fn(&str) -> Option<Vec<u8>>,
    ) -> Self {
        Self {
            states: std::array::from_fn(|index| State::read(&files[index], &map, &ini)),
            orbit: ini("SkyCommon")
                .map(|bytes| Orbit::read(&bytes))
                .ok_or_else(|| "SkyCommon is missing".into()),
        }
    }

    /// The files and tracks that are missing, each once.
    pub(super) fn errors(&self) -> Vec<&str> {
        let mut errors: Vec<_> = (self.states.iter())
            .flat_map(|state| {
                [
                    state.haze.as_ref().err(),
                    state.water.as_ref().err(),
                    state.light.as_ref().err(),
                ]
            })
            .chain([self.orbit.as_ref().err()])
            .flatten()
            .map(String::as_str)
            .collect();
        errors.sort_unstable();
        errors.dedup();
        errors
    }

    /// The scene under a sky of this cloudiness. Fog of the scripts lets no
    /// less than three times its strength of clouds count, up to a stormy sky.
    pub(super) fn at(&self, cloudiness: f32, moment: Moment) -> Scene {
        let clouds = cloudiness.max((moment.fog * 3.).clamp(0., 3.));
        let Some(blend) = Blend::new(clouds) else {
            return Scene::default();
        };
        let hours = |hour| sky_hours(hour, moment.sunrise, moment.sunset);
        let hour = hours(moment.hour);
        let haze = (self.tracks(blend, hour, |state| &state.haze)).map_or_else(
            Haze::default,
            |[distances, dark, light]| Haze {
                distances,
                horizon: [dark, light],
                falling: moment.falling.max(0.),
            },
        );
        let water = (self.orbit.as_ref().ok())
            .zip(self.tracks(blend, hour, |state| &state.water))
            .map_or_else(
                WaterLight::default,
                |(orbit, [tint, glint, dark, light])| {
                    let (toward_sun, toward_light) = orbit.directions(moment.hour, moment);
                    WaterLight {
                        tint,
                        horizon: [dark, light],
                        toward_sun,
                        toward_light,
                        glint,
                    }
                },
            );
        let now = self.light(blend, moment.hour, moment);
        let next =
            now.and_then(|_| self.light(blend, self.next_reflection(blend, moment)?, moment));
        Scene {
            haze,
            water,
            sky: [now, next].map(Option::unwrap_or_default),
        }
    }

    /// The light at a game hour of the day of `moment`.
    fn light(&self, blend: Blend, hour: f32, moment: Moment) -> Option<SkyLight> {
        let orbit = self.orbit.as_ref().ok()?;
        let sky = sky_hours(hour, moment.sunrise, moment.sunset);
        let [_, horizon_dark, horizon_light] = self.tracks(blend, sky, |state| &state.haze)?;
        let [light, dark, bright, top, bottom] = self.tracks(blend, sky, |state| &state.light)?;
        let (toward_sun, toward_light) = orbit.directions(hour, moment);
        let bloom = blend.scalar(self.states.each_ref().map(|state| state.bloom));
        Some(SkyLight {
            known: 1,
            night: u8::from(orbit.moonlit(hour, moment.sunrise, moment.sunset)),
            hour,
            light,
            toward_light,
            toward_sun,
            horizon: [horizon_dark, horizon_light],
            zenith: [dark, bright],
            ambient: [top, bottom],
            // The sky stops blooming when the sun is well below the horizon.
            bloom: ((toward_sun[1] + 0.25) * 8. * bloom).clamp(0., bloom),
        })
    }

    fn next_reflection(&self, blend: Blend, moment: Moment) -> Option<f32> {
        let bright = |hour| {
            let sky = sky_hours(hour, moment.sunrise, moment.sunset);
            (self.tracks(blend, sky, |state| &state.light)).map(|[_, _, bright, ..]| bright)
        };
        let now = bright(moment.hour)?;
        let [mut ahead, step, end] = REFLECTION_HOURS;
        loop {
            let hour = (moment.hour + ahead).rem_euclid(24.);
            let then = bright(hour)?;
            let change: f32 = now.iter().zip(then).map(|(a, b)| (a - b).abs()).sum();
            ahead += step;
            if change > REFLECTION_CHANGE || ahead >= end {
                return Some(hour);
            }
        }
    }

    /// The values of some tracks at a sky hour, blended by the clouds.
    fn tracks<const N: usize>(
        &self,
        blend: Blend,
        hour: f32,
        of: impl Fn(&State) -> &Tracks<N>,
    ) -> Option<[[f32; 3]; N]> {
        let read = |index: usize| -> Option<[[f32; 3]; N]> {
            let tracks = of(&self.states[index]).as_ref().ok()?;
            let mut values = [[0.; 3]; N];
            for (value, track) in values.iter_mut().zip(tracks) {
                *value = at(track, hour)?;
            }
            Some(values)
        };
        let mut values = read(blend.from)?;
        if blend.part > 0. {
            for (value, to) in values.iter_mut().zip(read(blend.to)?) {
                *value = std::array::from_fn(|i| value[i] * (1. - blend.part) + to[i] * blend.part);
            }
        }
        Some(values)
    }
}

/// Two skies and how much the second one counts.
#[derive(Clone, Copy)]
struct Blend {
    from: usize,
    to: usize,
    part: f32,
}

impl Blend {
    fn new(clouds: f32) -> Option<Self> {
        (0. ..5.).contains(&clouds).then(|| Self {
            from: clouds as usize,
            // Behind the last state the first one follows.
            to: (clouds as usize + 1) % 5,
            part: clouds.fract(),
        })
    }

    fn scalar(self, values: [f32; 5]) -> f32 {
        values[self.from] * (1. - self.part) + values[self.to] * self.part
    }
}

impl State {
    fn read(
        files: &StateFiles,
        map: impl Fn(&str) -> Option<Vec<u8>>,
        ini: impl Fn(&str) -> Option<Vec<u8>>,
    ) -> Self {
        let file = |name: &str| ini(name).ok_or_else(|| format!("{name} is missing"));
        let bloom = |bytes: Option<Vec<u8>>| {
            (bytes.and_then(|bytes| ini_number(&bytes, "DaytimeBloom")))
                .map_or(0., |bloom| bloom.clamp(0., 1.))
        };
        if let Some(bytes) = map(&files.texture) {
            let colors = || {
                EnvironmentMap::parse(&bytes)
                    .map(|map| move |row| map.day(row).collect::<Track>())
                    .ok_or_else(|| format!("{} is not an environment map", files.texture))
            };
            let name = &files.environment_ini;
            return Self {
                haze: file(name).and_then(|bytes| {
                    let distances = distances(name, &bytes)?;
                    let day = colors()?;
                    Ok([distances, day(Row::HorizonDark), day(Row::HorizonLight)])
                }),
                water: colors().map(|day| {
                    [
                        Row::Water,
                        Row::SunMoonReflection,
                        Row::HorizonDark,
                        Row::HorizonLight,
                    ]
                    .map(day)
                }),
                light: colors().map(|day| {
                    [
                        Row::SunMoonLight,
                        Row::SkyDark,
                        Row::SkyLight,
                        Row::AmbientSkyTop,
                        Row::AmbientSkyBottom,
                    ]
                    .map(day)
                }),
                bloom: bloom(ini(name)),
            };
        }
        let haze = || {
            let sky = file(&files.sky_ini)?;
            let light = file(&files.light_ini)?;
            Ok([
                distances(&files.light_ini, &light)?,
                color(&files.sky_ini, &sky, "HorizonDark")?,
                color(&files.sky_ini, &sky, "HorizonLight")?,
            ])
        };
        let water = || {
            let (sea, sky) = (file(&files.sea_ini)?, file(&files.sky_ini)?);
            Ok([
                color(&files.sea_ini, &sea, "WaterColor")?,
                color(&files.sea_ini, &sea, "SunMoonColor")?,
                color(&files.sky_ini, &sky, "HorizonDark")?,
                color(&files.sky_ini, &sky, "HorizonLight")?,
            ])
        };
        let light = || {
            let (light, sky) = (file(&files.light_ini)?, file(&files.sky_ini)?);
            Ok([
                color(&files.light_ini, &light, "SunMoonLight")?,
                color(&files.sky_ini, &sky, "SkyDark")?,
                color(&files.sky_ini, &sky, "SkyLight")?,
                color(&files.light_ini, &light, "AmbientSkyTop")?,
                color(&files.light_ini, &light, "AmbientSkyBottom")?,
            ])
        };
        Self {
            haze: haze(),
            water: water(),
            light: light(),
            bloom: bloom(ini(&files.sky_ini)),
        }
    }
}

/// The colors of a track, one being full brightness.
fn color(name: &str, bytes: &[u8], prefix: &str) -> Result<Track, String> {
    let mut keys = keys_of(bytes, prefix, ["red", "green", "blue"], [None; 3])
        .filter(|keys| !keys.is_empty())
        .ok_or_else(|| format!("{name} has no {prefix}"))?;
    for channel in keys.iter_mut().flat_map(|(_, color)| color) {
        *channel /= 255.;
        if !(0.0..=BRIGHTEST).contains(channel) {
            return Err(format!("{name} has an unusable {prefix}"));
        }
    }
    Ok(keys)
}

/// Start, end and curve of the fog by the hour.
fn distances(name: &str, bytes: &[u8]) -> Result<Track, String> {
    let defaults = [Some(300.), Some(2000.), Some(1.)];
    let keys = keys_of(bytes, "FogDistance", ["start", "end", "curve"], defaults)
        .filter(|keys| !keys.is_empty())
        .ok_or_else(|| format!("{name} has no FogDistance"))?;
    // Usable keys stay usable when the hours and the clouds blend them.
    let unusable = |[start, end, curve]: [f32; 3]| start < 0. || end <= start || curve <= 0.;
    match keys.iter().find(|&&(_, fog)| unusable(fog)) {
        Some((_, fog)) => Err(format!("{name} has an unusable FogDistance {fog:?}")),
        None => Ok(keys),
    }
}

impl Orbit {
    fn read(common: &[u8]) -> Self {
        let number = |key, default| ini_number(common, key).unwrap_or(default);
        let step = number("SunDegreeMovementStep", 5.);
        Self {
            tilt: number("SunDegreeOffset", 30.).to_radians(),
            step: step.to_radians(),
            blend: number("SunDegreeMovementBlendThreshold", 1.)
                .max(0.)
                .min(step)
                .to_radians(),
            skew: number("HorizonLightSkewFactor", 0.25),
            minimum: number("HorizonLightMinimum", 0.15),
            dominance: number("SunDominanceTime", 1.),
        }
    }

    /// Whether the moon gives the light at this hour.
    fn moonlit(self, hours: f32, sunrise: f32, sunset: f32) -> bool {
        !(sunrise - self.dominance..=sunset + self.dominance).contains(&hours)
    }

    /// Toward the sun at an angle from sunrise. The moon is opposite.
    fn sun(self, angle: f32) -> [f32; 3] {
        let [sin, cos] = [angle.sin(), angle.cos()];
        [
            cos * self.tilt.cos(),
            sin * self.tilt.cos(),
            self.tilt.sin(),
        ]
    }

    /// Toward the sun and toward what gives the light, at a game hour.
    fn directions(self, hour: f32, moment: Moment) -> ([f32; 3], [f32; 3]) {
        let Moment {
            sunrise, sunset, ..
        } = moment;
        let angle = (sky_hours(hour, sunrise, sunset) - 6.).rem_euclid(24.) / 12. * PI;
        (self.sun(angle), self.light(angle, hour, sunrise, sunset))
    }

    /// The angle the light has reached: it rests at a step until the next one
    /// is near.
    fn stepped(self, angle: f32) -> f32 {
        if self.step <= 0. {
            return angle;
        }
        let from = (angle / self.step).floor() * self.step;
        let left = from + self.step - angle;
        if self.blend <= 0. || left > self.blend {
            from
        } else {
            from + self.step * (self.blend - left) / self.blend
        }
    }

    fn light(self, angle: f32, hours: f32, sunrise: f32, sunset: f32) -> [f32; 3] {
        let [mut x, y, z] = self.sun(self.stepped(angle));
        let y = (y * self.skew).max(self.minimum);
        // The moon crosses the same side of the sky as the sun.
        if self.moonlit(hours, sunrise, sunset) {
            x = -x;
        }
        let length = (x * x + y * y + z * z).sqrt();
        [x, y, z].map(|axis| if length > 0. { axis / length } else { 0. })
    }
}

/// The hours of a track and their values, in order. A key without a time ends
/// the track.
fn keys_of(
    bytes: &[u8],
    prefix: &str,
    names: [&str; 3],
    defaults: [Option<f32>; 3],
) -> Option<Vec<(f32, [f32; 3])>> {
    let text = String::from_utf8_lossy(bytes);
    let mut keys = Vec::new();
    for ordinal in 1..=KEYS {
        let section = format!("{prefix}{ordinal}");
        let Some(time) = value(&text, &section, "timeOfDay") else {
            break;
        };
        let mut key = [0.; 3];
        for ((slot, name), default) in key.iter_mut().zip(names).zip(defaults) {
            *slot = value(&text, &section, name).or(default)?;
        }
        keys.push((time, key));
    }
    keys.sort_by(|(a, _), (b, _)| a.total_cmp(b));
    Some(keys)
}

/// The value of a track at an hour: straight between two keys, and the nearest
/// key outside of them. The day does not close over midnight.
fn at(keys: &[(f32, [f32; 3])], hour: f32) -> Option<[f32; 3]> {
    match keys.partition_point(|&(time, _)| time < hour) {
        0 => keys.first().map(|&(_, key)| key),
        index if index == keys.len() => keys.last().map(|&(_, key)| key),
        index => {
            let [(from, a), (to, b)] = [keys[index - 1], keys[index]];
            let part = (hour - from) / (to - from);
            Some(std::array::from_fn(|i| a[i] + (b[i] - a[i]) * part))
        }
    }
}

/// The number a section of a settings file gives `key`. Words behind the
/// number do not count.
fn value(text: &str, section: &str, key: &str) -> Option<f32> {
    let mut inside = false;
    for line in text.trim_start_matches('\u{feff}').lines() {
        let line = line.split(';').next().unwrap_or_default().trim();
        if let Some(name) = line.strip_prefix('[') {
            if inside {
                return None;
            }
            inside =
                (name.split(']').next()).is_some_and(|name| name.eq_ignore_ascii_case(section));
            continue;
        }
        let Some((name, value)) = line.split_once('=').filter(|_| inside) else {
            continue;
        };
        if name.trim().eq_ignore_ascii_case(key) {
            let value = value.trim();
            let end = value
                .find(|c: char| !c.is_ascii_digit() && !matches!(c, '.' | '-' | '+'))
                .unwrap_or(value.len());
            return value[..end].parse().ok().filter(|v: &f32| v.is_finite());
        }
    }
    None
}

#[cfg(test)]
mod tests;
