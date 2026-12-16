//! Precise route obstruction queries on the lot under the destination.
//! See docs/scriptcore/RouteObstruction.md.

use super::{local_xz, query_cache, RoutePoint, SavedSearchWorld, Unsupported};
use crate::route_search::candidate::CandidateWorld;

#[cfg(native_stubs)]
mod idle;
mod waiting;

const SIM_RADIUS: f32 = 0.25;

impl SavedSearchWorld<'_> {
    /// Exact destination check against each group of a blocking object.
    pub(crate) fn destination_object(
        &self,
        position: [f32; 3],
        excluded: &[u64],
        path_type: u32,
    ) -> Result<u64, Unsupported> {
        let Some(lot) = self.lot_containing(position[0], position[2])? else {
            return Ok(0);
        };
        let point = RoutePoint::at(position, lot.point_level(position)?);
        let cache = query_cache(path_type, 0);
        let candidates = self.lot_footprints_at(lot.id, &point, 0., true, &cache)?;
        let (_, tables) = self.lot_register(lot.id)?;
        let [x, z] = local_xz(tables, &point);
        for handle in candidates {
            if self.footprint_kind(handle)? == 20 {
                continue;
            }
            let owner = self.footprint_owner_id(handle)?;
            if excluded.contains(&owner)
                || self.filter.ignored.contains(&owner)
                || self.filter.end_turn_ignored.contains(&owner)
            {
                continue;
            }
            for part in 0..self.footprint_owner_parts(handle)? {
                if self.footprint_owner_part_contains(handle, part, [x, 0., z, 0.])? {
                    return Ok(owner);
                }
            }
        }
        Ok(0)
    }

    /// An addressed lot, even if empty, ends the search. Only points
    /// outside lots can select an owner from the global register.
    #[cfg(native_stubs)]
    pub(crate) fn world_or_lot_obstruction(
        &self,
        position: [f32; 3],
        follower: u64,
        path_type: u32,
    ) -> Result<u64, Unsupported> {
        use crate::route_search::radial::RadialWorld;
        if let Some(owner) = self.lot_obstruction(position, follower, path_type)? {
            return Ok(owner);
        }
        let [x, _, z] = position;
        let routing = self.routing.ok_or(Unsupported)?;
        routing.blockers.outside_obstruction(
            [x, z],
            SIM_RADIUS,
            follower,
            path_type,
            &self.filter.ignored,
            |[x, z]| Ok(self.terrain_height(x, z, 0)? > self.water_height()),
        )
    }

    fn lot_obstruction(
        &self,
        position: [f32; 3],
        follower: u64,
        path_type: u32,
    ) -> Result<Option<u64>, Unsupported> {
        let Some(lot) = self.lot_containing(position[0], position[2])? else {
            return Ok(None);
        };
        let level = lot.floor_level_checked(lot.local(position), true)?;
        let point = RoutePoint::at(position, level);
        let handles = self.lot_footprints_at(
            lot.id,
            &point,
            SIM_RADIUS,
            false,
            &query_cache(path_type, 0),
        )?;
        for handle in handles {
            if !matches!(self.footprint_kind(handle)?, 1 | 20) {
                continue;
            }
            let owner = self.footprint_owner_id(handle)?;
            if owner != follower && !self.filter.ignored.contains(&owner) {
                return Ok(Some(owner));
            }
        }
        Ok(Some(0))
    }

    /// Find a Sim whose direct footprint covers the point on the supporting floor.
    pub(crate) fn sim_obstruction(
        &self,
        position: [f32; 3],
        follower: u64,
        path_type: u32,
    ) -> Result<u64, Unsupported> {
        let Some(lot) = self.lot_containing(position[0], position[2])? else {
            return Ok(0);
        };
        let level = lot.floor_level_checked(lot.local(position), true)?;
        let point = RoutePoint::at(position, level);
        let cache = query_cache(path_type, 0);
        let candidates = self.lot_footprints_at(lot.id, &point, SIM_RADIUS, false, &cache)?;
        let (_, tables) = self.lot_register(lot.id)?;
        let [x, z] = local_xz(tables, &point);
        for handle in candidates {
            if self.footprint_kind(handle)? != 20 {
                continue;
            }
            let owner = self.footprint_owner_id(handle)?;
            if owner != follower
                && !self.filter.ignored.contains(&owner)
                && self.footprint_owner_c0(handle)?
                && self.footprint_owner_covers(handle, x, z, SIM_RADIUS)?
            {
                return Ok(owner);
            }
        }
        Ok(0)
    }
}

#[cfg(test)]
mod tests;
