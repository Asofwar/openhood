//! Hides trees, buildings and stairs close to the camera, as the original does.

use std::{io::ErrorKind, path::Path, time::Duration};

use anyhow::{Context, Result};
use glam::Vec3;
use oh_formats::{
    rcol::modl::{CameraFade, FadeRange},
    speedtree::{closeness, PlantType},
};
use oh_render::preview::SOLID;

/// Opacity below this counts as hidden.
const HIDDEN: f32 = 0.005;
/// A tree on its way to this opacity or below lets clicks through.
pub(super) const UNCLICKABLE: f32 = 0.3;

/// The `[TreeFading]` and `[ObjectFading]` settings of `CameraFade.ini`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::lot_data) struct TreeFading {
    /// Cushion in tree widths and opacity per metre beyond it.
    large: [f32; 2],
    small: [f32; 2],
    /// A tree below this opacity goes on to disappear.
    threshold: f32,
    /// Seconds between opaque and transparent.
    time: f32,
    /// Where each category starts to lose detail, where it is a flat picture,
    /// where that starts to fade and where it is gone.
    ranges: [[f32; 4]; 4],
    /// Metres from a model where it starts to fade and where it is gone.
    objects: [f32; 2],
    rabbit_holes: [f32; 2],
}

impl Default for TreeFading {
    /// The values the original uses without the file.
    fn default() -> Self {
        Self {
            large: [0.35, 0.1],
            small: [0.35, 0.1],
            threshold: 0.8,
            time: 0.75,
            ranges: detail_ranges(None),
            objects: [0.5, 0.],
            rabbit_holes: [2., 0.],
        }
    }
}

/// How opaque a tree is now and whether the next frame changes that.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Step {
    pub opacity: f32,
    pub moving: bool,
    /// A tree that is about to disappear lets clicks through at once.
    pub clickable: bool,
}

/// The distances of `GraphicsRules.sgr` for large and small trees, shrubs and
/// ground cover, by the `TreeQuality` option. Without the option the high quality
/// applies. The low one never shows a plant in full detail and none far away.
fn detail_ranges(quality: Option<u8>) -> [[f32; 4]; 4] {
    let detail = match quality {
        Some(1) => {
            return [
                [-100., 80., 200., 220.],
                [-100., 60., 120., 132.],
                [-100., 60., 60., 66.],
                [-100., 30., 60., 66.],
            ]
        }
        Some(2) => [[30., 200.], [30., 175.], [30., 150.], [15., 45.]],
        Some(4) => [[30., 400.], [30., 350.], [30., 300.], [15., 80.]],
        _ => [[30., 300.], [30., 250.], [30., 200.], [15., 60.]],
    };
    detail.map(|[near, picture]| [near, picture, 3000., 3300.])
}

impl TreeFading {
    pub(in crate::lot_data) fn read(root: &Path) -> Result<Self> {
        let path = root.join("GameData/Shared/NonPackaged/Ini/CameraFade.ini");
        match std::fs::read(&path) {
            Ok(bytes) => Ok(Self::parse(&String::from_utf8_lossy(&bytes))),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(Self::default()),
            Err(error) => Err(error).with_context(|| format!("read {}", path.display())),
        }
    }

    pub(in crate::lot_data) fn with_quality(self, tree_quality: Option<u8>) -> Self {
        Self {
            ranges: detail_ranges(tree_quality),
            ..self
        }
    }

    /// A missing or unreadable setting keeps its default.
    fn parse(source: &str) -> Self {
        let mut result = Self::default();
        let mut section = String::new();
        for line in source.trim_start_matches('\u{feff}').lines() {
            let line = line.split_once(';').map_or(line, |(value, _)| value).trim();
            if let Some(name) = line.strip_prefix('[') {
                section = name.trim_end_matches(']').trim().to_ascii_lowercase();
                continue;
            }
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            let Some(value) = value.trim().parse().ok().filter(|v: &f32| v.is_finite()) else {
                continue;
            };
            let positive = value > 0.;
            match (section.as_str(), key.trim().to_ascii_lowercase().as_str()) {
                ("objectfading", "defaultobjectfadestart") => result.objects[0] = value,
                ("objectfading", "defaultobjectfadefinish") => result.objects[1] = value,
                ("objectfading", "defaultrabbitholefadestart") => result.rabbit_holes[0] = value,
                ("objectfading", "defaultrabbitholefadefinish") => result.rabbit_holes[1] = value,
                ("treefading", "largetreefadedistance") => result.large[0] = value,
                ("treefading", "largetreefaderate") => result.large[1] = value,
                ("treefading", "smalltreefadedistance") => result.small[0] = value,
                ("treefading", "smalltreefaderate") => result.small[1] = value,
                ("treefading", "treefadeoutthreshold") if positive => {
                    result.threshold = value.max(0.001)
                }
                ("treefading", "treefadeouttime") if positive => result.time = value.max(0.001),
                _ => {}
            }
        }
        result
    }

