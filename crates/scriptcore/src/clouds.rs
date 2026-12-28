//! Sky cloudiness: a value on the 0..4 scale of the five sky states (clear,
//! partly cloudy, overcast, stormy, custom) that drifts between random
//! values every few sky hours, never below the cloudiness the weather
//! scripts ask for, with a timed override blended on top. Only the sky and
//! lighting read it; the sound mixer does not.

#![cfg_attr(not(native_stubs), allow(dead_code))]

use std::sync::Mutex;

mod day;
pub(crate) use day::{Moment, Place, Scene};

/// Sky hours between two random cloudiness values, unless the sky settings
/// say otherwise.
pub(crate) const DEFAULT_INTERVAL: f32 = 8.;
/// A clock jump this large (in sky hours) does not start a new transition.
const JUMP: f32 = 1.;

/// Resource type of the sky ini files in a world.
pub(crate) const SKY_INI_TYPE: u32 = 0x1F88_6EAD;

/// Instance of a sky ini: the 64-bit FNV-1 hash of its lower-case name
/// without the extension, such as `sky_clearsky`.
pub(crate) fn ini_instance(name: &str) -> u64 {
    name.bytes().fold(0xCBF2_9CE4_8422_2325_u64, |hash, byte| {
        hash.wrapping_mul(0x0100_0000_01B3) ^ u64::from(byte.to_ascii_lowercase())
    })
}

/// The first finite number an ini gives `key`, in any section.
pub(crate) fn ini_number(bytes: &[u8], key: &str) -> Option<f32> {
    let text = std::str::from_utf8(bytes).ok()?;
    text.trim_start_matches('\u{feff}')
        .lines()
        .find_map(|line| {
            let line = line.split(';').next().unwrap_or_default();
            let (name, value) = line.split_once('=')?;
            name.trim()
                .eq_ignore_ascii_case(key)
                .then(|| leading_number(value))
                .flatten()
        })
}

/// The number a value starts with; remarks may follow it.
fn leading_number(value: &str) -> Option<f32> {
    let value = value.trim();
    let end = value
        .find(|c: char| !c.is_ascii_digit() && !matches!(c, '.' | '-' | '+'))
        .unwrap_or(value.len());
    value[..end].parse().ok().filter(|v: &f32| v.is_finite())
}

/// `ProbabilityWeight` of a sky state ini; the first one found counts.
pub(crate) fn probability_weight(bytes: &[u8]) -> Option<f32> {
    ini_number(bytes, "ProbabilityWeight")
}

/// Texture type and group of a world's per-state environment maps.
pub(crate) const ENVIRONMENT_TEXTURE_TYPE: u32 = oh_formats::environment_map::TYPE;
pub(crate) const ENVIRONMENT_TEXTURE_GROUP: u32 = oh_formats::environment_map::GROUP;
/// `ProbabilityWeight` of a settings file without the key: full weight
/// on the scale the loader multiplies by.
const MISSING_WEIGHT: f32 = 255.;

/// The environment names of the sky states.
const ENVIRONMENT_STATES: [&str; 5] = ["Clear", "PartlyCloudy", "Overcast", "Stormy", "Special"];
/// The fallback sky names of the sky states.
const SKY_STATES: [&str; 5] = ["Clear", "PartlyCloudy", "Overcast", "Stormy", "Custom"];

/// Where a world keeps the settings of each sky state.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct StateFiles {
    /// `WorldEnvt_<state>`: the world's environment map; when the world has
    /// it, the settings come from `environment_ini`.
    pub(crate) texture: String,
    pub(crate) environment_ini: String,
    /// `Sky_<state>Sky`: the shared settings of worlds without their own.
    pub(crate) sky_ini: String,
    /// `Sky_<state>Light`: the shared light and fog of such worlds.
    pub(crate) light_ini: String,
    /// `Sky_<state>Sea`: the shared colors of the water of such worlds.
    pub(crate) sea_ini: String,
    /// `Sky_<state>1` and `2`: the shared two layers of clouds of such worlds.
    pub(crate) cloud_inis: [String; 2],
}

/// The settings files of the five sky states for a world. The future world
/// modes (1 and 2) use their own environment variants, and a few worlds
/// carry a name prefix such as `DOT05_`.
pub(crate) fn state_files(world_mode: u32, prefix: &str) -> [StateFiles; 5] {
    let variant = match world_mode {
        1 => "_Dumpster",
        2 => "_Rainbow",
        _ => "",
    };
    std::array::from_fn(|index| StateFiles {
        texture: format!("{prefix}WorldEnvt_{}{variant}", ENVIRONMENT_STATES[index]),
        environment_ini: format!(
            "{prefix}WorldEnvtIni_{}{variant}",
            ENVIRONMENT_STATES[index]
        ),
        sky_ini: format!("Sky_{}Sky", SKY_STATES[index]),
        light_ini: format!("Sky_{}Light", SKY_STATES[index]),
        sea_ini: format!("Sky_{}Sea", SKY_STATES[index]),
        cloud_inis: [1, 2].map(|layer| format!("Sky_{}{layer}", SKY_STATES[index])),
    })
}

