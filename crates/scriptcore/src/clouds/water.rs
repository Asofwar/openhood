//! What the clear sky gives the water through the day: its own color, the
//! horizon it mirrors, and the sun or the moon with their reflection.

use std::f32::consts::PI;

use oh_formats::environment_map::{EnvironmentMap, Row};
use oh_world::lot_weather::WaterLight;

use super::{
    ini_number,
    noon::{at, keys_of, BRIGHTEST},
    sky_hours, StateFiles,
};

type Track = Vec<(f32, [f32; 3])>;

pub(super) struct Day {
    tint: Track,
    glint: Track,
    /// Away from the sun and towards it.
    horizon: [Track; 2],
    orbit: Orbit,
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

/// Reads the clear sky of a world. `Err` names the file or track it lacks.
pub(super) fn read(
    state: &StateFiles,
    map: impl Fn(&str) -> Option<Vec<u8>>,
    ini: impl Fn(&str) -> Option<Vec<u8>>,
) -> Result<Day, String> {
    let orbit = Orbit::read(&ini("SkyCommon").ok_or("SkyCommon is missing")?);
    if let Some(map) = map(&state.texture) {
        let map = EnvironmentMap::parse(&map)
            .ok_or_else(|| format!("{} is not an environment map", state.texture))?;
        let track = |row| map.day(row).collect();
        return Ok(Day {
            tint: track(Row::Water),
            glint: track(Row::SunMoonReflection),
            horizon: [Row::HorizonDark, Row::HorizonLight].map(track),
            orbit,
        });
    }
    let track = |name: &str, bytes: &[u8], prefix| {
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
    };
    let file = |name: &str| ini(name).ok_or_else(|| format!("{name} is missing"));
    let (sea, sky) = (file(&state.sea_ini)?, file(&state.sky_ini)?);
    Ok(Day {
        tint: track(&state.sea_ini, &sea, "WaterColor")?,
        glint: track(&state.sea_ini, &sea, "SunMoonColor")?,
        horizon: [
            track(&state.sky_ini, &sky, "HorizonDark")?,
            track(&state.sky_ini, &sky, "HorizonLight")?,
        ],
        orbit,
    })
}

impl Day {
    pub(super) fn at(&self, hours: f32, sunrise: f32, sunset: f32) -> Option<WaterLight> {
        let sky = sky_hours(hours, sunrise, sunset);
        let [dark, light] = &self.horizon;
        let angle = (sky - 6.).rem_euclid(24.) / 12. * PI;
        Some(WaterLight {
            tint: at(&self.tint, sky)?,
            horizon: [at(dark, sky)?, at(light, sky)?],
            toward_sun: self.orbit.sun(angle),
            toward_light: self.orbit.light(angle, hours, sunrise, sunset),
            glint: at(&self.glint, sky)?,
        })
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

    /// Toward the sun at an angle from sunrise. The moon is opposite.
    fn sun(self, angle: f32) -> [f32; 3] {
        let [sin, cos] = [angle.sin(), angle.cos()];
        [
            cos * self.tilt.cos(),
            sin * self.tilt.cos(),
            self.tilt.sin(),
        ]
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
        let day = sunrise - self.dominance <= hours && hours <= sunset + self.dominance;
        // The moon crosses the same side of the sky as the sun.
        if !day {
            x = -x;
        }
        let length = (x * x + y * y + z * z).sqrt();
        [x, y, z].map(|axis| if length > 0. { axis / length } else { 0. })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clouds::state_files;

    const COMMON: &str = "[MiscSkyParams]\nSunDegreeOffset = 20\nSunDegreeMovementStep = 5.0\n\
         SunDegreeMovementBlendThreshold = 5.0\nHorizonLightSkewFactor = 0.5\n\
         HorizonLightMinimum = 1\nSunDominanceTime = 1.0\n";

    fn track(prefix: &str, keys: &[(f32, u32)]) -> String {
        (1..)
            .zip(keys)
            .map(|(ordinal, (time, red))| {
                format!("[{prefix}{ordinal}]\nred={red}\ngreen=0\nblue=0\ntimeOfDay={time}\n")
            })
            .collect()
    }

    fn day() -> Day {
        read(
            &state_files(0, "")[0],
            |_| None,
            |name| {
                let text = match name {
                    "SkyCommon" => COMMON.into(),
                    "Sky_ClearSea" => {
                        track("WaterColor", &[(4., 51), (8., 102), (16., 102), (20., 51)])
                            + &track("SunMoonColor", &[(12., 255), (18., 0), (20., 51)])
                    }
                    "Sky_ClearSky" => {
                        track("HorizonDark", &[(12., 204), (20., 0)])
                            + &track("HorizonLight", &[(12., 255), (20., 51)])
                    }
                    _ => return None,
                };
                Some(text.into_bytes())
            },
        )
        .expect("a clear sky")
    }

    fn close(a: impl AsRef<[f32]>, b: impl AsRef<[f32]>) {
        let (a, b) = (a.as_ref(), b.as_ref());
        assert!(
            a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1e-5),
            "{a:?} is not {b:?}"
        );
    }

    #[test]
    fn the_water_has_the_colors_of_the_hour() {
        let day = day();
        let at = |hours| day.at(hours, 6., 18.).expect("known");
        let noon = at(12.);
        close(noon.tint, [0.4, 0., 0.]);
        close(noon.glint, [1., 0., 0.]);
        close(noon.horizon.concat(), [0.8, 0., 0., 1., 0., 0.]);
        let dusk = at(18.);
        close(dusk.tint, [0.3, 0., 0.]);
        close(dusk.horizon.concat(), [0.2, 0., 0., 0.4, 0., 0.]);
        // The last key holds until midnight and the first one from there.
        close(at(23.9).tint, [0.2, 0., 0.]);
        close(at(23.9).glint, [0.2, 0., 0.]);
        close(at(0.1).glint, [1., 0., 0.]);
        // A season moves the dusk.
        assert_eq!(day.at(20., 4., 20.).expect("known").tint, dusk.tint);
    }

    #[test]
    fn the_sun_sets_and_the_moon_takes_over_an_hour_later() {
        let day = day();
        let at = |hours| day.at(hours, 6., 18.).expect("known");
        let (sin, cos) = 20_f32.to_radians().sin_cos();
        close(at(12.).toward_sun, [0., cos, sin]);
        close(at(0.).toward_sun, [0., -cos, sin]);
        close(at(18.).toward_sun, [-cos, 0., sin]);
        // The light never comes from below one metre over the horizon.
        let low = |x: f32| {
            let length = (x * x + 1. + sin * sin).sqrt();
            [x / length, 1. / length, sin / length]
        };
        close(at(18.).toward_light, low(-cos));
        let late = 15_f32.to_radians().cos() * cos;
        close(at(19.).toward_light, low(-late));
        let moon = at(19.01).toward_light;
        assert!(moon[0] > 0.6 && moon[1] > 0.6, "{moon:?}");
        assert!(at(4.99).toward_light[0] < 0. && at(5.).toward_light[0] > 0.);
    }

    #[test]
    fn the_light_rests_between_its_steps() {
        let orbit = Orbit::read(b"SunDegreeMovementStep=10\nSunDegreeMovementBlendThreshold=4\n");
        let stepped = |degrees: f32| orbit.stepped(degrees.to_radians()).to_degrees();
        for (angle, light) in [(20., 20.), (25.9, 20.), (28., 25.), (29.999, 30.)] {
            assert!((stepped(angle) - light).abs() < 0.01, "{angle}");
        }
    }

    #[test]
    fn a_sky_without_its_files_says_which_one_is_missing() {
        let state = &state_files(0, "")[0];
        let error = |ini: &dyn Fn(&str) -> Option<Vec<u8>>| read(state, |_| None, ini).err();
        assert_eq!(error(&|_| None), Some("SkyCommon is missing".into()));
        assert_eq!(
            error(&|name| (name == "SkyCommon").then(Vec::new)),
            Some("Sky_ClearSea is missing".into())
        );
        assert_eq!(
            error(&|_| Some(b"[WaterColor1]\nred=1\n".to_vec())),
            Some("Sky_ClearSea has no WaterColor".into())
        );
    }

    #[test]
    #[ignore = "requires OPENHOOD_GAME_DIR with the installed sky"]
    fn the_installed_sky_has_a_day_for_the_water() {
        let root = std::env::var("OPENHOOD_GAME_DIR").expect("OPENHOOD_GAME_DIR");
        let ini = |name: &str| {
            let directory = std::path::Path::new(&root).join("GameData/Shared/NonPackaged/Ini");
            std::fs::read(directory.join(format!("{name}.ini"))).ok()
        };
        let day = read(&state_files(0, "")[0], |_| None, ini).expect("the shared sky");
        let bytes = |color: [f32; 3]| color.map(|channel| (channel * 255.).round());
        let at = |hours| day.at(hours, 6., 18.).expect("known");
        assert_eq!(bytes(at(12.).tint), [10., 25., 40.]);
        assert_eq!(bytes(at(23.).tint), [5., 10., 20.]);
        assert_eq!(bytes(at(23.).glint), [50., 50., 90.]);
        assert_eq!(
            at(23.).horizon.map(bytes),
            [[10., 10., 20.], [20., 15., 45.]]
        );
    }
}
