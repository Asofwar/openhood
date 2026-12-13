//! Lot-local placement over saved surfaces and routing geometry.

use super::{
    lot::{facings, LotSearch, Rooms},
    mounted::{angle_step, draw_facing, Request},
    PlacementSubject, PlacementTest, Unsupported, BRIDGES, ROUTABLE, SIDEWALKS, STREETS,
};
use crate::{
    route_search::{
        world::{RouteFilter, SavedSearchWorld},
        world_candidate::WorldSources,
        world_lot::{LotPoint, LotView},
        SearchWorld,
    },
    saved_native_reader::{ground_height, Reader, READERS},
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
const LOT_FLAGS: u32 =
    2 | CHECK_TILE | 8 | ROUTABLE | ALTERNATE_AREAS | STREETS | SIDEWALKS | BRIDGES | 0x8_0000;
type Hit = ([f32; 3], f32);

struct Probe {
    position: [f32; 3],
    angle: f32,
    lift: f32,
}

pub(super) struct Placement {
    lot: u64,
    level: i32,
    heading: f32,
    base: u32,
    subject: PlacementSubject,
    tiles: LotSearch,
    rooms: Rooms,
    walls: OnceCell<Result<HashSet<[i32; 2]>, Unsupported>>,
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
    ) -> Result<Option<Self>, Unsupported> {
        let options = &request.lot;
        // The alternate area mask affects whole-tile and footprint tests.
        // An ordinary model with neither test never consults that mask.
        if request.flags & !LOT_FLAGS != 0
            || (request.flags & ALTERNATE_AREAS != 0
                && (subject.spatial.sim || request.flags & CHECK_TILE != 0))
            || options.has_ignored
            || request.initial >= 0
            || lot.houseboat
            || (options.facings != 0 && options.facings & 255 == 0)
        {
            return Err(Unsupported);
        }
        if subject.location.is_none() {
            return Ok(None);
        }
        let start = lot.local(request.start);
        let level = lot.nearest_level(start, false)?;
        if level < 0 {
            return Err(Unsupported);
        }
        let (frame, size) =
            crate::save_handles::lot_frame(package, lot.id).map_err(|_| Unsupported)?;
        let tiles = LotSearch::new(
            [start.x, start.z],
            size,
            request.direction,
            request.initial,
            options.scale,
            request.radius,
        )?;
        let corner = tiles.origin.map(|v| v as f32);
        let Some(rooms) = Rooms::new(request.flags, options.room, options.platform, |kind| {
            world.placement_room(lot.id, level, corner, kind)
        })?
        else {
            return Ok(None);
        };
        let profile = PlacementSubject::new(reader, subject.guid)?;
        let angle = world.placement_angle(subject.guid, lot.id, frame.heading)?;
        let base = (angle / angle_step()).round_ties_even() as i32 as u32 & 7;
        Ok(Some(Self {
            lot: lot.id,
            level,
            heading: frame.heading,
            base,
            subject: profile,
            tiles,
            rooms,
            walls: OnceCell::new(),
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
        while let Some(Probe {
            mut position,
            angle,
            lift,
        }) = self.next_free(request, package, handle)?
        {
            // The script may move or remove objects. The next batch reads a
            // fresh placement cache and the new routing state after a refusal.
            if validate(position, angle)? {
                position[1] += lift;
                return Ok(Some((position, angle + self.heading)));
            }
        }
        Ok(None)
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
        let level = self.level;
        let storey = i8::try_from(level).map_err(|_| Unsupported)?;
        let routable = request.flags & ROUTABLE != 0;
        for tile in &mut self.tiles {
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
                && world.sim_placement_blocked(self.lot, &square, level, true, |_| false)?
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
            for facing in facings(
                self.base,
                request.lot.facings,
                request.flags,
                draw_facing(true),
            ) {
                let angle = facing as f32 * angle_step();
                let test = PlacementTest {
                    lot: self.lot,
                    local: centre,
                    level,
                    angle,
                    ignored: &[],
                };
                if !self.subject.can_place(&world, test)? {
                    continue;
                }
                if !self.subject.sim_outline {
                    // The validator gets the unadjusted floor. The returned
                    // position includes the platform offset for plain models.
                    let lift = if lot.deck.fountain(centre, level)? {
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
                if !routable
                    || world.placement_shape_clear(
                        self.lot,
                        level,
                        request.object,
                        &test.outline(),
                    )?
                {
                    return Ok(Some(Probe {
                        position,
                        angle,
                        lift: 0.,
                    }));
                }
            }
        }
        Ok(None)
    }
}