/// The settings name prefix of a world, by its world file stem.
pub(crate) fn world_prefix(world: Option<&str>) -> &'static str {
    match world
        .map(|name| name.replace(' ', "").to_ascii_lowercase())
        .as_deref()
    {
        Some("luckypalms") => "DOT05_",
        Some("sunlittides") => "DOT06_",
        _ => "",
    }
}

/// Sky state weights and the transition interval of a world. `has_texture`
/// tells whether the world has an environment map; `ini` reads a settings
/// file by name. A file without `ProbabilityWeight` weighs 255; a missing
/// file 0.
pub(crate) fn sky_settings(
    files: &[StateFiles; 5],
    has_texture: impl Fn(&str) -> bool,
    ini: impl Fn(&str) -> Option<Vec<u8>>,
) -> ([f32; 5], f32) {
    let weights = std::array::from_fn(|index| {
        let state = &files[index];
        let name = if has_texture(&state.texture) {
            &state.environment_ini
        } else {
            &state.sky_ini
        };
        ini(name).map_or(0., |bytes| {
            probability_weight(&bytes).unwrap_or(MISSING_WEIGHT)
        })
    });
    let interval = ini("SkyCommon")
        .and_then(|bytes| ini_number(&bytes, "WeatherRandomizeInterval"))
        .unwrap_or(DEFAULT_INTERVAL);
    (weights, interval)
}

/// The sky clock: game hours with sunrise..sunset stretched onto 6..18 and
/// the night onto 18..30 (wrapping at 24).
pub(crate) fn sky_hours(hours: f32, sunrise: f32, sunset: f32) -> f32 {
    let day = sunset - sunrise;
    if !(day > 0. && day < 24.) {
        return hours.rem_euclid(24.);
    }
    let since_sunrise = (hours - sunrise).rem_euclid(24.);
    let sky = if since_sunrise <= day {
        6. + since_sunrise * 12. / day
    } else {
        18. + (since_sunrise - day) * 12. / (24. - day)
    };
    sky.rem_euclid(24.)
}

/// The sky's own generator: a 32-bit multiplicative step whose state, read
/// as a signed number over 2^32 plus one half, gives a value in [0, 1).
#[derive(Clone, Debug)]
pub(crate) struct Random(u32);

impl Random {
    pub(crate) fn new(seed: u32) -> Self {
        Self(seed | 1)
    }

    pub(crate) fn next(&mut self) -> f32 {
        self.0 = self.0.wrapping_mul(0x278D_DE6D);
        (f64::from(self.0 as i32) / 4_294_967_296. + 0.5) as f32
    }
}

/// A random cloudiness: a sky state drawn by its weight, plus the position
/// within its share of the draw, minus one half, not below zero.
pub(crate) fn random_cloudiness(weights: &[f32; 5], random: &mut Random) -> f32 {
    let total: f32 = weights.iter().map(|w| w.max(0.)).sum();
    if total <= 0. {
        return 0.;
    }
    let draw = random.next() * total;
    let mut before = 0.;
    for (index, weight) in weights.iter().map(|w| w.max(0.)).enumerate() {
        if weight > 0. && draw < before + weight {
            let fraction = (draw - before) / weight;
            return (index as f32 + fraction - 0.5).max(0.);
        }
        before += weight;
    }
    // Rounding left the draw at the top: the last weighted state.
    let last = weights.iter().rposition(|w| *w > 0.).unwrap_or(0);
    (last as f32 + 0.5).max(0.)
}

/// The cloud controller of the sky.
#[derive(Clone, Debug)]
pub(crate) struct Clouds {
    weights: [f32; 5],
    interval: f32,
    random: Random,
    started: bool,
    from: f32,
    to: f32,
    start_hour: f32,
    last_hour: f32,
    natural: f32,
    override_value: f32,
    blend: f32,
    rate: f32,
    /// What the last update returned.
    shown: f32,
}

