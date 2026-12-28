use super::*;
use crate::clouds::state_files;

const COMMON: &str = "[MiscSkyParams]\nSunDegreeOffset = 20\nSunDegreeMovementStep = 5.0\n\
     SunDegreeMovementBlendThreshold = 5.0\nHorizonLightSkewFactor = 0.5\n\
     HorizonLightMinimum = 1\nSunDominanceTime = 1.0\n\
     SunRadius = 280\nSunHaloRadius = 0 //nothing\nMoonRadius = 200\nStarfieldDegreeOffset = 90\n";

/// Keys of an hour and the red of 255.
fn track(prefix: &str, keys: &[(f32, u32)]) -> String {
    (1..)
        .zip(keys)
        .map(|(ordinal, (time, red))| {
            format!("[{prefix}{ordinal}]\nred={red}\ngreen=0\nblue=0\ntimeOfDay={time}\n")
        })
        .collect()
}

/// A shared sky whose light, zenith and horizon fall from noon to 20:00.
fn sky_file(name: &str) -> Option<Vec<u8>> {
    let level = if name.contains("Partly") { 2 } else { 1 };
    let text = match name {
        "SkyCommon" => COMMON.into(),
        "Sky_ClearSea" | "Sky_PartlyCloudySea" => {
            track(
                "WaterColor",
                &[(4., 51), (8., 102 * level), (16., 102 * level), (20., 51)],
            ) + &track("SunMoonColor", &[(12., 255), (18., 0), (20., 51)])
        }
        "Sky_ClearSky" | "Sky_PartlyCloudySky" => {
            track("HorizonDark", &[(12., 204), (20., 0)])
                + &track("HorizonLight", &[(12., 255), (20., 51)])
                + &track("SkyDark", &[(12., 51 * level), (20., 0)])
                + &track("SkyLight", &[(12., 255), (20., 0)])
                + &track("SunColor", &[(12., 255), (18., 51)])
                + &track("HaloColor", &[(12., 51)])
                + &format!(
                    "[MiscParams]\nDaytimeBloom=0.2\nStarIntensity={}\n",
                    255 / level
                )
        }
        "Sky_Clear1" | "Sky_Clear2" | "Sky_PartlyCloudy1" | "Sky_PartlyCloudy2" => {
            let layer = if name.ends_with('1') { 1 } else { 2 };
            [
                "ColorWRTSunDark",
                "ColorWRTSunLight",
                "ColorWRTHorizonDark",
                "ColorWRTHorizonLight",
                "ColorWRTShadow",
            ]
            .iter()
            .zip(0..)
            .map(|(prefix, tint)| track(prefix, &[(12., 51 * tint), (18., 0)]))
            .collect::<String>()
                + &format!(
                    "[MiscParams]\nVisibilityThreshold={}\t;125\nSharpness= .9\n\
                     [TextureOffsetChangeRate]\ntexCoordU=-0.0{layer}\ntexCoordV=0.0{level}\n",
                    51 * level
                )
        }
        // The second key is later in the day, and words follow its time.
        "Sky_ClearLight" | "Sky_PartlyCloudyLight" => {
            let near = 30 * level;
            format!(
                "[FogDistance1]\nstart = 90\nend = 900\ncurve=1\ntimeOfDay = 16 color\n\
                 [FogDistance2]\nstart = {near}\nend = 500 ; far\ncurve = .5\ntimeOfDay = 8\n\
                 [FogDistance4]\nstart = 7\nend = 8\ncurve = 9\ntimeOfDay = 12\n"
            ) + &track(
                "SunMoonLight",
                &[(12., 255), (18., 51), (19., 0), (20., 26)],
            ) + &track("AmbientSkyTop", &[(16., 102), (17., 306)])
                + &track("AmbientSkyBottom", &[(16., 102), (18., 51)])
        }
        _ => return None,
    };
    Some(text.into_bytes())
}

fn sky(ini: impl Fn(&str) -> Option<Vec<u8>>) -> Sky {
    Sky::read(Place::Ordinary, &state_files(0, ""), |_| None, ini)
}

fn hour(hour: f32) -> Moment {
    Moment {
        hour,
        sunrise: 6.,
        sunset: 18.,
        ..Default::default()
    }
}

fn close(a: impl AsRef<[f32]>, b: impl AsRef<[f32]>) {
    let (a, b) = (a.as_ref(), b.as_ref());
    assert!(
        a.len() == b.len() && a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1e-5),
        "{a:?} is not {b:?}"
    );
}

