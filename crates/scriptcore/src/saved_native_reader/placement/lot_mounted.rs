//! Lot-local placement over saved surfaces and routing geometry.

use super::{
    depth,
    lot::{facings, LotSearch, Rooms},
    mounted::{angle_step, draw_facing, material, model_bounds, Request},
    refuse, PlacementSubject, PlacementTest, Unsupported, ALLOW_OFF_LOT, BRIDGES, ROUTABLE,
    SIDEWALKS, STREETS,
};
use crate::{
    route_search::{
        world::{RouteFilter, SavedSearchWorld},
        world_candidate::{OtherAreas, WorldSources},
        world_lot::{LotPoint, LotView},
        SearchWorld,
    },
    saved_native_reader::{ground_height, offscreen_road::slope, Reader, READERS},
};
use oh_dbpf::{Package, Tgi};
use oh_formats::{lot, types};
use oh_world::native_objects::NativeObjectState;
use std::{cell::OnceCell, collections::HashSet};

#[cfg(test)]
#[path = "lot_tests.rs"]
mod tests;

const CHECK_TILE: u32 = 4;
const ALTERNATE_AREAS: u32 = 0x40;
const MATERIAL: u32 = 0x800 | 0x1000 | 0x2_0000;
// AllowOffLot only exempts an outline from the lot bounds. A Sim octagon at
// a tile centre stays inside, and an area-free model has no outline.
const LOT_FLAGS: u32 = 2
    | CHECK_TILE
    | 8
    | ROUTABLE
    | ALTERNATE_AREAS
    | STREETS
    | SIDEWALKS
    | BRIDGES
    | ALLOW_OFF_LOT
    | 0x8_0000
    | MATERIAL
    | depth::OCEAN
    | depth::CUSTOM;
type Hit = ([f32; 3], f32);

struct Probe {
    position: [f32; 3],
    angle: f32,
    lift: f32,
}

pub(super) struct Placement {
    lot: u64,
    heading: f32,
    base: u32,
    bounds: Option<slope::Bounds>,
    subject: PlacementSubject,
    tiles: LotSearch,
    rooms: Rooms,
    walls: OnceCell<Result<HashSet<[i32; 2]>, Unsupported>>,
    /// A candidate to test again once managed code has answered its questions.
    replay: Option<Replay>,
}

/// The tile, its drawn first facing and the facing that raised a question.
struct Replay {
    tile: [i32; 2],
    start: u32,
    index: usize,
}

fn diagonals(package: &Package, id: u64, level: i32) -> Result<HashSet<[i32; 2]>, Unsupported> {
    let key = Tgi {
        type_id: types::LOT_WALL,
        group: crate::save_handles::WALL_QUERY_GRAPH_GROUP,
        instance: id,
    };
    let entry = package
        .entries()
        .iter()
        .find(|e| e.tgi == key)
        .ok_or(Unsupported)?;
    let bytes = package.read(entry).map_err(|_| Unsupported)?;
    let graph = lot::parse_walls(&bytes).map_err(|_| Unsupported)?;
    let mut tiles = HashSet::new();
    for edge in graph.edges {
        let [a, b] = edge.vertices.map(|v| &graph.vertices[&v]);
        if a.floor != level || b.floor != level {
            continue;
        }
        let [x, z] = a.position.map(|v| v.round_ties_even() as i32);
        let [u, v] = b.position.map(|v| v.round_ties_even() as i32);
        if x.abs_diff(u) == 1 && z.abs_diff(v) == 1 {
            tiles.insert([x.min(u), z.min(v)]);
        }
    }
    Ok(tiles)
}

