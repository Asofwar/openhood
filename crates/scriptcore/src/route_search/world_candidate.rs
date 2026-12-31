//! Candidate tests through [`CandidateWorld`] in a saved world.
//!
//! The lot grids supply four room definitions (`Lot+0x298`), floor heights
//! (`Lot+0x290`) and the water surface (`Lot+0x294`). Additional sources
//! include the foundation catalog, world ponds, bridge decks and terrain
//! classes. The mounted reader can provide these through [`WorldSources`].
//! Queries that lack the required data return [`Unsupported`]. Footprint tests
//! read the lot's routing space and geometry register. See
//! `docs/scriptcore/RouteCandidateWorld.md`.

use oh_dbpf::{Package, Tgi};
use oh_formats::{lot, types, world_pond::WorldPond};

use crate::route_plan::Unsupported;

#[cfg(native_stubs)]
mod area_queries;
pub(crate) mod contours;
mod footprints;
pub(super) mod map;
mod placement;
#[cfg(native_stubs)]
pub(crate) use area_queries::{Crossing, EdgeProduct};
#[cfg(native_stubs)]
pub(crate) use placement::{lot_angle, wall_pivot, Learned, OtherAreas, Skip, Stance};
mod probe;
mod water;

pub(crate) use probe::Probe;

use super::{
    candidate::CandidateWorld, point::RoutePoint, world::SavedSearchWorld, world_lot::LotView,
};

pub(crate) fn request_cache(
    request: &crate::route_plan::SearchRequest<'_>,
) -> super::planner::portal_state::PortalCheckCache {
    filtered_cache(
        request.path_type,
        request.follower,
        request.options,
        &request.filter.leading_lists[1],
    )
}

pub(super) fn filtered_cache(
    path_type: u32,
    follower: u64,
    [primary, secondary]: [u64; 2],
    ignored: &[u64],
) -> super::planner::portal_state::PortalCheckCache {
    let mut cache = footprints::query_cache(path_type, follower);
    cache.options = Some(super::options::RouteOptions { primary, secondary });
    cache.ignored.extend_from_slice(ignored);
    cache
}

/// Off-grid region sentinel for a lookup with flag 1.
pub(super) const NO_REGION: u16 = 0xFFFF;

/// Whether the foundation at lot-local `(x, z, level)` is a fountain (kind 5),
/// or `None` if the source cannot tell.
pub(crate) type FountainTest<'a> = &'a dyn Fn(u64, [f32; 2], i32) -> Option<bool>;
/// World positions of the three routing slots of the first bridge found.
pub(crate) type BridgeTest<'a> = &'a dyn Fn(f32, f32) -> Result<Option<[[f32; 3]; 3]>, Unsupported>;
/// Terrain class for `(x, z, 0)`, or `None` if the source cannot tell.
pub(crate) type SurfaceKind<'a> = &'a dyn Fn(f32, f32) -> Option<u32>;

/// World data outside the save package. Every field may be left out.
#[derive(Clone, Copy, Default)]
pub(crate) struct WorldSources<'a> {
    pub(crate) map: Option<map::WorldMap<'a>>,
    pub(crate) fountain: Option<FountainTest<'a>>,
    /// The world ponds in index order (`World+0x100`).
    pub(crate) ponds: Option<&'a [WorldPond]>,
    /// `[World+0x5C] != 0`: the world has the bridge layer.
    pub(crate) bridge_layer: Option<bool>,
    pub(crate) bridges: Option<BridgeTest<'a>>,
    pub(crate) extents: Option<[f32; 4]>,
    pub(crate) ocean_lots: bool,
    pub(crate) surface: Option<SurfaceKind<'a>>,
}

