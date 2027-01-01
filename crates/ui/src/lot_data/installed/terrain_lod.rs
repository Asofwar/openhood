use oh_assets::camera_profile::{device_defaults, graphics_options, saved_options, DrawDistance};

const CHUNK_METRES: f32 = 256.0;
const NEAR_RADIUS_METRES: f32 = 181.119_34;
const MAX_NEAR_EYE_HEIGHT: f32 = 600.0;
const MAX_CHUNKS: usize = 4;
/// The low-detail mode bakes each 256 m chunk into a 512 texel color texture.
const BAKED_TEXEL_METRES: f32 = CHUNK_METRES / 512.0;

/// Installed rendering options used by the lot viewer.
#[derive(Clone, Copy, Default)]
pub(in crate::lot_data) struct TerrainLod {
    advanced_rendering_off: bool,
    boost: bool,
    high_lighting_quality: Option<bool>,
    bloom_enabled: bool,
    draw_distance: Option<DrawDistance>,
    tree_quality: Option<u8>,
}

impl TerrainLod {
    /// Reads the options that this start of the game uses.
    pub(in crate::lot_data) fn installed() -> Self {
        Self::from_settings(&saved_options().unwrap_or_default(), &device_defaults())
    }

    fn from_settings(options: &str, device_config: &str) -> Self {
        let mut settings = Self::default();
        for (key, value) in graphics_options(options, device_config) {
            settings.set_option(key, value);
        }
        settings
    }

