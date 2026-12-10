use std::{fs, path::Path};

use anyhow::{ensure, Context, Result};

use super::terrain_lod::DrawDistance;

/// The ordinary camera's clip-plane and optional fog settings from the installation.
#[derive(Clone, Copy, Debug)]
pub(in crate::lot_data) struct InstalledCameraProfile {
    pub(in crate::lot_data) distances: [f32; 4],
    pub(in crate::lot_data) exponent: f32,
    pub(in crate::lot_data) zoom_close: f32,
    pub(in crate::lot_data) zoom_distant: f32,
    pub(in crate::lot_data) fog: Option<CameraFogProfile>,
}

#[derive(Clone, Copy, Debug)]
pub(in crate::lot_data) struct CameraFogProfile {
    distances: [f32; 4],
    curves: [f32; 2],
}

impl InstalledCameraProfile {
    pub(in crate::lot_data) fn load(root: &Path, quality: DrawDistance) -> Result<Self> {
        let path = root.join("Game/Bin/GraphicsRules.sgr");
        let rules =
            fs::read_to_string(&path).with_context(|| format!("read {}", path.display()))?;
        Self::parse(&rules, quality)
            .with_context(|| format!("read DrawDistance in {}", path.display()))
    }

    /// Returns the ordinary view's near and far planes for a camera-to-focus distance.
    pub(in crate::lot_data) fn clipping_planes(self, focus_distance: f32) -> [f32; 2] {
        let weight = self.zoom_weight(focus_distance);
        let [near_close, near_distant, far_close, far_distant] = self.distances;
        [
            interpolate(near_close, near_distant, weight),
            interpolate(far_close, far_distant, weight),
        ]
    }

    /// Returns the start, end and curve of the authored fog at this camera zoom.
    pub(in crate::lot_data) fn fog_parameters(
        self,
        authored: [f32; 3],
        focus_distance: f32,
    ) -> Option<[f32; 3]> {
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

    fn parse(rules: &str, quality: DrawDistance) -> Result<Self> {
        let quality = match quality {
            DrawDistance::Low => "$Low",
            DrawDistance::Medium => "$Medium",
            DrawDistance::High => "$High",
        };
        let lines = rules.trim_start_matches('\u{feff}').lines().map(|line| {
            let line = line.split(['#', ';']).next().unwrap_or_default();
            line.split("//").next().unwrap_or_default().trim()
        });
        let mut option =
            lines.skip_while(|line| !line.split_whitespace().eq(["option", "DrawDistance"]));
        option.next().context("missing DrawDistance option")?;
        let mut in_setting = false;
        let mut found_setting = false;
        let mut ended = false;
        let mut properties = [None; 6];
        let mut duplicate_fog_property = false;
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
                    _ => continue,
                };
                if properties[index].replace(value.trim()).is_some() {
                    ensure!(index >= 4, "duplicate {name} in {quality}");
                    duplicate_fog_property = true;
                }
            }
        }
        ensure!(
            ended && found_setting,
            "missing complete DrawDistance setting {quality}"
        );
        let [Some(distances), Some(exponent), Some(zoom_close), Some(zoom_distant), fog_distances, fog_curves] =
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
        Ok(Self {
            distances,
            exponent,
            zoom_close,
            zoom_distant,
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
