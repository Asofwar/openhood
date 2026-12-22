//! Placement of a subject that carries its own placement areas.
//!
//! The original tests every enabled area of the subject in list order and
//! then the whole object. A position is accepted only when every check
//! passes, so one established failure anywhere decides the answer. A check
//! that is not established here becomes an exact refusal, which wins only
//! when no other check fails. See `docs/scriptcore/WorldPlacement.md`,
//! section «Собственные области объекта».

use super::{
    allowance, answered, refuse,
    subject::{inside, model_box},
    trace_rejected, PlacementTest, Refusal, Unsupported,
};
use crate::{
    route_search::{
        planner::world_grid::{bounds, overlap},
        world::SavedSearchWorld,
        world_candidate::OtherAreas,
        world_lot::{AreaSector, LotPoint, LotView},
    },
    saved_native_reader::{
        footprints::{scripted, tile_sims},
        sight, sim_shape, Reader,
    },
    special_lot_placement::CatalogPlacement,
};
use oh_dbpf::Package;
use oh_formats::{lot, objd, types};

/// Surface masks with established sector rules.
const GROUND: u32 = 0x3;
const AIR: u32 = 0x40;
/// Area surface attributes: inside a room, outside rooms.
const INSIDE: u32 = 1;
const OUTSIDE: u32 = 2;

/// One enabled placement area in the subject's own frame.
pub(super) struct OwnArea {
    pub(super) name: u32,
    pub(super) points: Vec<[f32; 2]>,
    pub(super) offset: i32,
    pub(super) intersection: u32,
    pub(super) surface: u32,
    pub(super) attributes: u32,
}

/// Inputs of the own-area test that do not depend on the position.
pub(super) struct OwnAreas {
    pub(super) owner: u64,
    pub(super) areas: Vec<OwnArea>,
    /// Whether the Model component has a box; `None` when it is unreadable.
    pub(super) model: Option<bool>,
    /// Bottom and top of the model box, when it is readable.
    pub(super) heights: Option<[f32; 2]>,
    /// Radius around the position that holds the model box and the stored
    /// box of every area in any facing, when the model box is readable.
    pub(super) reach: Option<f32>,
    /// Catalog room flag that exempts the subject from the height check.
    pub(super) clearance_exempt: bool,
    /// The subject's Script component allows a managed overlap exception.
    pub(super) scripted: bool,
    /// The editor build restriction is active in an editor mode.
    pub(super) restricted_editor: bool,
    /// The subject carries children in slots.
    pub(super) slotted: bool,
}

/// Collects the outcome of every check in the original order.
#[derive(Default)]
struct Verdict {
    /// The first failure and whether no refusal precedes it.
    fail: Option<(Option<(u64, u64)>, bool)>,
    unknown: Option<(&'static str, String)>,
}

impl Verdict {
    /// `code` is the diagnostic pair, when both its type and data are known.
    fn fail(
        &mut self,
        code: Option<(u64, u64)>,
        stage: &'static str,
        detail: impl FnOnce() -> String,
    ) {
        if self.fail.is_none() {
            trace_rejected(stage, detail);
            self.fail = Some((code, self.unknown.is_none()));
        }
    }

    fn unknown(&mut self, stage: &'static str, detail: impl FnOnce() -> String) {
        if self.unknown.is_none() {
            self.unknown = Some((stage, detail()));
        }
    }