    fn set_option(&mut self, key: &str, value: &str) {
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
        } else if key.eq_ignore_ascii_case("TreeQuality") {
            if let Some(quality) = value
                .parse()
                .ok()
                .filter(|quality| (1..=4).contains(quality))
            {
                self.tree_quality = Some(quality);
            }
        } else if let Some(quality) = DrawDistance::from_option(key, value) {
            self.draw_distance = Some(quality);
        }
    }

    /// Returns the saved Draw Distance or the valid device default, when available.
    pub(in crate::lot_data) fn draw_distance(self) -> Option<DrawDistance> {
        self.draw_distance
    }

    /// Returns the saved tree quality from 1 to 4 or the valid device default.
    pub(in crate::lot_data) fn tree_quality(self) -> Option<u8> {
        self.tree_quality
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
        for (ordinal, origin) in origins.iter().take(MAX_CHUNKS).enumerate() {
            // The paint maps start at the corner, but LOD uses the chunk's center.
            let [cx, cz] = origin.map(|v| v as f32 + CHUNK_METRES * 0.5);
            let distance = (x - cx).abs().max((z - cz).abs());
            if distance < radius {
                near |= 1 << ordinal;
            }
        }
        near
    }

    /// The chunks that [`Self::near_chunks`] selects without the boost, nearest first.
    pub(in crate::lot_data) fn chunks_around(self, anchor: [f32; 2], eye_y: f32) -> Vec<[u32; 2]> {
        let corner = anchor.map(|side| snap(side) - CHUNK_METRES);
        let mut chunks: Vec<_> = [[0., 0.], [1., 0.], [0., 1.], [1., 1.]]
            .into_iter()
            .map(|[x, z]| [corner[0] + x * CHUNK_METRES, corner[1] + z * CHUNK_METRES])
            .filter(|chunk| chunk.iter().all(|&side| side >= 0.))
            .map(|chunk| chunk.map(|side| side as u32))
            .collect();
        chunks.retain(|&chunk| self.near_chunks(anchor, eye_y, &[chunk]) != 0);
        chunks.sort_by(|a, b| {
            let distance = |chunk: &[u32; 2]| {
                let [x, z] = [0, 1].map(|i| chunk[i] as f32 + CHUNK_METRES * 0.5 - anchor[i]);
                x.hypot(z)
            };
            distance(a).total_cmp(&distance(b))
        });
        chunks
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

    const ORIGINS: [[u32; 2]; 4] = [[1024, 768], [1024, 1024], [1280, 1280], [1536, 1536]];

    #[test]
    fn low_detail_selects_all_four_chunks_meeting_at_the_snapped_target() {
        let lod = TerrainLod::from_settings("AdvancedRendering=0\nTerrainQuality=1", "");
        let origins = [[768, 1536], [1024, 1536], [768, 1792], [1024, 1792]];
        // Looking at the lot entrance snaps to (1024, 1792). All four
        // centers are 128 m away on both axes, including the active lot.
        assert_eq!(lod.near_chunks([979., 1681.], 18., &origins), 0b1111);
        assert_eq!(lod.near_chunks([1152., 1681.], 18., &origins), 0b1010);
    }

    #[test]
    fn selects_native_ranges_for_the_three_terrain_qualities() {
        for (quality, expected) in [(1, 0b0011), (2, 0b0111), (3, 0b0111)] {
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
            assert_eq!(lod.near_chunks([1024.0, 1024.0], 50.0, &ORIGINS), 0b0011);
            assert_eq!(lod.near_baked_texel_metres(), 0.5);
        }
    }

    #[test]
    fn four_chunks_lie_around_the_target_of_a_low_camera() {
        let lod = TerrainLod::default();
        assert_eq!(
            lod.chunks_around([1000., 1100.], 50.),
            [[768, 1024], [1024, 1024], [768, 768], [1024, 768]]
        );
        // The world begins at zero.
        assert_eq!(lod.chunks_around([10., 10.], 50.), [[0, 0]]);
        assert!(lod.chunks_around([1000., 1100.], 601.).is_empty());
        assert!(lod.chunks_around([f32::NAN, 0.], 50.).is_empty());
    }

    #[test]
    fn checks_height_and_caps_the_mask_in_source_order() {
        let lod = TerrainLod::default();
        assert_eq!(lod.near_chunks([1024.0; 2], 600.0, &ORIGINS), 0b0011);
        assert_eq!(lod.near_chunks([1024.0; 2], 600.01, &ORIGINS), 0);
        assert_eq!(lod.near_chunks([1024.0; 2], f32::NAN, &ORIGINS), 0);
        assert_eq!(lod.near_chunks([f32::INFINITY, 0.0], 50.0, &ORIGINS), 0);
        assert_eq!(lod.near_chunks([1024.0; 2], 50.0, &[[1024; 2]; 12]), 0b1111);
        // Synthetic origins place the centers 181 and 182 m from the anchor.
        assert_eq!(lod.near_chunks([0.0; 2], 50.0, &[[53; 2], [54; 2]]), 1);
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
    fn reads_tree_quality_and_skips_invalid_values() {
        let device = "=== Default Options ===\nTreeQuality 2";
        for (options, expected) in [("", 2), ("TreeQuality=4", 4), ("treequality=5", 2)] {
            let settings = TerrainLod::from_settings(options, device);
            assert_eq!(settings.tree_quality(), Some(expected));
        }
        assert_eq!(TerrainLod::default().tree_quality(), None);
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

    const EXPECTED: &str = "OPENHOOD_TEST_LOT_OPTIONS";

    /// One start of the game. Does nothing in an ordinary run.
    #[test]
    fn a_start_reads_the_options_of_the_lot() {
        let Ok(expected) = std::env::var(EXPECTED) else {
            return;
        };
        let lod = TerrainLod::installed();
        let high = expected == "high";
        assert_eq!(lod.force_minspec_shaders(), !high);
        assert_eq!(lod.shadow_map_resolution(), if high { 2048 } else { 1024 });
        assert_eq!(lod.bloom_high_resolution(), high.then_some(true));
        let (distance, trees) = match high {
            true => (DrawDistance::High, 3),
            false => (DrawDistance::Low, 1),
        };
        assert_eq!(lod.draw_distance(), Some(distance));
        assert_eq!(lod.tree_quality(), Some(trees));
    }

    #[test]
    fn a_lot_uses_the_saved_options_before_the_profile_of_the_player() {
        use std::{env, fs, process::Command};

        let options = |quality: u8, advanced: u8| {
            format!(
                "[options]\nlightingquality = {quality}\nvisualeffects = {quality}\n\
                 treequality = {quality}\ndrawdistance = {quality}\n\
                 advancedrendering = {advanced}\n"
            )
        };
        let root = env::temp_dir().join(format!("oh-ui-lot-options-{}", std::process::id()));
        let [user, device] = ["user", "scratch/device"].map(|name| root.join(name));
        fs::create_dir_all(&user).unwrap();
        fs::create_dir_all(&device).unwrap();
        fs::write(user.join("Options.ini"), options(3, 1)).unwrap();
        let start = |expected: &str, user: &std::path::Path| {
            let run = Command::new(env::current_exe().unwrap())
                .args(["--exact", "--nocapture"])
                .arg(
                    "lot_data::installed::terrain_lod::tests::a_start_reads_the_options_of_the_lot",
                )
                .env(EXPECTED, expected)
                .env("OPENHOOD_USER_DIR", user)
                .env("OPENHOOD_BOOT_SCRATCH", root.join("scratch"))
                .output()
                .unwrap();
            let text = String::from_utf8_lossy(&run.stdout).into_owned();
            (run.status.success() && text.contains("1 passed"), text)
        };
        let untouched = start("high", &user);
        fs::write(device.join("Options.ini"), options(1, 0)).unwrap();
        let chosen = start("low", &user);
        let without_profile = start("low", std::path::Path::new(""));
        let profile = fs::read_to_string(user.join("Options.ini")).unwrap();
        fs::remove_dir_all(&root).unwrap();
        for (ok, text) in [untouched, chosen, without_profile] {
            assert!(ok, "{text}");
        }
        assert_eq!(profile, options(3, 1));
    }

    #[test]
    fn reads_options_over_device_defaults_per_key() {
        let device = "=== Options ===\nTerrainQuality 1\nAdvancedRendering 1\n\
                      === Default Options ===\nTerrainQuality 3\nAdvancedRendering 0\n\
                      === Other ===\nTerrainQuality 1\nAdvancedRendering 1\n";
        let defaults = TerrainLod::from_settings("", device);
        assert!(defaults.force_minspec_shaders());
        assert!(defaults.boost);
        assert_eq!(defaults.near_chunks([1024.0; 2], 50.0, &ORIGINS), 0b0011);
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