#[test]
fn the_world_has_the_light_of_the_hour() {
    let mut sky = sky(sky_file);
    let mut at = |time| sky.at(0., hour(time)).sky[0];
    let noon = at(12.);
    assert_eq!((noon.known, noon.night, noon.hour), (1, 0, 12.));
    close(noon.light, [1., 0., 0.]);
    close(noon.zenith.concat(), [0.2, 0., 0., 1., 0., 0.]);
    close(noon.horizon.concat(), [0.8, 0., 0., 1., 0., 0.]);
    close(noon.ambient.concat(), [0.4, 0., 0., 0.4, 0., 0.]);
    assert_eq!(noon.bloom, 0.2);
    let dusk = at(18.);
    close(dusk.light, [0.2, 0., 0.]);
    close(dusk.zenith.concat(), [0.05, 0., 0., 0.25, 0., 0.]);
    // The ambient light of the stock evening is brighter than one.
    close(dusk.ambient.concat(), [1.2, 0., 0., 0.2, 0., 0.]);
    assert_eq!(dusk.night, 0);
    let night = at(19.5);
    assert_eq!((night.night, night.bloom), (1, 0.));
    assert_eq!(at(4.9).night, 1);
}

#[test]
fn the_water_has_the_colors_of_the_hour() {
    let mut sky = sky(sky_file);
    let mut at = |time| sky.at(0., hour(time)).water;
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
    let late = Moment {
        sunrise: 4.,
        sunset: 20.,
        ..hour(20.)
    };
    assert_eq!(sky.at(0., late).water.tint, dusk.tint);
}

#[test]
fn clouds_and_fog_blend_every_track_of_two_skies() {
    let mut sky = sky(sky_file);
    let mut at = |clouds, fog, falling| {
        let moment = Moment {
            fog,
            falling,
            ..hour(12.)
        };
        sky.at(clouds, moment)
    };
    close(at(0., 0., 0.).haze.distances, [60., 700., 0.75]);
    let half = at(0.5, 0., 0.7);
    close(half.haze.distances, [67.5, 700., 0.75]);
    assert_eq!(half.haze.falling, 0.7);
    close(half.water.tint, [0.6, 0., 0.]);
    close(half.sky[0].zenith[0], [0.3, 0., 0.]);
    // A light fog looks like the next state, whatever the clouds do.
    assert_eq!(at(0.5, 1. / 3., 0.), at(1., 0., 0.));
    // A state without files leaves the scene unknown and says why.
    for scene in [at(1.5, 0., 0.), at(0., 1., 0.)] {
        assert!(!scene.haze.known() && !scene.water.known());
        assert_eq!(scene.sky, [SkyLight::default(); 2]);
    }
    assert!(sky.errors().contains(&"Sky_OvercastSky is missing"));
}

#[test]
fn the_reflection_waits_for_a_visible_change_of_the_sky() {
    let mut sky = sky(sky_file);
    let mut next = |time| sky.at(0., hour(time)).sky[1].hour;
    // The zenith falls by an eighth in an hour from noon on.
    assert_eq!(next(12.), 13.25);
    // Nothing changes in the night: nearly four hours.
    assert_eq!(next(20.), 23.75);
    assert_eq!(
        sky.at(0., hour(12.)).sky[1].light,
        sky.at(0., hour(13.25)).sky[0].light
    );
}

#[test]
fn numbers_that_make_no_sky_are_told_and_cost_only_what_needs_them() {
    let with = |file: &'static str, text: &'static str| {
        sky(move |name| match name {
            name if name == file => Some(text.as_bytes().to_vec()),
            name => sky_file(name),
        })
    };
    for (fog, numbers) in [
        ("start=0\nend=9\ncurve=0", "[0.0, 9.0, 0.0]"),
        ("start=-1\nend=9\ncurve=1", "[-1.0, 9.0, 1.0]"),
        ("start=9\nend=9\ncurve=1", "[9.0, 9.0, 1.0]"),
    ] {
        let text = format!("[FogDistance1]\n{fog}\ntimeOfDay=12\n");
        let error = format!("Sky_ClearLight has an unusable FogDistance {numbers}");
        assert_eq!(distances("Sky_ClearLight", text.as_bytes()), Err(error));
    }
    let bright = "[SkyDark1]\nred=9000\ngreen=0\nblue=0\ntimeOfDay=1\n\
        [HorizonDark1]\nred=0\ngreen=0\nblue=0\ntimeOfDay=1\n\
        [HorizonLight1]\nred=0\ngreen=0\nblue=0\ntimeOfDay=1\n";
    let mut broken = with("Sky_ClearSky", bright);
    assert!((broken.errors()).contains(&"Sky_ClearSky has an unusable SkyDark"));
    let scene = broken.at(0., hour(12.));
    assert!(scene.haze.known() && scene.water.known());
    assert_eq!(scene.sky[0].known, 0);
    let orbit = Sky::read(Place::Ordinary, &state_files(0, ""), |_| None, |_| None);
    assert!(orbit.errors().contains(&"SkyCommon is missing"));
    let mut water = with("Sky_ClearSea", "[WaterColor1]\nred=1\n");
    assert!(water.errors().contains(&"Sky_ClearSea has no WaterColor"));
    assert_eq!(water.at(0., hour(12.)).sky[0].known, 1);
}