    fn finish(self, owner: u64) -> Result<Option<Refusal>, Unsupported> {
        match (self.fail, self.unknown) {
            (Some((code, first)), _) => Ok(Some(Refusal::Area {
                code: code.filter(|_| first),
                owner,
            })),
            (None, Some((stage, detail))) => refuse(stage, || detail),
            (None, None) => Ok(None),
        }
    }
}

/// Sector rule of one surface mask. `None` is an unestablished case.
pub(super) fn surface_passes(
    mask: u32,
    level: i32,
    special: bool,
    sector: &AreaSector,
) -> Option<bool> {
    let pool = matches!(sector.kind, Some(3 | 6));
    let floor = sector.finish != 0 && !pool && !sector.pool_below;
    let terrain = level == 0
        && sector.finish == 0
        && !sector.pond
        && !sector.sea
        && !sector.pool_below
        && !sector.outside_ring;
    match mask {
        // Sea water on a special lot is also read one level up.
        _ if special && (0..=1).contains(&level) => None,
        GROUND => Some(terrain || floor),
        AIR => Some(sector.sea || !(terrain || floor || sector.pool_here || sector.pond)),
        _ => None,
    }
}

/// Room rule of the area attributes for the room of definition 0. A room
/// sector can still admit an outside area, but only for catalogs that the
/// subject gate excludes.
pub(super) fn room_passes(attributes: u32, room: i16) -> bool {
    attributes & (INSIDE | OUTSIDE) == INSIDE | OUTSIDE
        || (room != 0 && attributes & INSIDE != 0)
        || (room == 0 && attributes & OUTSIDE != 0)
}

/// Tile triangles of the lot that the outline touches, within the lot.
pub(super) fn sectors(
    lot: &LotView,
    level: i32,
    shape: &[[f32; 2]],
) -> Option<Vec<([i32; 2], usize)>> {
    let limits = bounds(shape)?;
    let [left, top, right, bottom] = limits;
    let [w, d] = lot.dimensions().map(|v| v as i32);
    let mut out = Vec::new();
    if lot.layer(level).is_none() {
        return Some(out);
    }
    for i in (left.floor() as i32).max(0)..(right.ceil() as i32).min(w) {
        for j in (top.floor() as i32).max(0)..(bottom.ceil() as i32).min(d) {
            let [x, z] = [i as f32, j as f32];
            let corners = [[x, z], [x + 1., z], [x + 1., z + 1.], [x, z + 1.]];
            for side in 0..4 {
                let triangle = [corners[(side + 1) & 3], corners[side], [x + 0.5, z + 0.5]];
                if overlap(&triangle, bounds(&triangle)?, shape, limits) {
                    out.push(([i, j], side));
                }
            }
        }
    }
    Some(out)
}

/// One area at one position: the inputs shared by its checks.
struct AreaTest<'w, 'a> {
    world: &'w SavedSearchWorld<'a>,
    lot: &'w LotView,
    test: PlacementTest<'w>,
    area: &'w OwnArea,
    /// The area's level.
    at: i32,
    shape: Vec<[f32; 2]>,
    sectors: Vec<([i32; 2], usize)>,
}

impl AreaTest<'_, '_> {
    fn detail(&self, owner: u64, what: &str) -> String {
        format!(
            "object={owner:016X} lot={:016X} area={:08X} level={} local={:?} angle={} {what}",
            self.test.lot, self.area.name, self.at, self.test.local, self.test.angle
        )
    }
}

impl OwnAreas {
    pub(super) fn refusal(
        &self,
        reader: Option<&Reader>,
        world: &SavedSearchWorld<'_>,
        lot: &LotView,
        test: PlacementTest<'_>,
        level: i32,
        ignore: impl Fn(u64) -> bool + Copy,
    ) -> Result<Option<Refusal>, Unsupported> {
        let mut verdict = Verdict::default();
        let owner = self.owner;
        let [lowest, highest] = lot.level_range();
        let sea = world.sea_height();
        for area in &self.areas {
            let name = area.name;
            let at = level.wrapping_add(area.offset);
            if at < lowest || at > highest {
                // An air area above the top storey has nothing to collide with.
                if !(area.offset > 0 && area.surface & AIR != 0 && at > highest) {
                    verdict.fail(Some((2, 0)), "area_level", || {
                        format!("object={owner:016X} area={name:08X} level={at}")
                    });
                }
                continue;
            }
            let about = || {
                format!(
                    "object={owner:016X} lot={:016X} area={name:08X} level={at} local={:?} angle={}",
                    test.lot, test.local, test.angle
                )
            };
            let outline =
                world.hypothetical_outline(owner, &area.points, test.local, test.angle, 0);
            let shape = answered("area_outline", outline, about)?;
            let sectors = sectors(lot, at, &shape).ok_or(Unsupported);
            let sectors = answered("area_tiles", sectors, about)?;
            let check = AreaTest {
                world,
                lot,
                test,
                area,
                at,
                shape,
                sectors,
            };
            // AllowOffLot skips the bounds test for catalogs without the
            // counter rule (object flag 20, build bits 1, 3, 8 and 30).
            if !test.off_lot && !answered("area_bounds", inside(lot, &check.shape), about)? {
                verdict.fail(Some((2, 0)), "area_outside", || check.detail(owner, ""));
                continue;
            }
            self.surface(&mut verdict, &check, sea)?;
            self.contents(&mut verdict, reader, &check, ignore)?;
        }
        if self.restricted_editor {
            verdict.unknown("whole_build_restriction", || {
                format!("object={owner:016X} lot={:016X}", test.lot)
            });
        }
        if self.slotted {
            verdict.unknown("whole_slots", || format!("object={owner:016X}"));
        }
        verdict.finish(owner)
    }