/// The saved grids of one lot that the candidate and filter queries read.
#[derive(Clone, Debug, Default)]
pub(super) struct LotGrids {
    pub(super) id: u64,
    /// `Lot+0x17C`, `+0x180`.
    pub(super) lowest: i32,
    pub(super) highest: i32,
    /// `Lot+0x174`, `+0x178`.
    pub(super) width: u32,
    pub(super) depth: u32,
    /// Room grids of the definitions 0..=3 (`Lot+0x298`, `+0x44 + 4·kind`).
    pub(super) rooms: [Option<Vec<u8>>; 4],
    /// Floor heights (`Lot+0x290`).
    pub(super) heights: Option<Vec<u8>>,
    /// Lot water surface (`Lot+0x294`); none without the resource.
    pub(super) water: Option<Vec<u8>>,
}

fn resource(package: &Package, key: Tgi) -> Option<Vec<u8>> {
    let entry = package.entries().iter().find(|entry| entry.tgi == key)?;
    package.read(entry).ok().map(|bytes| bytes.into_owned())
}

impl LotGrids {
    /// The grids of a saved lot; `None` without a readable LDES.
    pub(super) fn read(package: &Package, id: u64) -> Option<Self> {
        let ldes = resource(
            package,
            Tgi {
                type_id: types::LDES,
                group: 0,
                instance: id,
            },
        )?;
        let desc = lot::parse_description(&ldes).ok()?;
        let [lowest, highest] = desc.level_range;
        let [width, depth] = desc.dimensions;
        Some(Self {
            id,
            lowest,
            highest,
            width,
            depth,
            rooms: std::array::from_fn(|kind| {
                resource(package, lot::rooms::definition_key(id, kind as i32))
            }),
            heights: resource(package, lot::floors::height_grid_key(id)),
            water: resource(package, lot::floors::terrain_grid_key(id)),
        })
    }

    fn layers(&self) -> u32 {
        u32::try_from(i64::from(self.highest) - i64::from(self.lowest) + 1).unwrap_or(0)
    }

    pub(super) fn room_grid(&self, kind: u32) -> Result<lot::rooms::RoomGrid<'_>, Unsupported> {
        let bytes = self
            .rooms
            .get(kind as usize)
            .and_then(Option::as_deref)
            .ok_or(Unsupported)?;
        let grid = lot::rooms::parse(bytes).map_err(|_| Unsupported)?;
        if grid.dimensions() != [self.width, self.depth, self.layers()] {
            return Err(Unsupported);
        }
        Ok(grid)
    }

    /// Largest nonnegative room of the connectivity definition, over all levels.
    pub(super) fn max_room(&self) -> Result<u16, Unsupported> {
        let grid = self.room_grid(2)?;
        let mut max = 0;
        for layer in 0..self.layers() {
            for x in 0..self.width {
                for z in 0..self.depth {
                    for sector in 0..4 {
                        let tile = [x as i32, z as i32];
                        let room = grid
                            .room_in_sector(tile, layer, sector)
                            .ok_or(Unsupported)?;
                        max = max.max(room);
                    }
                }
            }
        }
        Ok(max as u16)
    }

    /// Read definition `kind` from `lot+0x298` with flag 1. The grid returns
    /// `0xFFFF` outside its tiles or levels. The low byte of each floored
    /// coordinate identifies the tile for points inside the lot's closed
    /// bounds.
    pub(super) fn region(
        &self,
        kind: u32,
        [x, z]: [f32; 2],
        level: i32,
    ) -> Result<u16, Unsupported> {
        let grid = self.room_grid(kind)?;
        if !(0.0..=self.width as f32).contains(&x) || !(0.0..=self.depth as f32).contains(&z) {
            return Err(Unsupported);
        }
        let Ok(layer) = u32::try_from(i64::from(level) - i64::from(self.lowest)) else {
            return Ok(NO_REGION);
        };
        Ok(grid
            .room([x, z], layer)
            .map_or(NO_REGION, |room| room as u16))
    }

    /// Test whether the water surface lies above the floor inside the closed
    /// lot bounds and level range. Compare the water height at x87 precision
    /// against the floor rounded to `f32`.
    pub(super) fn water_above_floor(
        &self,
        [x, z]: [f32; 2],
        level: i32,
    ) -> Result<bool, Unsupported> {
        let inside =
            x >= 0.0 && self.width as i32 as f32 >= x && z >= 0.0 && self.depth as i32 as f32 >= z;
        if !inside || level < self.lowest || level > self.highest {
            return Ok(false);
        }
        let Some(water) = self.water.as_deref() else {
            return Ok(false);
        };
        let heights = self.heights.as_deref().ok_or(Unsupported)?;
        let heights = lot::floors::HeightGrid::parse(heights).map_err(|_| Unsupported)?;
        if heights.dimensions() != [self.width + 1, self.depth + 1, self.layers()] {
            return Err(Unsupported);
        }
        let floor = heights
            .height([x, z], (level - self.lowest) as u32)
            .ok_or(Unsupported)? as f32;
        let water = lot::floors::TerrainGrid::parse(water).map_err(|_| Unsupported)?;
        if water.dimensions() != [self.width + 1, self.depth + 1] {
            return Err(Unsupported);
        }
        let surface = water.height([x, z]).ok_or(Unsupported)?;
        // `fcompi`/`jbe`: unordered answers false.
        Ok(surface > f64::from(floor))
    }
}

