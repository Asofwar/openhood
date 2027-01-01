use std::{fs, path::Path};

use anyhow::{ensure, Context, Result};

mod saved;
mod shadows;
pub use saved::{device_defaults, device_folder, saved_options};
pub use shadows::{active_lot_objects_high_lod, one_lot_camera_speed};

fn read_graphics_rules<T>(
    root: &Path,
    property: &str,
    parse: impl FnOnce(&str) -> Result<T>,
) -> Result<T> {
    let path = root.join("Game/Bin/GraphicsRules.sgr");
    let rules = fs::read_to_string(&path).with_context(|| format!("read {}", path.display()))?;
    parse(&rules).with_context(|| format!("read {property} in {}", path.display()))
}

fn rule_lines(rules: &str) -> impl Iterator<Item = &str> {
    rules.trim_start_matches('\u{feff}').lines().map(|line| {
        let line = line.split(['#', ';']).next().unwrap_or_default();
        line.split("//").next().unwrap_or_default().trim()
    })
}

/// The horizontal field of view of the installed world camera, in radians.
pub const WORLD_FOV: f32 = std::f32::consts::FRAC_PI_4;

/// The three Draw Distance settings stored in an installed game profile.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DrawDistance {
    Low,
    Medium,
    High,
}

impl DrawDistance {
    /// A valid user selection overrides the device's default.
    pub fn from_settings(options: &str, device_config: &str) -> Option<Self> {
        graphics_options(options, device_config)
            .filter_map(|(key, value)| Self::from_option(key, value))
            .last()
    }

    /// Reads a single entry from the installed graphics options.
    pub fn from_option(key: &str, value: &str) -> Option<Self> {
        if !key.eq_ignore_ascii_case("DrawDistance") {
            return None;
        }
        match value {
            "1" => Some(Self::Low),
            "2" => Some(Self::Medium),
            "3" => Some(Self::High),
            _ => None,
        }
    }
}

/// Device defaults followed by the user's overrides, with comments removed.
pub fn graphics_options<'a>(
    options: &'a str,
    device_config: &'a str,
) -> impl Iterator<Item = (&'a str, &'a str)> {
    let defaults = device_config
        .trim_start_matches('\u{feff}')
        .lines()
        .map(str::trim)
        .skip_while(|line| !line.eq_ignore_ascii_case("=== Default Options ==="))
        .skip(1)
        .take_while(|line| !line.starts_with("==="))
        .filter_map(|line| line.split_once(char::is_whitespace));
    let mut in_options = true;
    let overrides = options
        .trim_start_matches('\u{feff}')
        .lines()
        .map(str::trim)
        .filter_map(move |line| {
            if let Some(section) = line
                .strip_prefix('[')
                .and_then(|line| line.strip_suffix(']'))
            {
                in_options = section.trim().eq_ignore_ascii_case("options");
                return None;
            }
            if in_options {
                line.split_once('=')
            } else {
                None
            }
        });
    defaults.chain(overrides).map(|(key, value)| {
        (
            key.trim(),
            value.split([';', '#']).next().unwrap_or_default().trim(),
        )
    })
}

/// Clip planes and optional fog settings from the selected graphics rule.
#[derive(Clone, Copy, Debug)]
pub struct InstalledCameraProfile {
    distances: [f32; 4],
    exponent: f32,
    zoom_close: f32,
    zoom_distant: f32,
    map: Option<[f32; 2]>,
    fog: Option<CameraFogProfile>,
}

#[derive(Clone, Copy, Debug)]
struct CameraFogProfile {
    distances: [f32; 4],
    curves: [f32; 2],
}

impl InstalledCameraProfile {
    /// Reads the selected Draw Distance rule from the game installation.
    pub fn load(root: &Path, quality: DrawDistance) -> Result<Self> {
        read_graphics_rules(root, "DrawDistance", |rules| Self::parse(rules, quality))
    }

    /// Returns the ordinary view's near and far planes for a camera-to-focus distance.
    pub fn clipping_planes(self, focus_distance: f32) -> [f32; 2] {
        let weight = self.zoom_weight(focus_distance);
        let [near_close, near_distant, far_close, far_distant] = self.distances;
        [
            interpolate(near_close, near_distant, weight),
            interpolate(far_close, far_distant, weight),
        ]
    }

    /// Returns the fixed near and far distances authored for map mode.
    pub fn map_clipping_planes(self) -> Option<[f32; 2]> {
        self.map
    }

    /// The auxiliary map-tag camera uses the distant pair of ordinary
    /// clip distances independently of the active camera's zoom or mode.
    pub fn distant_clipping_planes(self) -> [f32; 2] {
        [self.distances[1], self.distances[3]]
    }