#[test]
fn the_sun_sets_and_the_moon_takes_over_an_hour_later() {
    let mut sky = sky(sky_file);
    let mut at = |time| sky.at(0., hour(time)).water;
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
    let world = sky.at(0., hour(19.01)).sky[0];
    assert_eq!(world.toward_light, moon);
}

#[test]
fn the_sun_and_the_moon_stand_opposite_and_go_below_the_horizon() {
    let mut sky = sky(sky_file);
    let mut at = |time, phase| {
        let moment = Moment {
            phase,
            ..hour(time)
        };
        sky.at(0., moment).sky[0].dome
    };
    let (sun, moon) = (280. / 4800., 200. / 4800.);
    let noon = at(12., None);
    assert_eq!((noon.known, noon.stars), (1, 0.));
    close(noon.sun, [1., 0., 0.]);
    close(noon.sizes, [sun, 0., 0., 0.]);
    // Both stand at the horizon at sunset.
    close(at(18., None).sizes, [sun, 0., moon, 0.]);
    close(at(18., None).sun, [0.2, 0., 0.]);
    // Only the pack has phases, a larger moon and the halo of the full one.
    close(at(0., None).sizes, [0., 0., moon, 0.]);
    close(at(0., Some(0)).sizes, [0., 0., 1.5 * moon, 2.75 * moon]);
    let quarter = at(0., Some(6));
    assert_eq!(quarter.phase, 6);
    close(quarter.sizes, [0., 0., 1.5 * moon, 0.]);
    close(at(0., Some(4)).sizes, [0.; 4]);
    // The stars are out at midnight and turn with the sun round the clock.
    let midnight = at(0., None);
    assert_eq!((midnight.stars, midnight.moon), (1., 1.));
    close(midnight.star_turn, [2. * PI, PI / 2.]);
    close(at(6., None).star_turn, [PI / 2., PI / 2.]);
    let day = 20_f32.to_radians().cos();
    close([at(12., None).moon], [0.2]);
    close([at(8., None).moon], [0.8 - day / 2.]);
    // Under the clouds of the next state they are half as bright.
    let cloudy = sky.at(1., hour(0.)).sky[0].dome;
    close([cloudy.stars, cloudy.moon], [1., 127. / 255.]);
}

#[test]
fn two_worlds_have_a_moon_and_an_evening_of_their_own() {
    let world = |name| {
        Sky::read(
            Place::of(Some(name)),
            &state_files(0, ""),
            |_| None,
            sky_file,
        )
    };
    let night = |name, time| world(name).at(0., hour(time)).sky[0].night;
    let ends = [
        ("Sunset Valley", 19.),
        ("IslaParadiso", 21.),
        ("Isla Paradiso", 21.),
    ];
    for (name, end) in ends {
        assert_eq!(night(name, end - 0.01), 0, "{name}");
        assert_eq!(night(name, end + 0.01), 1, "{name}");
        // The mornings are the same.
        assert_eq!((night(name, 4.99), night(name, 5.)), (1, 0), "{name}");
    }
    // Lunar Lakes shows any phase as a full moon, but a new moon nowhere.
    let lakes = |phase| {
        let moment = Moment {
            phase: Some(phase),
            ..hour(0.)
        };
        world("Lunar Lakes").at(0., moment).sky[0].dome
    };
    assert_eq!(lakes(3).phase, 0);
    close(lakes(3).sizes, [0., 0., 200. / 4800., 0.]);
    close(lakes(4).sizes, [0.; 4]);
}