/// What [`SavedSearchWorld`] keeps for the candidate and filter queries.
#[derive(Clone, Default)]
pub(crate) struct CandidateData<'a> {
    pub(super) lots: std::sync::Arc<[LotGrids]>,
    pub(super) sources: WorldSources<'a>,
    pub(super) contours: map::ContourCache,
    pub(super) placements: std::rc::Rc<placement::PlacementCache>,
    #[cfg(native_stubs)]
    pub(super) walls: std::rc::Rc<area_queries::WallCache>,
    #[cfg(native_stubs)]
    pub(super) sectors: std::rc::Rc<area_queries::SectorCache>,
    /// Answers of `placement::idle_in_slot` by object.
    #[cfg(native_stubs)]
    pub(super) idle: std::rc::Rc<placement::IdleCache>,
    /// The Sims of the world in its order.
    #[cfg(native_stubs)]
    pub(super) sims: std::rc::Rc<std::cell::OnceCell<Vec<u64>>>,
    /// Bodies of those Sims, as far as the registry places them exactly.
    #[cfg(native_stubs)]
    pub(super) bodies: std::rc::Rc<placement::BodyCache>,
    /// Answers of `diagonal_pivot`.
    #[cfg(native_stubs)]
    pub(super) pivots: std::rc::Rc<placement::PivotCache>,
    #[cfg(native_stubs)]
    pub(super) scene:
        std::cell::OnceCell<std::rc::Rc<crate::saved_native_reader::route_candidates::RouteScene>>,
}

impl<'a> SavedSearchWorld<'a> {
    /// Adds the saved lot grids of the world's lots from `package` and the
    /// outside sources. A lot whose LDES cannot be read keeps its queries
    /// unsupported.
    pub(crate) fn with_sources(
        mut self,
        package: &Package,
        lot_ids: impl IntoIterator<Item = u64>,
        sources: WorldSources<'a>,
    ) -> Self {
        self.candidate = CandidateData {
            contours: Default::default(),
            placements: Default::default(),
            #[cfg(native_stubs)]
            walls: Default::default(),
            #[cfg(native_stubs)]
            sectors: Default::default(),
            #[cfg(native_stubs)]
            idle: Default::default(),
            #[cfg(native_stubs)]
            sims: Default::default(),
            #[cfg(native_stubs)]
            bodies: Default::default(),
            #[cfg(native_stubs)]
            pivots: Default::default(),
            #[cfg(native_stubs)]
            scene: Default::default(),
            lots: lot_ids
                .into_iter()
                .filter_map(|id| LotGrids::read(package, id))
                .collect(),
            sources,
        };
        self
    }

    pub(super) fn view(&self, lot: u64) -> Result<&LotView, Unsupported> {
        self.lot(lot).ok_or(Unsupported)
    }