    /// Returns the start, end and curve of the authored fog at this camera zoom.
    pub fn fog_parameters(self, authored: [f32; 3], focus_distance: f32) -> Option<[f32; 3]> {
        let fog = self.fog?;
        if !authored.into_iter().all(f32::is_finite) {
            return None;
        }
        let [start_close, start_distant, end_close, end_distant] = fog.distances;
        let [curve_close, curve_distant] = fog.curves;
        let [authored_start, authored_end, authored_curve] = authored;
        let weight = self.zoom_weight(focus_distance);
        let start = interpolate(authored_start.min(start_close), start_distant, weight);
        let end = interpolate(authored_end.min(end_close), end_distant, weight);
        let curve = interpolate(authored_curve.max(curve_close), curve_distant, weight);
        let parameters = [start, end, curve];
        (parameters.into_iter().all(f32::is_finite) && start >= 0.0 && start < end && curve > 0.0)
            .then_some(parameters)
    }

    fn zoom_weight(self, focus_distance: f32) -> f32 {
        let zoom = focus_distance.max(self.zoom_close) - self.zoom_close;
        (zoom / (self.zoom_distant - self.zoom_close))
            .clamp(0.0, 1.0)
            .powf(self.exponent)
    }

    /// Selects the clip and fog properties for one Draw Distance setting.
    pub fn parse(rules: &str, quality: DrawDistance) -> Result<Self> {
        let quality = match quality {
            DrawDistance::Low => "$Low",
            DrawDistance::Medium => "$Medium",
            DrawDistance::High => "$High",
        };
        let mut option = rule_lines(rules)
            .skip_while(|line| !line.split_whitespace().eq(["option", "DrawDistance"]));
        option.next().context("missing DrawDistance option")?;
        let mut in_setting = false;
        let mut found_setting = false;
        let mut ended = false;
        let mut properties = [None; 7];
        let mut duplicate_fog_property = false;
        let mut duplicate_map_property = false;
        for line in option {
            if line == "end" {
                ended = true;
                break;
            }
            let Some((directive, arguments)) = line.split_once(char::is_whitespace) else {
                continue;
            };
            let arguments = arguments.trim_start();
            if directive == "setting" {
                in_setting = arguments == quality;
                if in_setting {
                    ensure!(!found_setting, "duplicate DrawDistance setting {quality}");
                    found_setting = true;
                }
            } else if in_setting && directive == "prop" {
                let Some(("$ConfigGroup", rest)) = arguments.split_once(char::is_whitespace) else {
                    continue;
                };
                let Some((name, value)) = rest.trim_start().split_once(char::is_whitespace) else {
                    continue;
                };
                let index = match name {
                    "ClipPlaneDistances" => 0,
                    "ClipPlaneExponent" => 1,
                    "ClipPlaneZoomClose" => 2,
                    "ClipPlaneZoomDistant" => 3,
                    "FogDistances" => 4,
                    "FogCurveModifier" => 5,
                    "ClipPlaneMapViewDistances" => 6,
                    _ => continue,
                };
                if properties[index].replace(value.trim()).is_some() {
                    ensure!(index >= 4, "duplicate {name} in {quality}");
                    if index == 6 {
                        duplicate_map_property = true;
                    } else {
                        duplicate_fog_property = true;
                    }
                }
            }
        }
        ensure!(
            ended && found_setting,
            "missing complete DrawDistance setting {quality}"
        );
        let [Some(distances), Some(exponent), Some(zoom_close), Some(zoom_distant), fog_distances, fog_curves, map_distances] =
            properties
        else {
            anyhow::bail!("missing clip-plane properties in DrawDistance setting {quality}");
        };
        let distances = numbers(distances).context("read ClipPlaneDistances")?;
        ensure!(
            distances[0] > 0.0
                && distances[1] > 0.0
                && distances[0] < distances[2]
                && distances[1] < distances[3],
            "invalid ClipPlaneDistances"
        );
        let exponent = number(unquote(exponent)?)?;
        ensure!(exponent > 0.0, "invalid ClipPlaneExponent");
        let zoom_close = number(unquote(zoom_close)?)?;
        let zoom_distant = number(unquote(zoom_distant)?)?;
        ensure!(
            zoom_close >= 0.0 && zoom_close < zoom_distant,
            "invalid ClipPlaneZoomClose/ClipPlaneZoomDistant interval"
        );
        let fog = (!duplicate_fog_property)
            .then(|| CameraFogProfile::parse(fog_distances?, fog_curves?).ok())
            .flatten();
        let map = map_distances
            .filter(|_| !duplicate_map_property)
            .and_then(|values| numbers::<2>(values).ok())
            .filter(|&[near, far]| near > 0. && near < far);
        Ok(Self {
            distances,
            exponent,
            zoom_close,
            zoom_distant,
            map,
            fog,
        })
    }
}

