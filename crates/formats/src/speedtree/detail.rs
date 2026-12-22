//! Which levels of detail a plant shows at a distance.

use super::recipe::{LeafFade, Recipe};

/// What a plant shows at one distance.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Detail {
    /// Level of the branches with their fade. `None` when only the picture is left.
    pub branches: Option<(usize, f32)>,
    /// Level of the fronds with their fade.
    pub fronds: Option<(usize, f32)>,
    /// Levels of the leaves with their fades. Between two levels both are visible.
    pub leaves: [Option<(usize, f32)>; 2],
    /// Share of the far picture, from 0 to 1.
    pub picture: f32,
}

/// Closeness of a plant: 1 up to the distance `near`, 0 from `far` on.
pub fn closeness(distance: f32, near: f32, far: f32) -> f32 {
    ((far - distance) / (far - near)).clamp(0., 1.)
}

impl Recipe {
    /// Chooses the levels for a [`closeness`]. A fade is 0 for a full level and 1
    /// for an invisible one. The original raises the alpha limit of the texture by
    /// it, so that a level dissolves instead of becoming transparent.
    pub fn detail(&self, closeness: f32) -> Detail {
        let leaf_count = self.leaf_details.count as usize;
        let last = leaf_count.saturating_sub(1);
        if closeness >= 1. {
            return Detail {
                branches: Some((0, 0.)),
                fronds: Some((0, 0.)),
                leaves: [Some((0, 0.)), None],
                picture: 0.,
            };
        }
        // Also covers a number that is not finite.
        if closeness <= 0. || closeness.is_nan() {
            return Detail {
                branches: None,
                fronds: None,
                leaves: [None; 2],
                picture: 1.,
            };
        }
        let width = 2. * self.fade_radius;
        let gone = |share: f32| share.clamp(0., 1.).powf(self.fade_power).min(1.);
        let (picture, fade) = if closeness < width {
            let share = 1. - closeness / width;
            ((1.5 * share).min(1.), gone(share))
        } else {
            (0., 0.)
        };
        let step =
            |count: usize| ((count as f32 * (1. - closeness)) as usize).min(count.max(1) - 1);
        let leaves = match self.leaf_details.fade {
            LeafFade::Never => [Some((0, 0.)), None],
            LeafFade::Sudden => [Some((step(leaf_count), 0.)), None],
            LeafFade::Smooth if closeness < width => [Some((last, fade)), None],
            LeafFade::Smooth => {
                // The farther levels and the changes share the part above the change
                // to the picture. The nearest level is only full at 1.
                let hold = if last == 0 {
                    1.
                } else {
                    (1. - leaf_count as f32 * width) / last as f32
                };
                let period = hold + width;
                let above = closeness - width;
                let steps = (above / period) as usize;
                let level = last.saturating_sub(steps);
                let share = (above - steps as f32 * period - hold) / width;
                if level == 0 || share < 0. || share.is_nan() {
                    [Some((level, 0.)), None]
                } else {
                    let nearer = Some((level - 1, gone(1. - share)));
                    [nearer, Some((level, gone(share)))]
                }
            }
        };
        Detail {
            branches: Some((step(self.branch_details.count as usize), fade)),
            fronds: Some((step(self.frond_details.count as usize), fade)),
            leaves,
            picture,
        }
    }
}