    /// Shows only the flat pictures, as if every plant were far away.
    #[cfg(test)]
    pub(in crate::lot_data) fn pictures_only(self) -> Self {
        Self {
            ranges: [[-1., -0.5, 3000., 3300.]; 4],
            ..self
        }
    }

    fn range(&self, plant: PlantType) -> [f32; 4] {
        self.ranges[match plant {
            PlantType::Large => 0,
            PlantType::Small => 1,
            PlantType::Shrub => 2,
            PlantType::Cover => 3,
        }]
    }

    /// How close a plant is: 1 for all details, 0 for the flat picture alone.
    pub(super) fn closeness(&self, plant: PlantType, distance: f32) -> f32 {
        let [near, picture, ..] = self.range(plant);
        closeness(distance, near, picture)
    }

    /// Opacity of a plant far away, 0 where it is no longer drawn. The original
    /// leaves out a whole group of plants, as far beyond the end as the group
    /// reaches. Here every plant counts alone, so the rim of a group goes sooner.
    pub(super) fn far_away(&self, plant: PlantType, distance: f32) -> f32 {
        let [.., start, end] = self.range(plant);
        closeness(distance, start, end)
    }

    /// Opacity by position alone for a tree of the given width along the world X
    /// axis. Height does not count. Shrubs, ground cover and trees so far away
    /// that they are flat pictures do not fade.
    pub(super) fn by_distance(
        &self,
        plant: PlantType,
        eye: Vec3,
        position: Vec3,
        width: impl FnOnce() -> f32,
    ) -> Option<f32> {
        let [cushion, rate] = match plant {
            PlantType::Large => self.large,
            PlantType::Small => self.small,
            PlantType::Shrub | PlantType::Cover => return None,
        };
        let [_, picture, ..] = self.range(plant);
        if eye.distance(position) >= picture {
            return None;
        }
        let distance = eye.with_y(0.).distance(position.with_y(0.));
        Some(((distance - width() * cushion) * rate).clamp(0., 1.))
    }

    /// Opacity of a model for an eye in the space of that model. The distance to
    /// a box is the longest of its three parts along the axes. A model without a
    /// range is taken for a piece of stairs, which fades over one metre.
    pub(super) fn by_boxes(&self, fade: &CameraFade, eye: Vec3) -> f32 {
        let [start, finish] = match fade.range {
            FadeRange::From(start) => [start, 0.],
            FadeRange::RabbitHole => self.rabbit_holes,
            FadeRange::Object => self.objects,
            FadeRange::Unset => [1., 0.],
        };
        let distance = |&[low, high]: &[[f32; 3]; 2]| {
            (Vec3::from(low) - eye)
                .max(eye - Vec3::from(high))
                .max_element()
        };
        if start <= finish || distance(&fade.bounds) >= start {
            return 1.;
        }
        let nearest = fade.boxes.iter().map(distance).fold(f32::MAX, f32::min);
        ((nearest - finish) / (start - finish)).clamp(0., 1.)
    }

