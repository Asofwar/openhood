//! Boundary probes over the saved routing tree, placed objects and ground finishes.

use super::{
    ComponentWorld, LotConnectivity, LotPortalWorld, LotView, PortalCheckCache, Probe, Unsupported,
};
use crate::route_search::{
    candidate::CandidateWorld,
    geometry::Level,
    planner::tunnels::edges::{self, EdgeWorld, Surface},
};
use oh_dbpf::{Package, Tgi};
use oh_formats::{lot, types};
use std::{cell::OnceCell, collections::BTreeMap, sync::Arc};

type Point = [f32; 2];

/// Texture instances accepted by the lot's entrance search, in query order.
const APPROACHES: [u64; 5] = [
    0x4d7a_4dfe_feb8_18ca,
    0xbea6_6f3e_faed_4c67,
    0xe3f7_35e1_4127_adf7,
    0x2c76_61e6_7c86_740d,
    0xced3_373c_cb46_c2ce,
];

fn resource(package: &Package, key: Tgi) -> Result<Option<Vec<u8>>, Unsupported> {
    package
        .entries()
        .iter()
        .find(|e| e.tgi == key)
        .map(|entry| {
            package
                .read(entry)
                .map(|bytes| bytes.into_owned())
                .map_err(|_| Unsupported)
        })
        .transpose()
}

struct Paving {
    patterns: Option<Vec<u8>>,
    mask: Option<Vec<u8>>,
    floors: BTreeMap<u16, [u32; 4]>,
    paint: Vec<Vec<u8>>,
}

impl Paving {
    fn read(package: &Package, id: u64) -> Result<Self, Unsupported> {
        let key = |type_id, group| Tgi {
            type_id,
            group,
            instance: id,
        };
        let mut data = Self {
            patterns: resource(package, lot::floors::floor_pattern_key(id))?,
            mask: resource(package, lot::floors::floor_mask_key(id))?,
            floors: BTreeMap::new(),
            paint: Vec::new(),
        };
        let palette = resource(package, key(0x0553_ead4, 0x0093_d9d1))?;
        let layers = resource(package, key(types::LOT_TERRAIN_LAYERS, 0))?;
        if palette.is_none() && layers.is_none() {
            return Ok(data);
        }
        let table = resource(package, key(types::LOT_KEYS, 0))?.ok_or(Unsupported)?;
        let keys = lot::parse_key_table(&table).map_err(|_| Unsupported)?.keys;
        if let Some(bytes) = palette {
            for (index, entry) in
                lot::parse_floor_finish_palette(&bytes).map_err(|_| Unsupported)?
            {
                let Some(material) = keys.get(&entry.key_ordinals[0]) else {
                    continue;
                };
                data.floors.insert(
                    index,
                    [
                        material.instance as u32,
                        (material.instance >> 32) as u32,
                        material.type_id,
                        material.group,
                    ],
                );
            }
        }
        if let Some(bytes) = layers {
            let layers = lot::parse_terrain_layers(&bytes)
                .map_err(|_| Unsupported)?
                .layers;
            for instance in APPROACHES {
                let texture = Tgi {
                    type_id: types::DDS,
                    group: 0,
                    instance,
                };
                if let Some(slot) = layers
                    .iter()
                    .position(|l| keys.get(&l.texture_ref) == Some(&texture))
                {
                    let mask = key(types::LOT_TERRAIN_PAINT, 0x00d4_daa4 + slot as u32);
                    data.paint
                        .push(resource(package, mask)?.ok_or(Unsupported)?);
                }
            }
        }
        Ok(data)
    }

    fn floor(&self, tile: [i32; 2], layer: u32) -> Result<Option<Surface>, Unsupported> {
        let (Some(patterns), Some(mask)) = (&self.patterns, &self.mask) else {
            return Ok(None);
        };
        let patterns = lot::floors::PatternLayer::parse(patterns).map_err(|_| Unsupported)?;
        let Some(ids) = patterns.tile(tile.map(|n| n as u32), layer) else {
            return Ok(None);
        };
        if ids[0] == 0 || ids.iter().any(|&id| id != ids[0]) {
            return Ok(None);
        }
        let mask = lot::floors::FloorMask::parse(mask).map_err(|_| Unsupported)?;
        if mask.sectors(tile, layer) != Some(15) {
            return Ok(None);
        }
        Ok(self.floors.get(&ids[0]).copied().map(Surface::Floor))
    }

    fn sample(
        &self,
        tile: [i32; 2],
        layer: u32,
        previous: Option<Surface>,
    ) -> Result<Option<Surface>, Unsupported> {
        if !matches!(previous, Some(Surface::Paint(_))) {
            let floor = self.floor(tile, layer)?;
            if previous.is_some() {
                return Ok(floor.filter(|f| previous == Some(*f)));
            }
            if floor.is_some() {
                return Ok(floor);
            }
        }
        for (index, bytes) in self.paint.iter().enumerate() {
            let surface = Surface::Paint(index as u32);
            if previous.is_some_and(|value| value != surface) {
                continue;
            }
            let mask = lot::parse_terrain_mask(bytes).map_err(|_| Unsupported)?;
            let [x, z] = tile.map(|n| n as u32);
            let block = z as usize * mask.size[0].div_ceil(4) as usize + x as usize;
            let samples = mask.block(block).ok_or(Unsupported)?;
            if samples.iter().filter(|&&v| v > 0).count() >= 8 {
                return Ok(Some(surface));
            }
        }
        Ok(None)
    }
}

struct Boundary<'a, 'world> {
    map: &'a LotPortalWorld<'world>,
    cache: PortalCheckCache,
    level: Option<Arc<Level>>,
    paving: OnceCell<Result<Paving, Unsupported>>,
}