    pub(super) fn route_body_center(&self, object: u64) -> Result<Option<[f32; 3]>, Unsupported> {
        let Some(state) = self
            .objects
            .handle_for_guid(object)
            .and_then(|handle| self.objects.get(handle))
        else {
            return Ok(None);
        };
        if state.spatial.physics_visible_for_los.is_none() {
            return Ok(None);
        }
        #[cfg(native_stubs)]
        if let Some(reader) = self.reader {
            return reader.route_body_center(object);
        }
        Err(Unsupported)
    }

    #[cfg(native_stubs)]
    fn route_scene(
        &self,
    ) -> Result<&crate::saved_native_reader::route_candidates::RouteScene, Unsupported> {
        let reader = self.reader.ok_or(Unsupported)?;
        Ok(self
            .candidate
            .scene
            .get_or_init(|| std::rc::Rc::new(reader.route_scene())))
    }

    pub(super) fn route_first_hit(
        &self,
        start: [f32; 3],
        end: [f32; 3],
    ) -> Result<Option<(u64, [f32; 3])>, Unsupported> {
        if start == end {
            return Ok(None);
        }
        #[cfg(native_stubs)]
        if let Some(reader) = self.reader {
            return self.route_scene()?.first_hit(reader, start, end);
        }
        Err(Unsupported)
    }

    pub(super) fn grids(&self, lot: u64) -> Result<&LotGrids, Unsupported> {
        self.candidate
            .lots
            .iter()
            .find(|grids| grids.id == lot)
            .ok_or(Unsupported)
    }

    /// Transform the point's X and Z into lot coordinates.
    pub(super) fn local_xz(&self, lot: u64, point: &RoutePoint) -> Result<[f32; 2], Unsupported> {
        let [x, y, z, _] = point.position;
        let local = self.view(lot)?.local([x, y, z]);
        Ok([local.x, local.z])
    }

    /// Return the lot-local point and its nearest level with the floor test
    /// enabled (`1`).
    pub(super) fn nearest_cell(
        &self,
        lot: u64,
        point: &RoutePoint,
    ) -> Result<(super::world_lot::LotPoint, i32), Unsupported> {
        let [x, y, z, _] = point.position;
        let view = self.view(lot)?;
        let local = view.local([x, y, z]);
        Ok((local, view.nearest_level(local, true)?))
    }

    /// Return the lot-local point and its floor level with the extra floor test
    /// disabled (`0`).
    pub(super) fn floor_cell(
        &self,
        lot: u64,
        point: &RoutePoint,
    ) -> Result<(super::world_lot::LotPoint, i32), Unsupported> {
        let [x, y, z, _] = point.position;
        let view = self.view(lot)?;
        let local = view.local([x, y, z]);
        Ok((local, view.floor_level(local)?))
    }
}

