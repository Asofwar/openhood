use std::{path::Path, str::FromStr};

use anyhow::{ensure, Context, Result};

/// Computes the lot-local sun direction at 12:00 with no seasonal time offsets.
pub(in crate::lot_data) fn clear_noon(root: &Path, heading: f32) -> Result<[f32; 3]> {
    read_noon_direction(root, heading, SunDirection::Surface)
}

fn read_noon_direction(root: &Path, heading: f32, direction: SunDirection) -> Result<[f32; 3]> {
    let path = root.join("GameData/Shared/NonPackaged/Ini/SkyCommon.ini");
    let source =
        std::fs::read_to_string(&path).with_context(|| format!("read {}", path.display()))?;
    clear_noon_direction(&source, heading, direction)
        .with_context(|| format!("parse {}", path.display()))
}

/// Reads the clear-noon fog track and direction-independent horizon color.
///
/// Returns the configured distance start, end and curve, followed by normalized RGB.
pub(in crate::lot_data) fn clear_noon_fog(root: &Path) -> Result<([f32; 3], [f32; 3])> {
    let ini = root.join("GameData/Shared/NonPackaged/Ini");
    let read = |name| {
        let path = ini.join(name);
        std::fs::read_to_string(&path).with_context(|| format!("read {}", path.display()))
    };
    let fog = noon_fog_values(&read("Sky_ClearLight.ini")?).context("parse Sky_ClearLight.ini")?;
    let horizon = noon_horizon(&read("Sky_ClearSky.ini")?).context("parse Sky_ClearSky.ini")?;
    Ok((fog, horizon))
}

pub(in crate::lot_data) struct ClearNoonSky {
    /// Normalized RGB in horizon dark, horizon light, sky dark, sky light order.
    pub colors: [[f32; 3]; 4],
    pub toward_sun: [f32; 3],
    pub bloom_weight: Result<Option<f32>>,
}

/// Reads the color gradient, lot-local sun vector and bloom weight.
/// Call after checking the active world for embedded INI overrides.
pub(in crate::lot_data) fn clear_noon_sky(root: &Path, heading: f32) -> Result<ClearNoonSky> {
    let path = root.join("GameData/Shared/NonPackaged/Ini/Sky_ClearSky.ini");
    let source =
        std::fs::read_to_string(&path).with_context(|| format!("read {}", path.display()))?;
    let read_sky = || -> Result<ClearNoonSky> {
        Ok(ClearNoonSky {
            colors: noon_sky(&source)?,
            toward_sun: read_noon_direction(root, heading, SunDirection::Sky)?,
            bloom_weight: noon_bloom_weight(&source),
        })
    };
    read_sky().with_context(|| format!("load clear-noon sky from {}", path.display()))
}

/// Reads the normalized RGB water color from the installed clear-noon sea track.
pub(in crate::lot_data) fn clear_noon_water_color(root: &Path) -> Result<[f32; 3]> {
    let path = root.join("GameData/Shared/NonPackaged/Ini/Sky_ClearSea.ini");
    let source =
        std::fs::read_to_string(&path).with_context(|| format!("read {}", path.display()))?;
    noon_water_color(&source).with_context(|| format!("parse {}", path.display()))
}

/// Per-channel gamma before applying any world or numbered profile.
pub(in crate::lot_data) const DEFAULT_GAMMA: [f32; 3] = [0.4; 3];

/// Returns the per-channel gamma exponent for the default lighting profile.
/// Call after checking the active world for embedded INI overrides.
pub(in crate::lot_data) fn clear_noon_gamma(root: &Path) -> Result<Option<[f32; 3]>> {
    let ini = root.join("GameData/Shared/NonPackaged/Ini");
    Ok((!has_lighting_override(&ini)?).then_some(DEFAULT_GAMMA))
}

/// Reads normalized RGB in sky top, sky bottom order for the default lighting profile.
/// Call after checking the active world for embedded INI overrides.
pub(in crate::lot_data) fn clear_noon_probe_dome(root: &Path) -> Result<Option<[[f32; 3]; 2]>> {
    let ini = root.join("GameData/Shared/NonPackaged/Ini");
    if has_lighting_override(&ini)? {
        return Ok(None);
    }
    let path = ini.join("Sky_ClearLight.ini");
    let source =
        std::fs::read_to_string(&path).with_context(|| format!("read {}", path.display()))?;
    noon_probe_dome(&source)
        .map(Some)
        .with_context(|| format!("parse {}", path.display()))
}

