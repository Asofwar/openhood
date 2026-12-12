//! The candidate test queries ([`CandidateWorld`]) over OpenHood's saved
//! world.
//!
//! Lot queries read the saved lot grids: the four room definitions
//! (`Lot+0x298`, `0xB499D0`), the floor heights (`Lot+0x290`) and the lot
//! water surface (`Lot+0x294`). Queries whose data lives outside the save
//! package (the foundation catalog of `0xB066E0`, the world ponds, the bridge
//! decks of `0xB793F0`, the terrain classes of `0x789890`) take it from
//! [`WorldSources`], which the caller fills from the mounted reader; a source
//! that is not given or cannot answer a point makes the query
//! [`Unsupported`]. Footprints, the physics raycast, the deep water grid,
//! the lot routing obstacles and the lot object index are not modeled and
//! keep the trait's [`Unsupported`] default. The Russian specification is the
//! "Мир проверки кандидата и фильтра" section of
//! `docs/scriptcore/RouteSearch.md`.

use oh_dbpf::{Package, Tgi};
use oh_formats::{lot, types, world_pond::WorldPond};

use crate::route_plan::Unsupported;

use super::{
    candidate::CandidateWorld, point::RoutePoint, world::SavedSearchWorld, world_lot::LotView,
};

/// `0xC05430` with flag 1 off the grid: no region.
pub(super) const NO_REGION: u16 = 0xFFFF;

/// `0xB066E0(lot, (x, z, level))`: the foundation of the lot-local point on
/// `level` is a fountain (kind 5); `None` where the source cannot tell.
pub(crate) type FountainTest<'a> = &'a dyn Fn(u64, [f32; 2], i32) -> Option<bool>;
/// `0xB793F0(x, z, 1, 0, null, null, 0)`: a bridge deck holds the point;
/// `None` where the source cannot tell.
pub(crate) type BridgeTest<'a> = &'a dyn Fn(f32, f32) -> Option<bool>;
/// `0x789890(x, z, 0)`: the terrain class; `None` where the source cannot
/// tell.
pub(crate) type SurfaceKind<'a> = &'a dyn Fn(f32, f32) -> Option<u32>;

