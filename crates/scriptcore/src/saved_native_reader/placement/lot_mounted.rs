//! Lot-local placement over saved surfaces and routing geometry.

use super::{
    count_rejected, depth, level_text,
    lot::{facings, LotSearch, Rooms},
    mounted::{angle_step, draw_facing, model_bounds, Request},
    options::{
        IGNORE_DISCOURAGED, IN_FRONT_OF_DOORS, IN_SEA, PLATFORM_WALLS, STAIR_LANDINGS, TEMPORARY,
        TUNNELS,
    },
    refuse, trace_rejected, PlacementSubject, PlacementTest, Rejected, SearchLog, Step,
    Unsupported, ALLOW_OFF_LOT, BRIDGES, ROUTABLE, SIDEWALKS, STREETS,
};
use crate::{
    roof_volumes::outline::Roofs,
    route_search::{
        height::foundation::sector_mask,
        world::{RouteFilter, SavedSearchWorld},
        world_candidate::{Learned, OtherAreas, WorldSources},
        world_lot::{LotPoint, LotView},
        SearchWorld,
    },
    saved_native_reader::{
        ground_height, offscreen_road::slope, rooms::terrain_surface::Filter, Reader, READERS,
    },
};
use oh_dbpf::{Package, Tgi};
use oh_formats::{lot, types};
use oh_world::native_objects::NativeObjectState;
use std::{cell::OnceCell, collections::HashSet};

#[cfg(test)]
#[path = "lot_tests.rs"]
pub(in crate::saved_native_reader) mod tests;

/// MustHaveLineOfSightToCenter.
const IN_SIGHT: u32 = 1;
const STAY_IN_ROOM: u32 = 2;
const CHECK_TILE: u32 = 4;
/// AllowPlacementInRoofs.
const IN_ROOFS: u32 = 0x20;
const MATERIAL: u32 = 0x800 | 0x1000 | 0x2_0000;
// AllowOffLot only exempts an outline from the lot bounds. A Sim octagon at
// a tile centre stays inside, and an area-free model has no outline.
const LOT_FLAGS: u32 = IN_SIGHT
    | STAY_IN_ROOM
    | CHECK_TILE
    | 8
    | ROUTABLE
    | IN_ROOFS
    | TEMPORARY
    | STREETS
    | SIDEWALKS
    | BRIDGES
    | ALLOW_OFF_LOT
    | 0x8_0000
    | MATERIAL
    | depth::OCEAN
    | depth::CUSTOM
    | IGNORE_DISCOURAGED
    | STAIR_LANDINGS
    | IN_SEA
    | IGNORED;
/// The lot search passes these bits to none of its checks, so its outline
/// test behaves as if they were clear. ForceSameDirection and AllowOnSlopes
/// matter only off the lot.
const IGNORED: u32 = IN_FRONT_OF_DOORS | TUNNELS | 0x4000 | PLATFORM_WALLS | 0x20_0000;
/// The walls that separate rooms of definition 2. The sight test reads this
/// graph, not the one of the diagonal walls.
const ROOM_WALLS: u32 = 0x002e_7b1c;
type Hit = ([f32; 3], f32);
type Line = [[f32; 2]; 2];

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
    /// The level under the anchor.
    level: i32,
    /// The search starts in a pool below ground and may leave its room.
    from_pool: bool,
    /// Diagonal walls of the start level and of the level above it.
    walls: [OnceCell<Result<HashSet<[i32; 2]>, Unsupported>>; 2],
    /// The exact start point on the lot.
    eye: [f32; 2],
    /// Walls of the start level that can hide a candidate from the start.
    screens: OnceCell<Result<Vec<Line>, Unsupported>>,
    /// A candidate to test again once managed code has answered its questions.
    replay: Option<Replay>,
    /// What one search reads of the lot and its objects.
    learned: Learned,
    roofs: Option<Roofs>,
    /// Tiles taken from the search so far, for the trace.
    tried: u32,
    rejected: Rejected,
}

/// The tile, its drawn first facing and the facing that raised a question.
struct Replay {
    tile: [i32; 2],
    start: u32,
    index: usize,
}

fn wall_graph(package: &Package, id: u64, group: u32) -> Result<lot::Walls, Unsupported> {
    let key = Tgi {
        type_id: types::LOT_WALL,
        group,
        instance: id,
    };
    let entry = package
        .entries()
        .iter()
        .find(|e| e.tgi == key)
        .ok_or(Unsupported)?;
    let bytes = package.read(entry).map_err(|_| Unsupported)?;
    lot::parse_walls(&bytes).map_err(|_| Unsupported)
}