impl Clouds {
    pub(crate) fn new(weights: [f32; 5], interval: f32, seed: u32) -> Self {
        Self {
            weights,
            interval: if interval > 0. {
                interval
            } else {
                DEFAULT_INTERVAL
            },
            random: Random::new(seed),
            started: false,
            from: 0.,
            to: 0.,
            start_hour: 0.,
            last_hour: 0.,
            natural: 0.,
            override_value: 0.,
            blend: 0.,
            rate: 0.,
            shown: 0.,
        }
    }

    fn random(&mut self) -> f32 {
        random_cloudiness(&self.weights, &mut self.random)
    }

    fn transition(&mut self, from: f32, hour: f32) {
        self.from = from;
        self.to = self.random();
        self.start_hour = hour;
    }

    /// One sky update at sky hour `hour`, `seconds` of real time after the
    /// last; `target` is the scripts' lowest cloudiness. Returns the
    /// cloudiness the sky shows.
    pub(crate) fn update(&mut self, hour: f32, seconds: f32, target: f32) -> f32 {
        if !self.started {
            self.started = true;
            self.from = self.random();
            self.to = self.random();
            self.start_hour = hour;
            self.last_hour = hour;
        }
        let step = (hour - self.last_hour).rem_euclid(24.);
        let jumped = step.min(24. - step) >= JUMP;
        let period = |h: f32| (h / self.interval).floor();
        if period(hour) != period(self.last_hour) && !jumped {
            self.transition(self.natural, hour);
        }
        self.last_hour = hour;

        let elapsed = (hour - self.start_hour).rem_euclid(24.);
        let t = if elapsed > self.interval / 2. + 12. {
            0.
        } else if elapsed >= self.interval {
            1.
        } else {
            elapsed / self.interval
        };
        let mut value = self.from + (self.to - self.from) * t;
        if target > 0. && target > value {
            value = target;
        }
        self.natural = value;

        self.blend = (self.blend + self.rate * seconds).clamp(0., 1.);
        self.shown = value + (self.override_value - value) * self.blend;
        self.shown
    }

    /// `GameUtils_SetWeatherOverride`: with a positive time, blend towards
    /// `value` over that many real seconds; with zero or less, fade the
    /// override out the same way. Times up to 0.01 s act at once.
    pub(crate) fn set_override(&mut self, value: f32, seconds: f32) {
        if seconds > 0. {
            self.override_value = value;
            if seconds <= 0.01 {
                self.blend = 1.;
                self.rate = 0.;
            } else {
                self.rate = 1. / seconds;
            }
        } else if seconds >= -0.01 {
            self.blend = 0.;
            self.rate = 0.;
        } else {
            self.rate = 1. / seconds;
        }
    }

    /// `World_RandomizeCloudinessImmediately`: below zero start a new random
    /// transition now; otherwise hold the cloudiness at `value`.
    pub(crate) fn randomize(&mut self, value: f32) {
        let hour = self.last_hour;
        if value < 0. {
            self.transition(self.natural, hour);
        } else {
            self.from = value;
            self.to = value;
            self.start_hour = hour;
            self.natural = value;
        }
        self.started = true;
    }
}

static CLOUDS: Mutex<Option<Clouds>> = Mutex::new(None);

/// The sky of the mounted world, none until one mounts.
static SKY: Mutex<Option<day::Sky>> = Mutex::new(None);

/// A world mounted: reads the day under each of its sky states. `map` reads an
/// environment map and `ini` a settings file, both by name.
pub(crate) fn read_sky(
    place: Place,
    files: &[StateFiles; 5],
    map: impl Fn(&str) -> Option<Vec<u8>>,
    ini: impl Fn(&str) -> Option<Vec<u8>>,
) {
    let sky = day::Sky::read(place, files, map, ini);
    for error in sky.errors() {
        eprintln!("SKY_FAIL {error}");
    }
    *SKY.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(sky);
}

/// What the sky gives the scene at this moment.
pub(crate) fn scene(moment: Moment) -> Scene {
    let cloudiness = with(|clouds| clouds.shown);
    let mut sky = SKY.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    sky.as_mut()
        .map_or_else(Scene::default, |sky| sky.at(cloudiness, moment))
}

/// Run `f` on the sky's cloud controller, made with no weights until a
/// world mounts.
pub(crate) fn with<R>(f: impl FnOnce(&mut Clouds) -> R) -> R {
    let mut clouds = CLOUDS
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    f(clouds.get_or_insert_with(|| Clouds::new([0.; 5], DEFAULT_INTERVAL, 1)))
}

/// A world mounted: a fresh controller with its sky state weights.
pub(crate) fn start(weights: [f32; 5], interval: f32) {
    let seed = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(1, |time| time.subsec_nanos() ^ time.as_secs() as u32);
    let mut clouds = CLOUDS
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    *clouds = Some(Clouds::new(weights, interval, seed));
}