impl CandidateWorld for SavedSearchWorld<'_> {
    /// Queries that name themselves keep their own stage.
    fn refused_in(&self, part: &'static str) {
        if self.last_stage() == "goal.candidate" {
            self.trace_stage(part);
        }
    }

    fn physics_raycast(
        &self,
        from: [f32; 4],
        target: u64,
        ignored: &[u64],
    ) -> Result<(bool, u64), Unsupported> {
        self.trace_stage("candidate.physics_raycast");
        if !self
            .objects
            .handle_for_guid(target)
            .and_then(|h| self.objects.get(h))
            .is_some_and(|state| {
                state.location.is_some() && state.spatial.physics_visible_for_los.is_some()
            })
        {
            return Ok((false, 0));
        }
        #[cfg(native_stubs)]
        if let Some(reader) = self.reader {
            return self.route_scene()?.to_object(
                reader,
                [from[0], from[1], from[2]],
                target,
                ignored,
            );
        }
        let _ = (from, ignored);
        Err(Unsupported)
    }

    fn lot_object_flags(
        &self,
        lot: u64,
        polygon: &[[f32; 2]; 4],
        level: i32,
    ) -> Result<Vec<u32>, Unsupported> {
        self.trace_stage("candidate.lot_objects");
        self.occupying_categories(lot, polygon, level)
    }

    #[cfg(native_stubs)]
    fn route_obstacle_at(
        &self,
        (x, z, _level): (f32, f32, i32),
        ignored: &[u64],
        owner: u64,
        path_type: u32,
    ) -> Result<bool, Unsupported> {
        use super::radial::RadialWorld;
        self.trace_stage("candidate.route_obstacle");
        self.routing.ok_or(Unsupported)?.blockers.point_blocked(
            [x, z],
            ignored,
            owner,
            path_type,
            |[px, pz]| Ok(self.floor_height_at(px, pz, 0, false)? > self.water_height()),
        )
    }

    /// Look up `(id, 0)` among the world's saved lots. Lot objects return 1
    /// from virtual slot `0x40`.
    fn lot_by_id(&self, lot_id: u64) -> Result<Option<u64>, Unsupported> {
        Ok(self.lot(lot_id).map(|lot| lot.id))
    }

    /// Read the lot's room grid at the supplied level. Definition indices above
    /// 3 exceed the table.
    fn lot_room(
        &self,
        lot: u64,
        level: i32,
        point: &RoutePoint,
        kind: u32,
    ) -> Result<u16, Unsupported> {
        if kind > 3 {
            return Err(Unsupported);
        }
        let local = self.local_xz(lot, point)?;
        self.grids(lot)?.region(kind, local, level)
    }

    fn special_lot(&self, lot: u64) -> Result<bool, Unsupported> {
        Ok(self.view(lot)?.special)
    }

    fn lot_tile_test(&self, lot: u64, point: &RoutePoint) -> Result<bool, Unsupported> {
        let [x, y, z, _] = point.position;
        self.view(lot)?.point_in_pool([x, y, z])
    }

    /// Transform X and Z to lot space and test for a fountain foundation on
    /// `level`.
    fn on_platform(&self, lot: u64, x: f32, z: f32, level: i32) -> Result<bool, Unsupported> {
        let view = self.view(lot)?;
        let local = view.local([x, 0.0, z]);
        match self.candidate.sources.fountain {
            Some(fountain) => fountain(lot, [local.x, local.z], level).ok_or(Unsupported),
            None => view.fountain(local, level),
        }
    }

    /// Read definition 3 at the nearest cell that passes the floor test.
    fn platform_id(&self, lot: u64, point: &RoutePoint) -> Result<u16, Unsupported> {
        let (local, level) = self.nearest_cell(lot, point)?;
        self.grids(lot)?.region(3, [local.x, local.z], level)
    }

    fn bridge_layer(&self) -> Result<bool, Unsupported> {
        if let Some(layer) = self.candidate.sources.bridge_layer {
            return Ok(layer);
        }
        #[cfg(native_stubs)]
        if let Some(world) = self.routing {
            return Ok(world.roads.is_some());
        }
        Err(Unsupported)
    }

    fn bridge_at(&self, x: f32, z: f32) -> Result<bool, Unsupported> {
        self.bridge_profile_at(x, z)
            .map(|profile| profile.is_some())
    }

    /// Floor on the requested level, with the fountain lift, else the terrain.
    fn terrain_height(&self, x: f32, z: f32, level: i32) -> Result<f32, Unsupported> {
        self.floor_height_at(x, z, level, false)
    }

    /// For `(x, z, 0)`, find the first pond whose quadtree contains the point
    /// and whose surface is above the ground on level 0. Skip the bridge test.
    fn pond_level_at(&self, x: f32, z: f32) -> Result<Option<f32>, Unsupported> {
        self.water_level_at(x, z, false)
    }

    /// The routing host exists while a world is loaded.
    fn routing_host_present(&self) -> Result<bool, Unsupported> {
        Ok(true)
    }

    /// The lot routing world exists while a world is loaded.
    fn lot_routing_present(&self) -> Result<bool, Unsupported> {
        Ok(true)
    }

    fn deep_water_at(&self, x: f32, z: f32) -> Result<bool, Unsupported> {
        Ok(self.world_map()?.grid.contains([x, z]))
    }

    fn deep_water_cell(&self, x: f32, _y: f32, z: f32) -> Result<u32, Unsupported> {
        Ok(self.world_map()?.grid.cell([x, z]))
    }

    fn deep_water_cell_open(&self, cell: u32, path_type: u32) -> Result<bool, Unsupported> {
        self.water_cell_open(0, cell, path_type)
    }

    fn footprints_near(
        &self,
        point: &RoutePoint,
        radius: f32,
        path_type: u32,
    ) -> Result<Option<Vec<u64>>, Unsupported> {
        self.route_footprints_near(point, radius, false, path_type)
    }

    fn footprints_between(
        &self,
        from: &RoutePoint,
        to: &RoutePoint,
        path_type: u32,
    ) -> Result<Option<Vec<u64>>, Unsupported> {
        let (lot, start, end) =
            if let Some(lot) = self.lot_containing(from.position[0], from.position[2])? {
                (lot.id, from, to)
            } else if let Some(lot) = self.lot_containing(to.position[0], to.position[2])? {
                (lot.id, to, from)
            } else {
                return Ok(None);
            };
        let cache = footprints::query_cache(path_type, 0).excepting([&self.filter.follower]);
        self.lot_footprints_between(lot, start, end, 0.0001, true, &cache)
            .map(Some)
    }

    fn footprint_id(&self, handle: u64) -> Result<u64, Unsupported> {
        self.footprint(handle)?.record.owner.ok_or(Unsupported)
    }

    fn footprint_kind(&self, handle: u64) -> Result<u32, Unsupported> {
        self.footprint(handle)?.kind()
    }

    fn footprint_flag(&self, handle: u64) -> Result<bool, Unsupported> {
        self.footprint(handle)?.obstructs()
    }

    fn footprint_owner_id(&self, handle: u64) -> Result<u64, Unsupported> {
        self.footprint(handle)?.owner()
    }

    fn footprint_owner_c0(&self, handle: u64) -> Result<bool, Unsupported> {
        Ok(!matches!(self.footprint(handle)?.record.kind, 1 | 7))
    }

    fn footprint_owner_5c(&self, handle: u64) -> Result<bool, Unsupported> {
        Ok(self.footprint(handle)?.record.kind == 1)
    }

    fn footprint_owner_traversable(&self, handle: u64) -> Result<bool, Unsupported> {
        self.footprint(handle)?.traversable()
    }

    fn footprint_owner_covers(
        &self,
        handle: u64,
        x: f32,
        z: f32,
        radius: f32,
    ) -> Result<bool, Unsupported> {
        self.footprint(handle)?.covers([x, z], radius)
    }

    fn footprint_owner_unbound(&self, handle: u64) -> Result<bool, Unsupported> {
        use oh_formats::lot_routing::GeometryData;
        match self.footprint(handle)?.record.data {
            GeometryData::Proxy { permissions, .. } => Ok(permissions == u64::MAX),
            GeometryData::Shape { .. } => Err(Unsupported),
        }
    }

    fn footprint_owner_parts(&self, handle: u64) -> Result<u32, Unsupported> {
        self.footprint(handle)?.parts()
    }

    fn footprint_owner_part_contains(
        &self,
        handle: u64,
        part: u32,
        point: [f32; 4],
    ) -> Result<bool, Unsupported> {
        self.footprint(handle)?.contains(part, point)
    }

    /// The `w` lane is approximate. OpenHood writes 0 in place of
    /// `cos·dx + cos·(w − Lot+0x19C)`. The X, Y and Z coordinates are exact.
    fn lot_local(&self, lot: u64, point: [f32; 4]) -> Result<[f32; 4], Unsupported> {
        let local = self.view(lot)?.local([point[0], point[1], point[2]]);
        Ok([local.x, local.y, local.z, 0.0])
    }

    /// Use the point's lot-local X and Z as the cell coordinates.
    fn lot_cell(&self, lot: u64, point: &RoutePoint) -> Result<[f32; 2], Unsupported> {
        self.local_xz(lot, point)
    }
}