/// Reads the normalized RGB of the noon directional light from `Sky_ClearLight.ini`.
/// The `SunMoonLight` track drives both sun and moon; values above 255 brighten the light.
pub(in crate::lot_data) fn clear_noon_sun_color(root: &Path) -> Result<[f32; 3]> {
    let path = root.join("GameData/Shared/NonPackaged/Ini/Sky_ClearLight.ini");
    let source =
        std::fs::read_to_string(&path).with_context(|| format!("read {}", path.display()))?;
    noon_sun_color(&source).with_context(|| format!("parse {}", path.display()))
}

fn noon_sun_color(source: &str) -> Result<[f32; 3]> {
    let color = noon_track::<u16>(source, "SunMoonLight", ["red", "green", "blue"], |_| true)?;
    Ok(color.map(|channel| f32::from(channel) / 255.))
}

fn has_lighting_override(ini: &Path) -> Result<bool> {
    let lighting = ini.join("LightingCommon.ini");
    lighting
        .try_exists()
        .with_context(|| format!("check {}", lighting.display()))
}

fn noon_probe_dome(source: &str) -> Result<[[f32; 3]; 2]> {
    let rgb = |prefix| {
        // Other hours can contain values above 255 in the stock tracks.
        let color = noon_track::<u16>(source, prefix, ["red", "green", "blue"], |_| true)?;
        ensure!(
            color.iter().all(|&channel| channel <= 255),
            "{prefix} is outside the supported noon RGB range"
        );
        Ok(color.map(|channel| f32::from(channel) / 255.))
    };
    Ok([rgb("AmbientSkyTop")?, rgb("AmbientSkyBottom")?])
}

pub(super) fn noon_water_color(source: &str) -> Result<[f32; 3]> {
    noon_rgb(source, "WaterColor")
}

/// The horizon away from the sun and towards it.
pub(super) fn noon_horizon_sides(source: &str) -> Result<[[f32; 3]; 2]> {
    Ok([
        noon_rgb(source, "HorizonDark")?,
        noon_rgb(source, "HorizonLight")?,
    ])
}

fn noon_sky(source: &str) -> Result<[[f32; 3]; 4]> {
    Ok([
        noon_rgb(source, "HorizonDark")?,
        noon_rgb(source, "HorizonLight")?,
        noon_rgb(source, "SkyDark")?,
        noon_rgb(source, "SkyLight")?,
    ])
}

fn noon_bloom_weight(source: &str) -> Result<Option<f32>> {
    let mut in_misc = false;
    let mut weight = None;
    for line in source.trim_start_matches('\u{feff}').lines() {
        let line = line.split_once("//").map_or(line, |(value, _)| value);
        let line = line
            .split_once([';', '#'])
            .map_or(line, |(value, _)| value)
            .trim();
        if let Some(section) = line
            .strip_prefix('[')
            .and_then(|line| line.strip_suffix(']'))
        {
            in_misc = section.trim().eq_ignore_ascii_case("MiscParams");
            continue;
        }
        let Some((_, value)) = line
            .split_once('=')
            .filter(|(key, _)| in_misc && key.trim().eq_ignore_ascii_case("DaytimeBloom"))
        else {
            continue;
        };
        ensure!(weight.is_none(), "duplicate DaytimeBloom");
        let value = value
            .trim()
            .parse::<f32>()
            .context("invalid DaytimeBloom")?;
        ensure!(value.is_finite(), "invalid DaytimeBloom");
        // The weather loader cancels the INI reader's 1/255 scale.
        // At noon the sun-height factor reaches the authored maximum.
        weight = Some(value.clamp(0., 1.));
    }
    Ok(weight)
}

fn noon_rgb(source: &str, prefix: &str) -> Result<[f32; 3]> {
    let color = noon_track::<u8>(source, prefix, ["red", "green", "blue"], |_| true)?;
    Ok(color.map(|byte| f32::from(byte) / 255.))
}