#[cfg(native_stubs)]
pub(crate) fn set_override(value: f32, seconds: f32) {
    with(|clouds| clouds.set_override(value, seconds));
}

#[cfg(native_stubs)]
pub(crate) fn randomize(value: f32) {
    with(|clouds| clouds.randomize(value));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sky_ini_names_hash_like_the_sky_settings() {
        assert_eq!(ini_instance("skycommon"), 0x5E20_253A_F53E_517F);
    }

    #[test]
    fn the_first_probability_weight_counts() {
        assert_eq!(
            probability_weight(
                b"[Sky]\r\nProbabilityWeight = 0.35 ; share\r\nProbabilityWeight=1\r\n"
            ),
            Some(0.35)
        );
        assert_eq!(probability_weight(b"[Sky]\nOther=1\n"), None);
        assert_eq!(probability_weight(&[0xFF, 0xFE]), None);
    }

    #[test]
    fn worlds_with_environment_maps_use_their_own_state_settings() {
        let files = state_files(0, "");
        assert_eq!(files[0].environment_ini, "WorldEnvtIni_Clear");
        assert_eq!(files[4].sky_ini, "Sky_CustomSky");
        assert_eq!(ini_instance("WorldEnvtIni_Clear"), 0x967B_C6C3_B380_8C00);
        assert_eq!(
            ini_instance(&state_files(1, "")[4].environment_ini),
            0x9603_A9CB_B3C6_F357
        );
        assert_eq!(
            ini_instance(&state_files(2, "")[0].environment_ini),
            0x7F45_FAE2_45A1_B52B
        );
        assert_eq!(world_prefix(Some("Lucky Palms")), "DOT05_");
        let ini = |name: &str| match name {
            "WorldEnvtIni_Clear" => Some(b"[MiscParams]\nProbabilityWeight=0.2\n".to_vec()),
            "WorldEnvtIni_Overcast" => Some(b"[MiscParams]\n".to_vec()),
            "Sky_PartlyCloudySky" => Some(b"ProbabilityWeight=0.35".to_vec()),
            "SkyCommon" => Some(b"[MiscSkyParams]\nWeatherRandomizeInterval=6\n".to_vec()),
            _ => None,
        };
        let with_maps = |name: &str| name.ends_with("Clear") || name.ends_with("Overcast");
        assert_eq!(
            sky_settings(&files, with_maps, ini),
            ([0.2, 0.35, 255., 0., 0.], 6.)
        );
        assert_eq!(
            sky_settings(&files, |_| false, |_| None),
            ([0.; 5], DEFAULT_INTERVAL)
        );
    }

    #[test]
    #[ignore = "requires OPENHOOD_GAME_DIR"]
    fn installed_worlds_weight_their_sky_states() -> anyhow::Result<()> {
        use anyhow::Context;
        let game = std::path::PathBuf::from(
            std::env::var_os("OPENHOOD_GAME_DIR").context("set OPENHOOD_GAME_DIR")?,
        );
        let mut pending = vec![game.clone()];
        let mut worlds = Vec::new();
        while let Some(dir) = pending.pop() {
            for entry in std::fs::read_dir(dir)? {
                let path = entry?.path();
                if path.is_dir() {
                    pending.push(path);
                } else if path
                    .extension()
                    .is_some_and(|e| e.eq_ignore_ascii_case("world"))
                {
                    worlds.push(path);
                }
            }
        }
        let mut own = 0;
        let files = state_files(0, "");
        for world in &worlds {
            let package = oh_dbpf::Package::open(world)?;
            let find = |type_id: u32, name: &str| {
                package.entries().iter().find(|entry| {
                    entry.tgi.type_id == type_id && entry.tgi.instance == ini_instance(name)
                })
            };
            let (weights, interval) = sky_settings(
                &files,
                |name| find(ENVIRONMENT_TEXTURE_TYPE, name).is_some(),
                |name| {
                    let entry = find(SKY_INI_TYPE, name)?;
                    package.read(entry).ok().map(|bytes| bytes.into_owned())
                },
            );
            assert!(interval > 0.);
            let read = |type_id, name: &str| {
                find(type_id, name)
                    .and_then(|entry| package.read(entry).ok().map(|bytes| bytes.into_owned()))
            };
            let loose = game.join("GameData/Shared/NonPackaged/Ini");
            let mut sky = day::Sky::read(
                Place::Ordinary,
                &files,
                |name| read(ENVIRONMENT_TEXTURE_TYPE, name),
                |name| {
                    read(SKY_INI_TYPE, name)
                        .or_else(|| std::fs::read(loose.join(format!("{name}.ini"))).ok())
                },
            );
            assert_eq!(sky.errors(), [""; 0], "{}", world.display());
            // Every world is brighter at noon than at midnight.
            let mut light = |hour| {
                let [now, _] = sky
                    .at(
                        0.,
                        Moment {
                            hour,
                            sunrise: 6.,
                            sunset: 18.,
                            ..Default::default()
                        },
                    )
                    .sky;
                assert_eq!(now.dome.known, 1);
                now.light
                    .iter()
                    .chain(now.zenith.iter().flatten())
                    .sum::<f32>()
            };
            println!("{}: {} {}", world.display(), light(12.), light(0.));
            assert!(light(12.) > 1.5 * light(0.), "{}", world.display());
            own += usize::from(weights.iter().any(|w| *w > 0.));
        }
        let weighted = own;
        println!(
            "{} worlds, {weighted} with their own sky state weights",
            worlds.len()
        );
        assert!(weighted > 0);
        Ok(())
    }

    #[test]
    fn the_sky_clock_stretches_daylight_onto_six_to_eighteen() {
        assert_eq!(sky_hours(6., 6., 18.), 6.);
        assert_eq!(sky_hours(12., 6., 18.), 12.);
        assert_eq!(sky_hours(7., 7., 17.), 6.);
        assert_eq!(sky_hours(17., 7., 17.), 18.);
        assert!((sky_hours(12., 7., 17.) - 12.).abs() < 1e-5);
        assert!((sky_hours(2., 7., 17.) - 1.714_286).abs() < 1e-4);
    }

    #[test]
    fn the_generator_steps_multiplicatively() {
        let mut random = Random(1);
        let value = random.next();
        assert_eq!(random.0, 0x278D_DE6D);
        assert!((value - (0x278D_DE6D as f32 / 4_294_967_296. + 0.5)).abs() < 1e-6);
        for _ in 0..1000 {
            let value = random.next();
            assert!((0. ..1.).contains(&value));
        }
    }

    #[test]
    fn installed_weights_keep_cloudiness_below_one_and_a_half() {
        let weights = [0.2, 0.35, 0., 0., 0.];
        let mut random = Random::new(7);
        let draws: Vec<f32> = (0..2000)
            .map(|_| random_cloudiness(&weights, &mut random))
            .collect();
        assert!(draws.iter().all(|v| (0. ..1.5).contains(v)));
        assert!(draws.iter().any(|v| *v > 1.));
        assert_eq!(random_cloudiness(&[0.; 5], &mut random), 0.);
    }

    #[test]
    fn cloudiness_moves_from_one_random_value_to_the_next_over_the_interval() {
        let mut clouds = Clouds::new([0.2, 0.35, 0., 0., 0.], 8., 3);
        let start = clouds.update(1., 0.1, 0.);
        assert_eq!(start, clouds.from);
        let (from, to) = (clouds.from, clouds.to);
        let middle = clouds.update(5., 0.1, 0.);
        // A jump of four hours does not start a new transition.
        assert!((middle - (from + (to - from) * 0.5)).abs() < 1e-5);
        let late = clouds.update(7.9, 0.1, 0.);
        // Crossing hour 8 in a small step starts from the current value.
        let crossed = clouds.update(8.2, 0.1, 0.);
        assert!((clouds.from - late).abs() < 1e-5);
        assert_eq!(clouds.start_hour, 8.2);
        assert!((crossed - late).abs() < 1e-5);
    }

    #[test]
    fn the_scripts_target_is_a_floor_and_the_override_blends_over_it() {
        let mut clouds = Clouds::new([1., 0., 0., 0., 0.], 8., 3);
        clouds.randomize(0.5);
        assert_eq!(clouds.update(3., 0., 0.), 0.5);
        assert_eq!(clouds.update(3.1, 0., 2.), 2.);
        assert_eq!(clouds.update(3.2, 0., 0.2), 0.5);
        clouds.set_override(4., 2.5);
        assert!((clouds.update(3.3, 1.25, 0.) - 2.25).abs() < 1e-5);
        assert_eq!(clouds.update(3.4, 5., 0.), 4.);
        clouds.set_override(0., -2.5);
        assert!((clouds.update(3.5, 1.25, 0.) - 2.25).abs() < 1e-5);
        clouds.set_override(3., 0.005);
        assert_eq!(clouds.update(3.6, 0., 0.), 3.);
        clouds.set_override(0., 0.);
        assert_eq!(clouds.update(3.7, 0., 0.), 0.5);
    }
}
