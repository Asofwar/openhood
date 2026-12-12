//! Address the lot connectivity table with a local portal endpoint.

use super::{planner::portal_search::NodePoint, world_candidate::LotGrids};
use crate::route_plan::Unsupported;

impl LotGrids {
    /// The portal query uses room definition 2. Off-grid samples read
    /// exterior room zero. A negative room stored on the grid is invalid.
    pub(crate) fn portal_area(&self, point: NodePoint) -> Result<u16, Unsupported> {
        if !point.x.is_finite() || !point.z.is_finite() {
            return Err(Unsupported);
        }
        let axis = |coordinate: f32| {
            let tile = coordinate.floor();
            let cell = tile as i32 as i8;
            coordinate + (f32::from(cell) - tile)
        };
        let x = axis(point.x);
        let z = axis(point.z);
        let level = i32::from(point.level as i8);
        let room = if (0.0..self.width as f32).contains(&x)
            && (0.0..self.depth as f32).contains(&z)
            && (self.lowest..=self.highest).contains(&level)
        {
            self.region(2, [x, z], level)? as i16
        } else {
            0
        };
        Ok(match room {
            1.. => (room as u16) + 16,
            0 => (point.level as u16).wrapping_add(4),
            _ => u16::MAX,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::route_search::world_lot::tests::lot_package;

    #[test]
    fn portal_room_preserves_stored_negative_ids_and_uses_the_level_outside() {
        let mut grids = LotGrids::read(&lot_package(0.0, [9, -1]), 0x77).unwrap();
        let point = NodePoint {
            x: 0.5,
            z: 0.25,
            level: 0,
        };
        assert_eq!(grids.portal_area(point), Err(Unsupported));
        grids.rooms[2] = grids.rooms[0].clone();
        assert_eq!(grids.portal_area(point), Ok(25));
        assert_eq!(
            grids.portal_area(NodePoint { level: 1, ..point }),
            Ok(u16::MAX)
        );
        assert_eq!(grids.portal_area(NodePoint { level: -1, ..point }), Ok(3));
        assert_eq!(grids.portal_area(NodePoint { level: 2, ..point }), Ok(6));
        assert_eq!(grids.portal_area(NodePoint { x: -0.01, ..point }), Ok(4));
        assert_eq!(
            grids.portal_area(NodePoint {
                x: -1.0e-9,
                ..point
            }),
            Ok(4)
        );
        assert_eq!(
            grids.portal_area(NodePoint {
                x: f32::NAN,
                ..point
            }),
            Err(Unsupported)
        );
        assert_eq!(grids.portal_area(NodePoint { x: 2.0, ..point }), Ok(4));
        assert_eq!(grids.portal_area(NodePoint { z: 1.1, ..point }), Ok(4));
        // Tile indices use the signed low byte, before the bounds test.
        assert_eq!(grids.portal_area(NodePoint { x: 256.5, ..point }), Ok(25));
    }
}
