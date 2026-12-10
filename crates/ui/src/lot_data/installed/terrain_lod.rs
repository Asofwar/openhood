use std::{env, fs, path::PathBuf};

const CHUNK_METRES: f32 = 256.0;
const NEAR_RADIUS_METRES: f32 = 181.119_34;
const MAX_NEAR_EYE_HEIGHT: f32 = 600.0;
const MAX_CHUNKS: usize = 4;
/// The low-detail mode bakes each 256 m chunk into a 512 texel color texture.
const BAKED_TEXEL_METRES: f32 = CHUNK_METRES / 512.0;

/// The three Draw Distance settings stored in an installed game profile.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::lot_data) enum DrawDistance {
    Low,
    Medium,
    High,
}

/// Installed rendering options used by the lot viewer.
#[derive(Clone, Copy, Default)]
pub(in crate::lot_data) struct TerrainLod {
    advanced_rendering_off: bool,
    boost: bool,
    high_lighting_quality: Option<bool>,
    bloom_enabled: bool,
    draw_distance: Option<DrawDistance>,
}

impl TerrainLod {
    pub(in crate::lot_data) fn from_user_dir() -> Self {
        let Some(root) = env::var_os("OPENHOOD_USER_DIR")
            .filter(|path| !path.is_empty())
            .map(PathBuf::from)
        else {
            return Self::default();
        };
        let options = fs::read_to_string(root.join("Options.ini")).unwrap_or_default();
        let device_config = fs::read_to_string(root.join("DeviceConfig.log")).unwrap_or_default();
        Self::from_settings(&options, &device_config)
    }

    fn from_settings(options: &str, device_config: &str) -> Self {
        let mut settings = Self::default();
        let defaults = device_config
            .trim_start_matches('\u{feff}')
            .lines()
            .map(str::trim)
            .skip_while(|line| !line.eq_ignore_ascii_case("=== Default Options ==="))
            .skip(1)
            .take_while(|line| !line.starts_with("==="));
        for line in defaults {
            if let Some((key, value)) = line.split_once(char::is_whitespace) {
                settings.set_option(key, value);
            }
        }

        let mut in_options = true;
        for line in options
            .trim_start_matches('\u{feff}')
            .lines()
            .map(str::trim)
        {
            if let Some(section) = line
                .strip_prefix('[')
                .and_then(|line| line.strip_suffix(']'))
            {
                in_options = section.trim().eq_ignore_ascii_case("options");
            } else if in_options {
                if let Some((key, value)) = line.split_once('=') {
                    settings.set_option(key.trim(), value);
                }
            }
        }
        settings
    }

    fn set_option(&mut self, key: &str, value: &str) {
        let value = value.split([';', '#']).next().unwrap_or_default().trim();
        if key.eq_ignore_ascii_case("AdvancedRendering") {
            match value {
                "0" => self.advanced_rendering_off = true,
                "1" => self.advanced_rendering_off = false,
                _ => {}
            }
        } else if key.eq_ignore_ascii_case("TerrainQuality") {
            match value {
                "1" => self.boost = false,
                "2" | "3" => self.boost = true,
                _ => {}
            }
        } else if key.eq_ignore_ascii_case("LightingQuality") {
            match value {
                "1" | "2" => self.high_lighting_quality = Some(false),
                "3" => self.high_lighting_quality = Some(true),
                _ => {}
            }
        } else if key.eq_ignore_ascii_case("VisualEffects") {
            match value {
                "1" => self.bloom_enabled = false,
                "2" | "3" => self.bloom_enabled = true,
                _ => {}
            }
        } else if key.eq_ignore_ascii_case("DrawDistance") {
            self.draw_distance = Some(match value {
                "1" => DrawDistance::Low,
                "2" => DrawDistance::Medium,
                "3" => DrawDistance::High,
                _ => return,
            });
        }
    }

    /// Returns the saved Draw Distance or the valid device default, when available.
    pub(in crate::lot_data) fn draw_distance(self) -> Option<DrawDistance> {
        self.draw_distance
    }

    /// Returns the native shadow-map side length for the installed lighting quality.
    pub(in crate::lot_data) fn shadow_map_resolution(self) -> u32 {
        if self.high_lighting_quality == Some(false) {
            1024
        } else {
            2048
        }
    }

    /// Returns the requested Bloom resolution when the profile enables post-processing.
    /// The device defaults already incorporate the card and GPU memory rating.
    pub(in crate::lot_data) fn bloom_high_resolution(self) -> Option<bool> {
        (self.bloom_enabled && !self.advanced_rendering_off)
            .then_some(self.high_lighting_quality == Some(true))
    }

