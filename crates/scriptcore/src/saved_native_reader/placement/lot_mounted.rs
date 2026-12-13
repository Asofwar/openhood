//! Lot-local placement over saved surfaces and routing geometry.

use super::{
    lot::{facings, LotSearch, Rooms},
    mounted::{angle_step, draw_facing, Request},
    Unsupported, BRIDGES, ROUTABLE, SIDEWALKS, STREETS,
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
use oh_formats::{lot, objd, types};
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
    sim_outline: bool,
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

/// Only Sims get a fallback area without a Footprint component. A model's
/// visual bounds do not create a placement area on a lot.
fn ordinary_subject(reader: &Reader, subject: &NativeObjectState) -> Result<(), Unsupported> {
    if subject.spatial.tree
        || subject.spatial.footprint
        || reader.footprints.contains_key(&subject.guid)
        || reader.world.children(subject.guid).next().is_some()
    {
        return Err(Unsupported);
    }
    let key = subject
        .catalog
        .filter(|key| key.type_id == types::OBJD)
        .ok_or(Unsupported)?;
    let data = crate::object_factory::saved_or_catalog(key)
        .map_err(|_| Unsupported)?
        .ok_or(Unsupported)?;
    let profile = objd::parse(&data).map_err(|_| Unsupported)?;
    let ordinary = if subject.spatial.sim {
        profile.object_flags == 2 && matches!(profile.movement_flags, 0 | 0x1c)
    } else {
        subject.spatial.model
            && !subject.spatial.steering
            && !subject.spatial.effect
            && profile.object_flags == 0
            && profile.movement_flags == 0
    };
    if !ordinary
        || profile.secondary_flags != 0
        || profile.wall_placement != 0
        || !profile.wall_cutouts.is_empty()
        || profile.placement_masks != 0
        || profile.build_categories != 0
    {
        return Err(Unsupported);
    }
    Ok(())
}

fn outline([x, z]: [f32; 2], angle: f32) -> [[f32; 2]; 8] {
    let (s, c) = f64::from(angle).sin_cos();
    let (s, c) = (s as f32, c as f32);
    let mut t = 0f32;
    std::array::from_fn(|_| {
        let (v, u) = f64::from(t).sin_cos();
        t += std::f32::consts::FRAC_PI_4;
        let (u, v) = ((u * 0.25) as f32, (v * 0.25) as f32);
        [u * c + v * s + x, v * c - u * s + z]
    })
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
        ordinary_subject(reader, subject)?;
        let angle = world.placement_angle(subject.guid, lot.id, frame.heading)?;
        let base = (angle / angle_step()).round_ties_even() as i32 as u32 & 7;
        Ok(Some(Self {
            lot: lot.id,
            level,
            heading: frame.heading,
            base,
            sim_outline: subject.spatial.sim,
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
                && world.sim_placement_blocked(self.lot, &square, level, true)?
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
                if !self.sim_outline {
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
                if !lot.placement_floor(tile, level)? {
                    break;
                }
                if lot.in_pool(point, level - 1)? || lot.deck.fountain(centre, level)? {
                    return Err(Unsupported);
                }
                let shape = outline(centre, angle);
                if world.sim_placement_blocked(self.lot, &shape, level, false)? {
                    continue;
                }
                if !routable
                    || world.placement_shape_clear(self.lot, level, request.object, &shape)?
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
