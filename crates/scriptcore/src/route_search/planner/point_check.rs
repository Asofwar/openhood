//! The point check `0x6338A0`.
//!
//! The point classification core (`0x6320D0` -> `0x664B10` -> `0x66B600`)
//! belongs to the world space code; this module sees it only through
//! [`PointClass`].

use super::portal_search::NodePoint;
use super::portal_state::PortalCheckCache;
use crate::route_plan::Unsupported;

/// The routing class of a point.
pub(crate) trait PointClass {
    /// `0x6320D0(lot, point)` then `0x66B600(cell, cache)`: the signed class
    /// byte `+0x20` of the quadtree cell under `x`, `z` on `level` of the
    /// lot. `None` when `0x6320D0` finds no cell (unknown lot, no quadtree
    /// for the level, no cell).
    fn point_class(&self, lot: u64, x: f32, z: f32, level: i32) -> Result<Option<i8>, Unsupported>;
}

/// A class lets a route through when it is below 2 (unsigned comparison,
/// so negative classes fail) or exactly 13.
pub(crate) fn open_class(class: i8) -> bool {
    (i32::from(class) as u32) < 2 || class == 13
}

/// `0x6338A0(cache, lot, point)`: is the cell under the point open?
///
/// TS3W builds a new check cache with the plan parameters of `cache`
/// (`+0x40`) for the class query; without a cell the answer is false.
pub(crate) fn point_open<W: PointClass>(
    world: &W,
    _cache: &PortalCheckCache,
    lot: u64,
    point: NodePoint,
) -> Result<bool, Unsupported> {
    Ok(world
        .point_class(lot, point.x, point.z, point.level)?
        .is_some_and(open_class))
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Classes;

    impl PointClass for Classes {
        fn point_class(
            &self,
            lot: u64,
            _: f32,
            _: f32,
            level: i32,
        ) -> Result<Option<i8>, Unsupported> {
            let class = [0, 1, 2, 13, -1, 12][level as usize];
            Ok((lot == 5).then_some(class))
        }
    }

    #[test]
    fn open_classes_are_below_two_or_thirteen() {
        let cache = PortalCheckCache::new(None);
        let at = |level| NodePoint {
            level,
            ..NodePoint::default()
        };
        let open: Vec<bool> = (0..6)
            .map(|l| point_open(&Classes, &cache, 5, at(l)).unwrap())
            .collect();
        assert_eq!(open, [true, true, false, true, false, false]);
        assert!(!point_open(&Classes, &cache, 6, at(0)).unwrap());
    }
}