fn noon_fog_values(source: &str) -> Result<[f32; 3]> {
    noon_track::<f32>(source, "FogDistance", ["start", "end", "curve"], |values| {
        let [start, end, curve] = values;
        values.iter().all(|value| value.is_finite()) && start >= 0. && end > start && curve > 0.
    })
}

fn noon_horizon(source: &str) -> Result<[f32; 3]> {
    let channels = ["red", "green", "blue"];
    let light = noon_track::<u8>(source, "HorizonLight", channels, |_| true)?;
    let dark = noon_track::<u8>(source, "HorizonDark", channels, |_| true)?;
    ensure!(
        light == dark,
        "noon horizon colors depend on the light direction"
    );
    Ok(light.map(|byte| f32::from(byte) / 255.))
}

fn noon_track<T: Copy + FromStr + PartialEq>(
    source: &str,
    prefix: &str,
    keys: [&str; 3],
    valid: impl Fn([T; 3]) -> bool,
) -> Result<[T; 3]> {
    const NOON: f64 = 12.;

    let mut lines = source
        .trim_start_matches('\u{feff}')
        .lines()
        .map(|line| line.split_once("//").map_or(line, |(value, _)| value))
        .map(|line| {
            line.split_once([';', '#'])
                .map_or(line, |(value, _)| value)
                .trim()
        })
        .peekable();
    let names = ["timeOfDay", keys[0], keys[1], keys[2]];
    let mut track = Vec::new();
    while let Some(line) = lines.next() {
        let Some(section) = line
            .strip_prefix('[')
            .and_then(|line| line.strip_suffix(']'))
        else {
            continue;
        };
        let section = section.trim();
        if !section
            .get(..prefix.len())
            .is_some_and(|name| name.eq_ignore_ascii_case(prefix))
            || !section.get(prefix.len()..).is_some_and(|suffix| {
                !suffix.is_empty() && suffix.bytes().all(|byte| byte.is_ascii_digit())
            })
        {
            continue;
        }

        let mut fields = [None; 4];
        while let Some(line) = lines.next_if(|line| !line.starts_with('[')) {
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            if let Some(index) = names
                .iter()
                .position(|name| key.trim().eq_ignore_ascii_case(name))
            {
                ensure!(fields[index].is_none(), "duplicate {key} in [{section}]");
                fields[index] = Some(value.trim());
            }
        }
        let field = |index: usize| {
            fields[index].with_context(|| format!("missing {} in [{section}]", names[index]))
        };
        let time = field(0)?
            .parse::<f64>()
            .with_context(|| format!("invalid timeOfDay in [{section}]"))?;
        ensure!(
            (0. ..=24.).contains(&time),
            "invalid timeOfDay in [{section}]"
        );
        let component = |index: usize| {
            field(index)?
                .parse::<T>()
                .ok()
                .with_context(|| format!("invalid {} in [{section}]", names[index]))
        };
        let values = [component(1)?, component(2)?, component(3)?];
        ensure!(valid(values), "invalid track values in [{section}]");
        track.push((time, values));
    }

    track.sort_unstable_by(|(first, _), (second, _)| first.total_cmp(second));
    ensure!(
        track.windows(2).all(|pair| pair[0].0 != pair[1].0),
        "duplicate timeOfDay in {prefix}"
    );
    let index = track.partition_point(|(time, _)| *time < NOON);
    let &(time, after) = track
        .get(index)
        .with_context(|| format!("{prefix} does not cover noon"))?;
    if time == NOON {
        return Ok(after);
    }
    ensure!(index > 0, "{prefix} does not cover noon");
    ensure!(
        track[index - 1].1 == after,
        "{prefix} values change across noon"
    );
    Ok(after)
}

enum SunDirection {
    Surface,
    Sky,
}