#[cfg(test)]
pub(super) mod tests {
    use oh_world::native_objects::NativeObjects;

    use super::super::world_lot::tests::lot_package;
    use super::*;

    pub(in super::super) fn point(x: f32, y: f32, z: f32, level: i32) -> RoutePoint {
        RoutePoint::at([x, y, z], level)
    }

    #[test]
    fn footprint_queries_require_at_least_one_lot_and_distinguish_missing_tables() {
        let objects = NativeObjects::from_saved([]).unwrap();
        let package = lot_package(0.0, [0, 0]);
        let world =
            SavedSearchWorld::new(&objects, &package, [0x77], None, &|_, _| Some(0.0)).unwrap();
        let outside = point(8.0, 0.0, 9.0, 0);
        let inside = point(1.0, 5.0, 1.0, 0);
        assert_eq!(world.footprints_near(&outside, 0.1, 0), Ok(None));
        assert_eq!(world.footprints_between(&outside, &outside, 0), Ok(None));
        assert_eq!(
            world.footprints_between(&outside, &inside, 0),
            Err(Unsupported)
        );
        assert_eq!(
            world.footprints_between(&inside, &outside, 0),
            Err(Unsupported)
        );
    }

    #[test]
    fn lot_queries_read_the_saved_grids() {
        let objects = NativeObjects::from_saved([]).unwrap();
        let package = lot_package(0.0, [0, 0]);
        let ground = |x: f32, _: f32| Some(x);
        let fountain =
            |lot: u64, [x, _]: [f32; 2], level: i32| (lot == 0x77).then_some(x < 1.0 && level == 0);
        let world = SavedSearchWorld::new(&objects, &package, [0x77], None, &ground)
            .unwrap()
            .with_sources(
                &package,
                [0x77],
                WorldSources {
                    fountain: Some(&fountain),
                    bridge_layer: Some(false),
                    ..WorldSources::default()
                },
            );
        assert_eq!(world.lot_by_id(0x77), Ok(Some(0x77)));
        assert_eq!(world.lot_by_id(0x78), Ok(None));
        assert_eq!(world.special_lot(0x77), Ok(false));
        let inside = point(0.5, 5.0, 0.5, 0);
        // Definition 0 is the room grid of the package; the others are absent.
        assert_eq!(world.lot_room(0x77, 0, &inside, 0), Ok(0));
        assert_eq!(world.lot_room(0x77, 3, &inside, 0), Ok(NO_REGION));
        assert_eq!(world.lot_room(0x77, 0, &inside, 2), Err(Unsupported));
        assert_eq!(world.lot_room(0x77, 0, &inside, 4), Err(Unsupported));
        assert_eq!(world.lot_tile_test(0x77, &inside), Ok(false));
        assert_eq!(world.lot_cell(0x77, &inside), Ok([0.5, 0.5]));
        assert_eq!(
            world.lot_local(0x77, [1.0, 6.0, 2.0, 1.0]),
            Ok([1.0, 1.0, 2.0, 0.0])
        );
        assert_eq!(world.on_platform(0x77, 0.5, 0.5, 0), Ok(true));
        assert_eq!(world.on_platform(0x77, 1.5, 0.5, 0), Ok(false));
        assert_eq!(world.on_platform(0x78, 0.5, 0.5, 0), Err(Unsupported));
        assert_eq!(world.bridge_layer(), Ok(false));
        assert_eq!(world.bridge_at(1.0, 1.0), Err(Unsupported));
        assert_eq!(world.terrain_height(3.0, 0.0, 0), Ok(3.0));
        assert_eq!(world.terrain_height(3.0, 0.0, 1), Ok(3.0));
        assert_eq!(world.pond_level_at(3.0, 0.0), Err(Unsupported));
        assert_eq!(world.routing_host_present(), Ok(true));
        assert_eq!(world.lot_routing_present(), Ok(true));
        // The package has no LOT_LOCATION or physics scene.
        assert_eq!(world.footprints_near(&inside, 0.1, 0), Err(Unsupported));
        assert_eq!(world.route_first_hit([0.; 3], [1.; 3]), Err(Unsupported));
        assert_eq!(world.physics_raycast([0.0; 4], 0, &[]), Ok((false, 0)));
    }

