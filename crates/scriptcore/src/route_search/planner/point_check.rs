//! Point accessibility in a lot's routing space. [`PointClass`] supplies the
//! quadtree lookup and classification.

use super::portal_search::NodePoint;
use super::portal_state::PortalCheckCache;
use crate::route_plan::Unsupported;

/// The routing class of a point.
pub(crate) trait PointClass {
    /// Signed class byte (`+0x20`) of the quadtree cell at the point's X/Z and
    /// level. Return `None` for an unknown lot, missing level tree or absent
    /// cell.
    fn point_class(
        &self,
        lot: u64,
        point: NodePoint,
        cache: &PortalCheckCache,
    ) -> Result<Option<i8>, Unsupported>;
}

/// A class lets a route through when it is below 2 (unsigned comparison,
/// so negative classes fail) or exactly 13.
pub(crate) fn open_class(class: i8) -> bool {
    (i32::from(class) as u32) < 2 || class == 13
}

/// Check the point with the supplied cache's plan parameters (`+0x40`) in a
/// fresh classification context. A missing cell is closed.
pub(crate) fn point_open<W: PointClass>(
    world: &W,
    cache: &PortalCheckCache,
    lot: u64,
    point: NodePoint,
) -> Result<bool, Unsupported> {
    Ok(world
        .point_class(lot, point, cache)?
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
            point: NodePoint,
            _: &PortalCheckCache,
        ) -> Result<Option<i8>, Unsupported> {
            let class = [0, 1, 2, 13, -1, 12][point.level as usize];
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