#[test]
fn a_world_may_have_stars_brighter_than_one() {
    let mut sky = sky(|name| {
        let text = String::from_utf8(sky_file(name)?).ok()?;
        let bright = text.replace("StarIntensity=255\n", "StarIntensity=510\n");
        Some(bright.into_bytes())
    });
    let mut at = |clouds, time| sky.at(clouds, hour(time)).sky[0].dome;
    close([at(0., 0.).stars, at(0., 0.).moon], [1., 2.]);
    // The mean with the next state is not limited either.
    close([at(0.5, 0.).moon], [(2. + 127. / 255.) / 2.]);
}

#[test]
fn the_clouds_drift_with_the_clock_and_blend_with_the_sky() {
    let mut sky = sky(sky_file);
    let mut at = |clouds, seconds| {
        let moment = Moment {
            seconds,
            ..hour(12.)
        };
        sky.at(clouds, moment).sky.map(|sky| sky.dome.clouds)
    };
    let [[lower, upper], next] = at(0., 49_990.);
    assert_eq!((lower.offset, upper.offset), ([0.; 2], [0.; 2]));
    close([lower.threshold, lower.sharpness], [0.2, 0.9]);
    close(lower.tints.map(|[red, ..]| red), [0., 0.2, 0.4, 0.6, 0.8]);
    // The reflection for a later hour has the clouds of that hour.
    close([next[0].tints[4][0]], [0.8 * (18. - 13.25) / 6.]);
    // The clock starts over after 50 000 seconds.
    let [[lower, upper], next] = at(0., 10.);
    close([lower.offset, upper.offset].concat(), [0.8, 0.2, 0.6, 0.2]);
    assert_eq!(next[0].offset, lower.offset);
    let [[lower, _], _] = at(0.5, 20.);
    close(lower.offset, [0.7, 0.35]);
    close([lower.threshold], [0.3]);
    // A paused game holds them.
    assert_eq!(at(0.5, 20.)[0][0], lower);
}

#[test]
fn a_sky_without_clouds_has_no_dome_but_keeps_its_light() {
    let mut sky = sky(|name| sky_file(name).filter(|_| name != "Sky_Clear2"));
    assert!(sky.errors().contains(&"Sky_Clear2 is missing"));
    let [now, _] = sky.at(0., hour(12.)).sky;
    assert_eq!((now.known, now.dome), (1, SkyDome::default()));
}

#[test]
fn the_shadow_of_a_cloud_may_take_light_away() {
    let mut sky = sky(|name| {
        let mut text = sky_file(name)?;
        if name == "Sky_Clear1" {
            let dark = String::from_utf8_lossy(&text).replace("red=204\n", "red=-1000\n");
            text = dark.into_bytes();
        }
        Some(text)
    });
    let [lower, _] = sky.at(0., hour(12.)).sky[0].dome.clouds;
    close(lower.tints[3], [0.6, 0., 0.]);
    close(lower.tints[4], [-1000. / 255., 0., 0.]);
}

#[test]
fn the_light_of_every_hour_follows_the_weather() {
    let mut sky = sky(sky_file);
    let late = Moment {
        sunset: 20.,
        ..hour(12.)
    };
    let scene = sky.at(0., late);
    for time in [0.4, 12., 15.2, 19.6, 21.4] {
        let then = sky.at(0., Moment { hour: time, ..late }).sky[0].light;
        close(scene.light_day.at(time), then);
    }
    assert_eq!(sky.at(1.5, late).light_day, LightDay::default());
}

#[test]
fn the_light_rests_between_its_steps() {
    let steps = b"SunDegreeMovementStep=10\nSunDegreeMovementBlendThreshold=4\n";
    let orbit = Orbit::read(steps, Place::Ordinary);
    let stepped = |degrees: f32| orbit.stepped(degrees.to_radians()).to_degrees();
    for (angle, light) in [(20., 20.), (25.9, 20.), (28., 25.), (29.999, 30.)] {
        assert!((stepped(angle) - light).abs() < 0.01, "{angle}");
    }
}