    #[test]
    fn max_room_reads_all_levels_of_definition_two_and_skips_negative_rooms() {
        let mut grid = LotGrids::read(&lot_package(0.0, [5, 13]), 0x77).unwrap();
        assert_eq!(grid.max_room(), Err(Unsupported));
        grid.rooms[2] = grid.rooms[0].clone();
        assert_eq!(grid.max_room(), Ok(13));
        grid.rooms[2] = LotGrids::read(&lot_package(0.0, [-1, 4]), 0x77)
            .unwrap()
            .rooms[0]
            .clone();
        assert_eq!(grid.max_room(), Ok(4));
        grid.width += 1;
        assert_eq!(grid.max_room(), Err(Unsupported));
    }

    #[test]
    fn regions_follow_the_level_and_the_sector() {
        let grids = LotGrids::read(&lot_package(0.0, [7, 9]), 0x77).unwrap();
        // Tile (0, 0) holds room 7 in sector 0 of layer 0 and 9 of layer 1.
        assert_eq!(grids.region(0, [0.6, 0.2], 0), Ok(7));
        assert_eq!(grids.region(0, [0.2, 0.6], 0), Ok(0));
        assert_eq!(grids.region(0, [0.6, 0.2], 1), Ok(9));
        assert_eq!(grids.region(0, [0.6, 0.2], 2), Ok(NO_REGION));
        assert_eq!(grids.region(0, [0.6, 0.2], -1), Ok(NO_REGION));
        // The far edge lies on the next tile, off the grid.
        assert_eq!(grids.region(0, [2.0, 0.2], 0), Ok(NO_REGION));
        // Without a water surface nothing is a pool.
        assert_eq!(grids.water_above_floor([0.5, 0.5], 0), Ok(false));
    }
    #[test]
    fn ray_to_absent_object_needs_no_scene() {
        let objects = NativeObjects::from_saved([]).unwrap();
        let package = lot_package(0., [0, 0]);
        let world =
            SavedSearchWorld::new(&objects, &package, [0x77], None, &|_, _| Some(0.)).unwrap();
        assert_eq!(world.route_body_center(42), Ok(None));
        assert_eq!(world.physics_raycast([0.; 4], 42, &[]), Ok((false, 0)));
        assert_eq!(world.route_first_hit([0.; 3], [0.; 3]), Ok(None));
    }