/// World data outside the save package. Every field may be left out.
#[derive(Clone, Copy, Default)]
pub(crate) struct WorldSources<'a> {
    pub(crate) fountain: Option<FountainTest<'a>>,
    /// The world ponds in index order (`World+0x100`).
    pub(crate) ponds: Option<&'a [WorldPond]>,
    /// `[World+0x5C] != 0`: the world has the bridge layer.
    pub(crate) bridge_layer: Option<bool>,
    pub(crate) bridges: Option<BridgeTest<'a>>,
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
        (self.highest - self.lowest + 1).max(0) as u32
    }

    /// `0xB499D0(lot+0x298, &(x, z, level), kind, 1)`: the region id of
    /// definition `kind` at the lot-local point; `0xFFFF` off the grid or
    /// the levels. `0xAF9770` keeps the low byte of each floored coordinate;
    /// the callers only pass points inside the lot bounds, where that byte
    /// is the tile itself.
    pub(super) fn region(
        &self,
        kind: u32,
        [x, z]: [f32; 2],
        level: i32,
    ) -> Result<u16, Unsupported> {
        let bytes = self
            .rooms
            .get(kind as usize)
            .ok_or(Unsupported)?
            .as_deref()
            .ok_or(Unsupported)?;
        let grid = lot::rooms::parse(bytes).map_err(|_| Unsupported)?;
        if grid.dimensions() != [self.width, self.depth, self.layers()] {
            return Err(Unsupported);
        }
        if !(0.0..=self.width as f32).contains(&x) || !(0.0..=self.depth as f32).contains(&z) {
            return Err(Unsupported);
        }
        let Ok(layer) = u32::try_from(level - self.lowest) else {
            return Ok(NO_REGION);
        };
        Ok(grid
            .room([x, z], layer)
            .map_or(NO_REGION, |room| room as u16))
    }

    /// `0xAFD8B0(lot, &(x, z, level))`: inside the closed bounds and the
    /// levels, with a water surface, the water (`0xAEC0A0`, x87) lies above
    /// the floor (`0xA8DF80`, rounded to `f32`).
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
    pub(super) lots: Vec<LotGrids>,
    pub(super) sources: WorldSources<'a>,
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

    pub(super) fn grids(&self, lot: u64) -> Result<&LotGrids, Unsupported> {
        self.candidate
            .lots
            .iter()
            .find(|grids| grids.id == lot)
            .ok_or(Unsupported)
    }

    /// `0xAB88A0`: X and Z of the point in lot space.
    pub(super) fn local_xz(&self, lot: u64, point: &RoutePoint) -> Result<[f32; 2], Unsupported> {
        let [x, y, z, _] = point.position;
        let local = self.view(lot)?.local([x, y, z]);
        Ok([local.x, local.z])
    }

    /// `0xADD7A0`: the lot-local point and the nearest level with the floor
    /// test (`0xAB74C0(.., 1)`).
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

    /// `0xADD800`: the lot-local point and the floor level (`0xAB78B0(.., 0)`).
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
    /// `0xC62D40(id, 0)`: the world object with this id when it is a lot
    /// (vslot `0x40` answers 1). Every saved lot of the world is loaded.
    fn lot_by_id(&self, lot_id: u64) -> Result<Option<u64>, Unsupported> {
        Ok(self.lot(lot_id).map(|lot| lot.id))
    }

    /// `0x74BC60`: `0xB499D0` over the room grids of the lot with the level
    /// as given. Definitions past 3 read past the native table.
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

    /// `0xB06A10`: `0xB066E0` at the lot-local point (`0xAB8540`) on `level`.
    fn on_platform(&self, lot: u64, x: f32, z: f32, level: i32) -> Result<bool, Unsupported> {
        let local = self.view(lot)?.local([x, 0.0, z]);
        let fountain = self.candidate.sources.fountain.ok_or(Unsupported)?;
        fountain(lot, [local.x, local.z], level).ok_or(Unsupported)
    }

    /// Definition 3 at the cell of `0xADD7A0`.
    fn platform_id(&self, lot: u64, point: &RoutePoint) -> Result<u16, Unsupported> {
        let (local, level) = self.nearest_cell(lot, point)?;
        self.grids(lot)?.region(3, [local.x, local.z], level)
    }

    fn bridge_layer(&self) -> Result<bool, Unsupported> {
        self.candidate.sources.bridge_layer.ok_or(Unsupported)
    }

    fn bridge_at(&self, x: f32, z: f32) -> Result<bool, Unsupported> {
        let bridges = self.candidate.sources.bridges.ok_or(Unsupported)?;
        bridges(x, z).ok_or(Unsupported)
    }

    /// `0xC6A250(x, z, level, 1, 0, 0, 0, 0, 1)`: per lot of the point's
    /// bucket the floor of `level` (`0xAB8EE0`) plus the fountain lift, else
    /// the heightmap. On level 0 that is the world's ground height; the
    /// floors of other levels are not modeled.
    fn terrain_height(&self, x: f32, z: f32, level: i32) -> Result<f32, Unsupported> {
        if level != 0 {
            return Err(Unsupported);
        }
        (self.ground)(x, z).ok_or(Unsupported)
    }

    /// `0xC60E70(x, z, 0)`: the first pond (`0xB5FC40` without the bridge
    /// test) whose quadtree holds the point and whose level lies above the
    /// ground height on level 0.
    fn pond_level_at(&self, x: f32, z: f32) -> Result<Option<f32>, Unsupported> {
        let ponds = self.candidate.sources.ponds.ok_or(Unsupported)?;
        let mut ground = None;
        for pond in ponds {
            if !pond.water_at([x, z]) {
                continue;
            }
            let height = match ground {
                Some(height) => height,
                None => *ground.insert((self.ground)(x, z).ok_or(Unsupported)?),
            };
            if pond.water_level > height {
                return Ok(Some(pond.water_level));
            }
        }
        Ok(None)
    }

    /// The routing host exists while a world is loaded.
    fn routing_host_present(&self) -> Result<bool, Unsupported> {
        Ok(true)
    }

    /// The lot routing world exists while a world is loaded.
    fn lot_routing_present(&self) -> Result<bool, Unsupported> {
        Ok(true)
    }

    /// APPROXIMATE: the `w` lane of `0xAB88A0` is `cos·dx + cos·(w − Lot+0x19C)`,
    /// which OpenHood writes as 0; X, Y and Z are exact.
    fn lot_local(&self, lot: u64, point: [f32; 4]) -> Result<[f32; 4], Unsupported> {
        let local = self.view(lot)?.local([point[0], point[1], point[2]]);
        Ok([local.x, local.y, local.z, 0.0])
    }

    /// `0xADD7A0`: X and Z of the cell are the lot-local point.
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
        assert_eq!(world.terrain_height(3.0, 0.0, 1), Err(Unsupported));
        assert_eq!(world.pond_level_at(3.0, 0.0), Err(Unsupported));
        assert_eq!(world.routing_host_present(), Ok(true));
        assert_eq!(world.lot_routing_present(), Ok(true));
        // Not modeled: footprints, the raycast, the lot objects.
        assert_eq!(world.footprints_near(&inside, 0.1, 0), Err(Unsupported));
        assert_eq!(world.physics_raycast([0.0; 4], 0, &[]), Err(Unsupported));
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
    fn the_candidate_test_runs_off_the_lots_and_stops_at_lot_objects() {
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
            Err(Unsupported)
        );
    }
}
