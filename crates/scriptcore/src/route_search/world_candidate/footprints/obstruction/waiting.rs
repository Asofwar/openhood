//! Lot-side checks for a stationary Sim. See docs/scriptcore/RouteManager.md.

use super::{CandidateWorld, RoutePoint, SavedSearchWorld, Unsupported};
use crate::route_search::{
    candidate::room_node,
    goal_slot::transform_row,
    planner::{connectivity::LotConnectivity, portal_search::NodePoint},
};

pub(super) fn in_doorway(
    table: &LotConnectivity,
    room: u16,
    level: i32,
    [x, y, z]: [f32; 3],
    radius: f32,
) -> bool {
    let node = room_node(room, level);
    let Some(area) = table.areas.get(usize::from(node)) else {
        return false;
    };
    let [x, _, z, _] = transform_row([x, y, z, 1.], &table.matrices[0]);
    let near = |end: NodePoint| {
        let dx = x - end.x;
        let dz = z - end.z;
        dz * dz + dx * dx < radius * radius
    };
    area.portals.iter().flatten().any(|portal| {
        (room != 0 || !portal.shared_ends())
            && near(portal.ends[usize::from(portal.sides[0] != node)])
    }) || area
        .internal
        .iter()
        .any(|portal| portal.ends.into_iter().any(near))
}

impl SavedSearchWorld<'_> {
    /// The lot-side part of `RouteManager_IsOkToIdleAtCurrentLocation`.
    /// An `Err` names the step OpenHood cannot answer as TS3W would.
    pub(crate) fn idle_rejection(
        &self,
        position: [f32; 3],
        location: Option<(u64, i32)>,
        ignored: &[u64],
        radius: f32,
        path_type: u32,
    ) -> Result<u32, &'static str> {
        let refused = |check| move |Unsupported| check;
        let (lot, level) = if let Some((id, level)) = location {
            (self.lot(id), if level == i32::MAX { 0 } else { level })
        } else if let Some(lot) = self
            .lot_containing(position[0], position[2])
            .map_err(refused("lot_level"))?
        {
            (
                Some(lot),
                lot.point_level(position).map_err(refused("lot_level"))?,
            )
        } else {
            return Ok(0);
        };
        if let Some(lot) = lot {
            let local = lot.local(position);
            // Without a door table the step is skipped for any room.
            let portals = self.portals.iter().find(|(id, _)| *id == lot.id);
            if let Some((_, portals)) = portals.filter(|_| lot.contains(local)) {
                let nearest = lot
                    .nearest_level(local, false)
                    .map_err(refused("room_level"))?;
                let room = self
                    .grids(lot.id)
                    .and_then(|grids| grids.region(0, [local.x, local.z], nearest))
                    .map_err(refused("room"))?;
                if in_doorway(&portals.connectivity, room, level, position, radius) {
                    return Ok(64);
                }
            }
        }

        // The footprint register belongs to the lot under the point, even
        // when the placement component names a different lot.
        let point = RoutePoint::at(position, level);
        let Some(handles) = self
            .route_footprints_near(&point, radius, false, path_type)
            .map_err(refused("footprints"))?
        else {
            return Ok(0);
        };
        let record = refused("footprint_record");
        for handle in handles {
            if self.footprint(handle).map_err(record)?.record.kind == 5 {
                if ignored.is_empty() {
                    return Ok(32);
                }
                let owner = self.footprint_id(handle).map_err(record)?;
                if ignored.contains(&owner) {
                    continue;
                }
                let sim = self
                    .objects
                    .handle_for_guid(owner)
                    .and_then(|h| self.objects.get(h))
                    .is_some_and(|object| object.spatial.sim);
                return Ok(if sim { 4 } else { 32 });
            }
            if self.footprint_flag(handle).map_err(record)? {
                match self.footprint_kind(handle).map_err(record)? {
                    1 => return Ok(16),
                    12 | 23 => return Ok(8),
                    _ => {}
                }
            }
        }
        Ok(0)
    }
}
