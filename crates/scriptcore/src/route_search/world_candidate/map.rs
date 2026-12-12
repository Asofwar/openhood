//! World routing checks at the start of a path and on streets.

use std::cell::OnceCell;

use oh_formats::{world_bounds::WorldBounds, world_routing::Graph};

use super::{
    contours::{self, Outline},
    CandidateWorld, SavedSearchWorld, Unsupported,
};
use crate::route_search::{planner::world_grid::WorldGrid, radial::RadialWorld};

#[derive(Clone, Copy)]
pub(crate) struct WorldMap<'a> {
    pub(crate) graph: &'a Graph,
    pub(crate) bounds: &'a WorldBounds,
    pub(crate) grid: &'a WorldGrid,
}

type Tile = OnceCell<Result<Outline, Unsupported>>;
pub(in crate::route_search) type ContourCache = OnceCell<Box<[Tile]>>;

impl SavedSearchWorld<'_> {
    pub(in crate::route_search) fn world_map(&self) -> Result<WorldMap<'_>, Unsupported> {
        #[cfg(native_stubs)]
        if let Some(routing) = self.routing {
            return Ok(WorldMap {
                graph: &routing.graph,
                bounds: &routing.bounds,
                grid: &routing.grid,
            });
        }
        self.candidate.sources.map.ok_or(Unsupported)
    }

    fn map_extents(&self) -> Result<[f32; 4], Unsupported> {
        #[cfg(native_stubs)]
        if let Some(extents) = self.routing.and_then(|routing| routing.extents) {
            return Ok(extents);
        }
        self.candidate.sources.extents.ok_or(Unsupported)
    }

    pub(crate) fn world_contours(&self, index: u32) -> Result<&[Vec<[f32; 2]>], Unsupported> {
        let graph = self.world_map()?.graph;
        let [x, z, _, _] = self.map_extents()?;
        let [width, height] = graph.dimensions;
        let count = width.checked_mul(height).ok_or(Unsupported)?;
        if index >= count {
            return Err(Unsupported);
        }
        let tiles = self
            .candidate
            .contours
            .get_or_init(|| (0..count).map(|_| Tile::new()).collect());
        let tile = tiles.get(index as usize).ok_or(Unsupported)?;
        tile.get_or_init(|| contours::read_contours(graph, [x, z], index))
            .as_deref()
            .map_err(|_| Unsupported)
    }

    fn in_world_obstacle(
        &self,
        [x, z]: [f32; 2],
        [min_x, min_z, _, _]: [f32; 4],
    ) -> Result<bool, Unsupported> {
        let [width, height] = self.world_map()?.graph.dimensions;
        let tx = ((f64::from(x) - f64::from(min_x)) / 32.0) as i64;
        let tz = ((f64::from(z) - f64::from(min_z)) / 32.0) as i64;
        let index = (tx as u32).wrapping_add((tz as u32).wrapping_mul(width));
        let count = width.checked_mul(height).ok_or(Unsupported)?;
        for tile in [index, index.wrapping_sub(1), index.wrapping_add(1)] {
            if tile < count
                && self
                    .world_contours(tile)?
                    .iter()
                    .any(|p| contours::covers(p, [x, z], 0.001337))
            {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn deck_accepts(&self, [x, z]: [f32; 2], height: f32) -> Result<bool, Unsupported> {
        if !self.bridge_layer()? {
            return Ok(false);
        }
        let Some(profile) = self.bridge_profile_at(x, z)? else {
            return Ok(false);
        };
        if height == f32::MAX {
            return Ok(true);
        }
        let y = self.bridge_deck_height(profile, [x, z])?;
        Ok((height - y).abs() < 0.1)
    }

    /// The graph path tests contours with a fixed tolerance, independent of
    /// the radius passed to the physics version of the query.
    pub(crate) fn world_point_routable(
        &self,
        mask: u32,
        x: f32,
        z: f32,
        radius: f32,
        height: f32,
    ) -> Result<bool, Unsupported> {
        Ok(self.world_point_rejection(mask, x, z, radius, height)? == 0)
    }

    /// Return just the first failing check. The world-path retry uses its
    /// category to decide whether to move the goal to a nearby vertex.
    pub(crate) fn world_point_rejection(
        &self,
        mask: u32,
        x: f32,
        z: f32,
        _radius: f32,
        height: f32,
    ) -> Result<u32, Unsupported> {
        let extents = self.map_extents()?;
        let [min_x, min_z, max_x, max_z] = extents;
        let extended = self.candidate.sources.ocean_lots;
        #[cfg(native_stubs)]
        let offshore = crate::route_search::planner::streets::off_world(extents, [x, z]);
        #[cfg(not(native_stubs))]
        let offshore = extended && x >= min_x && x < max_x && z > max_z && z < max_z + 2048.;
        if !offshore && self.deck_accepts([x, z], height)? {
            return Ok(0);
        }
        let lot = self.lot_containing(x, z)?.is_some();
        if mask & 0x10 != 0 {
            let top = if extended || offshore {
                max_z + 2048.
            } else {
                max_z
            };
            if !(min_x..max_x).contains(&x) || !(min_z..top).contains(&z) {
                return Ok(0x10);
            }
            let value = self
                .world_map()?
                .bounds
                .value([x.floor() as usize, z.floor() as usize]);
            if let Some(mark) = value.filter(|&mark| mark >= 128 && !lot) {
                if mask & 4 != 0 || z >= max_z || mark == 255 {
                    return Ok(0x10);
                }
                if self.ground_sample([x, z], 0, false, true, false)? > self.water_height()
                    && (crate::save_resource_scope::world_identity()
                        .ok_or(Unsupported)?
                        .world_type
                        == 4
                        || self.pond_level_at(x, z)?.is_none())
                {
                    return Ok(0x10);
                }
            }
        }
        if mask & 1 != 0 && lot {
            return Ok(1);
        }
        if offshore {
            return Ok(0);
        }
        if mask & 4 != 0
            && !lot
            && self.water_height() >= self.ground_sample([x, z], 0, false, true, false)?
        {
            return Ok(4);
        }
        if mask & 0x20 != 0 && self.water_level_at(x, z, true)?.is_some() {
            return Ok(0x20);
        }
        if mask & 2 != 0 {
            #[cfg(native_stubs)]
            if let Some(roads) = self.routing.ok_or(Unsupported)?.roads.as_ref() {
                // The road at a crossing and the two pedestrian layers have
                // distinct polygons. Reject any of the three.
                let point = [x, z];
                if roads.on_road(point) || roads.lot_edge_flags(point).contains(&true) {
                    return Ok(2);
                }
            }
            #[cfg(not(native_stubs))]
            return Err(Unsupported);
        }
        if mask & 0x40 != 0 && self.in_world_obstacle([x, z], extents)? {
            return Ok(0x40);
        }
        Ok(0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::route_search::{
        filter::FilterWorld, world_candidate::WorldSources, world_lot::tests::lot_package,
    };
    use oh_world::native_objects::NativeObjects;

    #[cfg(native_stubs)]
    #[test]
    fn the_road_test_includes_pavement_and_independent_footpaths() {
        use crate::road_network::Roads;
        use oh_formats::world_roads::{Spline, WorldRoads};
        let objects = NativeObjects::from_saved([]).unwrap();
        let package = lot_package(0., [0; 2]);
        let mut routing = crate::saved_world_routing::routing_fixture(0, false);
        routing.extents = Some([0., 0., 32., 32.]);
        let line = |z| Spline {
            points: [[0., z], [10., z], [20., z], [30., z]],
            texture_set: 0,
            flag: false,
            flag_b: false,
            flag_c: false,
            links: vec![],
        };
        routing.roads = Some(Roads::new(WorldRoads {
            roads: vec![line(8.)],
            sidewalks: vec![line(20.)],
            ..Default::default()
        }));
        let mut world =
            SavedSearchWorld::new(&objects, &package, [], None, &|_, _| Some(0.)).unwrap();
        world.routing = Some(&routing);
        let test = |mask, z| world.world_point_rejection(mask, 15., z, 0.7, f32::MAX);
        assert_eq!(test(0, 8.), Ok(0));
        assert_eq!(test(2, 8.), Ok(2));
        // The spline box includes the low edge and excludes the high one.
        assert_eq!(test(2, 2.), Ok(2));
        assert_eq!(test(2, 13.99), Ok(2));
        assert_eq!(test(2, 14.), Ok(0));
        assert_eq!(test(2, 14.01), Ok(0));
        assert_eq!(test(2, 19.), Ok(2));
        assert_eq!(test(2, 21.01), Ok(0));
    }

    fn bounds(value: u8) -> WorldBounds {
        let mut bytes: Vec<_> = [0xa5ff_0300_u32, 16, 16, 16, 16, 1, 9, 1]
            .into_iter()
            .flat_map(u32::to_le_bytes)
            .collect();
        bytes.extend([0, 0, 0, 1, value]);
        oh_formats::world_bounds::parse(&bytes).unwrap()
    }

    #[test]
    fn map_checks_world_bounds_water_codes_and_bridge_elevation() {
        let grid = WorldGrid {
            width: 2,
            height: 1,
            cells: vec![[7, 4], [127, 0]],
            ..Default::default()
        };
        let graph = Graph {
            dimensions: [1, 1],
            nodes: vec![],
        };
        let objects = NativeObjects::from_saved([]).unwrap();
        let package = lot_package(0.0, [0, 0]);
        let bridge =
            |x: f32, _: f32| Ok((x == 4.0).then_some([[0., 8., 4.], [4., 8., 4.], [8., 8., 4.]]));
        let ground = |_: f32, _: f32| Some(1.0);
        for mark in [0, 128, 255] {
            let bounds = bounds(mark);
            let mut world =
                SavedSearchWorld::new(&objects, &package, [0x77], Some(2.0), &ground).unwrap();
            world.candidate.sources = WorldSources {
                map: Some(WorldMap {
                    grid: &grid,
                    graph: &graph,
                    bounds: &bounds,
                }),
                bridge_layer: Some(true),
                bridges: Some(&bridge),
                extents: Some([0., 0., 16., 16.]),
                ponds: Some(&[]),
                ..Default::default()
            };
            assert_eq!(world.land_code(0.5, 1.0), Ok(7));
            assert_eq!(world.deep_water_cell(4.0, 200.0, 1.0), Ok(1));
            assert_eq!(world.deep_water_at(4.0, 1.0), Ok(false));
            assert_eq!(world.deep_water_cell_open(0, 0x4100), Ok(false));
            assert_eq!(world.deep_water_cell_open(0, 0x4200), Ok(true));
            assert_eq!(world.deep_water_cell_open(2, 0x4100), Err(Unsupported));
            assert_eq!(world.deep_water_cell_open(3, 0x4100), Ok(false));
            let check = |mask, x, z, y| world.world_point_routable(mask, x, z, 0.7, y);
            // A lot overrides even a full prohibition. The ocean does not.
            assert_eq!(check(0x7c, 1.0, 1.0, 0.0), Ok(true));
            assert_eq!(check(0x7c, 8.0, 7.0, 0.0), Ok(false));
            assert_eq!(check(0x58, 8.0, 7.0, 0.0), Ok(mark != 255));
            assert_eq!(check(0x58, 16.0, 7.0, 0.0), Ok(false));
            assert_eq!(check(0x7c, 4.0, 4.0, f32::MAX), Ok(true));
            assert_eq!(check(0x7c, 4.0, 4.0, 8.09), Ok(true));
            // Missing the deck tolerance resumes the normal WBND test.
            assert_eq!(check(0x7c, 4.0, 4.0, 8.11), Ok(mark == 0));
            let rejection = |mask, x, z| world.world_point_rejection(mask, x, z, 0.7, f32::MAX);
            assert_eq!(rejection(0x7c, 16., 8.), Ok(0x10));
            assert_eq!(
                rejection(0x7c, 8., 7.),
                Ok(if mark == 0 { 4 } else { 0x10 })
            );
            assert_eq!(rejection(0x7c, 4., 4.), Ok(0));
            assert_eq!(rejection(1, 1., 1.), Ok(1));
        }
    }
}