    #[test]
    fn the_candidate_test_allows_an_empty_goal_square_on_and_off_the_lot() {
        use super::super::{
            candidate::{check, CandidateCheck, CandidateContext, LotRestriction},
            options::RouteOptions,
        };

        let objects = NativeObjects::from_saved([]).unwrap();
        let package = lot_package(0.0, [0, 0]);
        let ground = |_: f32, _: f32| Some(0.0);
        let world = SavedSearchWorld::new(&objects, &package, [0x77], None, &ground)
            .unwrap()
            .with_sources(
                &package,
                [0x77],
                WorldSources {
                    bridge_layer: Some(false),
                    ..WorldSources::default()
                },
            );
        let restriction = LotRestriction::new(&world, 0, Vec::new(), 0).unwrap();
        let context = CandidateContext {
            path_type: 0,
            options: RouteOptions::default(),
            ignored: &[],
            goal_owner: 0,
            restriction: &restriction,
            target: 0,
            raycast_offset: 0.0,
        };
        let mut recorded = 0;
        let off = point(10.0, 0.0, 10.0, 0);
        assert_eq!(
            check(
                &world,
                &context,
                &off,
                &point(12.0, 0.0, 10.0, 0),
                &mut recorded
            ),
            Ok(CandidateCheck {
                rejected: false,
                score: 1.0
            })
        );
        // On the lot the test asks for the objects of the goal square.
        let on = point(0.5, 5.0, 0.5, 0);
        assert_eq!(
            check(
                &world,
                &context,
                &on,
                &point(1.5, 5.0, 0.5, 0),
                &mut recorded
            ),
            Ok(CandidateCheck {
                rejected: false,
                score: 1.0
            })
        );
    }
}