    /// Disabling Advanced Rendering forces the installed minimum shader tier.
    pub(in crate::lot_data) fn force_minspec_shaders(self) -> bool {
        self.advanced_rendering_off
    }

    /// Returns the world size of a nearby color texel, or zero for the full-detail layers.
    pub(in crate::lot_data) fn near_baked_texel_metres(self) -> f32 {
        if self.advanced_rendering_off {
            BAKED_TEXEL_METRES
        } else {
            0.0
        }
    }

    /// Returns a bit for each source chunk that requests the native close material.
    pub(in crate::lot_data) fn near_chunks(
        self,
        anchor: [f32; 2],
        eye_y: f32,
        origins: &[[u32; 2]],
    ) -> u8 {
        if !eye_y.is_finite()
            || eye_y > MAX_NEAR_EYE_HEIGHT
            || !anchor.into_iter().all(f32::is_finite)
        {
            return 0;
        }
        let [x, z] = anchor.map(snap);
        // Disabled Advanced Rendering selects the low-detail mode, which ignores the boost.
        let boost = self.boost && !self.advanced_rendering_off;
        let radius = if boost { 3.0 } else { 1.0 } * NEAR_RADIUS_METRES;
        let mut near = 0;
        for (ordinal, &[origin_x, origin_z]) in origins.iter().take(MAX_CHUNKS).enumerate() {
            let distance = (x - origin_x as f32).abs().max((z - origin_z as f32).abs());
            if distance < radius {
                near |= 1 << ordinal;
            }
        }
        near
    }
}

fn snap(metres: f32) -> f32 {
    // The native grid rounds half-chunk offsets toward positive infinity.
    // Compute in f64 so a nearby f32 position does not round to the tie before floor.
    let side = f64::from(CHUNK_METRES);
    ((f64::from(metres) / side + 0.5).floor() * side) as f32
}

#[cfg(test)]
mod tests {
    use super::*;

    const ORIGINS: [[u32; 2]; 4] = [[1024, 768], [1024, 1024], [1536, 1536], [1792, 1792]];

    #[test]
    fn selects_native_ranges_for_the_three_terrain_qualities() {
        for (quality, expected) in [(1, 0b0010), (2, 0b0111), (3, 0b0111)] {
            let lod = TerrainLod::from_settings(&format!("TerrainQuality={quality}"), "");
            assert_eq!(lod.near_chunks([1024.0, 1024.0], 50.0, &ORIGINS), expected);
            assert_eq!(lod.near_baked_texel_metres(), 0.0);
        }
    }

    #[test]
    fn disabled_advanced_rendering_keeps_baked_near_chunks_without_boost() {
        for quality in 1..=3 {
            let lod = TerrainLod::from_settings(
                &format!("AdvancedRendering=0\nTerrainQuality={quality}"),
                "",
            );
            assert_eq!(lod.near_chunks([1024.0, 1024.0], 50.0, &ORIGINS), 0b0010);
            assert_eq!(lod.near_baked_texel_metres(), 0.5);
        }
    }

    #[test]
    fn checks_height_and_caps_the_mask_in_source_order() {
        let lod = TerrainLod::default();
        assert_eq!(lod.near_chunks([1024.0; 2], 600.0, &ORIGINS), 0b0010);
        assert_eq!(lod.near_chunks([1024.0; 2], 600.01, &ORIGINS), 0);
        assert_eq!(lod.near_chunks([1024.0; 2], f32::NAN, &ORIGINS), 0);
        assert_eq!(lod.near_chunks([f32::INFINITY, 0.0], 50.0, &ORIGINS), 0);
        assert_eq!(lod.near_chunks([1024.0; 2], 50.0, &[[1024; 2]; 12]), 0b1111);
        let inside = NEAR_RADIUS_METRES.floor() as u32;
        assert_eq!(
            lod.near_chunks([0.0; 2], 50.0, &[[inside; 2], [inside + 1; 2]]),
            1
        );
    }

    #[test]
    fn rounds_both_positive_and_negative_half_chunks_toward_positive_infinity() {
        assert_eq!(snap(128.0_f32.next_down()), 0.0);
        assert_eq!(snap(128.0), 256.0);
        assert_eq!(snap((-128.0_f32).next_down()), -256.0);
        assert_eq!(snap(-128.0), 0.0);
        assert_eq!(snap(-384.0), -256.0);
    }

