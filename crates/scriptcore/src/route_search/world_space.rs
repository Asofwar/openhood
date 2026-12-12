//! Lot-local endpoint checks, specified in docs/scriptcore/RouteGeometry.md.

use super::planner::{
    point_check::{open_class, PointClass},
    portal_search::NodePoint,
    portal_state::PortalCheckCache,
    quadtree::CellWorld,
};
use super::world_portals::LotPortals;
use crate::route_plan::Unsupported;

impl PointClass for LotPortals {
    fn point_class(
        &self,
        lot: u64,
        point: NodePoint,
        cache: &PortalCheckCache,
    ) -> Result<Option<i8>, Unsupported> {
        if lot != self.connectivity.lot_id {
            return Ok(None);
        }
        let geometry = self.geometry.as_ref().ok_or(Unsupported)?;
        Ok(geometry.endpoint(point, cache)?.map(|cell| cell.class))
    }
}

/// Class of a lot destination point without a route filter.
pub(crate) fn point_class(
    lot: &LotPortals,
    x: f32,
    z: f32,
    level: i32,
) -> Result<Option<i8>, Unsupported> {
    let geometry = lot.geometry.as_ref().ok_or(Unsupported)?;
    let mut cache = PortalCheckCache::new(None);
    cache.flags = 0x10000;
    Ok(geometry
        .cell(NodePoint { x, z, level }, &cache)?
        .map(|cell| cell.class))
}

/// A lot destination must have an open cell on the specified floor.
pub(crate) fn point_open(
    lot: &LotPortals,
    x: f32,
    z: f32,
    level: i32,
) -> Result<bool, Unsupported> {
    Ok(point_class(lot, x, z, level)?.is_some_and(open_class))
}
