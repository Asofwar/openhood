//! Goal filtering through [`FilterWorld`] in a saved world.
//!
//! Tile tests use the nearest level or the floor level and read the saved lot
//! grids. [`super::world_candidate::WorldSources`] supplies the surface class.
//! Spatial queries use the mounted reader directly. See
//! `docs/scriptcore/RouteCandidateWorld.md`.

use crate::route_plan::{SearchRequest, Unsupported};

use super::{
    filter::FilterWorld,
    planner::portal_state::{PlanParams, PortalCheckCache},
    point::RoutePoint,
    world::SavedSearchWorld,
    world_candidate::{filtered_cache, request_cache},
};

fn routing_mask([primary, secondary]: [u64; 2]) -> u32 {
    if primary & (1 << 60) != 0 || secondary & 2 != 0 {
        0x58
    } else if primary & (1 << 61) != 0 {
        0x5c
    } else {
        0x7c
    }
}

impl SavedSearchWorld<'_> {
    /// An explicit point query uses the current route type and follower,
    /// even before a goal exists. Street placement has no such profile.
    pub(crate) fn routable_origin(
        &self,
        position: [f32; 3],
        params: Option<PlanParams>,
    ) -> Result<bool, Unsupported> {
        let cache = params
            .map(|p| {
                filtered_cache(
                    p.path_type,
                    p.router,
                    self.filter.options,
                    &self.filter.ignored,
                )
            })
            .unwrap_or_default();
        self.origin_with_cache(position, cache)
    }

    fn origin_with_cache(
        &self,
        [x, y, z]: [f32; 3],
        mut cache: PortalCheckCache,
    ) -> Result<bool, Unsupported> {
        self.trace_stage("filter.start_lot");
        if let Some(lot) = self.lot_containing(x, z)? {
            self.trace_stage("filter.start_level");
            let level = lot.point_level([x, y, z])?;
            let start = RoutePoint::at([x, y, z], level);
            self.trace_stage("filter.start_footprints");
            if !self.lot_origin_open(lot.id, &start, &mut cache)? {
                self.trace_stage("filter.goals");
                return Ok(false);
            }
            if level != 0 {
                self.trace_stage("filter.goals");
                return Ok(true);
            }
        }
        self.trace_stage("filter.start_map");
        let pass = self.world_point_routable(
            routing_mask(cache.options.map_or([0; 2], |o| [o.primary, o.secondary])),
            x,
            z,
            std::f32::consts::FRAC_1_SQRT_2,
            y,
        )?;
        self.trace_stage("filter.goals");
        Ok(pass)
    }
}

