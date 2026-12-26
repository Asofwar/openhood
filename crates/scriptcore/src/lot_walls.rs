//! Lot walls as solid boxes for the walls-up view segments of the sound
//! focus.
//!
//! Each wall edge of a lot becomes one box along its segment (see
//! [`crate::scene_ray::WallBox`]). The bottom is the lower of the floors
//! under its two ends; the top is the highest of the wall's height rule
//! evaluated at both ends and at the middle. The height rule comes from the
//! catalog wall product of the edge.
//!
//! See `docs/scriptcore/Audio.md`, «Луч по сцене».

#![cfg_attr(not(native_stubs), allow(dead_code))]

use crate::scene_ray::WallBox;

/// Storey height used to extend the floors above the highest and below
/// the lowest level of a lot.
pub(crate) const STOREY: f32 = 3.;
/// Margin every height rule but the next-floor-less-beam one takes off.
const TOP_MARGIN: f32 = 0.01;
/// Gap under the next floor of the walls that stop short of it.
const BEAM: f32 = 0.15;
/// Gap under the roof of the walls that run up to it.
const UNDER_ROOF: f32 = 0.25;
/// Height of a wall that runs up to a roof where no roof lies over it.
const ROOFLESS: f32 = 0.2;

/// One wall edge of a lot in the lot frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct WallSegment {
    pub(crate) ends: [[f32; 2]; 2],
    /// The level of each end.
    pub(crate) levels: [i32; 2],
    /// The height rule of the edge's catalog wall.
    pub(crate) mode: u32,
}

/// What lies over a point of a wall that runs up to the roof.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Roof {
    /// No roof piece of the wall's level covers the point.
    None,
    /// The highest roof surface over the point.
    At(f32),
    /// A roof whose surface is not known covers the point, such as a pagoda
    /// without its profile: the wall runs up to the next floor instead.
    Unresolved,
}

/// The lot heights a wall needs.
pub(crate) trait WallFloors {
    /// The floor height of a level at a point, extended a storey per level
    /// beyond the lot's levels. The original rounds it only once the top or
    /// bottom of the wall is made of it.
    fn floor(&self, level: i32, point: [f32; 2]) -> Option<f64>;
    /// The roof over a point for a wall standing on `level`.
    fn roof(&self, level: i32, point: [f32; 2]) -> Roof;
}

/// Floor height of `level` from the lot's `range` of levels: a level beyond
/// the range takes the nearest level's floor at the point, a storey further
/// per level.
pub(crate) fn extended_floor(
    range: [i32; 2],
    level: i32,
    sample: impl Fn(i32) -> Option<f64>,
) -> Option<f64> {
    let [low, high] = range;
    if low > high {
        return None;
    }
    let nearest = level.clamp(low, high);
    Some(sample(nearest)? + f64::from(STOREY) * f64::from(level - nearest))
}

/// The top of a wall at one point from its height rule, and whether it is
/// the rule's own top rather than the next floor standing in for a roof
/// that is not restored; `None` for rules that give no wall.
pub(crate) fn wall_top(
    mode: u32,
    floors: &impl WallFloors,
    level: i32,
    point: [f32; 2],
) -> Option<(f32, bool)> {
    let less = |height: f64, gap: f32| (height - f64::from(gap)) as f32;
    let floor = floors.floor(level, point)?;
    let next = || floors.floor(level + 1, point);
    let top = match mode {
        0 => floor + f64::from(STOREY),
        1 => next()?,
        2 => match floors.roof(level, point) {
            Roof::At(roof) => f64::from((roof - UNDER_ROOF).max(floor as f32)),
            Roof::None => floor + f64::from(ROOFLESS),
            Roof::Unresolved => return Some((less(next()?, TOP_MARGIN), false)),
        },
        4 => return Some((less(next()?, BEAM), true)),
        5 => floor + 2. * f64::from(STOREY),
        7 => floor + 1.,
        _ => return None,
    };
    Some((less(top, TOP_MARGIN), true))
}

/// The box of a wall edge; `None` when its rule gives no height or the top
/// does not rise over the bottom.
pub(crate) fn wall_box(segment: WallSegment, floors: &impl WallFloors) -> Option<WallBox> {
    let [a, b] = segment.ends;
    let [la, lb] = segment.levels;
    let bottom = floors.floor(la, a)?.min(floors.floor(lb, b)?) as f32;
    let middle = [(a[0] + b[0]) / 2., (a[1] + b[1]) / 2.];
    let tops = [(la, a), (lb, b), (la, middle)]
        .into_iter()
        .map(|(level, point)| wall_top(segment.mode, floors, level, point))
        .collect::<Option<Vec<_>>>()?;
    let top = tops
        .iter()
        .map(|&(top, _)| top)
        .fold(f32::NEG_INFINITY, f32::max);
    (top > bottom).then_some(WallBox {
        a,
        b,
        bottom,
        top,
        level: la,
        exact_top: tops.iter().all(|&(_, exact)| exact),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Flat storeys three metres apart on levels 0..=1, a sloping ground.
    struct Flat {
        roof: Roof,
    }

    impl WallFloors for Flat {
        fn floor(&self, level: i32, [x, _]: [f32; 2]) -> Option<f64> {
            extended_floor([0, 1], level, |level| {
                Some(if level == 0 { f64::from(x) * 0.1 } else { 3. })
            })
        }

        fn roof(&self, _: i32, _: [f32; 2]) -> Roof {
            self.roof
        }
    }

    fn segment(mode: u32, level: i32) -> WallSegment {
        WallSegment {
            ends: [[0., 0.], [2., 0.]],
            levels: [level; 2],
            mode,
        }
    }

    #[test]
    fn floors_beyond_the_lot_levels_step_a_storey_per_level() {
        let flat = Flat { roof: Roof::None };
        assert_eq!(flat.floor(2, [0., 0.]), Some(6.));
        assert_eq!(flat.floor(-1, [0., 0.]), Some(-3.));
    }

    #[test]
    fn height_rules_set_the_top_of_the_box() {
        let flat = Flat { roof: Roof::None };
        let top = |mode, level| wall_box(segment(mode, level), &flat).map(|wall| wall.top);
        // Full storey up to the next floor, less the margin.
        assert_eq!(top(1, 0), Some(3. - 0.01));
        assert_eq!(top(4, 0), Some(3. - 0.15));
        // The highest of the ends and the middle: the ground rises to 0.2.
        assert_eq!(top(0, 0), Some(3.19));
        assert_eq!(top(5, 0), Some(6.19));
        assert_eq!(top(7, 0), Some(1.19));
        // On the top level the next floor is a storey up.
        assert_eq!(top(1, 1), Some(6. - 0.01));
        assert_eq!(top(3, 0), None);
        assert_eq!(top(6, 0), None);
        let bottom = wall_box(segment(1, 0), &flat).unwrap().bottom;
        assert_eq!(bottom, 0.);
    }

    #[test]
    fn walls_under_a_roof_stop_short_of_it_and_never_sink_under_the_floor() {
        let at = |roof| {
            wall_box(segment(2, 1), &Flat { roof })
                .map(|wall| wall.top)
                .unwrap()
        };
        assert_eq!(at(Roof::At(5.)), 5. - 0.25 - 0.01);
        assert_eq!(at(Roof::None), 3.19);
        assert_eq!(at(Roof::Unresolved), 6. - 0.01);
        // A roof just over the floor leaves no box.
        let low = Flat {
            roof: Roof::At(3.1),
        };
        assert_eq!(wall_box(segment(2, 1), &low), None);
    }
}