    /// Sector checks: surface masks, rooms, foundations and platforms.
    fn surface(
        &self,
        verdict: &mut Verdict,
        check: &AreaTest,
        sea: f32,
    ) -> Result<(), Unsupported> {
        let AreaTest {
            world,
            lot,
            test,
            area,
            at,
            ..
        } = *check;
        let detail = |what: &str| check.detail(self.owner, what);
        let mut facts = Vec::with_capacity(check.sectors.len());
        for &(tile, side) in &check.sectors {
            let sector = lot.area_sector(tile, at, side, sea);
            facts.push(answered("area_sector", sector, || {
                detail(&format!("tile={tile:?} sector={side}"))
            })?);
        }
        for (&(tile, side), sector) in check.sectors.iter().zip(&facts) {
            match surface_passes(area.surface, at, lot.special, sector) {
                Some(true) => {}
                Some(false) => {
                    verdict.fail(None, "area_surface", || {
                        detail(&format!("tile={tile:?} sector={side} {sector:?}"))
                    });
                    break;
                }
                None => {
                    verdict.unknown("area_surface", || {
                        detail(&format!(
                            "tile={tile:?} sector={side} mask={:#x}",
                            area.surface
                        ))
                    });
                    break;
                }
            }
        }
        for &(tile, side) in &check.sectors {
            let room = world.sector_room(test.lot, tile, at, side, 0);
            let room = answered("area_sector_room", room, || {
                detail(&format!("tile={tile:?} sector={side}"))
            })?;
            if !room_passes(area.attributes, room) {
                verdict.fail(None, "area_room", || {
                    detail(&format!("tile={tile:?} sector={side} room={room}"))
                });
                break;
            }
        }
        if at >= 0 {
            if let Some((&(tile, side), _)) = check
                .sectors
                .iter()
                .zip(&facts)
                .find(|(_, sector)| sector.sector_kind == Some(2))
            {
                verdict.fail(None, "area_foundation", || {
                    detail(&format!("tile={tile:?} sector={side}"))
                });
            }
        }
        // Platform sectors must match the platform under the centre.
        let [x, z] = test.local;
        let centre = lot.fountain(LotPoint { x, y: 0., z }, at.wrapping_sub(area.offset));
        let centre = answered("area_fountain", centre, || detail(""))?;
        if centre || facts.iter().any(|sector| sector.sector_kind == Some(5)) {
            verdict.unknown("area_platform", || detail(&format!("centre={centre}")));
        }
        Ok(())
    }

    /// Walls, objects, height, stairs, routing and the pool table.
    fn contents(
        &self,
        verdict: &mut Verdict,
        reader: Option<&Reader>,
        check: &AreaTest,
        ignore: impl Fn(u64) -> bool + Copy,
    ) -> Result<(), Unsupported> {
        let AreaTest {
            world,
            lot,
            test,
            area,
            at,
            ..
        } = *check;
        let shape = check.shape.as_slice();
        let detail = |what: &str| check.detail(self.owner, what);
        let hit = area.intersection;
        match world.area_wall_hits(test.lot, shape, at) {
            Ok(0) => {}
            Ok(n) => verdict.unknown("area_wall", || detail(&format!("segments={n}"))),
            Err(Unsupported) => verdict.unknown("area_wall", || detail("graph")),
        }
        if hit & 4 == 0 {
            match (self.model, reader) {
                (Some(false), _) => {}
                (None, _) => verdict.unknown("area_object", || detail("model bounds")),
                (Some(true), None) => verdict.unknown("area_object", || detail("no reader")),
                (Some(true), Some(reader)) => self.objects(verdict, reader, check, ignore)?,
            }
        }
        if !(hit & 0x10 != 0 || self.clearance_exempt || self.model == Some(false)) {
            self.clearance(verdict, check)?;
        }
        if hit & 0x40 == 0 {
            match self.model {
                Some(false) => {
                    verdict.fail(Some((0xe8, 0)), "area_stairs", || detail("no model bounds"))
                }
                Some(true) => {
                    let flights = stair_flights(world.package(), test.lot);
                    let flights = answered("area_stairs_resource", flights, || detail(""))?;
                    match self.reach {
                        // Without flights neither stair test can meet anything.
                        _ if flights.is_empty() => {}
                        None => verdict.unknown("area_stairs", || detail("model bounds")),
                        Some(reach) => {
                            let region = stair_region(shape, test.local, reach).ok_or(Unsupported);
                            let region = answered("area_stairs_region", region, || detail(""))?;
                            if let Some(flight) =
                                flights.iter().find(|&&flight| flight_near(flight, region))
                            {
                                verdict.unknown("area_stairs", || {
                                    detail(&format!("flight={flight:?}"))
                                });
                            }
                        }
                    }
                }
                None => verdict.unknown("area_stairs", || detail("model bounds")),
            }
        }
        if test.routable {
            match world.placement_shape_clear(test.lot, at, self.owner, shape) {
                Ok(true) => {}
                Ok(false) => verdict.fail(Some((0xe8, 0)), "area_route", || detail("")),
                Err(Unsupported) => verdict.unknown("area_route", || detail("unread")),
            }
        }
        if area.surface & 0x24 == 0 {
            for &(tile, _) in &check.sectors {
                let below = at.wrapping_sub(1);
                let kind = answered("area_deck", lot.foundation_kind(tile, below), || {
                    detail(&format!("tile={tile:?} below"))
                })?;
                if matches!(kind, Some(3 | 6)) {
                    verdict.unknown("area_pool_table", || detail(&format!("tile={tile:?}")));
                    break;
                }
            }
        }
        Ok(())
    }