    /// Moves the drawn opacity towards the one for the current distance.
    pub(super) fn step(&self, opacity: f32, by_distance: f32, elapsed: Duration) -> Step {
        let target = if by_distance >= SOLID {
            1.
        } else if by_distance < self.threshold {
            0.
        } else {
            by_distance
        };
        let opacity = opacity.min(by_distance);
        let change = elapsed.as_secs_f32() / self.time;
        let arrives = by_distance < HIDDEN || (target - opacity).abs() <= change.max(1. - SOLID);
        Step {
            opacity: if arrives {
                target
            } else {
                opacity + change.copysign(target - opacity)
            },
            moving: !arrives,
            clickable: target > UNCLICKABLE,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const INSTALLED: TreeFading = TreeFading {
        large: [0.6, 0.1],
        small: [0.5, 0.1],
        threshold: 0.8,
        time: 0.5,
        ranges: [
            [30., 300., 3000., 3300.],
            [30., 250., 3000., 3300.],
            [30., 200., 3000., 3300.],
            [15., 60., 3000., 3300.],
        ],
        objects: [12., 6.],
        rabbit_holes: [3., 0.],
    };

    #[test]
    fn a_picture_takes_the_opacity_of_its_view_in_one_step() {
        for by_distance in [0., 0.5, 0.9, 1.] {
            let step = INSTALLED.step(1., by_distance, Duration::MAX);
            let target = if by_distance < INSTALLED.threshold {
                0.
            } else {
                by_distance
            };
            assert_eq!((step.opacity, step.moving), (target, false));
        }
    }

    #[test]
    fn reads_each_setting_in_its_section_and_ignores_comments() {
        let source = "[ObjectFading]\nLargeTreeFadeRate=9\nDefaultObjectFadeStart = 12\n\
            DefaultObjectFadeFinish=6\nDefaultRabbitHoleFadeStart = 3.0\n\
            DefaultRabbitHoleFadeFinish = 0.0\n[TreeFading]\nDefaultObjectFadeStart=1\n; SmallTreeFadeRate=8\n\
            LargeTreeFadeDistance = .6 ; note\r\nsmalltreefadedistance=0.5\n\
            TreeFadeOutTime=0.5\nTreeFadeOutThreshold=-1\nLargeTreeFadeRate=x\n\
            [SimFading]\nTreeFadeOutTime=7\n";
        assert_eq!(TreeFading::parse(source), INSTALLED);
        assert_eq!(TreeFading::parse(""), TreeFading::default());
    }

    #[test]
    fn distance_is_horizontal_and_uses_the_width() {
        let at = |plant, eye| INSTALLED.by_distance(plant, eye, Vec3::ZERO, || 10.);
        // The large cushion is 6 m and the small one 5 m.
        assert_eq!(at(PlantType::Large, Vec3::new(0., 90., 6.)), Some(0.));
        assert_eq!(at(PlantType::Large, Vec3::new(11., 0., 0.)), Some(0.5));
        assert_eq!(at(PlantType::Small, Vec3::new(10., 0., 0.)), Some(0.5));
        assert_eq!(at(PlantType::Large, Vec3::new(0., 0., 16.)), Some(1.));
        assert_eq!(at(PlantType::Shrub, Vec3::ZERO), None);
        assert_eq!(at(PlantType::Cover, Vec3::ZERO), None);
    }

    #[test]
    fn a_model_fades_by_the_distance_to_its_nearest_box() {
        let mut fade = CameraFade {
            range: FadeRange::RabbitHole,
            bounds: [[-10., 0., -10.], [10., 8., 10.]],
            boxes: vec![
                [[-10., 0., -10.], [-6., 8., 10.]],
                [[6., 0., -10.], [10., 8., 10.]],
            ],
        };
        let at = |fade: &CameraFade, x, y, z| INSTALLED.by_boxes(fade, Vec3::new(x, y, z));
        assert_eq!(at(&fade, 13., 2., 0.), 1.);
        assert_eq!(at(&fade, 11.5, 2., 0.), 0.5);
        // The longest part counts, not the way across the corner.
        assert_eq!(at(&fade, 11.5, 9.5, 11.5), 0.5);
        assert_eq!(at(&fade, 8., 2., 0.), 0.);
        // A yard between two boxes.
        assert_eq!(at(&fade, 0., 2., 0.), 1.);
        assert_eq!(at(&fade, 4.5, 2., 0.), 0.5);
        fade.range = FadeRange::Object;
        assert_eq!(at(&fade, 22., 2., 0.), 1.);
        assert_eq!(at(&fade, 19., 2., 0.), 0.5);
        assert_eq!(at(&fade, 16., 2., 0.), 0.);
        fade.range = FadeRange::From(1.);
        assert_eq!(at(&fade, 10.5, 2., 0.), 0.5);
        fade.range = FadeRange::Unset;
        for (x, opacity) in [(11.5, 1.), (11., 1.), (10.5, 0.5), (10., 0.)] {
            assert_eq!(at(&fade, x, 2., 0.), opacity);
        }
        fade.range = FadeRange::From(0.);
        assert_eq!(at(&fade, 8., 2., 0.), 1.);
    }

    #[test]
    fn a_tree_that_is_a_flat_picture_does_not_fade_below_the_camera() {
        for (quality, large, small) in [
            (Some(1), 80., 60.),
            (Some(2), 200., 175.),
            (None, 300., 250.),
            (Some(4), 400., 350.),
        ] {
            let fading = INSTALLED.with_quality(quality);
            for (plant, picture) in [(PlantType::Large, large), (PlantType::Small, small)] {
                let above = |height| {
                    fading.by_distance(plant, Vec3::new(0., height, 0.), Vec3::ZERO, || 10.)
                };
                assert_eq!(above(picture - 1.), Some(0.));
                assert_eq!(above(picture), None);
            }
        }
    }

    #[test]
    fn every_category_loses_detail_over_its_own_distances() {
        let at =
            |quality, plant, distance| INSTALLED.with_quality(quality).closeness(plant, distance);
        assert_eq!(at(None, PlantType::Large, 30.), 1.);
        assert_eq!(at(None, PlantType::Shrub, 115.), 0.5);
        assert_eq!(at(None, PlantType::Cover, 60.), 0.);
        assert_eq!(at(Some(4), PlantType::Small, 350.), 0.);
        assert!(at(Some(4), PlantType::Small, 349.) > 0.);
        // The low quality never reaches the full detail.
        assert!(at(Some(1), PlantType::Large, 0.) < 0.5);
    }

    /// From the height of the town map only the low quality has no trees.
    #[test]
    fn only_the_low_quality_hides_plants_far_away() {
        let at =
            |quality, plant, distance| INSTALLED.with_quality(quality).far_away(plant, distance);
        assert_eq!(at(Some(1), PlantType::Large, 190.), 1.);
        assert_eq!(at(Some(1), PlantType::Large, 210.), 0.5);
        assert_eq!(at(Some(1), PlantType::Large, 230.), 0.);
        assert_eq!(at(Some(1), PlantType::Small, 132.), 0.);
        assert_eq!(at(Some(1), PlantType::Shrub, 66.), 0.);
        for quality in [Some(2), Some(3), Some(4), None] {
            assert_eq!(at(quality, PlantType::Large, 1000.), 1.);
            assert_eq!(at(quality, PlantType::Cover, 1000.), 1.);
        }
    }

    #[test]
    fn a_disappearing_tree_lets_clicks_through_at_once() {
        let step = |opacity, by_distance| INSTALLED.step(opacity, by_distance, Duration::ZERO);
        assert!(!step(1., 0.7).clickable);
        assert!(!step(1., 0.).clickable);
        assert!(step(1., 0.9).clickable);
        assert!(step(0., 1.).clickable);
    }

    #[test]
    fn a_tree_below_the_threshold_disappears_over_time() {
        let tick = Duration::from_millis(100);
        let first = INSTALLED.step(1., 0.7, tick);
        assert!((first.opacity - 0.5).abs() < 1e-6 && first.moving);
        let last = INSTALLED.step(0.15, 0.7, tick);
        assert_eq!((last.opacity, last.moving), (0., false));
    }

    #[test]
    fn a_tree_above_the_threshold_keeps_the_opacity_of_its_distance() {
        let step = INSTALLED.step(1., 0.9, Duration::ZERO);
        assert_eq!((step.opacity, step.moving), (0.9, false));
    }

    #[test]
    fn a_tree_inside_the_cushion_is_hidden_at_once() {
        assert_eq!(INSTALLED.step(1., 0., Duration::ZERO).opacity, 0.);
    }

    #[test]
    fn a_hidden_tree_returns_over_time_when_the_camera_leaves() {
        let back = INSTALLED.step(0., 1., Duration::from_millis(100));
        assert!((back.opacity - 0.2).abs() < 1e-6 && back.moving);
        let done = INSTALLED.step(0.9, 1., Duration::from_millis(100));
        assert_eq!((done.opacity, done.moving), (1., false));
    }

    #[test]
    #[ignore = "requires OPENHOOD_GAME_DIR pointing to a base-game installation"]
    fn installed_settings_differ_from_the_defaults() -> Result<()> {
        let root = std::env::var_os("OPENHOOD_GAME_DIR").context("missing OPENHOOD_GAME_DIR")?;
        assert_eq!(TreeFading::read(Path::new(&root))?, INSTALLED);
        Ok(())
    }
}