impl Placement {
    /// Capture the search frame and reject unsupported object-specific rules.
    pub(super) fn new(
        request: &Request,
        package: &Package,
        reader: &Reader,
        subject: &NativeObjectState,
        world: &SavedSearchWorld<'_>,
        lot: &LotView,
        anchor: [f32; 3],
    ) -> Result<Option<Self>, Unsupported> {
        let options = &request.lot;
        if request.flags & depth::POND != 0 {
            return Ok(None);
        }
        // The alternate area mask affects whole-tile and footprint tests.
        // An ordinary model with neither test never consults that mask.
        if request.flags & !LOT_FLAGS != 0
            || (request.flags & ALTERNATE_AREAS != 0 && subject.spatial.sim)
            || request.initial >= 0
            || (options.facings != 0 && options.facings & 255 == 0)
        {
            return refuse("lot_options", || {
                format!(
                    "object={:016X} lot={:016X} flags={:#x} initial={} facings={:#x} sim={}",
                    subject.guid,
                    lot.id,
                    request.flags,
                    request.initial,
                    options.facings,
                    subject.spatial.sim
                )
            });
        }
        if subject.location.is_none() {
            return Ok(None);
        }
        let start = lot.local(anchor);
        let center = lot.local(request.start);
        let level = lot.nearest_level(start, false)?;
        if level < 0 {
            return refuse("lot_level", || {
                format!(
                    "object={:016X} lot={:016X} level={level}",
                    subject.guid, lot.id
                )
            });
        }
        let (frame, size) =
            crate::save_handles::lot_frame(package, lot.id).map_err(|_| Unsupported)?;
        let tiles = LotSearch::new(
            [start.x, start.z],
            [center.x, center.z],
            size,
            request.direction,
            request.initial,
            options.scale,
            request.radius,
        )?;
        let tiles = if lot.houseboat {
            tiles.on_houseboat()
        } else {
            tiles
        };
        let corner = tiles.origin.map(|v| v as f32);
        let Some(rooms) = Rooms::new(request.flags, options.room, options.platform, |kind| {
            world.placement_room(lot.id, level, corner, kind)
        })?
        else {
            return Ok(None);
        };
        let profile = PlacementSubject::new(reader, subject.guid, level)?;
        let bounds = if request.flags & (depth::OCEAN | depth::CUSTOM) != 0 {
            model_bounds(reader, subject)?
        } else {
            None
        };
        let angle = world.placement_angle(subject.guid, lot.id, frame.heading)?;
        let base = (angle / angle_step()).round_ties_even() as i32 as u32 & 7;
        Ok(Some(Self {
            lot: lot.id,
            heading: frame.heading,
            base,
            bounds,
            subject: profile,
            tiles,
            rooms,
            walls: OnceCell::new(),
            replay: None,
        }))
    }

    /// The validator sees the local facing. The returned angle is world-relative.
    pub(super) fn find(
        mut self,
        request: &Request,
        package: &Package,
        handle: u32,
        mut validate: impl FnMut([f32; 3], f32) -> Result<bool, Unsupported>,
    ) -> Result<Option<Hit>, Unsupported> {
        super::allowance::scope(|| loop {
            let probe = self.next_free(request, package, handle)?;
            // A managed overlap exception is asked without the lock; the
            // tile that raised it is then tested again.
            if super::allowance::ask() {
                continue;
            }
            let Some(Probe {
                mut position,
                angle,
                lift,
            }) = probe
            else {
                return Ok(None);
            };
            // The script may move or remove objects. The next batch reads a
            // fresh placement cache and the new routing state after a refusal.
            if material(handle, package, request.flags, position, true)?
                && validate(position, angle)?
            {
                position[1] += lift;
                return Ok(Some((position, angle + self.heading)));
            }
        })
    }