fn clear_noon_direction(source: &str, heading: f32, direction: SunDirection) -> Result<[f32; 3]> {
    const NOON: f64 = 12.0;
    ensure!(heading.is_finite(), "invalid lot heading");

    let mut settings = [
        ("SunDegreeOffset", None),
        ("SunDegreeMovementStep", None),
        ("HorizonLightSkewFactor", None),
        ("HorizonLightMinimum", None),
        ("SunriseTime", None),
        ("SunsetTime", None),
    ];
    let mut sky_section = false;
    for line in source.trim_start_matches('\u{feff}').lines() {
        let line = line.split_once("//").map_or(line, |(value, _)| value);
        let line = line
            .split_once([';', '#'])
            .map_or(line, |(value, _)| value)
            .trim();
        if line.is_empty() {
            continue;
        }
        if let Some(section) = line
            .strip_prefix('[')
            .and_then(|line| line.strip_suffix(']'))
        {
            sky_section = section.trim().eq_ignore_ascii_case("MiscSkyParams");
            continue;
        }
        if !sky_section {
            continue;
        }
        let (key, value) = line
            .split_once('=')
            .context("invalid setting in [MiscSkyParams]")?;
        if let Some((name, slot)) = settings
            .iter_mut()
            .find(|(name, _)| key.trim().eq_ignore_ascii_case(name))
        {
            ensure!(slot.is_none(), "duplicate {name}");
            let value: f64 = value
                .trim()
                .parse()
                .with_context(|| format!("invalid {name}"))?;
            ensure!(value.is_finite(), "invalid {name}");
            *slot = Some(value);
        }
    }

    let [offset, step, skew, minimum, sunrise, sunset] =
        settings.map(|(name, slot)| slot.with_context(|| format!("missing {name}")));
    let (offset, step, skew, minimum) = (offset?, step?, skew?, minimum?);
    let (sunrise, sunset) = (sunrise?, sunset?);
    ensure!((-90.0..=90.0).contains(&offset), "invalid SunDegreeOffset");
    ensure!(step > 0.0 && step <= 360.0, "invalid SunDegreeMovementStep");
    ensure!(skew >= 0.0, "invalid HorizonLightSkewFactor");
    ensure!(minimum >= 0.0, "invalid HorizonLightMinimum");
    ensure!(
        (0.0..NOON).contains(&sunrise) && sunset > NOON && sunset <= 24.0,
        "12:00 is outside the supported daylight interval"
    );

    let orbit = 180.0 * (NOON - sunrise) / (sunset - sunrise);
    let steps = orbit / step;
    // Support positions on the authored angular grid while the native interpolation is unresolved.
    ensure!(
        (steps - steps.round()).abs() <= 1e-6,
        "12:00 does not match a configured sun movement step"
    );
    let (orbit_sin, orbit_cos) = orbit.to_radians().sin_cos();
    let (offset_sin, offset_cos) = offset.to_radians().sin_cos();
    let world_x = orbit_cos * offset_cos;
    let orbit_y = orbit_sin * offset_cos;
    let world_y = match direction {
        SunDirection::Surface => (orbit_y * skew).max(minimum),
        SunDirection::Sky => orbit_y,
    };
    let world_z = offset_sin;
    let length = world_x.hypot(world_y).hypot(world_z);
    ensure!(length > 1e-12, "invalid noon light direction");

    let (heading_sin, heading_cos) = f64::from(heading).sin_cos();
    Ok([
        ((heading_cos * world_x - heading_sin * world_z) / length) as f32,
        (world_y / length) as f32,
        ((heading_sin * world_x + heading_cos * world_z) / length) as f32,
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_daytime_bloom_in_target_alpha_units() -> Result<()> {
        let source =
            "\u{feff}[Other]\nDaytimeBloom=0.4\n[miscparams] ; noon\nDaytimeBloom = 0.2 // sky";
        assert_eq!(noon_bloom_weight(source)?, Some(0.2));
        assert_eq!(noon_bloom_weight(&source.replace("0.2", "2"))?, Some(1.0));
        assert_eq!(noon_bloom_weight("[Other]\nDaytimeBloom=0.4")?, None);
        assert!(noon_bloom_weight(&source.replace("0.2", "NaN")).is_err());
        Ok(())
    }

    #[test]
    fn reads_constant_probe_dome_colors_at_noon() -> Result<()> {
        let source = "[AmbientSkyTop1]\ntimeOfDay = 7\nred = 0\ngreen = 0\nblue = 300\n\
                      [AmbientSkyTop2]\ntimeOfDay = 8\nred = 48\ngreen = 52\nblue = 60\n\
                      [AmbientSkyTop3]\ntimeOfDay = 16\nred = 48\ngreen = 52\nblue = 60\n\
                      [AmbientSkyBottom1]\ntimeOfDay = 12\nred = 10\ngreen = 20\nblue = 30";
        assert_eq!(
            noon_probe_dome(source)?,
            [[48., 52., 60.], [10., 20., 30.]].map(|color| color.map(|channel| channel / 255.))
        );
        assert!(noon_probe_dome(&source.replacen("blue = 60", "blue = 61", 1)).is_err());
        assert!(noon_probe_dome(&source.replace("blue = 30", "blue = 256")).is_err());
        Ok(())
    }

    #[test]
    fn reads_the_noon_sun_color_including_overbright_channels() -> Result<()> {
        let source = "[SunMoonLight5]\nred = 255\ngreen = 255\nblue = 180\ntimeOfDay = 7\n\
                      [SunMoonLight6]\nred = 300\ngreen = 255\nblue = 51\n\
                      ;;red = 1\ntimeOfDay = 12\n\
                      [SunMoonLight7]\nred = 255\ngreen = 245\nblue = 235\ntimeOfDay = 17";
        assert_eq!(noon_sun_color(source)?, [300. / 255., 1., 0.2]);
        assert!(noon_sun_color(&source.replace("timeOfDay = 12", "timeOfDay = 13")).is_err());
        Ok(())
    }

    #[test]
    fn reads_and_normalizes_a_constant_noon_water_color() -> Result<()> {
        let source = "[WaterColor2]\nred = 12\ngreen = 34\nblue = 142\ntimeOfDay = 7.5\n\
                      [WaterColor4]\nred = 12\ngreen = 34\nblue = 142\ntimeOfDay = 15";
        assert_eq!(
            noon_water_color(source)?,
            [12u8, 34, 142].map(|channel| f32::from(channel) / 255.)
        );
        assert!(noon_water_color(&source.replacen("blue = 142", "blue = 141", 1)).is_err());
        Ok(())
    }

    #[test]
    fn reads_four_directional_noon_sky_colors_in_order() -> Result<()> {
        let mut source = String::new();
        for (prefix, time, red) in [
            ("SkyDark1", 9, 73),
            ("SkyDark2", 16, 73),
            ("SkyLight1", 12, 213),
            ("HorizonDark1", 12, 30),
            ("HorizonLight1", 12, 146),
        ] {
            source.push_str(&format!(
                "[{prefix}]\ntimeOfDay = {time}\nred = {red}\ngreen = 12\nblue = 255\n"
            ));
        }
        assert_eq!(
            noon_sky(&source)?,
            [30., 146., 73., 213.].map(|red| [red / 255., 12. / 255., 1.])
        );
        assert!(noon_sky(&source.replacen("red = 73", "red = 74", 1)).is_err());
        assert!(noon_sky(&source.replace("red = 213", "red = 256")).is_err());
        Ok(())
    }

    const FOG: &str = "\u{feff}
[FogDistance6] ; before noon
start = 14
end = 880
curve = 0.5
timeOfDay = 9.5
[Extra]
timeOfDay = invalid
[FogDistance6] // repeated ordinal, later time
Start = 14
end = 880
curve = 0.5
TIMEOFDAY = 13
    ";

    const HORIZON: &str = "
[HorizonDark1]
timeOfDay = 12
red = 45
green = 67
blue = 89
[HorizonLight1]
timeOfDay = 14
red = 45
green = 67
blue = 89
[HorizonLight2]
timeOfDay = 11
red = 45
green = 67
blue = 89
    ";

    #[test]
    fn reads_matching_noon_brackets_and_normalizes_the_horizon_bytes() -> Result<()> {
        assert_eq!(noon_fog_values(FOG)?, [14., 880., 0.5]);
        assert_eq!(
            noon_horizon(HORIZON)?,
            [45u8, 67, 89].map(|byte| f32::from(byte) / 255.)
        );
        let exact = FOG
            .replace("TIMEOFDAY = 13", "TIMEOFDAY = 12")
            .replace("start = 14", "start = 21");
        assert_eq!(noon_fog_values(&exact)?, [14., 880., 0.5]);
        Ok(())
    }

    #[test]
    fn rejects_ambiguous_noon_tracks_and_invalid_components() {
        let changing = FOG.replace("Start = 14", "Start = 16");
        let duplicate = FOG.replace("TIMEOFDAY = 13", "TIMEOFDAY = 9.5");
        let invalid = FOG.replace("curve = 0.5", "curve = NaN");
        let no_bracket = FOG.replace("TIMEOFDAY = 13", "TIMEOFDAY = 11");
        for source in [changing, duplicate, invalid, no_bracket] {
            assert!(noon_fog_values(&source).is_err());
        }
        let directional = HORIZON.replacen("green = 67", "green = 66", 1);
        assert!(noon_horizon(&directional).is_err());
        assert!(noon_horizon(&HORIZON.replace("green = 67", "green = 256")).is_err());
    }

    const SKY: &str = "\u{feff}; synthetic sky settings
[Other]
SunriseTime = 15
[MiscSkyParams] ; directional settings
SunDegreeOffset = 30
SunDegreeMovementStep = 30 // degrees
HorizonLightSkewFactor = 0.5
HorizonLightMinimum = 0.2
SunriseTime = 5
SunsetTime = 19
[Bloom]
SunsetTime = 14
";

    #[test]
    fn rotates_noon_light_into_lot_space() {
        let heading = std::f32::consts::FRAC_PI_2;
        let light = clear_noon_direction(SKY, heading, SunDirection::Surface).unwrap();
        let expected = [-0.755_928_93, 0.654_653_67, 0.0];
        for (actual, expected) in light.into_iter().zip(expected) {
            assert!((actual - expected).abs() < 1e-6, "{light:?}");
        }
    }

    #[test]
    fn sky_sun_direction_uses_the_unadjusted_orbit() -> Result<()> {
        let heading = std::f32::consts::FRAC_PI_2;
        let sky = clear_noon_direction(SKY, heading, SunDirection::Sky)?;
        let surface = clear_noon_direction(SKY, heading, SunDirection::Surface)?;
        let expected = [-0.5, 3.0_f32.sqrt() / 2., 0.];
        assert!((sky[1] - surface[1]).abs() > 0.2);
        for (actual, expected) in sky.into_iter().zip(expected) {
            assert!((actual - expected).abs() < 1e-6, "{sky:?}");
        }
        Ok(())
    }

    #[test]
    fn clamps_the_light_above_the_configured_horizon() {
        let sky = SKY.replace("HorizonLightMinimum = 0.2", "HorizonLightMinimum = 0.75");
        let light = clear_noon_direction(&sky, 0.0, SunDirection::Surface).unwrap();
        let expected = [0.0, 0.832_050_3, 0.554_700_2];
        for (actual, expected) in light.into_iter().zip(expected) {
            assert!((actual - expected).abs() < 1e-6, "{light:?}");
        }
    }

    #[test]
    fn rejects_invalid_or_unsupported_sky_settings() {
        for (sky, expected) in [
            (SKY.replace("SunriseTime = 5", ""), "missing SunriseTime"),
            (
                SKY.replace("SunriseTime = 5", "SunriseTime = 5\nSunriseTime = 6"),
                "duplicate SunriseTime",
            ),
            (
                SKY.replace("SunriseTime = 5", "SunriseTime = noon"),
                "invalid SunriseTime",
            ),
            (
                SKY.replace("SunriseTime = 5", "SunriseTime = NaN"),
                "invalid SunriseTime",
            ),
            (
                SKY.replace("SunriseTime = 5", "SunriseTime = 13"),
                "daylight interval",
            ),
            (
                SKY.replace("SunDegreeMovementStep = 30", "SunDegreeMovementStep = 40"),
                "movement step",
            ),
        ] {
            let error = clear_noon_direction(&sky, 0.0, SunDirection::Surface).unwrap_err();
            assert!(error.to_string().contains(expected), "{error:#}");
        }
        assert!(clear_noon_direction(SKY, f32::NAN, SunDirection::Surface).is_err());
    }
}