impl FilterWorld for SavedSearchWorld<'_> {
    fn people_near(
        &self,
        point: &RoutePoint,
        radius: f32,
        owner: u64,
    ) -> Result<bool, Unsupported> {
        self.trace_stage("filter.people_near");
        Ok(self
            .person_in_range(point.xyz(), radius, owner, None)?
            .is_some())
    }

    fn start_routable(
        &self,
        request: &SearchRequest<'_>,
        start: &RoutePoint,
    ) -> Result<bool, Unsupported> {
        self.origin_with_cache(start.xyz(), request_cache(request))
    }

    #[cfg(native_stubs)]
    fn names_refused_goals(&self) -> bool {
        self.plan_trace.is_some()
    }

    #[cfg(native_stubs)]
    fn goals_refused(
        &self,
        request: &SearchRequest<'_>,
        start: &RoutePoint,
        limit: &super::candidate::LotRestriction,
        refused: &[super::filter::Refused],
    ) {
        if let Some(trace) = &self.plan_trace {
            super::filter_trace::write_refused(
                &mut trace.borrow_mut(),
                request,
                start,
                limit,
                refused,
            );
        }
    }

    fn land_code(&self, x: f32, z: f32) -> Result<u8, Unsupported> {
        self.trace_stage("filter.land_code");
        let grid = self.world_map()?.grid;
        Ok(grid.region(grid.cell([x, z])))
    }

    fn connectivity_nodes(&self, lot: u64) -> Result<Option<u32>, Unsupported> {
        self.trace_stage("filter.connectivity_nodes");
        Ok(self
            .lot_portals(lot, None)
            .map(|map| map.connectivity_nodes()))
    }

    fn node_portals(&self, lot: u64, node: u16) -> Result<Vec<u16>, Unsupported> {
        self.trace_stage("filter.node_portals");
        self.lot_portals(lot, None)
            .ok_or(Unsupported)?
            .node_portals(node)
    }

    fn portal_search(
        &self,
        request: &SearchRequest<'_>,
        lot: u64,
        from: u32,
        goals: &[u32],
    ) -> Result<i32, Unsupported> {
        self.trace_stage("filter.portal_search");
        self.lot_portals(lot, Some(request.path_type))
            .ok_or(Unsupported)?
            .portal_search(request, from, goals)
    }

    /// Run the pool test with flag 1 at the floor cell.
    fn tile_level_above(&self, lot: u64, point: &RoutePoint) -> Result<bool, Unsupported> {
        self.trace_stage("filter.tile_level_above");
        let (local, level) = self.floor_cell(lot, point)?;
        self.view(lot)?.in_pool(local, level)
    }

    /// Test the nearest cell for a basement tile.
    fn tile_on_grid(&self, lot: u64, point: &RoutePoint) -> Result<bool, Unsupported> {
        self.trace_stage("filter.tile_on_grid");
        let (local, level) = self.nearest_cell(lot, point)?;
        self.view(lot)?.basement_tile(local, level)
    }

    /// Run the pool test with flag 1 at the nearest cell.
    fn tile_above(&self, lot: u64, point: &RoutePoint) -> Result<bool, Unsupported> {
        self.trace_stage("filter.tile_above");
        let (local, level) = self.nearest_cell(lot, point)?;
        self.view(lot)?.in_pool(local, level)
    }

    /// Check for lot water above the floor at the floor cell. Levels above 0
    /// always return false.
    fn pool_at(&self, lot: u64, point: &RoutePoint) -> Result<bool, Unsupported> {
        self.trace_stage("filter.pool_at");
        let (local, level) = self.floor_cell(lot, point)?;
        if level > 0 {
            return Ok(false);
        }
        self.grids(lot)?
            .water_above_floor([local.x, local.z], level)
    }

    /// The routing host starts with the lot-edge goal exclusion enabled.
    fn host_sub_path_footprints(&self) -> Result<bool, Unsupported> {
        Ok(true)
    }

    fn surface_kind(&self, x: f32, z: f32) -> Result<u32, Unsupported> {
        self.trace_stage("filter.surface_kind");
        let surface = self.candidate.sources.surface.ok_or(Unsupported)?;
        surface(x, z).ok_or(Unsupported)
    }

    fn ground_height(&self, x: f32, z: f32) -> Result<f64, Unsupported> {
        self.surface_height_at(x, z, 0, false, false).map(f64::from)
    }
}

