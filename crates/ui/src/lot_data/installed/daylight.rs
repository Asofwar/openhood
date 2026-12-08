use std::path::Path;

use anyhow::{ensure, Context, Result};

/// Computes the lot-local sun direction at 12:00 with no seasonal time offsets.
pub(in crate::lot_data) fn clear_noon(root: &Path, heading: f32) -> Result<[f32; 3]> {
    let path = root.join("GameData/Shared/NonPackaged/Ini/SkyCommon.ini");
    let source =
        std::fs::read_to_string(&path).with_context(|| format!("read {}", path.display()))?;
    clear_noon_direction(&source, heading).with_context(|| format!("parse {}", path.display()))
}

fn clear_noon_direction(source: &str, heading: f32) -> Result<[f32; 3]> {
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
    let world_y = (orbit_sin * offset_cos * skew).max(minimum);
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
        let light = clear_noon_direction(SKY, std::f32::consts::FRAC_PI_2).unwrap();
        let expected = [-0.755_928_93, 0.654_653_67, 0.0];
        for (actual, expected) in light.into_iter().zip(expected) {
            assert!((actual - expected).abs() < 1e-6, "{light:?}");
        }
    }

    #[test]
    fn clamps_the_light_above_the_configured_horizon() {
        let sky = SKY.replace("HorizonLightMinimum = 0.2", "HorizonLightMinimum = 0.75");
        let light = clear_noon_direction(&sky, 0.0).unwrap();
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
            let error = clear_noon_direction(&sky, 0.0).unwrap_err();
            assert!(error.to_string().contains(expected), "{error:#}");
        }
        assert!(clear_noon_direction(SKY, f32::NAN).is_err());
    }
}