impl CameraFogProfile {
    fn parse(distances: &str, curves: &str) -> Result<Self> {
        let distances: [f32; 4] = numbers(distances)?;
        let curves: [f32; 2] = numbers(curves)?;
        let [start_close, start_distant, end_close, end_distant] = distances;
        ensure!(
            start_close >= 0.0
                && start_distant >= 0.0
                && start_close < end_close
                && start_distant < end_distant
                && curves.into_iter().all(|curve| curve > 0.0),
            "invalid fog profile"
        );
        Ok(Self { distances, curves })
    }
}

fn interpolate(close: f32, distant: f32, weight: f32) -> f32 {
    close + (distant - close) * weight
}

fn numbers<const N: usize>(values: &str) -> Result<[f32; N]> {
    let mut values = unquote(values)?.split(',');
    let mut numbers = [0.0; N];
    for value in &mut numbers {
        *value = number(values.next().context("too few values")?)?;
    }
    ensure!(values.next().is_none(), "too many values");
    Ok(numbers)
}

fn unquote(value: &str) -> Result<&str> {
    match value.strip_prefix('"') {
        Some(inner) => inner
            .strip_suffix('"')
            .context("unterminated clip-plane value"),
        None => Ok(value),
    }
}

fn number(value: &str) -> Result<f32> {
    let number: f32 = value
        .trim()
        .parse()
        .with_context(|| format!("invalid clip-plane number {value:?}"))?;
    ensure!(number.is_finite(), "nonfinite clip-plane number {value:?}");
    Ok(number)
}

#[cfg(test)]
mod tests {
    use super::*;

    const RULES: &str = r#"
option AnotherOption
    setting $Low
        prop $ConfigGroup ClipPlaneExponent "10"
end
option   DrawDistance # ordinary clip planes
    setting $Low
        prop $ConfigGroup ClipPlaneDistances "0.25, 0.5, 150, 500"
        prop $ConfigGroup ClipPlaneExponent "2"
        prop $ConfigGroup ClipPlaneZoomClose 12
        prop $ConfigGroup ClipPlaneZoomDistant "32" ; end of line
        prop $ConfigGroup ClipPlaneMapViewDistances "NaN"
        prop $ConfigGroup FogDistances "0, 10, 200, 3000"
        prop $ConfigGroup FogCurveModifier "9, 3"
    setting $Medium
        prop $ConfigGroup ClipPlaneDistances "0.5, 1, 250, 500" // common range
        prop $ConfigGroup ClipPlaneExponent "2.5"
        prop $ConfigGroup ClipPlaneZoomClose "20"
        prop $ConfigGroup ClipPlaneZoomDistant "40"
    setting $High
        prop $ConfigGroup ClipPlaneDistances "1, 2, 600, 600"
        prop $ConfigGroup ClipPlaneExponent "1"
        prop $ConfigGroup ClipPlaneZoomClose "30"
        prop $ConfigGroup ClipPlaneZoomDistant "90"
        prop $ConfigGroup FogDistances "10000, 10, 100000, 3000"
        prop $ConfigGroup FogCurveModifier "1, 3"
end
"#;

    #[test]
    fn map_planes_are_independent_of_ordinary_zoom_and_fog() -> Result<()> {
        for (input, expected) in [
            ("4, 750", Some([4., 750.])),
            ("NaN", None),
            ("0, 750", None),
            ("40, 4", None),
            ("4, 750, 900", None),
        ] {
            let rules = RULES.replace("NaN", input);
            let profile = InstalledCameraProfile::parse(&rules, DrawDistance::Low)?;
            assert_eq!(profile.map_clipping_planes(), expected);
            assert_eq!(profile.distant_clipping_planes(), [0.5, 500.]);
            assert_eq!(profile.clipping_planes(12.0), [0.25, 150.0]);
            assert!(profile.fog.is_some());
        }
        Ok(())
    }

    #[test]
    fn user_draw_distance_overrides_the_default_only_for_valid_values() {
        let device = "=== Default Options ===\nDrawDistance 2\n=== Other ===\nDrawDistance 1";
        assert_eq!(
            DrawDistance::from_settings("drawdistance=0", device),
            Some(DrawDistance::Medium)
        );
        let options = "[Options]\n DrawDistance = 3 ; high\n[Other]\nDrawDistance = 1";
        assert_eq!(
            DrawDistance::from_settings(options, device),
            Some(DrawDistance::High)
        );
        assert_eq!(DrawDistance::from_settings("", ""), None);
    }

