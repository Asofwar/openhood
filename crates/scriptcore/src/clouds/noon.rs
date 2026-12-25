//! What each sky state gives the fog at noon: how far one sees and the color
//! of the horizon. The scene is lit as at noon, so no other hour is read.
//!
//! A world with an environment map keeps its colors in that picture and only
//! the distances in the settings file. All others share the loose files.

use oh_world::lot_weather::Haze;

use super::StateFiles;

const NOON: f32 = 12.;
/// The sky reads no more keys than this from one track.
const KEYS: u32 = 24;

/// Environment map: 64 rows of 128 BGRA pixels behind a DDS header. A row
/// holds one color of the sky every 0.2 hours from midnight.
const HEADER: usize = 128;
const ROW: usize = 128 * 4;
const MAP: usize = HEADER + 64 * ROW;
const NOON_COLUMN: usize = 60;
const HORIZON_LIGHT_ROW: usize = 19;
const HORIZON_DARK_ROW: usize = 23;
/// The brightest color of a map.
const MAP_SCALE: f32 = 1.5;
/// The brightest horizon the scene takes.
const BRIGHTEST: f32 = 8.;

/// One sky state at noon.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Noon {
    /// Start, end and curve of the fog.
    distances: [f32; 3],
    /// Away from the sun and towards it.
    horizon: [[f32; 3]; 2],
}

/// Reads the five sky states of a world. `Err` names the file or track that
/// a state lacks.
pub(crate) fn read(
    files: &[StateFiles; 5],
    map: impl Fn(&str) -> Option<Vec<u8>>,
    ini: impl Fn(&str) -> Option<Vec<u8>>,
) -> [Result<Noon, String>; 5] {
    let track = |name: &str, bytes: &[u8], prefix, keys, defaults| {
        noon(bytes, prefix, keys, defaults).ok_or_else(|| format!("{name} has no {prefix}"))
    };
    let distances = |name: &str| {
        let bytes = ini(name).ok_or_else(|| format!("{name} is missing"))?;
        let fog = track(
            name,
            &bytes,
            "FogDistance",
            ["start", "end", "curve"],
            [Some(300.), Some(2000.), Some(1.)],
        )?;
        // Two usable states stay usable when the clouds blend them.
        let [start, end, curve] = fog;
        if start >= 0. && end > start && curve > 0. {
            Ok(fog)
        } else {
            Err(format!("{name} has an unusable FogDistance {fog:?}"))
        }
    };
    std::array::from_fn(|index| {
        let state = &files[index];
        if let Some(map) = map(&state.texture) {
            let horizon = map_horizon(&map)
                .ok_or_else(|| format!("{} is not an environment map", state.texture))?;
            return Ok(Noon {
                distances: distances(&state.environment_ini)?,
                horizon,
            });
        }
        let name = &state.sky_ini;
        let sky = ini(name).ok_or_else(|| format!("{name} is missing"))?;
        let color = |prefix| {
            let color = track(
                name,
                &sky,
                prefix,
                ["red", "green", "blue"],
                [None, None, None],
            )?
            .map(|channel| channel / 255.);
            if color.iter().all(|value| (0.0..=BRIGHTEST).contains(value)) {
                Ok(color)
            } else {
                Err(format!("{name} has an unusable {prefix}"))
            }
        };
        Ok(Noon {
            distances: distances(&state.light_ini)?,
            horizon: [color("HorizonDark")?, color("HorizonLight")?],
        })
    })
}

/// The haze under a sky of this cloudiness. Fog of the scripts lets no less
/// than three times its strength of clouds count, up to a stormy sky.
/// `None` when a state that counts is unknown.
pub(crate) fn haze(
    states: &[Result<Noon, String>; 5],
    cloudiness: f32,
    fog: f32,
    falling: f32,
) -> Option<Haze> {
    let clouds = cloudiness.max((fog * 3.).clamp(0., 3.));
    if !(0. ..5.).contains(&clouds) {
        return None;
    }
    let first = clouds as usize;
    let part = clouds.fract();
    let from = states[first].as_ref().ok()?;
    // Behind the last state the first one follows.
    let to = match part > 0. {
        true => states[(first + 1) % 5].as_ref().ok()?,
        false => from,
    };
    let mix = |a: [f32; 3], b: [f32; 3]| std::array::from_fn(|i| a[i] * (1. - part) + b[i] * part);
    Some(Haze {
        distances: mix(from.distances, to.distances),
        horizon: [0, 1].map(|side| mix(from.horizon[side], to.horizon[side])),
        falling: falling.max(0.),
    })
}

fn map_horizon(map: &[u8]) -> Option<[[f32; 3]; 2]> {
    let word = |at: usize| Some(u32::from_le_bytes(map.get(at..at + 4)?.try_into().ok()?));
    let expected = [
        (0, 0x2053_4444),
        (12, 64),
        (16, 128),
        (84, 0),
        (88, 32),
        (92, 0x00FF_0000),
        (96, 0x0000_FF00),
        (100, 0x0000_00FF),
    ];
    if map.len() < MAP || expected.iter().any(|&(at, value)| word(at) != Some(value)) {
        return None;
    }
    let color = |row: usize| {
        let at = HEADER + row * ROW + NOON_COLUMN * 4;
        [2, 1, 0].map(|channel| f32::from(map[at + channel]) / 255. * MAP_SCALE)
    };
    Some([color(HORIZON_DARK_ROW), color(HORIZON_LIGHT_ROW)])
}