impl SavedSearchWorld<'_> {
    pub(super) fn person_in_range(
        &self,
        position: [f32; 3],
        radius: f32,
        owner: u64,
        slot_reference: Option<u64>,
    ) -> Result<Option<u64>, Unsupported> {
        #[cfg(native_stubs)]
        if let Some(reader) = self.reader {
            return reader.route_person(position, radius, owner, slot_reference);
        }
        let _ = (position, radius);
        // A standalone world without candidate bodies needs no spatial index.
        if self.objects.iter().any(|o| {
            o.guid != owner
                && Some(o.guid) != slot_reference
                && o.spatial.query_visible
                && (slot_reference.is_none() || o.spatial.steering_kind == 1)
                && (o.spatial.sim
                    || slot_reference.is_some() && o.spatial.model && o.spatial.steering)
        }) {
            return Err(Unsupported);
        }
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use oh_world::native_objects::NativeObjects;

    use super::super::{
        world_candidate::{tests::point, WorldSources},
        world_lot::tests::lot_package,
    };
    use super::*;

    #[test]
    fn water_planning_takes_priority_over_pond_planning() {
        assert_eq!(routing_mask([0, 0]), 0x7c);
        assert_eq!(routing_mask([1 << 61, 0]), 0x5c);
        assert_eq!(routing_mask([1 << 60, 0]), 0x58);
        assert_eq!(routing_mask([1 << 61, 2]), 0x58);
    }

    #[test]
    fn the_point_query_uses_the_current_profile_and_filter_on_an_upper_floor() {
        use crate::route_search::{geometry::tests::Fixture, planner::portal_cost::path_type_mask};
        let objects = NativeObjects::from_saved([]).unwrap();
        let package = lot_package(0.0, [0, 0]);
        let mut world =
            SavedSearchWorld::new(&objects, &package, [0x77], None, &|_, _| Some(0.)).unwrap();
        let mut lot = Fixture::on_floor(1);
        lot.shape(3, 1, 3, 1., 0);
        let proxy = lot.proxy(1, path_type_mask(0x2110), true);
        lot.leaf(0, &[(proxy, u64::MAX)]);
        world.portals = vec![(0x77, lot.lot())].into();
        let test = |world: &SavedSearchWorld<'_>, path_type, router| {
            world.routable_origin([0.5, 8., 0.5], Some(PlanParams { path_type, router }))
        };
        assert_eq!(test(&world, 0x2110, 7), Ok(false));
        assert_eq!(test(&world, 0x2110, 101), Ok(true));
        assert_eq!(test(&world, 0, 7), Ok(true));
        world.filter.end_turn_ignored.push(101);
        assert_eq!(test(&world, 0x2110, 7), Ok(false));
        world.filter.ignored.push(101);
        assert_eq!(test(&world, 0x2110, 7), Ok(true));
    }

    #[test]
    fn a_relocated_passage_replaces_its_saved_mask_for_point_queries() {
        use crate::route_search::{
            geometry::tests::Fixture,
            planner::tunnels::{TunnelFootprint, TUNNEL},
        };
        let objects = NativeObjects::from_saved([]).unwrap();
        let package = lot_package(0., [0, 0]);
        let mut world =
            SavedSearchWorld::new(&objects, &package, [0x77], None, &|_, _| Some(0.)).unwrap();
        let mut lot = Fixture::on_floor(1);
        let old = lot.shape(3, 19, 8, 1., 0);
        lot.leaf(0, &[(old, u64::MAX)]);
        let mut tables = lot.lot();
        tables.connectivity_mut().removed_footprints.push(101);
        tables.connectivity_mut().footprints.push(TunnelFootprint {
            id: 101,
            lot_id: 73,
            kind: TUNNEL,
            level: 1,
            class: 8,
            cost: 1.,
            polygon: [[0.1, 0.1], [0.3, 0.1], [0.3, 0.3], [0.1, 0.3]],
        });
        world.portals = vec![(0x77, tables)].into();
        let check = |x| world.routable_origin([x, 8., 0.2], Some(PlanParams::default()));
        assert_eq!(check(0.2), Ok(false));
        assert_eq!(check(0.8), Ok(true));
    }

    #[test]
    fn lot_portals_distinguish_missing_tables_from_an_empty_area() {
        use crate::route_search::geometry::tests::Fixture;
        use std::sync::Arc;
        let objects = NativeObjects::from_saved([]).unwrap();
        let package = lot_package(0.0, [0, 0]);
        let mut world =
            SavedSearchWorld::new(&objects, &package, [0x77], None, &|_, _| Some(0.)).unwrap();
        assert_eq!(world.connectivity_nodes(0x77), Ok(None));
        let mut lot = Fixture::default().lot();
        lot.connectivity_mut().lot_id = 0x77;
        lot.connectivity_mut().tunnels_built = true;
        lot.connectivity_mut().resize_areas(2);
        lot.connectivity_mut().areas[1].connected = true;
        world.portals = Arc::from([(0x77, lot)]);
        assert_eq!(world.connectivity_nodes(0x77), Ok(Some(2)));
        assert_eq!(world.node_portals(0x77, 1), Ok(vec![]));
    }

    #[test]
    fn lot_tiles_answer_from_the_level_searches() {
        let objects = NativeObjects::from_saved([]).unwrap();
        let package = lot_package(0.0, [0, 0]);
        let ground = |_: f32, _: f32| Some(0.0);
        let surface = |x: f32, _: f32| (x > 0.0).then_some(4);
        let world = SavedSearchWorld::new(&objects, &package, [0x77], None, &ground)
            .unwrap()
            .with_sources(
                &package,
                [0x77],
                WorldSources {
                    surface: Some(&surface),
                    ..WorldSources::default()
                },
            );
        // Tile (0, 0) lies in the exterior room on both levels.
        let ground_floor = point(0.5, 5.0, 0.5, 0);
        assert_eq!(world.tile_level_above(0x77, &ground_floor), Ok(false));
        assert_eq!(world.host_sub_path_footprints(), Ok(true));
        assert_eq!(world.tile_on_grid(0x77, &ground_floor), Ok(false));
        assert_eq!(world.tile_above(0x77, &ground_floor), Ok(false));
        // No water surface on the lot: no pool.
        assert_eq!(world.pool_at(0x77, &ground_floor), Ok(false));
        // Level 1 (floor 3 above the origin) is never a pool.
        assert_eq!(world.pool_at(0x77, &point(0.5, 8.0, 0.5, 1)), Ok(false));
        assert_eq!(world.pool_at(0x78, &ground_floor), Err(Unsupported));
        assert_eq!(world.surface_kind(1.0, 0.0), Ok(4));
        assert_eq!(world.surface_kind(-1.0, 0.0), Err(Unsupported));
        assert_eq!(world.people_near(&ground_floor, 0.3, 0), Ok(false));
        assert_eq!(world.ground_height(1.0, 1.0), Ok(5.0));
    }
}