pub(super) fn refresh(
    map: &LotPortalWorld<'_>,
    lot: &mut LotConnectivity,
) -> Result<(), Unsupported> {
    let mut cache = PortalCheckCache::new(None);
    cache.flags = 0x100;
    lot.seed_geometry(&mut cache);
    let level = if map.has_tree(lot.ground_level()) {
        map.geometry()?.active_level(lot.ground_level(), &cache)?
    } else {
        None
    };
    edges::refresh(
        &Boundary {
            map,
            cache,
            level,
            paving: OnceCell::new(),
        },
        lot,
    )
}

impl Boundary<'_, '_> {
    fn blocked(&self, slot: u32) -> Result<bool, Unsupported> {
        let geometry = self.map.geometry()?;
        let level = self.level.as_ref().ok_or(Unsupported)?;
        let Some((entry, info)) = geometry.group_info(level, slot, &self.cache, false)? else {
            return Ok(false);
        };
        if slot as usize >= level.entries.len() {
            return Ok(matches!(info.selector, 19 | 24));
        }
        let world = self.map.world;
        let handle = world.footprint_handle(self.map.id(), entry.geometry_id)?;
        match world.footprint_kind(handle)? {
            1 | 9 | 16 | 17 | 19 | 24 | 29 => Ok(true),
            2 | 4 | 12 | 13 | 21 | 23 | 25 => world.footprint_flag(handle),
            _ => Ok(false),
        }
    }
}

fn roadside(view: &LotView, [x, z]: Point) -> Point {
    let local = view.local([x, 0., z]);
    let mut point = [local.x, local.z];
    for (coordinate, size) in point.iter_mut().zip(view.dimensions()) {
        if *coordinate < 1.0 {
            *coordinate -= 2.0;
        }
        if *coordinate > size - 1.0 {
            *coordinate += 2.0;
        }
    }
    view.world_xz(point)
}

impl EdgeWorld for Boundary<'_, '_> {
    fn size(&self) -> Result<[u32; 2], Unsupported> {
        let view = self.map.view()?;
        Ok([view.width, view.depth])
    }

    fn ground_tree(&self, level: i32) -> bool {
        self.level.as_ref().is_some_and(|l| l.floor == level)
    }

    fn occupied(&self, lot: &LotConnectivity, [lo, hi]: [Point; 2]) -> Result<bool, Unsupported> {
        #[cfg(native_stubs)]
        self.map.world.trace_stage("portals.edge_shapes");
        let level = self.level.as_ref().ok_or(Unsupported)?;
        let probe = Probe::rect(lo, hi);
        if probe.try_masks(self.map.geometry()?, level, |slot| self.blocked(slot))? {
            return Ok(true);
        }
        #[cfg(native_stubs)]
        self.map.world.trace_stage("portals.edge_objects");
        let rectangle = [lo, [lo[0], hi[1]], hi, [hi[0], lo[1]]];
        Ok(!self
            .map
            .world
            .lot_placement_ids(lot.lot_id, &rectangle, level.floor)?
            .is_empty())
    }

    fn road_flags(&self, waypoint: Point) -> Result<[bool; 2], Unsupported> {
        #[cfg(native_stubs)]
        self.map.world.trace_stage("portals.road");
        let point = roadside(self.map.view()?, waypoint);
        #[cfg(native_stubs)]
        if let Some(roads) = self.map.world.routing.and_then(|r| r.roads.as_ref()) {
            return Ok(roads.lot_edge_flags(point));
        }
        let _ = point;
        Err(Unsupported)
    }

    fn anchor(&self, level: i32) -> Result<Option<Point>, Unsupported> {
        #[cfg(native_stubs)]
        self.map.world.trace_stage("portals.entrance");
        let world = self.map.world;
        let lot_id = self.map.id();
        #[cfg(native_stubs)]
        if let Some(reader) = world.reader {
            let entrance = reader.portal_edits.entrance(lot_id);
            if entrance.enabled {
                return Ok(Some([entrance.point[0], entrance.point[2]]));
            }
        }
        if world.grids(lot_id)?.water.is_none() {
            return Ok(None);
        }
        let [w, d] = self.size()?.map(|n| n as f32);
        let polygon = [[0., 0.], [0., d], [w, d], [w, 0.]];
        for floor in [level, level + 1] {
            for object in world.lot_placement_ids(lot_id, &polygon, floor)? {
                let Some(metadata) = world.catalog(object)? else {
                    continue;
                };
                if metadata.object_flags & (1 << 21) == 0 {
                    continue;
                }
                if let Some(location) = world
                    .objects
                    .handle_for_guid(object)
                    .and_then(|h| world.objects.get(h))
                    .and_then(|state| state.location)
                {
                    return Ok(Some([location.x, location.z]));
                }
                break;
            }
        }
        Ok(None)
    }

    fn paving(
        &self,
        tile: [i32; 2],
        level: i32,
        previous: Option<Surface>,
    ) -> Result<Option<Surface>, Unsupported> {
        #[cfg(native_stubs)]
        self.map.world.trace_stage("portals.edge_ground");
        let id = self.map.id();
        let grids = self.map.world.grids(id)?;
        if grids.heights.is_none() {
            return Ok(None);
        }
        let Some(layer) = self.map.view()?.layer(level) else {
            return Ok(None);
        };
        let data = self
            .paving
            .get_or_init(|| Paving::read(self.map.world.package, id));
        data.as_ref()
            .map_err(|_| Unsupported)?
            .sample(tile, layer, previous)
    }
}

#[cfg(test)]
mod tests;