#[test]
fn a_world_with_a_map_takes_its_colors_from_the_picture() {
    let mut map = vec![0; 128 + 64 * 512];
    map[..4].copy_from_slice(b"DDS ");
    for (at, value) in [
        (12, 64_u32),
        (16, 128),
        (88, 32),
        (92, 0x00FF_0000),
        (96, 0xFF00),
        (100, 0xFF),
    ] {
        map[at..at + 4].copy_from_slice(&value.to_le_bytes());
    }
    // Blue, green and red of a row at 12:00.
    for (row, color) in [
        (0, [51, 102, 255]),
        (2, [255, 0, 0]),
        (4, [0, 51, 0]),
        (12, [0, 51, 102]),
        (14, [102, 0, 0]),
        (17, [0, 0, 51]),
        (19, [255, 0, 51]),
        (21, [51, 0, 0]),
        (23, [0, 102, 0]),
        (27, [0, 0, 255]),
        (46, [0, 51, 0]),
    ] {
        let at = 128 + row * 512 + 240;
        map[at..at + 3].copy_from_slice(&color);
    }
    let with = |map: Vec<u8>| {
        Sky::read(
            Place::Ordinary,
            &state_files(0, ""),
            move |name| (name == "WorldEnvt_Clear").then(|| map.clone()),
            |name| match name {
                "WorldEnvtIni_Clear" => {
                    let mut text = sky_file("Sky_ClearLight").unwrap();
                    text.extend_from_slice(
                        b"[CloudLayer1Params]\nVisibilityThreshold=51\nSharpness=.5\n\
                        [CloudLayer2ScrollRate]\ntexCoordU=2\n",
                    );
                    Some(text)
                }
                name => sky_file(name),
            },
        )
    };
    let mut mapped = with(map.clone());
    mapped.at(0., hour(12.));
    let scene = mapped.at(
        0.,
        Moment {
            seconds: 0.25,
            ..hour(12.)
        },
    );
    close(scene.haze.distances, [60., 700., 0.75]);
    close(scene.haze.horizon.concat(), [0., 0.6, 0., 0.3, 0., 1.5]);
    let [now, _] = scene.sky;
    close(now.light, [1.5, 0.6, 0.3]);
    close(now.zenith.concat(), [0., 0., 0.3, 0.3, 0., 0.]);
    close(now.ambient.concat(), [0., 0., 1.5, 0., 0.3, 0.]);
    close(
        [now.dome.sun, now.dome.halo].concat(),
        [0.6, 0.3, 0., 0., 0., 0.6],
    );
    let [lower, upper] = now.dome.clouds;
    close(lower.tints[0], [1.5, 0., 0.]);
    close(upper.tints[4], [0., 0.3, 0.]);
    close([lower.threshold, lower.sharpness], [0.2, 0.5]);
    // What a file does not say.
    close([upper.threshold, upper.sharpness], [0.5, 0.97]);
    close([lower.offset, upper.offset].concat(), [0., 0., 0.5, 0.]);
    map.pop();
    let broken = with(map);
    assert!(broken
        .errors()
        .contains(&"WorldEnvt_Clear is not an environment map"));
}

#[test]
#[ignore = "requires OPENHOOD_GAME_DIR with the installed sky"]
fn the_installed_sky_has_a_day() {
    let root = std::env::var("OPENHOOD_GAME_DIR").expect("OPENHOOD_GAME_DIR");
    let mut sky = sky(|name| {
        let directory = std::path::Path::new(&root).join("GameData/Shared/NonPackaged/Ini");
        std::fs::read(directory.join(format!("{name}.ini"))).ok()
    });
    assert_eq!(sky.errors(), [""; 0]);
    let bytes = |color: [f32; 3]| color.map(|channel| (channel * 255.).round());
    let mut at = |time| sky.at(0., hour(time));
    assert_eq!(bytes(at(12.).water.tint), [10., 25., 40.]);
    assert_eq!(bytes(at(23.).water.tint), [5., 10., 20.]);
    assert_eq!(bytes(at(23.).water.glint), [50., 50., 90.]);
    assert_eq!(
        at(23.).haze.horizon.map(bytes),
        [[10., 10., 20.], [20., 15., 45.]]
    );
    let [noon, _] = at(12.).sky;
    assert_eq!(bytes(noon.light), [255.; 3]);
    assert_eq!(noon.ambient.map(bytes), [[100.; 3], [80.; 3]]);
    assert_eq!(bytes(at(22.).sky[0].light), [35., 35., 100.]);
    for time in [6., 9., 12., 15., 17.5, 18.5, 19.5, 22., 3.] {
        let [now, next] = at(time).sky;
        println!("{time}: until {} {now:?}", next.hour);
    }
}
