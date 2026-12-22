//! The saved world's lot, terrain and street services for the route planner.

use std::collections::BTreeSet;

use oh_formats::world_routing::Graph;

use super::{
    candidate::CandidateWorld,
    geometry::LotGeometry,
    options::RouteOptions,
    planner::{
        job::{GoalRecord, PlanAnswer, PlanCall, PlanOutput, PlanParams, PlanPoint, StartRecord},
        lot_entry::{self, LotEntryWorld},
        path::{
            self, Grid, Height, Lot, LotExits, PathObstacle, PathPlan, PathWorld, PortalPlan,
            Waypoint,
        },
        portal_cost::PortalTable,
        portal_state::{PlanParams as PortalParams, PortalCheckCache},
        portal_walk, postprocess,
        streets::{world as streets, Components},
    },
    point::RoutePoint,
    radial::RadialWorld,
    world::SavedSearchWorld,
    world_lot::LotView,
    SearchWorld,
};
use crate::{route_plan::Unsupported, saved_world_routing::SavedWorldRouting};

#[cfg(native_stubs)]
use super::planner::world_blockers::SegmentRefusal;

#[cfg(test)]
mod tests;

/// Append the `segment_refused` field once per trace.
#[cfg(native_stubs)]
fn write_segment_refused(
    trace: &mut String,
    cause: SegmentRefusal,
    from: [f32; 2],
    to: [f32; 2],
    water: bool,
) {
    use std::fmt::Write;
    if trace.contains(" segment_refused=") {
        return;
    }
    let _ = write!(
        trace,
        " segment_refused={cause},from:{},{},to:{},{},water:{water}",
        from[0], from[1], to[0], to[1]
    );
}

fn edge_key([tile, node]: Waypoint) -> u32 {
    (u32::from(tile) << 16) | u32::from(node)
}

impl SavedSearchWorld<'_> {
    /// `OPENHOOD_ROUTE_TRACE` names the cause of the first refused world
    /// segment query of a plan.
    #[cfg(native_stubs)]
    fn trace_segment_refused(
        &self,
        cause: SegmentRefusal,
        from: [f32; 2],
        to: [f32; 2],
        water: bool,
    ) {
        if let Some(trace) = &self.plan_trace {
            write_segment_refused(&mut trace.borrow_mut(), cause, from, to, water);
        }
    }

    pub(super) fn mounted_routing(&self) -> Result<&SavedWorldRouting, Unsupported> {
        self.routing.ok_or(Unsupported)
    }

    fn lot_segment(
        &self,
        lot: u64,
        points: [PlanPoint; 2],
        params: &PlanParams,
    ) -> Result<(&LotGeometry, PortalCheckCache, [PlanPoint; 2]), Unsupported> {
        let (_, tables) = self
            .portals
            .iter()
            .find(|(id, _)| *id == lot)
            .ok_or(Unsupported)?;
        let mut cache = PortalCheckCache::new(Some(PortalParams {
            path_type: params.path_type,
            router: params.follower,
        }));
        let [primary, secondary] = self.filter.options;
        cache.options = Some(RouteOptions { primary, secondary });
        cache.ignored.clone_from(&self.filter.ignored);
        tables.connectivity.seed_geometry(&mut cache);
        let local = points.map(|point| {
            let at = tables.connectivity.local(point);
            PlanPoint {
                x: at.x,
                z: at.z,
                level: point.level,
            }
        });
        Ok((tables.geometry.as_ref().ok_or(Unsupported)?, cache, local))
    }

    fn protected_obstacle(&self, object: u64) -> Result<bool, Unsupported> {
        // Lowercase FNV-1 instance of the StairsHelper catalog object.
        const STAIRS_HELPER: u64 = 0x7825_E2DF_EB8F_6D0F;
        let key = self
            .objects
            .handle_for_guid(object)
            .and_then(|handle| self.objects.get(handle))
            .and_then(|state| state.catalog);
        if key.is_some_and(|key| {
            key.type_id == oh_formats::types::OBJD
                && key.group == 0
                && key.instance == STAIRS_HELPER
        }) {
            return Ok(true);
        }
        Ok(self.catalog(object)?.is_some_and(|catalog| {
            catalog.build_categories & 0x1_0000 != 0 || catalog.movement_flags & 0x80 != 0
        }))
    }
}