    fn next_free(
        &mut self,
        request: &Request,
        package: &Package,
        handle: u32,
    ) -> Result<Option<Probe>, Unsupported> {
        let readers = READERS.lock().map_err(|_| Unsupported)?;
        let reader = readers
            .active
            .as_ref()
            .filter(|r| r.handle == handle)
            .ok_or(Unsupported)?;
        if reader.world.handle_for_guid(request.object).is_none() {
            return Ok(None);
        }
        let ground = |x, z| ground_height(reader, package, x, z);
        let world = SavedSearchWorld::from_routing(
            reader,
            package,
            &reader.routes.cache,
            &ground,
            WorldSources::default(),
            RouteFilter::default(),
            None,
        )
        .ok_or(Unsupported)?;
        world.world_failure()?;
        let lot = world.lot(self.lot).ok_or(Unsupported)?;
        let level = self.subject.level;
        let storey = i8::try_from(level).map_err(|_| Unsupported)?;
        let routable = request.flags & ROUTABLE != 0;
        // TemporaryPlacement switches the whole-tile test to routing areas.
        let tile_areas = if request.flags & ALTERNATE_AREAS != 0 {
            OtherAreas::Routing
        } else {
            OtherAreas::Placement
        };
        while let Some((tile, resume)) = match self.replay.take() {
            Some(replay) => Some((replay.tile, Some((replay.start, replay.index)))),
            None => self.tiles.next().map(|tile| (tile, None)),
        } {
            let walls = self
                .walls
                .get_or_init(|| diagonals(package, self.lot, level))
                .as_ref()
                .map_err(|_| Unsupported)?;
            if walls.contains(&tile) {
                continue;
            }
            let [x, z] = tile.map(|v| v as f32);
            let square = [[x, z], [x + 1., z], [x + 1., z + 1.], [x, z + 1.]];
            if request.flags & CHECK_TILE != 0
                && world.sim_placement_blocked(
                    self.lot,
                    &square,
                    level,
                    true,
                    tile_areas,
                    |id| request.lot.ignored.contains(&id),
                )?
            {
                continue;
            }
            let centre = [x + 0.5, z + 0.5];
            if !self
                .rooms
                .allows(|kind| world.placement_room(self.lot, level, centre, kind))?
            {
                continue;
            }
            let point = LotPoint {
                x: centre[0],
                z: centre[1],
                y: 0.,
            };
            if routable {
                let [wx, wz] = lot.world_xz(centre);
                let route_point = [wx, lot.floor_at(point, level, true)?, wz];
                if !world.placement_centre_clear(self.lot, route_point, level)? {
                    continue;
                }
            }
            if lot.curved_pool(point, level)? {
                continue;
            }
            // The full transform used for validation and output adds the
            // origin before the sine terms, changing the rounding order.
            let position = lot.world_tile_center(tile, storey, |_| {
                unreachable!("the search only yields tiles inside the lot")
            })?;
            let sample = if request.flags & depth::CUSTOM != 0 {
                let Some(sample) = depth::Depth::probe(
                    &world,
                    [position[0], position[2]],
                    true,
                    self.bounds,
                    request.lot.depth,
                )?
                else {
                    continue;
                };
                Some(sample)
            } else {
                None
            };
            if request.flags & (MATERIAL | depth::OCEAN) == depth::OCEAN {
                if let Some(angle) =
                    depth::ocean_angle(reader, &world, position, self.bounds, true)?
                {
                    self.base = (angle / angle_step()).round_ties_even() as i32 as u32 & 7;
                }
            }
            // A tested-again tile keeps its draw and resumes at its question.
            let (start, skip) = resume.unwrap_or_else(|| (draw_facing(true), 0));
            for (index, facing) in facings(self.base, request.lot.facings, request.flags, start)
                .enumerate()
                .skip(skip)
            {
                if let Some(sample) = &sample {
                    let slot = if request.lot.facings == 0 { 0 } else { facing };
                    if !sample.fits(&world, slot)? {
                        continue;
                    }
                }
                let angle = facing as f32 * angle_step();
                let test = PlacementTest {
                    lot: self.lot,
                    local: centre,
                    angle,
                    routable,
                    off_lot: request.flags & ALLOW_OFF_LOT != 0,
                    temporary: request.flags & ALTERNATE_AREAS != 0,
                    height: 0.,
                    ignored: &request.lot.ignored,
                };
                let placed = self.subject.can_place(&world, test);
                if super::allowance::waiting() {
                    self.replay = Some(Replay { tile, start, index });
                    return Ok(None);
                }
                if !placed? {
                    continue;
                }
                // The validator gets the unadjusted floor. The returned
                // position includes the platform offset for plain models.
                let lift = if !self.subject.sim_outline && lot.deck.fountain(centre, level)? {
                    0.1875
                } else {
                    0.
                };
                return Ok(Some(Probe {
                    position,
                    angle,
                    lift,
                }));
            }
        }
        Ok(None)
    }
}