/// The walls of a level that block the sight. A wall counts for the level
/// of its first end.
fn screens(package: &Package, id: u64, level: i32) -> Result<Vec<Line>, Unsupported> {
    let graph = wall_graph(package, id, ROOM_WALLS)?;
    let ends = graph
        .edges
        .iter()
        .map(|e| e.vertices.map(|v| &graph.vertices[&v]));
    Ok(ends
        .filter(|[first, _]| first.floor == level)
        .map(|ends| ends.map(|end| end.position))
        .collect())
}

fn diagonals(package: &Package, id: u64, level: i32) -> Result<HashSet<[i32; 2]>, Unsupported> {
    let graph = wall_graph(package, id, crate::save_handles::WALL_QUERY_GRAPH_GROUP)?;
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
        let about = |level: Option<i32>| {
            move || {
                format!(
                    "object={:016X} flags={:#x} start={:?} lot={:016X} level={} candidates=0",
                    subject.guid,
                    request.flags,
                    request.start,
                    lot.id,
                    level_text(level)
                )
            }
        };
        if request.flags & depth::POND != 0 {
            count_rejected("lot_for_pond");
            return Ok(None);
        }
        if request.flags & !LOT_FLAGS != 0 || (options.facings != 0 && options.facings & 255 == 0) {
            return refuse("lot_options", || {
                format!(
                    "object={:016X} lot={:016X} flags={:#x} initial={} facings={:#x}",
                    subject.guid, lot.id, request.flags, request.initial, options.facings
                )
            });
        }
        if subject.location.is_none() {
            count_rejected("object_no_location");
            return Ok(None);
        }
        let start = lot.local(anchor);
        let center = lot.local(request.start);
        let level = Step::LotStartLevel.named(lot.nearest_level(start, false), about(None))?;
        let at = Some(level);
        let (frame, size) = Step::LotFrame.named(
            crate::save_handles::lot_frame(package, lot.id).map_err(|_| Unsupported),
            about(at),
        )?;
        let tiles = LotSearch::new(
            [start.x, start.z],
            [center.x, center.z],
            size,
            request.direction,
            request.initial,
            options.scale,
            request.radius,
        );
        let tiles = Step::LotTiles.named(tiles, about(at))?;
        let tiles = if lot.houseboat {
            tiles.on_houseboat()
        } else {
            tiles
        };
        let corner = tiles.origin.map(|v| v as f32);
        let rooms = Rooms::new(request.flags, options.room, options.platform, |kind| {
            world.placement_room(lot.id, level, corner, kind)
        });
        let Some(rooms) = Step::LotStartRoom.named(rooms, about(at))? else {
            count_rejected("lot_start_room");
            return Ok(None);
        };
        let from_pool = if level < 0 && request.flags & STAY_IN_ROOM == 0 {
            // The original asks for the pool kind alone, without fountains.
            let sector = sector_mask([0.; 2]);
            let kind = lot.deck.sector_material(tiles.origin, level, sector, false);
            Step::LotLevelFloor.named(kind, about(at))? == Some(3)
        } else {
            false
        };
        // The subject's own rules name themselves. No catalog rule tells the
        // ground floor from the levels below it.
        let profile = Step::LotSubject.covering(
            || PlacementSubject::new(reader, subject.guid, level),
            about(at),
        )?;
        let bounds = if request.flags & (depth::OCEAN | depth::CUSTOM) != 0 {
            Step::LotBounds.named(model_bounds(reader, subject), about(at))?
        } else {
            None
        };
        let angle = world.placement_angle(subject.guid, lot.id, frame.heading);
        let angle = Step::LotAngle.named(angle, about(at))?;
        let base = (angle / angle_step()).round_ties_even() as i32 as u32 & 7;
        Ok(Some(Self {
            lot: lot.id,
            heading: frame.heading,
            base,
            bounds,
            subject: profile,
            tiles,
            rooms,
            level,
            from_pool,
            walls: Default::default(),
            eye: [start.x, start.z],
            screens: OnceCell::new(),
            replay: None,
            learned: Learned::default(),
            roofs: None,
            tried: 0,
            rejected: Rejected::default(),
        }))
    }

    /// The validator sees the local facing. The returned angle is world-relative.
    pub(super) fn find(
        mut self,
        request: &Request,
        package: &Package,
        handle: u32,
        log: &SearchLog,
        validate: impl FnMut([f32; 3], f32) -> Result<bool, Unsupported>,
    ) -> Result<Option<Hit>, Unsupported> {
        let result = self.search(request, package, handle, validate);
        log.level.set(Some(self.level));
        log.absorb(self.tried, &self.rejected);
        result
    }

    fn search(
        &mut self,
        request: &Request,
        package: &Package,
        handle: u32,
        mut validate: impl FnMut([f32; 3], f32) -> Result<bool, Unsupported>,
    ) -> Result<Option<Hit>, Unsupported> {
        super::allowance::scope(|| loop {
            let mut rejected = std::mem::take(&mut self.rejected);
            let probe = rejected.during(|| self.next_free(request, package, handle));
            self.rejected = rejected;
            let probe = probe?;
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
            // The script may move or remove objects. The next batch reads the
            // new routing state, and the placements again if they changed.
            let about = || format!("{} candidates={}", self.about(request), self.tried);
            if Step::LotValidator.named(validate(position, angle), about)? {
                position[1] += lift;
                return Ok(Some((position, angle + self.heading)));
            } else {
                self.rejected.count("script");
            }
        })
    }

    /// The inputs of the search for the line that names a refusing step.
    fn about(&self, request: &Request) -> String {
        format!(
            "object={:016X} flags={:#x} start={:?} lot={:016X} level={}",
            request.object, request.flags, request.start, self.lot, self.level
        )
    }

    fn next_free(
        &mut self,
        request: &Request,
        package: &Package,
        handle: u32,
    ) -> Result<Option<Probe>, Unsupported> {
        let tried = std::cell::Cell::new(self.tried);
        let (object, flags, start) = (request.object, request.flags, request.start);
        let (id, base) = (self.lot, self.level);
        let about = || {
            format!(
                "object={object:016X} flags={flags:#x} start={start:?} lot={id:016X} level={base} candidates={}",
                tried.get()
            )
        };
        let readers = Step::LotReaderLock.named(READERS.lock().map_err(|_| Unsupported), about)?;
        let reader = Step::LotNoReader.named(readers.active.as_ref().ok_or(Unsupported), about)?;
        let reader = Step::LotReaderChanged.named(
            Some(reader)
                .filter(|r| r.handle == handle)
                .ok_or(Unsupported),
            about,
        )?;
        if reader.world.handle_for_guid(request.object).is_none() {
            count_rejected("object_missing");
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
        .ok_or(Unsupported);
        let mut world = Step::LotMap.named(world, about)?;
        world.share(&mut self.learned);
        let world = world;
        Step::LotFailure.named(world.world_failure(), about)?;
        let lot = Step::LotMissing.named(world.lot(self.lot).ok_or(Unsupported), about)?;
        let routable = request.flags & ROUTABLE != 0;
        let material = Filter::from_options(request.flags);
        // TemporaryPlacement switches the whole-tile test to routing areas.
        let tile_areas = if request.flags & TEMPORARY != 0 {
            OtherAreas::Routing
        } else {
            OtherAreas::Placement
        };
        let [width, depth] = lot.dimensions().map(|side| side as u32);
        while let Some((tile, resume)) = match self.replay.take() {
            Some(replay) => Some((replay.tile, Some((replay.start, replay.index)))),
            None => self.tiles.next().map(|tile| {
                // A tile tested again was counted when it was drawn.
                self.tried += 1;
                (tile, None)
            }),
        } {
            tried.set(self.tried);
            // From a pool a tile without a floor below ground is tested one
            // level up, usually beside the pool.
            let raised = self.from_pool
                && !Step::LotLevelFloor.named(lot.floor_in_sectors(tile, base, 15), about)?;
            let level = base + i32::from(raised);
            self.subject.level = level;
            let rejected = || format!("{} tile={tile:?} at_level={level}", about());
            let storey =
                Step::LotStorey.named(i8::try_from(level).map_err(|_| Unsupported), about)?;
            let walls = self.walls[usize::from(raised)]
                .get_or_init(|| diagonals(package, self.lot, level))
                .as_ref()
                .map_err(|_| Unsupported);
            let walls = Step::LotWalls.named(walls, about)?;
            if walls.contains(&tile) {
                trace_rejected("tile_diagonal_wall", rejected);
                continue;
            }
            let [x, z] = tile.map(|v| v as f32);
            let square = [[x, z], [x + 1., z], [x + 1., z + 1.], [x, z + 1.]];
            if request.flags & CHECK_TILE != 0
                && Step::LotTileBlocked.named(
                    world.sim_placement_blocked(self.lot, &square, level, true, tile_areas, |id| {
                        request.lot.ignored.contains(&id)
                    }),
                    about,
                )?
            {
                trace_rejected("tile_occupied", rejected);
                continue;
            }
            let centre = [x + 0.5, z + 0.5];
            // The sight line keeps the start level, even for a raised tile.
            if request.flags & IN_SIGHT != 0 {
                let screens = self
                    .screens
                    .get_or_init(|| screens(package, self.lot, base))
                    .as_ref()
                    .map_err(|_| Unsupported);
                let line = [self.eye, centre];
                let hidden = Step::LotSight
                    .named(screens, about)?
                    .iter()
                    .any(|wall| crate::save_handles::segment_crosses_wall(line, *wall));
                if hidden {
                    trace_rejected("tile_out_of_sight", rejected);
                    continue;
                }
            }
            let allowed = self
                .rooms
                .allows(|kind| world.placement_room(self.lot, level, centre, kind));
            if !Step::LotRoom.named(allowed, about)? {
                trace_rejected("tile_other_room", rejected);
                continue;
            }
            let point = LotPoint {
                x: centre[0],
                z: centre[1],
                y: 0.,
            };
            if routable {
                let [wx, wz] = lot.world_xz(centre);
                let floor = Step::LotFloor.named(lot.floor_at(point, level, true), about)?;
                let clear = world.placement_centre_clear(self.lot, [wx, floor, wz], level);
                if !Step::LotCentreClear.named(clear, about)? {
                    trace_rejected("tile_centre_blocked", rejected);
                    continue;
                }
            }
            // A roof piece of the candidate's own level covers the tile.
            // Below ground there are none.
            if level >= 0 && request.flags & IN_ROOFS == 0 {
                let read = || Roofs::read(package, self.lot, [width, depth]);
                let covered = match &mut self.roofs {
                    Some(roofs) => Ok(roofs),
                    none => read().map(|roofs| none.insert(roofs)),
                }
                .map(|roofs| roofs.covers(package, centre, level, true))
                .map_err(|_| Unsupported);
                if Step::LotRoof.named(covered, about)? {
                    trace_rejected("tile_under_roof", rejected);
                    continue;
                }
            }
            // The ground decides before the object is turned, so a script
            // hears nothing about a tile without the material. Ground that
            // cannot be read refuses only a tile that passes all the rest.
            let ground = material.map_or(Ok(true), |filter| {
                filter.allows_tile(reader, package, self.lot, tile, level)
            });
            let ground = ground.map_err(|_| Unsupported);
            if matches!(ground, Ok(false)) {
                count_rejected("material");
                continue;
            }
            // The full transform used for validation and output adds the
            // origin before the sine terms, changing the rounding order.
            let position = lot.world_tile_center(tile, storey, |_| {
                unreachable!("the search only yields tiles inside the lot")
            });
            let position = Step::LotTileCentre.named(position, about)?;
            let sample = if request.flags & depth::CUSTOM != 0 {
                let probe = depth::Depth::probe(
                    &world,
                    [position[0], position[2]],
                    true,
                    self.bounds,
                    request.lot.depth,
                );
                let Some(sample) = Step::LotDepth.named(probe, about)? else {
                    trace_rejected("tile_depth", rejected);
                    continue;
                };
                Some(sample)
            } else {
                None
            };
            if request.flags & (MATERIAL | depth::OCEAN) == depth::OCEAN {
                let ocean = depth::ocean_angle(reader, &world, position, self.bounds, true);
                if let Some(angle) = Step::LotOcean.named(ocean, about)? {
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
                    if !Step::LotDepthFit.named(sample.fits(&world, slot), about)? {
                        trace_rejected("tile_depth_fit", rejected);
                        continue;
                    }
                }
                let angle = facing as f32 * angle_step();
                let test = PlacementTest {
                    lot: self.lot,
                    local: centre,
                    angle,
                    options: request.flags & !IGNORED,
                    height: 0.,
                    ignored: &request.lot.ignored,
                };
                let mark = Step::mark();
                let placed = self.subject.can_place(&world, test);
                if super::allowance::waiting() {
                    self.replay = Some(Replay { tile, start, index });
                    return Ok(None);
                }
                // The contour rules name themselves.
                if !Step::LotContour.named_since(mark, placed, about)? {
                    continue;
                }
                Step::LotMaterial.named(ground, about)?;
                // The validator gets the unadjusted floor. The returned
                // position includes the platform offset.
                let lift = self.subject.lift(&world, lot, &test);
                let lift = Step::LotFountain.named(lift, about)?;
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
