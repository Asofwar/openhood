use super::*;
use crate::clouds::state_files;

const COMMON: &str = "[MiscSkyParams]\nSunDegreeOffset = 20\nSunDegreeMovementStep = 5.0\n\
     SunDegreeMovementBlendThreshold = 5.0\nHorizonLightSkewFactor = 0.5\n\
     HorizonLightMinimum = 1\nSunDominanceTime = 1.0\n";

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
                + "[MiscParams]\nDaytimeBloom=0.2\n"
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
    Sky::read(&state_files(0, ""), |_| None, ini)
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
    let sky = sky(sky_file);
    let at = |time| sky.at(0., hour(time)).sky[0];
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
    let sky = sky(sky_file);
    let at = |time| sky.at(0., hour(time)).water;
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
    let sky = sky(sky_file);
    let at = |clouds, fog, falling| {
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
    let sky = sky(sky_file);
    let next = |time| sky.at(0., hour(time)).sky[1].hour;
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
    let broken = with("Sky_ClearSky", bright);
    assert!((broken.errors()).contains(&"Sky_ClearSky has an unusable SkyDark"));
    let scene = broken.at(0., hour(12.));
    assert!(scene.haze.known() && scene.water.known());
    assert_eq!(scene.sky[0].known, 0);
    let orbit = Sky::read(&state_files(0, ""), |_| None, |_| None);
    assert!(orbit.errors().contains(&"SkyCommon is missing"));
    let water = with("Sky_ClearSea", "[WaterColor1]\nred=1\n");
    assert!(water.errors().contains(&"Sky_ClearSea has no WaterColor"));
    assert_eq!(water.at(0., hour(12.)).sky[0].known, 1);
}

#[test]
fn the_sun_sets_and_the_moon_takes_over_an_hour_later() {
    let sky = sky(sky_file);
    let at = |time| sky.at(0., hour(time)).water;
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
fn the_light_rests_between_its_steps() {
    let orbit = Orbit::read(b"SunDegreeMovementStep=10\nSunDegreeMovementBlendThreshold=4\n");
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
        (17, [0, 0, 51]),
        (19, [255, 0, 51]),
        (21, [51, 0, 0]),
        (23, [0, 102, 0]),
    ] {
        let at = 128 + row * 512 + 240;
        map[at..at + 3].copy_from_slice(&color);
    }
    let with = |map: Vec<u8>| {
        Sky::read(
            &state_files(0, ""),
            move |name| (name == "WorldEnvt_Clear").then(|| map.clone()),
            |name| match name {
                "WorldEnvtIni_Clear" => sky_file("Sky_ClearLight"),
                name => sky_file(name),
            },
        )
    };
    let scene = with(map.clone()).at(0., hour(12.));
    close(scene.haze.distances, [60., 700., 0.75]);
    close(scene.haze.horizon.concat(), [0., 0.6, 0., 0.3, 0., 1.5]);
    let [now, _] = scene.sky;
    close(now.light, [1.5, 0.6, 0.3]);
    close(now.zenith.concat(), [0., 0., 0.3, 0.3, 0., 0.]);
    close(now.ambient.concat(), [0., 0., 1.5, 0., 0.3, 0.]);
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
    let sky = sky(|name| {
        let directory = std::path::Path::new(&root).join("GameData/Shared/NonPackaged/Ini");
        std::fs::read(directory.join(format!("{name}.ini"))).ok()
    });
    assert_eq!(sky.errors(), [""; 0]);
    let bytes = |color: [f32; 3]| color.map(|channel| (channel * 255.).round());
    let at = |time| sky.at(0., hour(time));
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
