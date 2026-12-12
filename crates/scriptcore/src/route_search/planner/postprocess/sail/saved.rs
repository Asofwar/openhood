use super::{PlanParams, PlanPoint, SailWorld, Unsupported, BOAT_PATH};
use crate::route_search::{
    candidate::CandidateWorld,
    options::RouteOptions,
    planner::portal_state::{PlanParams as PortalParams, PortalCheckCache},
    point::RoutePoint,
    world::SavedSearchWorld,
};

const CLEARANCE: f32 = 0.25;

impl SailWorld for SavedSearchWorld<'_> {
    fn sail_lot(&self, at: PlanPoint) -> Result<Option<(u64, bool)>, Unsupported> {
        Ok(self
            .lot_containing(at.x, at.z)?
            .map(|lot| (lot.id, lot.special)))
    }

    fn sail_room(&self, lot: u64, at: PlanPoint) -> Result<u16, Unsupported> {
        let point = RoutePoint::at([at.x, 0., at.z], at.level);
        self.lot_room(lot, at.level, &point, 2)
    }

    fn sail_host(&self) -> Result<bool, Unsupported> {
        self.routing_host_present()
    }

    fn sail_open(
        &self,
        at: PlanPoint,
        lot: Option<u64>,
        params: &PlanParams,
    ) -> Result<bool, Unsupported> {
        let cell = self.deep_water_cell(at.x, 0., at.z)?;
        if !self.deep_water_cell_open(cell, BOAT_PATH)? {
            return Ok(false);
        }

        if let Some(id) = lot {
            let view = self.lot(id).ok_or(Unsupported)?;
            let pos = [at.x, 0., at.z];
            let level = view.floor_level_checked(view.local(pos), true)?;
            return lot_clear(self, &RoutePoint::at(pos, level), params);
        }

        #[cfg(native_stubs)]
        if let Some(routing) = self.routing {
            use crate::route_search::radial::RadialWorld;
            let hits = routing.blockers.point_overlaps(
                [at.x, at.z],
                CLEARANCE,
                true,
                params.follower,
                params.path_type,
                |[x, z]| Ok(self.terrain_height(x, z, 0)? > self.water_height()),
            )?;
            return outside_clear(&hits);
        }
        Err(Unsupported)
    }
}

/// Collect by path type, then ask each selected footprint for the class it
/// gives the traveller with the full route filter.
fn lot_clear(
    world: &SavedSearchWorld<'_>,
    point: &RoutePoint,
    params: &PlanParams,
) -> Result<bool, Unsupported> {
    let handles = world
        .footprints_near(point, CLEARANCE, params.path_type)?
        .ok_or(Unsupported)?;
    if handles.is_empty() {
        return Ok(true);
    }
    let mut cache = PortalCheckCache::new(Some(PortalParams {
        path_type: params.path_type,
        router: params.follower,
    }));
    let [primary, secondary] = world.filter.options;
    cache.options = Some(RouteOptions { primary, secondary });
    cache.ignored.clone_from(&world.filter.ignored);
    for handle in handles {
        if world.footprint_blocks(handle, &cache)? {
            return Ok(false);
        }
    }
    Ok(true)
}

/// The world owner register only includes direct registrations on lot 0.
/// Crossing the lot boundary adds a shape to the spatial index alone.
/// The saved index carries no class information for live registrations.
#[cfg(any(native_stubs, test))]
fn outside_clear(hits: &[(u64, u64)]) -> Result<bool, Unsupported> {
    if hits.iter().any(|&(lot, _)| lot == 0) {
        return Err(Unsupported);
    }
    Ok(true)
}

#[cfg(test)]
mod tests;