    #[test]
    fn reads_lighting_quality_with_native_shadow_map_fallback() {
        let device = "=== Options ===\nLightingQuality 3\n\
                      === Default Options ===\nLightingQuality 2\n\
                      === Other ===\nLightingQuality 3";
        for (options, expected) in [
            ("", 1024),
            ("LightingQuality=1", 1024),
            ("[OPTIONS]\nlightingquality = 3 ; saved", 2048),
            (
                "[Options]\nLightingQuality=invalid\n[Other]\nLightingQuality=3",
                1024,
            ),
        ] {
            let settings = TerrainLod::from_settings(options, device);
            assert_eq!(settings.shadow_map_resolution(), expected);
        }
        assert_eq!(TerrainLod::default().shadow_map_resolution(), 2048);
    }

    #[test]
    fn resolves_bloom_from_visual_effects_and_lighting_quality() {
        let device = "=== Default Options ===\nVisualEffects 3\nLightingQuality 2";
        for (options, expected) in [
            ("", Some(false)),
            (
                "\u{feff}[OPTIONS]\nvisualeffects = 2\nLightingQuality = 3 ; saved",
                Some(true),
            ),
            (
                "VisualEffects=3\nLightingQuality=3\nLightingQuality=4",
                Some(true),
            ),
            (
                "VisualEffects=invalid\nLightingQuality=invalid",
                Some(false),
            ),
            ("VisualEffects=1\nLightingQuality=3", None),
            ("AdvancedRendering=0", None),
        ] {
            assert_eq!(
                TerrainLod::from_settings(options, device).bloom_high_resolution(),
                expected,
            );
        }
        assert_eq!(TerrainLod::default().bloom_high_resolution(), None);
        assert_eq!(
            TerrainLod::from_settings("VisualEffects=3", "").bloom_high_resolution(),
            Some(false),
        );
    }

    #[test]
    fn reads_draw_distance_from_saved_options_and_device_defaults() {
        let device = "\u{feff}=== Options ===\nDrawDistance 1\n\
                      === DEFAULT OPTIONS ===\nDRAWdistance 2\n\
                      === Other ===\nDrawDistance 3";
        for (options, expected) in [
            ("", DrawDistance::Medium),
            (
                "\u{feff}[OPTIONS]\nDrawDistance=1\nDRAWdistance = 3 ; saved",
                DrawDistance::High,
            ),
            ("drawdistance=1 # saved\nDrawDistance=4", DrawDistance::Low),
            (
                "[Options]\nDrawDistance=invalid\n[Other]\nDrawDistance=3",
                DrawDistance::Medium,
            ),
        ] {
            assert_eq!(
                TerrainLod::from_settings(options, device).draw_distance(),
                Some(expected)
            );
        }
        assert_eq!(TerrainLod::default().draw_distance(), None);
        assert_eq!(
            TerrainLod::from_settings("DrawDistance=0", "").draw_distance(),
            None
        );
    }

    #[test]
    fn reads_options_over_device_defaults_per_key() {
        let device = "=== Options ===\nTerrainQuality 1\nAdvancedRendering 1\n\
                      === Default Options ===\nTerrainQuality 3\nAdvancedRendering 0\n\
                      === Other ===\nTerrainQuality 1\nAdvancedRendering 1\n";
        let defaults = TerrainLod::from_settings("", device);
        assert!(defaults.force_minspec_shaders());
        assert!(defaults.boost);
        assert_eq!(defaults.near_chunks([1024.0; 2], 50.0, &ORIGINS), 0b0010);
        assert_eq!(defaults.near_baked_texel_metres(), 0.5);

        let options = "\u{feff}[OPTIONS]\nadvancedrendering=0\nAdvancedRendering = 1 ; saved\n\
                       TerrainQuality=invalid\n[other]\nTerrainQuality=1";
        let overridden = TerrainLod::from_settings(options, device);
        assert!(!overridden.force_minspec_shaders());
        assert!(overridden.boost);

        let fallback = TerrainLod::from_settings("", "=== Options ===\nAdvancedRendering 0");
        assert!(!fallback.force_minspec_shaders());
        assert!(!fallback.boost);

        let forced = TerrainLod::from_settings(
            "[options]\nAdvancedRendering = 0",
            "=== Default Options ===\nAdvancedRendering 1",
        );
        assert!(forced.force_minspec_shaders());
    }
}