impl PathWorld for SavedSearchWorld<'_> {
    fn lot(&self, point: PlanPoint) -> Result<Option<Lot>, Unsupported> {
        self.trace_stage("path.lot");
        Ok(self.lot_containing(point.x, point.z)?.map(|view| Lot {
            id: view.id,
            special: view.special,
            submerged: view.submerged,
            houseboat: view.houseboat,
        }))
    }

    fn height(&self, point: PlanPoint, kind: Height) -> Result<f32, Unsupported> {
        self.trace_stage("path.height");
        let PlanPoint { x, z, level } = point;
        match kind {
            Height::Ground => self.floor_height_at(x, z, level, false),
            Height::Surface => self.surface_height_at(x, z, level, true, false),
            Height::OffLevel => self.surface_height_at(x, z, level, false, false),
        }
    }

    fn water_at(&self, point: PlanPoint) -> Result<bool, Unsupported> {
        self.trace_stage("path.water");
        Ok(self.water_level_at(point.x, point.z, false)?.is_some())
    }

    fn water_wall(&self, lot: u64, at: PlanPoint) -> Result<bool, Unsupported> {
        self.trace_stage("path.water-wall");
        let local = self.lot(lot).ok_or(Unsupported)?.local([at.x, 0.0, at.z]);
        path::water_wall(
            self.package,
            lot,
            PlanPoint {
                x: local.x,
                z: local.z,
                level: at.level,
            },
        )
    }

    fn sea_level(&self) -> f32 {
        self.water_height()
    }

    fn grid(&self) -> Result<Option<Grid<'_>>, Unsupported> {
        self.trace_stage("path.grid");
        let routing = self.mounted_routing()?;
        if routing.grid.cells.is_empty() {
            return Err(Unsupported);
        }
        Ok(Some(Grid {
            bounds: routing.extents.ok_or(Unsupported)?,
            cells: &routing.grid,
        }))
    }

    fn world_enabled(&self) -> bool {
        // The enabling flag is the result of loading the world routing
        // graph. A mounted routing resource always has a parsed graph.
        self.routing.is_some()
    }

    fn graph(&self) -> Result<&Graph, Unsupported> {
        self.trace_stage("path.graph");
        Ok(&self.mounted_routing()?.graph)
    }

    fn components(&self) -> Result<&Components, Unsupported> {
        self.trace_stage("path.components");
        Ok(&self.mounted_routing()?.components)
    }

    fn waypoint_allowed(&self, [x, z]: [f32; 2]) -> Result<bool, Unsupported> {
        self.trace_stage("path.waypoint");
        if !self.inside_world(x, z, true)? {
            return Ok(false);
        }
        let mark = self
            .world_map()?
            .bounds
            .value([x.floor() as usize, z.floor() as usize]);
        if mark.is_some_and(|value| value >= 128) {
            return Ok(self.lot_containing(x, z)?.is_some());
        }
        Ok(true)
    }

    fn waypoint_blocked(&self, key: Waypoint) -> Result<bool, Unsupported> {
        self.trace_stage("path.waypoint-blocked");
        streets::waypoint_blocked(self, key)
    }

    fn exit_root(&self, key: Waypoint) -> Result<u32, Unsupported> {
        self.trace_stage("path.exit-root");
        let Some(lot) = path::waypoint_lot(self, key)? else {
            return Ok(u32::MAX);
        };
        let map = self.lot_portals(lot.id, None).ok_or(Unsupported)?;
        let portals = map.prepared(map.lot.lot_area)?;
        let Some(&index) = portals.connectivity.edge_waypoints.get(&edge_key(key)) else {
            return Ok(u32::MAX);
        };
        let root = map.exit_root(u16::from(index))?;
        Ok(if root == u16::MAX {
            u32::MAX
        } else {
            u32::from(root)
        })
    }

    fn exit_point(
        &self,
        lot: u64,
        key: Waypoint,
        world_space: bool,
    ) -> Result<Option<[f32; 2]>, Unsupported> {
        self.trace_stage("path.exit-point");
        let map = self.lot_portals(lot, None).ok_or(Unsupported)?;
        let portals = map.prepared(map.lot.lot_area)?;
        let connectivity = &portals.connectivity;
        if let Some(&index) = connectivity.edge_waypoints.get(&edge_key(key)) {
            if index >= connectivity.edge_count as u8 {
                return Ok(None);
            }
            let Some(portal) = connectivity.portal(portals.lot_area, u16::from(index)) else {
                return Ok(None);
            };
            let end = portal.ends[0];
            return Ok(Some(if world_space {
                super::world_lot_goals::lot_to_world(&portals.local_to_world, end.x, end.z)
            } else {
                [end.x, end.z]
            }));
        }
        let vertex = lot_entry::waypoint(self.graph()?, key)?;
        if !matches!(vertex.usage & 31, 2 | 21) {
            return Ok(None);
        }
        let [x, z] = lot_entry::waypoint_xz(vertex);
        Ok(Some(if world_space {
            [x, z]
        } else {
            let point = connectivity.local(PlanPoint { x, z, level: 0 });
            [point.x, point.z]
        }))
    }

    fn goal_clear(
        &self,
        lot: u64,
        point: PlanPoint,
        params: &PlanParams,
    ) -> Result<bool, Unsupported> {
        self.trace_stage("path.goal-clear");
        let cache = PortalCheckCache::new(Some(PortalParams {
            path_type: params.path_type,
            router: params.follower,
        }));
        let at = RoutePoint::at([point.x, 0.0, point.z], point.level);
        Ok(self
            .lot_footprints_at(lot, &at, 0.01, true, &cache)?
            .is_empty())
    }

    fn point_rejection(&self, [x, z]: [f32; 2], radius: f32) -> Result<u32, Unsupported> {
        self.trace_stage("path.point-rejection");
        self.world_point_rejection(0x7c, x, z, radius, f32::MAX)
    }

    fn postprocess(
        &self,
        plan: &mut PathPlan,
        start: &StartRecord,
        goal: &GoalRecord,
        flags: u32,
        adjust: bool,
        params: &PlanParams,
    ) -> Result<bool, Unsupported> {
        self.trace_stage("path.postprocess");
        postprocess::postprocess(self, plan, start, goal, flags, adjust, params)
    }

    fn portal_path(
        &self,
        lot: u64,
        call: &PlanCall<'_>,
        output: PlanOutput,
    ) -> Result<PortalPlan, Unsupported> {
        self.trace_stage("path.portals");
        let result = if let Some(world) = self.lot_portals(lot, Some(call.params.path_type)) {
            let mut connectivity = (*world.lot.connectivity).clone();
            let answer = portal_walk::walk(&world, &mut connectivity, call, output)?;
            self.world_failure()?;
            answer
        } else if self.lot(lot).is_none() {
            portal_walk::WalkResult::unavailable(call)
        } else {
            // The lot exists but its tables could not be decoded.
            return Err(Unsupported);
        };
        Ok(PortalPlan {
            answer: result.answer,
            start_index: result.start_index,
            goal_index: result.goal_index,
            used_portals: result.used_portals,
        })
    }

    fn reached_exits(
        &self,
        lot: u64,
        params: &PlanParams,
        point: PlanPoint,
        strict: bool,
    ) -> Result<BTreeSet<u32>, Unsupported> {
        self.trace_stage("path.reached-exits");
        let world = self
            .lot_portals(lot, Some(params.path_type))
            .ok_or(Unsupported)?;
        Ok(world
            .reached_exits(Some(params), point, strict)?
            .into_iter()
            .map(u32::from)
            .collect())
    }

    fn internal_passages(
        &self,
        lot: u64,
        params: &PlanParams,
        plan: &mut PathPlan,
    ) -> Result<(), Unsupported> {
        self.trace_stage("path.passages");
        let world = self
            .lot_portals(lot, Some(params.path_type))
            .ok_or(Unsupported)?;
        let cache = world.plan_cache(params);
        portal_walk::internal_passages(
            &world,
            &world.lot.connectivity,
            &cache,
            &mut plan.nodes,
            true,
        )
    }

    fn portal_object(&self, object: u64) -> Result<Option<(u32, bool)>, Unsupported> {
        self.trace_stage("path.portal-object");
        if object == 0 {
            return Ok(None);
        }
        let ocean = self.reader.ok_or(Unsupported)?.ocean_portal_owner;
        Ok(self
            .catalog(object)?
            .map(|catalog| (catalog.build_categories, Some(object) == ocean)))
    }

    fn segment_blocked(
        &self,
        from: [f32; 2],
        to: [f32; 2],
        params: &PlanParams,
        water: bool,
    ) -> Result<bool, Unsupported> {
        self.trace_stage("path.segment");
        let blockers = &self.mounted_routing()?.blockers;
        let failed_height = std::cell::Cell::new(None);
        let answer =
            blockers.segment_blocked(from, to, params, water, &self.filter.ignored, |[x, z]| {
                let height = self.terrain_height(x, z, 0);
                if height.is_err() {
                    failed_height.set(Some([x, z]));
                }
                Ok(height? > self.water_height())
            });
        #[cfg(native_stubs)]
        if answer.is_err() {
            let cause = blockers.segment_refusal(
                from,
                to,
                params,
                &self.filter.ignored,
                failed_height.get(),
            );
            self.trace_segment_refused(cause, from, to, water);
        }
        answer
    }

    fn crossing(
        &self,
        from: [f32; 2],
        to: [f32; 2],
    ) -> Result<Option<path::LotCrossing>, Unsupported> {
        self.trace_stage("path.crossing");
        path::crossing(&self.lots, from, to)
    }

    fn lot_ray(
        &self,
        lot: u64,
        from: PlanPoint,
        to: PlanPoint,
        params: &PlanParams,
        permit_obstacles: bool,
    ) -> Result<bool, Unsupported> {
        self.trace_stage("path.lot-ray");
        let (geometry, cache, [from, to]) = self.lot_segment(lot, [from, to], params)?;
        path::lot_ray(geometry, &cache, from, to, permit_obstacles, |id| {
            self.protected_obstacle(id)
        })
    }

    fn corridor_blocked(
        &self,
        lot: u64,
        from: PlanPoint,
        to: PlanPoint,
        radius: f32,
        params: &PlanParams,
    ) -> Result<bool, Unsupported> {
        self.trace_stage("path.corridor");
        let (geometry, cache, [from, to]) = self.lot_segment(lot, [from, to], params)?;
        path::corridor_blocked(geometry, &cache, from, to, radius)
    }

    fn world_ray(
        &self,
        mask: u32,
        from: [f32; 2],
        to: [f32; 2],
        step: f32,
        radius: f32,
        params: &PlanParams,
    ) -> Result<bool, Unsupported> {
        self.trace_stage("path.world-ray");
        streets::world_ray(self, mask, from, to, step, radius, params)
    }

    fn append_lot(
        &self,
        call: &PlanCall<'_>,
        cells: &[u32],
        endpoints: [[f32; 2]; 2],
        plan: &mut PathPlan,
        obstacles: Option<&mut Vec<PathObstacle>>,
    ) -> Result<bool, Unsupported> {
        self.trace_stage("path.entry");
        lot_entry::append(self, call, cells, endpoints, plan, None, obstacles)
    }

    fn lot_exits(
        &self,
        lot: Option<u64>,
        from: PlanPoint,
        to: PlanPoint,
        reachable: &BTreeSet<u32>,
        params: &PlanParams,
        options: u32,
    ) -> Result<LotExits, Unsupported> {
        self.trace_stage("path.exits");
        streets::lot_exits(self, lot, from, to, reachable, params, options)
    }

    fn closest_wps(
        &self,
        sides: &mut [LotExits; 2],
        points: [PlanPoint; 2],
        params: &PlanParams,
        options: [u32; 2],
        flags: u32,
        side: usize,
    ) -> Result<Option<Waypoint>, Unsupported> {
        self.trace_stage("path.closest-waypoints");
        streets::closest_wps(self, sides, points, params, options, flags, side)
    }

    fn same_component(&self, points: [PlanPoint; 2]) -> Result<bool, Unsupported> {
        self.trace_stage("path.same-component");
        streets::same_component(self, points)
    }

    fn lot_waypoint(&self, lot: u64) -> Result<Option<Waypoint>, Unsupported> {
        self.trace_stage("path.lot-waypoint");
        streets::lot_waypoint(self, lot)
    }

    fn waypoints(
        &self,
        from: [f32; 2],
        to: [f32; 2],
        lot: Option<u64>,
        ignore_lot: bool,
        flags: u32,
        params: &PlanParams,
        skip_ray: bool,
        limit: usize,
    ) -> Result<Vec<Waypoint>, Unsupported> {
        self.trace_stage("path.waypoints");
        streets::waypoints(
            self, from, to, lot, ignore_lot, flags, params, skip_ray, limit,
        )
    }

    fn analyze_streets(
        &self,
        data: &mut PathPlan,
        flags: u32,
        mode: u32,
        params: &PlanParams,
    ) -> Result<(), Unsupported> {
        self.trace_stage("path.streets");
        streets::analyze_streets(self, data, flags, mode, params)
    }
}

impl LotEntryWorld for SavedSearchWorld<'_> {
    fn entry_cell(&self, cell: u32) -> Result<([f32; 2], u8), Unsupported> {
        self.trace_stage("path.entry-cell");
        let grid = &self.mounted_routing()?.grid;
        Ok((grid.center(cell), grid.flags(cell)))
    }

    fn entry_lot(&self, [x, z]: [f32; 2]) -> Result<Option<&LotView>, Unsupported> {
        self.trace_stage("path.entry-lot");
        self.lot_containing(x, z)
    }

    fn entry_graph(&self) -> Result<&Graph, Unsupported> {
        PathWorld::graph(self)
    }

    fn entry_keys(&self, lot: u64, path_type: u32) -> Result<Vec<Waypoint>, Unsupported> {
        self.trace_stage("path.entry-keys");
        self.lot_portals(lot, Some(path_type))
            .ok_or(Unsupported)?
            .edge_keys()
    }

    fn entry_plan(
        &self,
        lot: u64,
        call: &PlanCall<'_>,
        output: PlanOutput,
    ) -> Result<PlanAnswer<PathPlan>, Unsupported> {
        Ok(self.portal_path(lot, call, output)?.answer)
    }
}