/// The value of a track at noon: straight between two keys, and the nearest
/// key outside of them. A key without a time ends the track.
fn noon(
    bytes: &[u8],
    prefix: &str,
    names: [&str; 3],
    defaults: [Option<f32>; 3],
) -> Option<[f32; 3]> {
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
    let after = keys.iter().position(|&(time, _)| time >= NOON);
    match after {
        None => keys.last().map(|&(_, key)| key),
        Some(0) => Some(keys[0].1),
        Some(index) => {
            let [(from, a), (to, b)] = [keys[index - 1], keys[index]];
            let part = (NOON - from) / (to - from);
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
mod tests {
    use super::*;
    use crate::clouds::state_files;

    fn light(start: u32) -> Vec<u8> {
        // The second key is later in the day, and words follow its time.
        format!(
            "[FogDistance1]\nstart = 90\nend = 900\ncurve=1\ntimeOfDay = 16 color\n\
             [FogDistance2]\nstart = {start}\nend = 500 ; far\ncurve = .5\ntimeOfDay = 8\n\
             [FogDistance4]\nstart = 7\nend = 8\ncurve = 9\ntimeOfDay = 12\n"
        )
        .into_bytes()
    }

    fn sky(level: u32) -> Vec<u8> {
        ["Dark", "Light"]
            .iter()
            .zip([level, level + 51])
            .map(|(side, red)| {
                format!(
                    "[Horizon{side}1]\nred={red}\ngreen=0\nblue=255\ntimeOfDay=10\n\
                     [Horizon{side}2]\nred={red}\ngreen=102\nblue=255\ntimeOfDay=14\n"
                )
            })
            .collect::<String>()
            .into_bytes()
    }

    fn close(haze: Haze, distances: [f32; 3], horizon: [[f32; 3]; 2]) {
        let found = haze.distances.iter().chain(haze.horizon.iter().flatten());
        let wanted = distances.iter().chain(horizon.iter().flatten());
        for (a, b) in found.zip(wanted) {
            assert!((a - b).abs() < 1e-5, "{haze:?}");
        }
    }

    #[test]
    fn a_shared_sky_is_read_between_its_keys_and_blended_by_the_clouds() {
        let files = state_files(0, "");
        let states = read(
            &files,
            |_| None,
            |name| match name {
                "Sky_ClearLight" => Some(light(30)),
                "Sky_ClearSky" => Some(sky(0)),
                "Sky_PartlyCloudyLight" => Some(light(70)),
                "Sky_PartlyCloudySky" => Some(sky(102)),
                _ => None,
            },
        );
        let clear = haze(&states, 0., 0., 0.).expect("clear");
        close(clear, [60., 700., 0.75], [[0., 0.2, 1.], [0.2, 0.2, 1.]]);
        let half = haze(&states, 0.5, 0., 0.7).expect("half");
        close(half, [70., 700., 0.75], [[0.2, 0.2, 1.], [0.4, 0.2, 1.]]);
        assert_eq!(half.falling, 0.7);
        // A light fog looks like the next state, whatever the clouds do.
        let foggy = haze(&states, 0.5, 1. / 3., 0.).expect("fog");
        close(foggy, [80., 700., 0.75], [[0.4, 0.2, 1.], [0.6, 0.2, 1.]]);
        // A state without files leaves the haze unknown and says why.
        assert_eq!(haze(&states, 1.5, 0., 0.), None);
        assert_eq!(haze(&states, 0., 1., 0.), None);
        assert_eq!(states[2], Err("Sky_OvercastSky is missing".into()));
    }

    #[test]
    fn numbers_that_make_no_fog_leave_the_haze_unknown() {
        let files = state_files(0, "");
        let one = |light: &str, sky: Vec<u8>| {
            let light = format!("[FogDistance1]\n{light}\ntimeOfDay = 12\n").into_bytes();
            let [clear, ..] = read(
                &files,
                |_| None,
                |name| match name {
                    "Sky_ClearLight" => Some(light.clone()),
                    "Sky_ClearSky" => Some(sky.clone()),
                    _ => None,
                },
            );
            clear.map(|_| ())
        };
        assert_eq!(one("start = 0\nend = 9\ncurve = 1", sky(0)), Ok(()));
        for (light, numbers) in [
            ("start = 0\nend = 9\ncurve = 0", "[0.0, 9.0, 0.0]"),
            ("start = -1\nend = 9\ncurve = 1", "[-1.0, 9.0, 1.0]"),
            ("start = 9\nend = 9\ncurve = 1", "[9.0, 9.0, 1.0]"),
        ] {
            let error = format!("Sky_ClearLight has an unusable FogDistance {numbers}");
            assert_eq!(one(light, sky(0)), Err(error));
        }
        assert_eq!(
            one("start = 0\nend = 9\ncurve = 1", sky(9000)),
            Err("Sky_ClearSky has an unusable HorizonDark".into())
        );
    }

    #[test]
    fn a_world_with_a_map_takes_its_colors_from_the_picture() {
        let mut map = vec![0; MAP];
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
        for (row, color) in [(19, [255, 0, 51]), (23, [0, 102, 0])] {
            let at = 128 + row * 512 + 240;
            map[at..at + 3].copy_from_slice(&color);
        }
        let files = state_files(0, "");
        let with = |map: Vec<u8>| {
            read(
                &files,
                move |name| (name == "WorldEnvt_Clear").then(|| map.clone()),
                |name| (name == "WorldEnvtIni_Clear").then(|| light(30)),
            )
        };
        let states = with(map.clone());
        close(
            haze(&states, 0., 0., 0.).expect("clear"),
            [60., 700., 0.75],
            [[0., 0.6, 0.], [0.3, 0., 1.5]],
        );
        map.truncate(MAP - 1);
        assert_eq!(
            with(map)[0],
            Err("WorldEnvt_Clear is not an environment map".into())
        );
    }
}
