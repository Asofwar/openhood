//! Populate the water grid from a mounted package before managed route calls.

use std::collections::HashMap;

use anyhow::{ensure, Context, Result};
use oh_formats::{objd, types};

use super::{bounds, shore::Coast, water::WaterMap, WorldGrid};
use crate::{
    footprints,
    object_factory::catalog_resource,
    route_plan::Unsupported,
    route_search::{height::bridge, world::SavedSearchWorld, world_lot::LotView},
    saved_native_reader::footprints::ObjectFootprint,
    saved_world_objects::world_layers,
    saved_world_routing::SavedWorldRouting,
    world_name::WorldIdentity,
};

/// Limit the repeated metre probes to lots crossing the same routing tile.
struct Lots<'a> {
    origin: [f32; 2],
    width: usize,
    tiles: Vec<Vec<&'a LotView>>,
}

impl<'a> Lots<'a> {
    fn new(lots: &'a [LotView], extents: [f32; 4], dimensions: [u32; 2]) -> Self {
        let [width, height] = dimensions.map(|n| n as usize);
        let mut result = Self {
            origin: [extents[0], extents[1]],
            width,
            tiles: vec![Vec::new(); width * height],
        };
        for lot in lots {
            let [x0, z0, x1, z1] = bounds(&lot.corners()).unwrap();
            // Pad the broad phase for rounding in the inverse rotation.
            let [left, top] = result.tile([x0 - 0.01, z0 - 0.01]);
            let [right, bottom] = result.tile([x1 + 0.01, z1 + 0.01]);
            for z in top..=bottom.min(height - 1) {
                for x in left..=right.min(width - 1) {
                    result.tiles[z * width + x].push(lot);
                }
            }
        }
        result
    }

    fn tile(&self, point: [f32; 2]) -> [usize; 2] {
        [0, 1].map(|i| ((point[i] - self.origin[i]) / 32.) as usize)
    }

    fn contains(&self, point: [f32; 2]) -> bool {
        let [x, z] = self.tile(point);
        x < self.width
            && self.tiles.get(z * self.width + x).is_some_and(|lots| {
                lots.iter()
                    .any(|lot| lot.contains(lot.local([point[0], 0., point[1]])))
            })
    }
}

/// The land graph stays readable until every shoreline probe succeeds.
pub(crate) struct PreparedGrid {
    grid: WorldGrid,
    usage: Vec<(usize, u16)>,
}

impl PreparedGrid {
    pub(crate) fn publish(self, routing: &mut SavedWorldRouting) {
        for (index, usage) in self.usage {
            routing.graph.nodes[index].usage = usage;
        }
        routing.grid = self.grid;
    }
}

impl WorldGrid {
    #[cfg(native_stubs)]
    /// In addition to world waypoints, land cells have a local shore
    /// inside a lot. Use the first eligible neighbour per land cell.
    fn internal_shores(
        &mut self,
        world: &SavedSearchWorld<'_>,
        coast: &Coast<'_>,
    ) -> Result<(), Unsupported> {
        let width = self.width as i32;
        let mut links = std::collections::BTreeMap::<u64, Vec<(u32, u32)>>::new();
        for (i, &[region, flags]) in self.cells.iter().enumerate() {
            if region != 0 || flags & 1 == 0 {
                continue;
            }
            let land = i as u32;
            let [x, z] = self.center(land);
            if !(coast.on_lot)([x, z]) {
                continue;
            }
            let Some(lot) = world.lot_containing(x, z)? else {
                continue;
            };
            if lot.id == 0 {
                continue;
            }

            for offset in [-width, -1, 1, width] {
                let water = land.wrapping_add_signed(offset);
                if self.flags(water) & 1 == 0 || matches!(self.region(water), 0 | 127) {
                    continue;
                }
                let p @ [u, v] = self.center(water);
                if !world
                    .lot_containing(u, v)?
                    .is_some_and(|other| other.id == lot.id)
                {
                    continue;
                }
                let h = world.ground_sample([x, z], 0, true, false, true)?;
                let level = world.ground_sample([u, v], 0, true, false, true)?;
                if level <= h - 1.
                    || level >= coast.sea && !(coast.pond)(p)?
                    || !(coast.can_wade)(p)?
                {
                    continue;
                }
                links.entry(lot.id).or_default().push((land, water));
                break;
            }
        }
        self.lot_shores = Some(links);
        Ok(())
    }