    #[test]
    fn reads_only_the_selected_draw_distance_setting() -> Result<()> {
        for (quality, distances, exponent, zoom) in [
            (DrawDistance::Low, [0.25, 0.5, 150., 500.], 2., [12., 32.]),
            (DrawDistance::Medium, [0.5, 1., 250., 500.], 2.5, [20., 40.]),
            (DrawDistance::High, [1., 2., 600., 600.], 1., [30., 90.]),
        ] {
            let profile = InstalledCameraProfile::parse(RULES, quality)?;
            assert_eq!(profile.distances, distances);
            assert_eq!(profile.exponent, exponent);
            assert_eq!([profile.zoom_close, profile.zoom_distant], zoom);
        }
        Ok(())
    }

    #[test]
    fn rejects_incomplete_or_invalid_selected_camera_values() -> Result<()> {
        let invalid = RULES.replace("0.5, 1, 250, 500", "0.5, 1, NaN, 500");
        assert!(InstalledCameraProfile::parse(&invalid, DrawDistance::Medium).is_err());
        InstalledCameraProfile::parse(&invalid, DrawDistance::Low)?;
        for rules in [
            RULES.replace("0.5, 1, 250, 500", "0.5, 1, 250"),
            RULES.replace("0.5, 1, 250, 500", "0.5, 1, 250, 500, 600"),
            RULES.replace("0.5, 1, 250, 500", "0, 1, 250, 500"),
            RULES.replace("0.5, 1, 250, 500", "0.5, 1, 0.25, 500"),
            RULES.replace("0.5, 1, 250, 500", "0.5, 1, 250, 1"),
            RULES.replace("ClipPlaneExponent \"2.5\"", "ClipPlaneExponent \"0\""),
            RULES.replace("ClipPlaneZoomDistant \"40\"", "ClipPlaneZoomDistant \"20\""),
            RULES.replace("ClipPlaneZoomDistant \"40\"", "Unknown \"40\""),
        ] {
            assert!(InstalledCameraProfile::parse(&rules, DrawDistance::Medium).is_err());
        }
        Ok(())
    }

    #[test]
    fn interpolates_both_planes_independently_with_the_native_exponent() -> Result<()> {
        let profile = InstalledCameraProfile::parse(RULES, DrawDistance::Low)?;
        assert_eq!(profile.clipping_planes(0.0), [0.25, 150.0]);
        assert_eq!(profile.clipping_planes(12.0), [0.25, 150.0]);
        assert_eq!(profile.clipping_planes(22.0), [0.3125, 237.5]);
        assert_eq!(profile.clipping_planes(32.0), [0.5, 500.0]);
        assert_eq!(profile.clipping_planes(300.0), [0.5, 500.0]);
        Ok(())
    }

    #[test]
    fn fog_clamps_the_authored_close_settings_and_blends_to_the_distant_curve() -> Result<()> {
        let low = InstalledCameraProfile::parse(RULES, DrawDistance::Low)?;
        let authored = [8.0, 160.0, 10.0];
        assert_eq!(low.fog_parameters(authored, 12.0), Some([0.0, 160.0, 10.0]));
        assert_eq!(low.fog_parameters(authored, 22.0), Some([2.5, 870.0, 8.25]));
        assert_eq!(
            low.fog_parameters(authored, 32.0),
            Some([10.0, 3000.0, 3.0])
        );

        let high = InstalledCameraProfile::parse(RULES, DrawDistance::High)?;
        let authored = [100.0, 500.0, 0.5];
        assert_eq!(
            high.fog_parameters(authored, 30.0),
            Some([100.0, 500.0, 1.0])
        );
        assert_eq!(
            high.fog_parameters(authored, 60.0),
            Some([55.0, 1750.0, 2.0])
        );
        assert!(high.fog_parameters([f32::NAN, 500.0, 1.0], 30.0).is_none());
        Ok(())
    }

    #[test]
    fn missing_or_invalid_fog_preserves_clip_planes() -> Result<()> {
        let mid = InstalledCameraProfile::parse(RULES, DrawDistance::Medium)?;
        assert!(mid.fog_parameters([8.0, 160.0, 10.0], 20.0).is_none());
        for rules in [
            RULES.replace("0, 10, 200, 3000", "0, 10, 200"),
            RULES.replace("0, 10, 200, 3000", "0, NaN, 200, 3000"),
            RULES.replace("0, 10, 200, 3000", "0, 10, 200, 5"),
            RULES.replace("FogCurveModifier \"9, 3\"", "FogCurveModifier \"9, 0\""),
            RULES.replace(
                "FogCurveModifier \"9, 3\"",
                "FogCurveModifier \"9, 3\"\nprop $ConfigGroup FogCurveModifier \"9, 3\"",
            ),
        ] {
            let profile = InstalledCameraProfile::parse(&rules, DrawDistance::Low)?;
            assert_eq!(profile.clipping_planes(22.0), [0.3125, 237.5]);
            assert!(profile.fog_parameters([8.0, 160.0, 10.0], 22.0).is_none());
        }
        Ok(())
    }
}