    /// Free height over the four corners of the area's box at the
    /// subject's level. A roof item over a corner fails only when its top
    /// lies 0.1 m inside the model's height range, so a model lower than
    /// 0.2 m is never stopped by a roof and needs no roof data.
    fn clearance(&self, verdict: &mut Verdict, check: &AreaTest) -> Result<(), Unsupported> {
        let detail = |what: &str| check.detail(self.owner, what);
        let Some([bottom, top]) = self.heights else {
            verdict.unknown("area_clearance", || detail("model bounds"));
            return Ok(());
        };
        let [low, high] = [bottom, top].map(|y| check.test.height + y);
        // Rounding of the floor sum is kept off the boundary.
        if high - low >= 0.2 - 1e-4 {
            verdict.unknown("area_clearance", || {
                detail(&format!("roof range={low}..{high}"))
            });
            return Ok(());
        }
        let lot = check.lot;
        let level = check.at.wrapping_sub(check.area.offset);
        let limits = bounds(&check.shape).ok_or(Unsupported);
        let [left, top_z, right, bottom_z] =
            answered("area_clearance_bounds", limits, || detail(""))?;
        let [_, highest] = lot.level_range();
        for [x, z] in [
            [left, top_z],
            [left, bottom_z],
            [right, bottom_z],
            [right, top_z],
        ] {
            let point = LotPoint { x, y: 0., z };
            let tile = [x.floor() as i32, z.floor() as i32];
            let kind = answered(
                "area_clearance_deck",
                lot.foundation_kind(tile, level),
                || detail(&format!("tile={tile:?}")),
            )?;
            let corner = Corner {
                level,
                highest,
                pool: matches!(kind, Some(3 | 6)),
                inside: lot.contains(point),
            };
            let clear = corner_clearance(&corner, high, |at| lot.floor_at(point, at, false));
            if !answered("area_clearance_floor", clear, || {
                detail(&format!("corner=[{x}, {z}]"))
            })? {
                verdict.unknown("area_clearance", || {
                    detail(&format!("corner=[{x}, {z}] height={high}"))
                });
                break;
            }
        }
        Ok(())
    }