    pub(crate) fn build(
        world: &SavedSearchWorld<'_>,
        identity: WorldIdentity,
    ) -> Result<PreparedGrid> {
        ensure!(
            identity.name != 0x0859_db48,
            "missing world-specific water exclusion outline"
        );
        let routing = world.routing.context("missing world routing data")?;
        let water = WaterMap {
            extents: routing.extents.context("missing water routing extents")?,
            sea: routing.sea_level.unwrap_or(-100.),
            heights: &routing.heightmap,
            bounds: &routing.bounds,
        };
        let lots = Lots::new(&world.lots, water.extents, routing.graph.dimensions);
        let footprint = |id, point| {
            let reader = world.reader.ok_or(Unsupported)?;
            bridge::footprint_holds(world.objects, &reader.footprints, id, point)
        };
        let low = if let Some(roads) = &routing.roads {
            roads
                .low_bridges(
                    25.,
                    |id| bridge::routing_slots(world.objects, id),
                    |point, _| {
                        let top = world.surface_sample(point, 0, true, false, false)?.height;
                        let below = world.surface_sample(point, 0, false, false, false)?.height;
                        Ok((top, f64::from(below)))
                    },
                )
                .map_err(|_| anyhow::anyhow!("cannot resolve bridge clearance for water routing"))?
        } else {
            Vec::new()
        };
        let on_lot = |p| lots.contains(p);
        let mut grid = water
            .scan(
                on_lot,
                |[x, z]| Ok(world.water_level_at(x, z, false)?.is_some()),
                |point| {
                    for deck in &low {
                        if deck.holds(point, |id| footprint(id, point))? {
                            return Ok(true);
                        }
                    }
                    Ok(false)
                },
            )
            .map_err(|_| anyhow::anyhow!("cannot sample water routing coverage"))?;
        grid.widen();
        grid.exclude_objects(world, water.extents)?;
        grid.label_regions();
        grid.prepare_layers();
        for lot in world.lots.iter().filter(|lot| !lot.special) {
            grid.mark_boundary(&lot.corners());
        }
        for bounds in routing.blockers.shore_bounds(None) {
            grid.block_bounds(bounds);
        }
        for (lot, key, mask, outline) in routing.blockers.outlines() {
            grid.mark_outline(lot, key, mask, outline);
        }
        let coast = Coast {
            sea: water.sea,
            on_lot: &on_lot,
            ground: &|point| {
                if !water.covers(point) {
                    return Ok(-100.);
                }
                routing.terrain.height(point[0], point[1]).map(|h| h as f32)
            },
            pond: &|[x, z]| Ok(world.water_level_at(x, z, true)?.is_some()),
            can_wade: &|p| {
                water.wading(p, identity.world_type, on_lot(p), || {
                    Ok(routing.terrain.normal(p[0], p[1])?[1])
                })
            },
        };
        let usage = grid
            .connect(&routing.graph, &coast, |i| {
                routing.components.key(&routing.graph, i)
            })
            .map_err(|Unsupported| anyhow::anyhow!("cannot link water routes to the land graph"))?;
        // A missing local water sample only invalidates swimming queries.
        #[cfg(native_stubs)]
        if grid.internal_shores(world, &coast).is_err() {
            grid.lot_shores = None;
        }
        Ok(PreparedGrid { grid, usage })
    }

    fn exclude_objects(&mut self, world: &SavedSearchWorld<'_>, extents: [f32; 4]) -> Result<()> {
        let layers = world_layers(world.package)?;
        let mut catalog = HashMap::new();
        for obj in world
            .objects
            .iter()
            .filter(|obj| layers.contains(&obj.group) && obj.spatial.footprint)
        {
            let Some(key) = obj.catalog.filter(|key| key.type_id == types::OBJD) else {
                continue;
            };
            let eligible = match catalog.entry(key) {
                std::collections::hash_map::Entry::Occupied(e) => *e.get(),
                std::collections::hash_map::Entry::Vacant(e) => {
                    let eligible = catalog_resource(key)?
                        .map(|data| objd::catalog_blocks_water(&data))
                        .transpose()
                        .with_context(|| format!("read water routing flags of {key}"))?
                        .unwrap_or(false);
                    *e.insert(eligible)
                }
            };
            if !eligible {
                continue;
            }
            let reader = world.reader.context("missing water routing objects")?;
            let loaded;
            let state = match reader.footprints.get(&obj.guid) {
                Some(ObjectFootprint::Loaded(state)) => state,
                Some(ObjectFootprint::Saved(saved)) => {
                    loaded = footprints::load(saved.clone())?.with_context(|| {
                        format!("invalid water footprint for {:016X}", obj.guid)
                    })?;
                    &loaded
                }
                _ => anyhow::bail!("missing saved water footprint for {:016X}", obj.guid),
            };
            for outline in state.routing_outlines(false) {
                let pose = world.objects.transform_pose(obj.guid).with_context(|| {
                    format!("unresolved water obstacle pose for {:016X}", obj.guid)
                })?;
                let points: Vec<_> = outline
                    .iter()
                    .map(|&[x, z]| {
                        let [x, _, z] = pose.transform_point([x, 0., z]);
                        [x, z]
                    })
                    .collect();
                self.exclude(extents, &points);
            }
        }
        Ok(())
    }
}