    /// Other objects, Sims and the world index under the area. The code of
    /// an object failure stays unnamed until the candidate order of all
    /// three sources is known.
    fn objects(
        &self,
        verdict: &mut Verdict,
        reader: &Reader,
        check: &AreaTest,
        ignore: impl Fn(u64) -> bool + Copy,
    ) -> Result<(), Unsupported> {
        let AreaTest {
            world,
            lot,
            test,
            at,
            ..
        } = *check;
        let shape = check.shape.as_slice();
        let detail = |what: &str| check.detail(self.owner, what);
        let others = if test.temporary {
            OtherAreas::Temporary
        } else {
            OtherAreas::Placement
        };
        match world.area_placement_hits(test.lot, shape, at, others, ignore) {
            Ok(hits) => {
                for id in hits {
                    let other = answered("area_object_state", other_object(reader, id), || {
                        detail(&format!("other={id:016X}"))
                    })?;
                    match other {
                        Other::Skip => {}
                        Other::Unknown(why) => verdict
                            .unknown("area_object", || detail(&format!("other={id:016X} {why}"))),
                        // A decided answer needs no exception.
                        Other::Overlap if verdict.fail.is_some() => {}
                        Other::Overlap if self.scripted && scripted(reader, id) => {
                            // HandToolAllowIntersection decides in managed code,
                            // asked for the object's own pose after the lock is
                            // released. An allowance clears the whole object.
                            let level = at.wrapping_sub(check.area.offset);
                            let matrix = lot.pose_matrix(test.local, test.angle, level);
                            let matrix = answered("area_object_pose", matrix, || detail(""))?;
                            match allowance::answer(self.owner, id, matrix) {
                                Some(true) => {}
                                Some(false) => verdict.fail(None, "area_object", || {
                                    detail(&format!("other={id:016X} script"))
                                }),
                                None => verdict.unknown("area_object", || {
                                    detail(&format!("other={id:016X} script"))
                                }),
                            }
                        }
                        Other::Overlap => verdict
                            .fail(None, "area_object", || detail(&format!("other={id:016X}"))),
                    }
                }
            }
            Err(Unsupported) => verdict.unknown("area_object", || detail("placements")),
        }
        let mut sims = Vec::new();
        let limits = bounds(shape).ok_or(Unsupported);
        let limits = answered("area_sim_bounds", limits, || detail(""))?;
        match tile_sims(reader, lot, at, limits, &mut sims) {
            Ok(()) => {
                if let Some(&id) = sims.iter().find(|&&id| !ignore(id)) {
                    verdict.unknown("area_sim", || detail(&format!("sim={id:016X}")));
                }
            }
            Err(Unsupported) => verdict.unknown("area_sim", || detail("bodies")),
        }
        // The world index adds Sim bodies near the area's tiles on the lot.
        // Each one is tested like any other Sim, which is not analysed.
        let disc = sim_disc(shape, lot.dimensions()).ok_or(Unsupported);
        let [x, z, radius] = answered("area_sim_disc", disc, || detail(""))?;
        let centre = lot.world_xz([x, z]);
        let near = reader.world.iter().find(|object| {
            object.spatial.sim
                && !ignore(object.guid)
                && sim_reaches(reader, object.guid, centre, radius) != Some(false)
        });
        if let Some(object) = near {
            verdict.unknown("area_world_objects", || {
                detail(&format!("sim={:016X}", object.guid))
            });
        }
        Ok(())
    }
}

/// Whether a Sim's body can be found by the area's Sim query around the
/// world `centre` with `radius`. The query admits a body whose centre or
/// foot point lies within the radius plus its bounding radius. The vertical
/// distance and the visibility flag are left out, so `Some(false)` is only
/// given for a body that no query height or state can reach. A body without
/// an exact pose is `None`.
fn sim_reaches(reader: &Reader, guid: u64, [x, z]: [f32; 2], radius: f32) -> Option<bool> {
    let shape = sim_shape(reader, guid)?;
    let (body, exact) = sight::sim_record(reader, guid, shape)?;
    if !exact {
        return None;
    }
    let [dx, dz] = [body.center[0] - x, body.center[2] - z];
    // A tolerance for the rounding of the squared sums of the original.
    Some((dx * dx + dz * dz).sqrt() <= radius + body.bound_squared.sqrt() + 1e-3)
}

/// Centre `[x, z]` and radius of the original's Sim query for an area:
/// the circle through the corners of the whole tiles under its box, once
/// they are clamped to the lot.
fn sim_disc(shape: &[[f32; 2]], [width, depth]: [f32; 2]) -> Option<[f32; 3]> {
    let [left, top, right, bottom] = bounds(shape)?;
    let clamp = |v: f32, size: f32| v.clamp(0., size);
    let [x0, x1] = [clamp(left.floor(), width), clamp(right.ceil(), width)];
    let [z0, z1] = [clamp(top.floor(), depth), clamp(bottom.ceil(), depth)];
    let [dx, dz] = [(x1 - x0) * 0.5, (z1 - z0) * 0.5];
    Some([(x0 + x1) * 0.5, (z0 + z1) * 0.5, (dx * dx + dz * dz).sqrt()])
}

/// What the catalog and state of an overlapped object decide before the
/// overlap itself counts.
enum Other {
    Skip,
    Unknown(&'static str),
    Overlap,
}

/// The per-object filters of the original for a subject with object flag 17
/// alone and no build categories or wall placement.
fn other_object(reader: &Reader, id: u64) -> Result<Other, Unsupported> {
    let state = reader
        .world
        .handle_for_guid(id)
        .and_then(|h| reader.world.get(h))
        .ok_or(Unsupported)?;
    if state.spatial.sim {
        return Ok(Other::Unknown("sim"));
    }
    // Saved custom content keeps its OBJD in the save package.
    let Some(key) = state.catalog.filter(|key| key.type_id == types::OBJD) else {
        return Ok(Other::Skip);
    };
    let Some(catalog) = crate::object_factory::saved_or_catalog(key)
        .ok()
        .flatten()
        .and_then(|data| objd::routing(&data).ok())
    else {
        return Ok(Other::Unknown("catalog"));
    };
    // The slot rule reads a catalog word and slot flags that are not mapped.
    if state.transform.and_then(|t| t.parent).is_some() {
        return Ok(Other::Unknown("slot"));
    }
    let categories = CatalogPlacement {
        object_flags: catalog.object_flags,
        build_categories: catalog.build_categories,
        ..Default::default()
    }
    .categories();
    let counter = catalog.object_flags & 0x10_0000 != 0 || categories & 0x4000_010a != 0;
    if !counter && categories & 0x1_0000 == 0 {
        // A wall-mounted object that is not lifted never meets a floor jig.
        if categories & 8 == 0 && catalog.wall_placement & 0xc000 == 0xc000 {
            return Ok(if catalog.object_flags & 0x100_0000 != 0 {
                Other::Unknown("lifted")
            } else {
                Other::Skip
            });
        }
    }
    // The vertical separation exception is only partly analysed.
    if catalog.object_flags & 0x400 != 0 || catalog.wall_placement & 0x403f != 0 {
        return Ok(Other::Unknown("vertical"));
    }
    Ok(match model_box(reader, state) {
        Some(false) => Other::Skip,
        None => Other::Unknown("model bounds"),
        Some(true) => Other::Overlap,
    })
}

/// What the lot says under one corner for the height check.
struct Corner {
    /// The subject's level.
    level: i32,
    /// The lot's top level.
    highest: i32,
    /// The tile under the corner has a pool foundation (kind 3 or 6).
    pool: bool,
    /// The corner lies on the lot.
    inside: bool,
}

/// The original's free-height test at one corner of an area's box, outside
/// any roof: `high` is the subject's height above its floor plus the top of
/// its model box, `floor` the floor height of a level. Every failure of
/// the original needs the sector kind or the floor-above query, which are
/// not mapped to saved data, so `false` means only that the corner is not
/// answered.
fn corner_clearance(
    corner: &Corner,
    high: f32,
    floor: impl Fn(i32) -> Result<f32, Unsupported>,
) -> Result<bool, Unsupported> {
    if corner.pool || !corner.inside {
        return Ok(true);
    }
    let level = corner.level;
    if level != 0 && high < 3. {
        // A low model passes before the sector kind is read.
        return Ok(high < 1.125);
    }
    let storeys = match level {
        0.. => (f64::from(high * (1. / 3.)).ceil() as i32).clamp(1, 3),
        -1 => 1,
        _ => return Ok(false),
    };
    let base = floor(level)?;
    for i in 1..=storeys {
        let above = level + i;
        if above > corner.highest {
            return Ok(true);
        }
        let taller = if level < 0 {
            high > i as f32 * 3.
        } else {
            high > floor(above)? - base
        };
        if taller {
            return Ok(false);
        }
    }
    Ok(true)
}

/// The lot-local box `[left, top, right, bottom]` between the two saved
/// ends of every modular stair flight. The original tests the area against
/// the lot's flight table, which this resource saves.
fn stair_flights(package: &Package, lot: u64) -> Result<Vec<[f32; 4]>, Unsupported> {
    let key = oh_dbpf::Tgi {
        type_id: lot::MODULAR_STAIRS_TYPE,
        group: 0,
        instance: lot,
    };
    let Some(entry) = package.entries().iter().find(|entry| entry.tgi == key) else {
        return Ok(Vec::new());
    };
    let bytes = package.read(entry).map_err(|_| Unsupported)?;
    let flights = lot::parse_modular_stairs(&bytes).map_err(|_| Unsupported)?;
    Ok(flights
        .iter()
        .map(|flight| {
            let [a, b] = [flight.from, flight.to];
            [a.x.min(b.x), a.z.min(b.z), a.x.max(b.x), a.z.max(b.z)]
        })
        .collect())
}

/// Every stair test of the original starts from the flight's box or from
/// a landing that reaches one metre past it, so a flight whose box grown by
/// one metre misses `region` cannot fail the area.
fn flight_near(flight: [f32; 4], region: [f32; 4]) -> bool {
    const LANDING: f32 = 1.;
    let [left, top, right, bottom] = flight;
    region[0] <= right + LANDING
        && left - LANDING <= region[2]
        && region[1] <= bottom + LANDING
        && top - LANDING <= region[3]
}

/// The box that holds both the area and the object's own box, which the
/// stair test uses instead of the area for some catalogs and objects.
/// `reach` bounds the object box around its position in any facing; negative
/// infinity leaves the area alone.
fn stair_region(shape: &[[f32; 2]], local: [f32; 2], reach: f32) -> Option<[f32; 4]> {
    let [left, top, right, bottom] = bounds(shape)?;
    let [x, z] = local;
    Some([
        left.min(x - reach),
        top.min(z - reach),
        right.max(x + reach),
        bottom.max(z + reach),
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sector() -> AreaSector {
        AreaSector::default()
    }

    #[test]
    fn ground_areas_accept_bare_dry_terrain_or_a_painted_floor() {
        let dry = sector();
        assert_eq!(surface_passes(GROUND, 0, false, &dry), Some(true));
        for wet in [
            AreaSector { pond: true, ..dry },
            AreaSector { sea: true, ..dry },
            AreaSector {
                pool_below: true,
                ..dry
            },
            AreaSector {
                outside_ring: true,
                ..dry
            },
        ] {
            assert_eq!(surface_passes(GROUND, 0, false, &wet), Some(false));
        }
        let painted = AreaSector {
            finish: 3,
            sea: true,
            ..dry
        };
        assert_eq!(surface_passes(GROUND, 0, false, &painted), Some(true));
        let pool = AreaSector {
            kind: Some(3),
            ..painted
        };
        assert_eq!(surface_passes(GROUND, 0, false, &pool), Some(false));
        assert_eq!(surface_passes(GROUND, 1, false, &dry), Some(false));
        assert_eq!(surface_passes(GROUND, 0, true, &dry), None);
    }

    #[test]
    fn a_low_model_clears_every_storey_outside_roofs() {
        let floors = |level: i32| Ok(level as f32 * 3.);
        let at = |level, highest| Corner {
            level,
            highest,
            pool: false,
            inside: true,
        };
        // Ground floor with a storey above: the storey is three metres up.
        assert_eq!(corner_clearance(&at(0, 2), 0., floors), Ok(true));
        assert_eq!(corner_clearance(&at(0, 2), 2.9, floors), Ok(true));
        // Taller than the storey: the floor-above query decides.
        assert_eq!(corner_clearance(&at(0, 2), 3.5, floors), Ok(false));
        // Nothing above the top storey.
        assert_eq!(corner_clearance(&at(2, 2), 5., floors), Ok(true));
        // An upper storey below 1.125 m passes without the sector kind.
        assert_eq!(corner_clearance(&at(1, 2), 1., floors), Ok(true));
        assert_eq!(corner_clearance(&at(1, 2), 2., floors), Ok(false));
        // A pool tile or a corner off the lot passes at once.
        let pool = Corner {
            pool: true,
            ..at(0, 2)
        };
        assert_eq!(corner_clearance(&pool, 9., floors), Ok(true));
        let off = Corner {
            inside: false,
            ..at(0, 2)
        };
        assert_eq!(corner_clearance(&off, 9., floors), Ok(true));
        // Below ground the same sector rule applies under three metres;
        // from there one storey up is checked only above three metres.
        assert_eq!(corner_clearance(&at(-1, 2), 1., floors), Ok(true));
        assert_eq!(corner_clearance(&at(-1, 2), 3., floors), Ok(true));
        assert_eq!(corner_clearance(&at(-1, 2), 4., floors), Ok(false));
        assert_eq!(corner_clearance(&at(-2, 2), 0., floors), Ok(true));
        assert_eq!(corner_clearance(&at(-2, 2), 3.5, floors), Ok(false));
    }

    #[test]
    fn saved_flights_give_their_boxes() {
        use oh_dbpf::PackageWriter;
        let package = |stairs: Option<Vec<u8>>| {
            let mut writer = PackageWriter::new();
            if let Some(bytes) = stairs {
                let key = oh_dbpf::Tgi {
                    type_id: lot::MODULAR_STAIRS_TYPE,
                    group: 0,
                    instance: 0x49,
                };
                writer.add(key, &bytes, false).unwrap();
            }
            Package::from_bytes(writer.finish().unwrap()).unwrap()
        };
        let words =
            |values: &[u32]| -> Vec<u8> { values.iter().flat_map(|v| v.to_le_bytes()).collect() };
        // An emptied table keeps its header: version, flights, railings.
        assert_eq!(stair_flights(&package(None), 0x49), Ok(Vec::new()));
        assert_eq!(
            stair_flights(&package(Some(words(&[6, 0, 0]))), 0x49),
            Ok(Vec::new())
        );
        let mut flight = words(&[6, 1, 42]);
        flight.extend([7u16, 3, 5, 9].into_iter().flat_map(u16::to_le_bytes));
        flight.extend(123u64.to_le_bytes());
        flight.extend(4u32.to_le_bytes());
        // Both ends with their levels; the box spans them in any order.
        flight.extend(
            [
                14f32.to_bits(),
                34f32.to_bits(),
                1,
                14.25f32.to_bits(),
                32f32.to_bits(),
                0,
            ]
            .into_iter()
            .flat_map(u32::to_le_bytes),
        );
        flight.extend(0u32.to_le_bytes());
        flight.extend(0u32.to_le_bytes());
        assert_eq!(
            stair_flights(&package(Some(flight)), 0x49),
            Ok(vec![[14., 32., 14.25, 34.]])
        );
        assert_eq!(
            stair_flights(&package(Some(words(&[9]))), 0x49),
            Err(Unsupported)
        );
    }

    #[test]
    fn the_sim_query_covers_the_whole_tiles_of_the_area_within_the_lot() {
        let shape = [[29.6, -2.5], [33.2, -2.5], [33.2, 3.5], [29.6, 3.5]];
        // Tiles 29..32 by 0..4 after clamping to the 32 by 40 lot.
        let [x, z, radius] = sim_disc(&shape, [32., 40.]).unwrap();
        assert_eq!([x, z], [30.5, 2.]);
        assert!((radius - 0.5 * (9_f32 + 16.).sqrt()).abs() < 1e-6);
        // An area wholly off the lot still queries around its clamped edge.
        assert_eq!(
            sim_disc(&[[33., 1.], [35., 1.], [35., 2.], [33., 2.]], [32., 40.]),
            Some([32., 1.5, 0.5])
        );
    }

    #[test]
    fn a_flight_meets_only_a_box_within_one_metre() {
        let flight = [14., 32., 14.25, 34.];
        // A landing reaches one metre past an end of the flight.
        assert!(flight_near(flight, [15., 30., 16., 31.]));
        assert!(flight_near(flight, [15.25, 35., 16., 36.]));
        assert!(!flight_near(flight, [15.3, 30., 16., 36.]));
        assert!(!flight_near(flight, [10., 20., 20., 30.9]));
        assert!(flight_near(flight, [10., 20., 20., 40.]));
    }

    #[test]
    fn the_stair_region_covers_the_object_box_in_every_facing() {
        let shape = [[30., 0.], [33., 0.], [33., 1.], [30., 1.]];
        // The object box reaches two metres from the position at most.
        assert_eq!(
            stair_region(&shape, [31.5, 0.5], 2.),
            Some([29.5, -1.5, 33.5, 2.5])
        );
        assert_eq!(
            stair_region(&shape, [31.5, 0.5], 0.5),
            Some([30., 0., 33., 1.])
        );
        // An area that does not hold the position is not extended to it.
        assert_eq!(
            stair_region(&shape, [40., 9.], f32::NEG_INFINITY),
            Some([30., 0., 33., 1.])
        );
    }

    #[test]
    fn air_areas_need_open_space_on_every_storey() {
        let open = sector();
        assert_eq!(surface_passes(AIR, 1, false, &open), Some(true));
        let floor = AreaSector { finish: 1, ..open };
        assert_eq!(surface_passes(AIR, 2, false, &floor), Some(false));
        let pool = AreaSector {
            kind: Some(6),
            pool_here: true,
            ..open
        };
        assert_eq!(surface_passes(AIR, 1, false, &pool), Some(false));
        // Bare terrain or water takes the air of the ground floor. Below it
        // earth carries neither floor nor terrain. The sea always passes.
        assert_eq!(surface_passes(AIR, 0, false, &open), Some(false));
        let over_pool = AreaSector {
            pool_below: true,
            ..open
        };
        assert_eq!(surface_passes(AIR, 0, false, &over_pool), Some(true));
        let pond = AreaSector { pond: true, ..open };
        assert_eq!(surface_passes(AIR, 0, false, &pond), Some(false));
        let sea = AreaSector { sea: true, ..pond };
        assert_eq!(surface_passes(AIR, 0, false, &sea), Some(true));
        assert_eq!(surface_passes(AIR, -1, false, &open), Some(true));
        assert_eq!(surface_passes(AIR, -1, false, &floor), Some(false));
        assert_eq!(surface_passes(AIR, 1, true, &open), None);
        assert_eq!(surface_passes(0x8, 1, false, &open), None);
    }

    #[test]
    fn outside_areas_reject_room_sectors() {
        assert!(room_passes(OUTSIDE, 0));
        assert!(!room_passes(OUTSIDE, 4));
        assert!(room_passes(INSIDE, 4));
        assert!(!room_passes(INSIDE, 0));
        assert!(room_passes(INSIDE | OUTSIDE, 0));
        assert!(!room_passes(0, 0));
    }

    /// Sector, room and wall stages of the UFO abduction jig at the mailbox
    /// of the P01 home lot, for the 16 poses of the live run, and the boxes
    /// of the lot's stair flights. Objects and heights need the mounted
    /// reader and are not probed here.
    #[test]
    #[ignore = "requires OPENHOOD_SAVED_LOT_NHD pointing to the Aurora Skies P01 save"]
    fn saved_jig_poses_at_the_home_mailbox() {
        use oh_dbpf::Package;
        use oh_formats::{lot, types};
        use oh_world::native_objects::NativeObjects;

        const HOME: u64 = 0xAE66_0050_4969_0AF0;
        let package = Package::open(std::env::var_os("OPENHOOD_SAVED_LOT_NHD").unwrap()).unwrap();
        let entry = package
            .entries()
            .iter()
            .find(|e| e.tgi.type_id == types::LDES && e.tgi.instance == HOME)
            .unwrap();
        let heading = lot::parse_description(&package.read(entry).unwrap())
            .unwrap()
            .heading;
        let objects = NativeObjects::from_saved([]).unwrap();
        let world = SavedSearchWorld::new(&objects, &package, [HOME], None, &|_, _| None).unwrap();
        let lot = world.lot(HOME).unwrap();
        let centre = lot.local([979.9283, 10.973_114, 1677.6536]);
        let level = lot.nearest_level(centre, false).unwrap();
        println!(
            "lot range={:?} local={centre:?} level={level} heading={heading}",
            lot.level_range()
        );
        for flight in stair_flights(&package, HOME).unwrap() {
            println!("flight={flight:?}");
        }
        let square = [[-3., -3.], [3., -3.], [3., 3.], [-3., 3.]];
        let areas = [
            (0x0583_6EF7u32, 1, AIR),
            (0x4908_3CC4, 2, AIR),
            (0xF048_CDA7, 0, GROUND),
        ];
        for step in 0..16 {
            let angle =
                std::f32::consts::FRAC_PI_2 + step as f32 * std::f32::consts::FRAC_PI_8 - heading;
            let (s, c) = f64::from(angle).sin_cos();
            let (s, c) = (s as f32, c as f32);
            let shape: Vec<[f32; 2]> = square
                .iter()
                .map(|&[x, z]| [x * c + z * s + centre.x, z * c - x * s + centre.z])
                .collect();
            let mut row = format!("step={step:2} inside={}", inside(lot, &shape).unwrap());
            for (name, offset, mask) in areas {
                let at = level + offset;
                if at > lot.level_range()[1] {
                    row += &format!(" {name:08X}:above");
                    continue;
                }
                let sectors = sectors(lot, at, &shape).unwrap();
                let (mut fails, mut unknown, mut rooms) = (0, 0, true);
                for &(tile, side) in &sectors {
                    let facts = lot.area_sector(tile, at, side, world.sea_height()).unwrap();
                    match surface_passes(mask, at, lot.special, &facts) {
                        Some(true) => {}
                        Some(false) => fails += 1,
                        None => unknown += 1,
                    }
                    rooms &=
                        room_passes(OUTSIDE, world.sector_room(HOME, tile, at, side, 0).unwrap());
                }
                let walls = world.area_wall_hits(HOME, &shape, at);
                row += &format!(
                     " {name:08X}:sectors={} surface_fail={fails} surface_unknown={unknown} rooms={rooms} walls={walls:?}",
                    sectors.len()
                );
            }
            println!("{row}");
        }
    }
}
