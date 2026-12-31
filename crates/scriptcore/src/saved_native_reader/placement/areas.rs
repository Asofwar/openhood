//! Placement of a subject that carries its own placement areas.
//!
//! The original tests every enabled area of the subject in list order and
//! then the whole object. A position is accepted only when every check
//! passes, so one established failure anywhere decides the answer. A check
//! that is not established here becomes an exact refusal, which wins only
//! when no other check fails. See `docs/scriptcore/WorldPlacement.md`,
//! section «Собственные области объекта».

use super::{
    allowance, answered,
    options::{IN_SEA, PLATFORM_WALLS, STAIR_LANDINGS},
    product::{meeting, Meeting, Placed, Product},
    refuse,
    subject::{inside, model_box, plant_box},
    trace_rejected,
    wall_fit::{octant, WallObject, Walls},
    wall_kinds::Standing,
    PlacementTest, Refusal, Unsupported,
};
use crate::{
    route_search::{
        height::foundation::sector_mask,
        planner::world_grid::{bounds, overlap},
        world::SavedSearchWorld,
        world_candidate::{Crossing, Skip, Stance},
        world_lot::{AreaSector, LotPoint, LotView},
    },
    saved_native_reader::{
        component_queries::on_roof,
        footprints::{pair, scripted},
        line_of_sight::IndexItem,
        manager_of_object,
        map_tag::{self, Bounds},
        roof_above::open_sky,
        roofs::points::Pieces,
        rooms::changes::{placed, Placement},
        sight, sim_shape, RangeRecord, Reader,
    },
};
use oh_dbpf::{Package, Tgi};
use oh_formats::{
    lot::{self, fence_posts, rooms::ExteriorRooms},
    objd, types,
};
use oh_world::native_objects::NativeObjectState;
use std::{cell::RefCell, cmp::Reverse, collections::HashMap, rc::Rc};

/// Surface bits with established sector rules.
const TERRAIN: u32 = 0x1;
const FLOOR: u32 = 0x2;
pub(super) const GROUND: u32 = TERRAIN | FLOOR;
/// The whole sector lies in a pool.
const POOL: u32 = 0x4;
const POND: u32 = 0x8;
/// A post of a fence at the point itself.
const FENCE_POINT: u32 = 0x10;
const ANYWHERE: u32 = 0x20;
const AIR: u32 = 0x40;
/// Read only for an object that is on a roof.
const ROOF: u32 = 0x80;
/// What an object under a ceiling takes besides, when its area takes the air.
const UNDER_CEILING: u32 = GROUND | POND | FENCE_POINT | AIR | ROOF;
const SEA: u32 = 0x4000;
const DEEP_SEA: u32 = 0x8000;
/// Surface bits of conditions that a sector meets besides its ground: no roof
/// or floor over it, and no door, gate or the like on its tile.
const OPEN_SKY: u32 = 0x1000;
const CLEAR_TILE: u32 = 0x2000;
/// Area intersection bits: what the area does not count.
const NO_WALLS: u32 = 0x2;
/// Neither other objects nor Sims.
const NO_OBJECTS: u32 = 0x4;
/// The original reads this bit nowhere in the placement test.
const UNREAD: u32 = 0x8;
/// The free height above the area.
const NO_HEIGHT: u32 = 0x10;
const NO_FENCES: u32 = 0x20;
const NO_STAIRS: u32 = 0x40;
/// Objects with the same two catalog flag words, as jigs of one kind.
const NO_LIKES: u32 = 0x80;
/// Counters, doors, gates and arches.
const NO_COUNTERS: u32 = 0x100;
const NO_WINDOWS: u32 = 0x200;
const INTERSECTIONS: u32 = NO_WALLS
    | NO_OBJECTS
    | UNREAD
    | NO_HEIGHT
    | NO_FENCES
    | NO_STAIRS
    | NO_LIKES
    | NO_COUNTERS
    | NO_WINDOWS;
/// Catalog flag of an object that cuts a rectangle out of a floor.
pub(super) const FLOOR_CUT: u32 = 0x200_0000;
/// Area surface attributes: inside a room, outside rooms.
const INSIDE: u32 = 1;
const OUTSIDE: u32 = 2;
/// The area takes an uneven floor.
const UNEVEN: u32 = 4;
/// Secondary object flag of an object that no diagonal turn suits.
const SQUARE_ONLY: u32 = 0x20;
/// Build category of an object that takes the whole height of a storey.
const STOREY_HIGH: u32 = 1 << 28;

/// One enabled placement area in the subject's own frame.
pub(super) struct OwnArea {
    pub(super) name: u32,
    pub(super) points: Vec<[f32; 2]>,
    pub(super) offset: i32,
    pub(super) intersection: u32,
    pub(super) surface: u32,
    pub(super) attributes: u32,
}

impl OwnArea {
    /// Whether every word of the area has established rules.
    pub(super) fn known(&self, on_roof: bool) -> bool {
        known_surface(self.surface, on_roof)
            && self.intersection & !INTERSECTIONS == 0
            && self.attributes & !(INSIDE | OUTSIDE | UNEVEN) == 0
            && !self.points.is_empty()
    }

    /// Whether walls and fences are exempt. An area that exempts both but
    /// lies wholly to one side of the middle of the object exempts neither.
    /// The kind of the object can exempt it from either as well.
    fn wall_exemptions(&self, product: &Product) -> [bool; 2] {
        const MIDDLE: f32 = 0.001;
        let exempt = [
            self.intersection & NO_WALLS != 0 || product.opening() || product.chimney(),
            self.intersection & NO_FENCES != 0 || product.window() || product.gate(),
        ];
        let mut sides = self.points.iter().map(|[x, _]| *x);
        let over = exempt != [true; 2]
            || (sides.clone().any(|x| x >= MIDDLE) && sides.any(|x| x <= MIDDLE));
        exempt.map(|exempt| exempt && over)
    }
}

/// Inputs of the own-area test that do not depend on the position.
pub(super) struct OwnAreas {
    pub(super) owner: u64,
    pub(super) areas: Vec<OwnArea>,
    /// Whether the Model component has a box; `None` when it is unreadable.
    pub(super) model: Option<bool>,
    /// The model box in the subject's own frame, joined with the boxes of
    /// what its slots hold, when it is readable.
    pub(super) corners: Option<Bounds>,
    /// Catalog room flag that exempts the subject from the height check.
    pub(super) clearance_exempt: bool,
    /// What kind of object it is.
    pub(super) product: Product,
    /// The walls that it asks for, unless it is tested off the wall.
    pub(super) wall: Option<WallObject>,
    /// It hangs on a wall at a height of its own.
    pub(super) hung: bool,
    /// It stands in a slot of another object only.
    pub(super) held_only: bool,
    /// It lies on a floor that nothing else may cut.
    pub(super) covers_floor: bool,
    /// Its box comes from a plant and is not cut to the areas.
    pub(super) plant: bool,
    /// Its turn now, in eighths.
    pub(super) stood: Option<i32>,
    /// The catalog takes an uneven floor (object flag 17 or 19).
    pub(super) flat_exempt: bool,
    /// The search takes an uneven floor.
    pub(super) uneven: bool,
    /// The error code of an object in the way. `None` for a catalog in whose
    /// way some objects have codes of their own.
    pub(super) overlap_code: Option<u64>,
    /// The catalog also stands on water (object flag 19).
    pub(super) water: bool,
    /// The Location flag of a subject that stands on a roof. It lifts the
    /// Sim and height checks.
    pub(super) on_roof: bool,
    /// The catalog keeps the subject off platforms.
    pub(super) off_platforms: bool,
    /// What the subject cuts out of the floor under it.
    pub(super) floor_cut: Option<objd::FloorCutout>,
    /// What the other objects of the lot tested last cut out of its floors.
    pub(super) cuts: RefCell<Option<(u64, Vec<Cut>)>>,
    /// Sides of the subject where the catalog takes no wall, as bits of
    /// [`FREE_SIDES`].
    pub(super) free_sides: u32,
    /// The box of [`side_box`] around the areas of the footprint alone. An
    /// outline that a script set does not widen it.
    pub(super) side_box: Option<[[f32; 2]; 4]>,
    /// The subject's Script component allows a managed overlap exception.
    pub(super) scripted: bool,
    /// The editor build restriction is active in an editor mode.
    pub(super) restricted_editor: bool,
    /// Roofs of the lot that was tested last.
    pub(super) roofs: RefCell<Option<(u64, Pieces)>>,
    /// Stair flights of the lot that was tested last.
    pub(super) stairs: RefCell<Option<(u64, Rc<[Flight]>)>>,
    /// The rooms of the lot tested last that count as outside.
    pub(super) exterior: RefCell<Option<(u64, ExteriorRooms)>>,
}

/// A rectangle cut out of one floor of a lot.
pub(super) struct Cut {
    level: i32,
    corners: [[f32; 2]; 4],
}

/// The rectangles that the placed objects of a lot, but for `owner`, cut out
/// of its floors.
fn cuts(
    reader: &Reader,
    world: &SavedSearchWorld<'_>,
    lot: u64,
    owner: u64,
) -> Result<Vec<Cut>, Unsupported> {
    let mut found = Vec::new();
    for object in reader.world.iter() {
        if object.guid == owner
            || object.location.map_or(true, |at| at.level == i32::MAX)
            || manager_of_object(reader, object.guid) != Some(lot)
        {
            continue;
        }
        let Some(key) = object.catalog.filter(|key| key.type_id == types::OBJD) else {
            continue;
        };
        let catalog = world.catalog(object.guid)?;
        if !catalog.is_some_and(|catalog| catalog.object_flags & FLOOR_CUT != 0) {
            continue;
        }
        let Some(cut) = floor_cut(key)? else {
            continue;
        };
        let place = Placement::read(reader, object.guid).ok_or(Unsupported)?;
        if let Some(corners) = place.cut(cut) {
            let level = place.level.wrapping_add(cut.storey);
            found.push(Cut { level, corners });
        }
    }
    Ok(found)
}

/// The floor cutout of a catalog object with [`FLOOR_CUT`]. An object with
/// openings for a wall has none.
pub(super) fn floor_cut(key: Tgi) -> Result<Option<objd::FloorCutout>, Unsupported> {
    let data = crate::object_factory::saved_or_catalog(key).ok().flatten();
    let data = data.ok_or(Unsupported)?;
    if objd::parse(&data).map_err(|_| Unsupported)?.cutout != Some(objd::Cutout::Floor) {
        return Ok(None);
    }
    let cut = objd::floor_cutout(&data).map_err(|_| Unsupported)?;
    cut.ok_or(Unsupported).map(Some)
}

/// Marks a failure whose diagnostic number in the original is not established.
fn coded(code: Option<(u64, u64)>, detail: String) -> String {
    if code.is_some() {
        detail
    } else {
        format!("{detail} code=unknown")
    }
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
            trace_rejected(stage, || coded(code, detail()));
            self.fail = Some((code, self.unknown.is_none()));
        }
    }

    /// Takes the code from the failure: something else may come before it.
    fn unnamed(&mut self) {
        if let Some((code, _)) = &mut self.fail {
            *code = None;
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

/// Whether a sector is of one of the kinds of ground that `mask` names, or
/// of the sea where AllowInSea is set (`in_sea`). An empty mask takes no
/// ground.
pub(super) fn surface_passes(mask: u32, level: i32, in_sea: bool, sector: &AreaSector) -> bool {
    let pool = matches!(sector.kind, Some(3 | 6));
    let floor = sector.finish != 0 && !pool && !sector.pool_below;
    let terrain = level == 0
        && sector.finish == 0
        && !sector.pond
        && !sector.sea
        && !sector.pool_below
        && !sector.outside_ring;
    let air = sector.sea || !(terrain || floor || sector.pool_here || sector.pond);
    (in_sea && sector.sea)
        || [
            (ANYWHERE, true),
            (TERRAIN, terrain),
            (FLOOR, floor),
            (POOL, sector.in_pool),
            (POND, sector.pond),
            (SEA, sector.sea),
            (DEEP_SEA, sector.deep),
            (AIR, air),
        ]
        .iter()
        .any(|&(bit, holds)| mask & bit != 0 && holds)
}

/// The error code of an area without its ground, by the whole surface mask.
/// `None` is a mask whose code is not known.
fn surface_code(mask: u32) -> Option<u64> {
    Some(match mask {
        0 => 0xe9,
        TERRAIN => 0x2c,
        FLOOR => 0x2e,
        GROUND => 0x30,
        POOL => 0x34,
        POND => 0x37,
        0xc | 0x4004 | 0x4008 | 0x400c => 0x3d,
        SEA => 0x39,
        _ => return None,
    })
}

/// Whether the ground bits of an area's surface have established rules.
fn known_surface(mask: u32, on_roof: bool) -> bool {
    const KINDS: u32 = GROUND | POOL | POND | FENCE_POINT | ANYWHERE | AIR | SEA | DEEP_SEA;
    let rest = mask & !(KINDS | OPEN_SKY | CLEAR_TILE);
    rest == 0 || (rest == ROOF && !on_roof)
}

/// Whether a shown door, gate or entered object other than `owner` has an
/// enabled area on the tile.
fn doors_on(
    reader: &Reader,
    world: &SavedSearchWorld<'_>,
    lot: u64,
    tile: [i32; 2],
    level: i32,
    owner: u64,
) -> Result<bool, Unsupported> {
    let [x, z] = tile.map(|v| v as f32);
    let square = [[x, z], [x + 1., z], [x + 1., z + 1.], [x, z + 1.]];
    for other in world.doors(lot, &square, level)? {
        let handle = reader.world.handle_for_guid(other);
        let shown = handle
            .and_then(|handle| reader.world.get(handle))
            .is_some_and(|object| object.spatial.query_visible)
            && reader.world.has_visual_state(other);
        if other != owner && shown {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Whether the outline keeps a tile from the edge of the lot.
fn inside_ring(lot: &LotView, shape: &[[f32; 2]]) -> Result<bool, Unsupported> {
    const RING: f32 = 0.999;
    let [left, near, right, far] = bounds(shape).ok_or(Unsupported)?;
    let [width, depth] = lot.dimensions();
    let within = |low: f32, high: f32, size: f32| low >= RING && high <= size - RING;
    Ok(within(left, right, width) && within(near, far, depth))
}

/// Whether one of the outlines enters the rectangle of tiles around `own`.
/// `None` when it only touches it or `own` ends right at a tile.
fn on_tiles(own: &[[f32; 2]], outlines: &[Vec<[f32; 2]>]) -> Option<bool> {
    const NEAR: f32 = 0.01;
    let [left, near, right, far] = bounds(own)?;
    let enters = |by: f32| {
        let low = [left - by, near - by].map(f32::floor).map(|v| v - by);
        let high = [right + by, far + by].map(f32::ceil).map(|v| v + by);
        let tiles = [low, [low[0], high[1]], high, [high[0], low[1]]];
        let limits = [low[0], low[1], high[0], high[1]];
        outlines.iter().any(|outline| {
            bounds(outline).is_some_and(|around| overlap(&tiles, limits, outline, around))
        })
    };
    let answer = enters(NEAR);
    (answer == enters(-NEAR)).then_some(answer)
}

/// Whether an object on a wall may be at this point: in the middle of a tile
/// or on the grid of half tiles.
fn on_grid(at: [f32; 2], whole_tiles: bool) -> bool {
    const NEAR: f32 = 0.001;
    at.into_iter().all(|v| {
        let step = if whole_tiles {
            v.floor() + 0.5
        } else {
            (v * 2.).round() * 0.5
        };
        (v - step).abs() <= NEAR
    })
}

/// Whether the point is where a fence post can be, for an area that asks.
fn near_corner(at: [f32; 2]) -> bool {
    at.into_iter().all(|v| (v - v.round()).abs() <= 0.1)
}

/// What kind of thing has a post at this corner of the lot: a fence or a wall.
/// `None` without a post there.
fn post_at(
    package: &Package,
    lot: u64,
    level: i32,
    at: [f32; 2],
) -> Result<Option<Tgi>, Unsupported> {
    let key = |type_id| Tgi {
        type_id,
        group: 0,
        instance: lot,
    };
    let Some(posts) = resource(package, key(fence_posts::TYPE))? else {
        return Ok(None);
    };
    let posts = fence_posts::parse(&posts).map_err(|_| Unsupported)?;
    let mut posts = posts.iter();
    let Some(post) = posts.find(|post| post.floor == level && post.position == at) else {
        return Ok(None);
    };
    let keys = resource(package, key(types::LOT_KEYS))?.ok_or(Unsupported)?;
    let keys = lot::parse_key_table(&keys).map_err(|_| Unsupported)?.keys;
    keys.get(&post.preset).copied().map(Some).ok_or(Unsupported)
}

/// Whether a product of this key counts as a fence.
fn is_fence(key: Tgi) -> Result<bool, Unsupported> {
    if key.type_id == objd::build::FENCE {
        return Ok(true);
    }
    let data = crate::object_factory::saved_or_catalog(key).map_err(|_| Unsupported)?;
    let wall = data.and_then(|data| Standing::read(key, &data));
    Ok(matches!(wall, Some(Standing::Wall { fence: true, .. })))
}

/// Whether a building shell stands on the lot. Its rooms have ceilings of
/// their own.
fn has_shell(world: &SavedSearchWorld<'_>, lot: u64) -> Result<bool, Unsupported> {
    const SHELL: u32 = 1 << 26;
    let reader = world.reader().ok_or(Unsupported)?;
    for object in reader.world.iter() {
        if manager_of_object(reader, object.guid) != Some(lot) {
            continue;
        }
        if let Some(catalog) = world.catalog(object.guid)? {
            if catalog.object_flags & SHELL != 0 {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

fn resource(package: &Package, key: Tgi) -> Result<Option<Vec<u8>>, Unsupported> {
    let bytes = package.stream(key).map_err(|_| Unsupported)?;
    Ok(bytes.map(|bytes| bytes.into_owned()))
}

/// Room rule of the area attributes for the room of definition 0. An area
/// for the open can still take a room that counts as outside.
pub(super) fn room_passes(attributes: u32, room: i16) -> bool {
    attributes & (INSIDE | OUTSIDE) == INSIDE | OUTSIDE
        || (room != 0 && attributes & INSIDE != 0)
        || (room == 0 && attributes & OUTSIDE != 0)
}

/// Catalog bits of the sides of an object where no wall may stand.
pub(super) const FREE_SIDES: u32 = 0x3c0;

/// Corners of the box around the areas on the subject's own level: left
/// front, right front, right back and left back. A box is at least half a
/// tile wide and deep.
pub(super) fn side_box(areas: &[OwnArea]) -> Option<[[f32; 2]; 4]> {
    let boxes = areas.iter().filter(|area| area.offset == 0);
    let boxes = boxes.filter_map(|area| bounds(&area.points));
    let [mut low_x, mut low_z, mut high_x, mut high_z] = boxes
        .filter(|[low_x, low_z, high_x, high_z]| low_x != high_x && low_z != high_z)
        .reduce(|a, b| {
            [
                a[0].min(b[0]),
                a[1].min(b[1]),
                a[2].max(b[2]),
                a[3].max(b[3]),
            ]
        })?;
    for (low, high) in [(&mut low_x, &mut high_x), (&mut low_z, &mut high_z)] {
        let missing = (0.5 - (*high - *low)).max(0.) * 0.5;
        (*low, *high) = (*low - missing, *high + missing);
    }
    Some([
        [low_x, high_z],
        [high_x, high_z],
        [high_x, low_z],
        [low_x, low_z],
    ])
}

/// Edges of the tile grid, or diagonals of tiles, along one side of a box.
/// A side that ends inside a tile takes the whole edge there.
pub(super) fn side_edges(from: [f32; 2], to: [f32; 2]) -> Vec<[[i32; 2]; 2]> {
    const SLACK: f32 = 0.01;
    let way = [to[0] - from[0], to[1] - from[1]];
    let length = (way[0] * way[0] + way[1] * way[1]).sqrt();
    let mut edges = Vec::new();
    if length <= SLACK {
        return edges;
    }
    let forward = way.map(|v| v >= 0.);
    let along = way.map(|v| v.abs() > SLACK);
    let diagonal = along == [true; 2];
    // The corner at or behind a point of the side, or at or beyond it.
    let corner = |behind: bool, [x, z]: [f32; 2]| -> [i32; 2] {
        if !diagonal {
            let near = |along: bool, up: bool, v: f32| {
                let whole = v.round_ties_even();
                (match (along && (v - whole).abs() >= 0.05, up) {
                    (false, _) => whole,
                    (true, true) => v.ceil(),
                    (true, false) => v.floor(),
                }) as i32
            };
            return [
                near(along[0], forward[0] != behind, x),
                near(along[1], forward[1] != behind, z),
            ];
        }
        // Along a diagonal one of the sum and the difference is constant,
        // and both are odd or both even at a corner.
        let (sum, difference) = (x + z, z - x);
        let rising = forward[0] == forward[1];
        let (moving, constant) = if rising {
            (sum, difference)
        } else {
            (difference, sum)
        };
        let constant = constant.round_ties_even() as i32;
        let moving = if forward[1] == behind {
            let whole = (moving + SLACK).floor() as i32;
            whole - ((whole + constant) & 1)
        } else {
            let whole = (moving - SLACK).ceil() as i32;
            whole + ((whole + constant) & 1)
        };
        let (sum, difference) = if rising {
            (moving, constant)
        } else {
            (constant, moving)
        };
        [(sum - difference) / 2, (sum + difference) / 2]
    };
    let step = if diagonal {
        std::f32::consts::SQRT_2
    } else {
        1.
    };
    let mut at = from;
    let mut last = corner(true, at);
    let mut next = corner(false, at);
    let mut gone = 0.;
    let mut end = false;
    loop {
        if next != last {
            edges.push([next, last]);
            last = next;
        }
        if end {
            return edges;
        }
        gone += step;
        at = [
            at[0] + way[0] * (step / length),
            at[1] + way[1] * (step / length),
        ];
        if gone >= length - SLACK {
            (at, end) = (to, true);
        }
        next = corner(false, at);
        // The slack can carry the corner over a whole edge.
        let [x, z] = [next[0] - last[0], next[1] - last[1]];
        if x * x + z * z > 2 {
            next = corner(true, at);
        }
    }
}

/// Tile triangles of the lot that the outline touches, within the lot.
pub(in crate::saved_native_reader) fn sectors(
    lot: &LotView,
    level: i32,
    shape: &[[f32; 2]],
) -> Option<Vec<([i32; 2], usize)>> {
    let limits = bounds(shape)?;
    let [left, top, right, bottom] = limits;
    let [w, d] = lot.dimensions().map(|v| v as i32);
    let mut out = Vec::with_capacity(16);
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

/// Where the object stands whose slot holds the subject of a test. No wall
/// may part the two on the holder's level. A holder whose catalog has cutouts
/// for a wall, as a door, is not given: walls do not part it from what it
/// holds.
#[derive(Clone, Copy)]
pub(super) struct Holder {
    pub(super) local: [f32; 2],
    pub(super) level: i32,
}

/// One area at one position: the inputs shared by its checks.
struct AreaTest<'w, 'a> {
    world: &'w SavedSearchWorld<'a>,
    lot: &'w LotView,
    test: PlacementTest<'w>,
    holder: Option<Holder>,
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
        world: &SavedSearchWorld<'_>,
        lot: &LotView,
        test: PlacementTest<'_>,
        holder: Option<Holder>,
        level: i32,
        ignore: impl Fn(u64) -> bool + Copy,
    ) -> Result<Option<Refusal>, Unsupported> {
        let reader = world.reader();
        let mut verdict = Verdict::default();
        let owner = self.owner;
        self.pose(&mut verdict, world, &test, level)?;
        let [lowest, highest] = lot.level_range();
        for area in &self.areas {
            // One established failure decides the answer.
            if verdict.fail.is_some() {
                break;
            }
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
                holder,
                area,
                at,
                shape,
                sectors,
            };
            // Above the ground a door keeps a tile from the edge of the lot,
            // whatever AllowOffLot says.
            let within = if level > 0 && self.product.passage() {
                inside_ring(lot, &check.shape)
            } else if test.off_lot() {
                Ok(true)
            } else {
                inside(lot, &check.shape)
            };
            if !answered("area_bounds", within, about)? {
                verdict.fail(Some((2, 0)), "area_outside", || check.detail(owner, ""));
                continue;
            }
            self.surface(&mut verdict, reader, &check)?;
            if verdict.fail.is_none() {
                self.contents(&mut verdict, reader, &check, ignore)?;
            }
        }
        if verdict.fail.is_none() {
            self.free_edges(&mut verdict, world, &test, level)?;
        }
        if verdict.fail.is_none() {
            self.floor(&mut verdict, world, lot, &test, level)?;
        }
        if verdict.fail.is_none() {
            self.place(&mut verdict, world, lot, &test, level)?;
        }
        if verdict.fail.is_none() {
            self.shared_walls(&mut verdict, world, lot, &test, level, ignore)?;
        }
        if self.restricted_editor {
            verdict.unknown("whole_build_restriction", || {
                format!("object={owner:016X} lot={:016X}", test.lot)
            });
        }
        let product = &self.product;
        let off = self.off_platforms || product.passage() || product.finish();
        let low = product.on_wall() && !product.window();
        if (off || low) && verdict.fail.is_none() {
            /// The rim of a platform hides a lower wall object.
            const RIM: f32 = 0.1875;
            let about = || format!("object={owner:016X} lot={:016X}", test.lot);
            let bottom = self.corners.map(|[low, _]| low[1] + test.height);
            match lot.deck.fountain(test.local, level) {
                Ok(false) => {}
                Ok(true) if off => verdict.fail(Some((0xf2, 0)), "whole_platform", about),
                Ok(true) => match bottom {
                    Some(bottom) if bottom < RIM => {
                        verdict.fail(Some((0xf9, 0)), "whole_platform", about)
                    }
                    Some(_) => {}
                    None => verdict.unknown("whole_platform", about),
                },
                Err(Unsupported) => verdict.unknown("whole_platform", about),
            }
        }
        verdict.finish(owner)
    }

    fn flag_words(&self) -> [u32; 2] {
        [self.product.object, self.product.secondary]
    }

    /// Whether its box is compared with others in full: on a roof and under a
    /// ceiling. No Sim is in its way then.
    fn raised(&self) -> bool {
        self.on_roof || self.product.under_ceiling()
    }

    /// The kinds of ground that an area takes.
    fn ground(&self, area: &OwnArea) -> u32 {
        area.surface
            | match area.surface & AIR != 0 {
                true if self.product.under_ceiling() => UNDER_CEILING,
                true if self.product.hangs() => ANYWHERE,
                _ => 0,
            }
    }

    /// The checks that precede the areas: the pose itself and the walls.
    fn pose(
        &self,
        verdict: &mut Verdict,
        world: &SavedSearchWorld<'_>,
        test: &PlacementTest<'_>,
        level: i32,
    ) -> Result<(), Unsupported> {
        let product = &self.product;
        let about = |what: &str| {
            format!(
                "object={:016X} lot={:016X} level={level} local={:?} angle={} {what}",
                self.owner, test.lot, test.local, test.angle
            )
        };
        if self.held_only {
            verdict.fail(Some((0x2f, 0)), "whole_slot", || about(""));
        }
        let diagonal = octant(test.angle) & 1 != 0;
        if diagonal && product.secondary & SQUARE_ONLY != 0 {
            let plain = !product.on_wall() && !product.cuts;
            let code = if plain { 0x1b } else { 0x65 };
            verdict.fail(Some((code, 0)), "whole_diagonal", || about(""));
        }
        if diagonal && product.gate() {
            verdict.fail(Some((0x66, 0)), "whole_diagonal", || about(""));
        }
        let has = |bit| self.areas.iter().any(|area| area.surface & bit != 0);
        if has(FENCE_POINT) && !has(ANYWHERE) {
            // The original looks for a post at this very point.
            let post = post_at(world.package(), test.lot, level, test.local);
            if answered("whole_post", post, || about(""))?.is_none() {
                verdict.fail(Some((0xbe, 0)), "whole_post", || about(""));
            }
        }
        if product.either() || verdict.fail.is_some() {
            return Ok(());
        }
        if product.hangs() && !on_grid(test.local, product.whole_tiles()) {
            verdict.fail(Some((9, 0)), "whole_grid", || about(""));
            return Ok(());
        }
        let Some(wall) = &self.wall else {
            return Ok(());
        };
        let walls = wall.tested(world, test.lot, level, test.local, test.angle, product);
        match walls {
            Ok(Walls::Fit) => {}
            Ok(Walls::Refuse(why)) => verdict.fail(None, "whole_wall", || about(why)),
            Ok(Walls::Unknown(rule)) => verdict.unknown("whole_wall", || about(rule)),
            Err(Unsupported) => verdict.unknown("whole_wall", || about("graph")),
        }
        Ok(())
    }

    /// What the original asks of the place besides the areas: a ceiling to
    /// hang from, a floor for a rug and a lot of its own for a building.
    fn place(
        &self,
        verdict: &mut Verdict,
        world: &SavedSearchWorld<'_>,
        lot: &LotView,
        test: &PlacementTest<'_>,
        level: i32,
    ) -> Result<(), Unsupported> {
        const BUILDING: u32 = 0x4020;
        let about = || {
            format!(
                "object={:016X} lot={:016X} level={level} local={:?} angle={}",
                self.owner, test.lot, test.local, test.angle
            )
        };
        if self.product.under_ceiling() {
            let turn = octant(test.angle);
            let point = if turn & 1 == 0 {
                Ok(test.local)
            } else {
                let turn = turn as f32 * std::f32::consts::FRAC_PI_4;
                let origin = [[0.; 2]];
                let outline = world.hypothetical_outline(self.owner, &origin, test.local, turn, 0);
                outline.map(|points| points[0])
            };
            let [x, z] = answered("whole_ceiling", point, about)?;
            let tile = [x, z].map(|v| v.floor() as i32);
            let sector = sector_mask([x, z].map(|v| v - v.floor()));
            let side = sector.trailing_zeros() as usize;
            let room = world.sector_room(test.lot, tile, level, side, 0);
            if answered("whole_ceiling", room, about)? == 0 {
                let floor = lot.floor_in_sectors(tile, level + 1, sector);
                if !answered("whole_ceiling", floor, about)? {
                    verdict.fail(Some((0x32, 0)), "whole_ceiling", about);
                }
            }
        }
        if self.covers_floor {
            // The original turns the upright box of the outline once more.
            let shape = self.areas.last().map(|area| {
                world.hypothetical_outline(self.owner, &area.points, test.local, test.angle, 0)
            });
            if let Some(shape) = shape {
                let shape = answered("whole_floor", shape, about)?;
                let limits = answered("whole_floor", bounds(&shape).ok_or(Unsupported), about)?;
                let [x, z] = [limits[2] - limits[0], limits[3] - limits[1]].map(|v| v * 0.5);
                let corners = [[-x, -z], [x, -z], [x, z], [-x, z]];
                let corners = corners.map(|v| placed(test.local, test.angle, v));
                if !self.whole_floor(world, lot, test.lot, &corners, level, &about)? {
                    verdict.fail(Some((0x11, 0)), "whole_floor", about);
                }
            }
        }
        if self.product.categories & BUILDING != 0 {
            let box_of = |[low, high]: Bounds| {
                let plan = [
                    [low[0], low[2]],
                    [low[0], high[2]],
                    [high[0], high[2]],
                    [high[0], low[2]],
                ];
                bounds(&plan.map(|v| lot.world_xz(placed(test.local, test.angle, v))))
            };
            match self.corners.and_then(box_of) {
                Some(limits) if world.meets_other_lot(test.lot, limits) => {
                    verdict.fail(Some((2, 0)), "whole_lots", about)
                }
                Some(_) => {}
                None if self.model == Some(false) => {}
                None => verdict.unknown("whole_lots", about),
            }
        }
        Ok(())
    }

    /// An opening and what hangs beside it meet when they need one edge of a
    /// wall, even where their areas do not.
    fn shared_walls(
        &self,
        verdict: &mut Verdict,
        world: &SavedSearchWorld<'_>,
        lot: &LotView,
        test: &PlacementTest<'_>,
        level: i32,
        ignore: impl Fn(u64) -> bool,
    ) -> Result<(), Unsupported> {
        let product = &self.product;
        let (Some(wall), Some(reader)) = (&self.wall, world.reader()) else {
            return Ok(());
        };
        if !(product.on_wall() || product.opening() || product.gate()) {
            return Ok(());
        }
        let about = |id: u64| {
            format!(
                "object={:016X} lot={:016X} level={level} local={:?} angle={} other={id:016X}",
                self.owner, test.lot, test.local, test.angle
            )
        };
        let own = wall.held_by(world, test.local, octant(test.angle))?;
        let Some(own) = own.filter(|sides| !sides.needed.is_empty()) else {
            return Ok(());
        };
        let same = |a: [[i32; 2]; 2], b: [[i32; 2]; 2]| a == b || a == [b[1], b[0]];
        for state in reader.world.iter() {
            let id = state.guid;
            if ignore(id) || state.location.map_or(true, |at| at.level != level) {
                continue;
            }
            if manager_of_object(reader, id) != Some(test.lot) {
                continue;
            }
            let Ok(Some(catalog)) = world.catalog(id) else {
                continue;
            };
            if catalog.wall_placement == 0 {
                continue;
            }
            let Some(at) = Placement::read(reader, id) else {
                continue;
            };
            let areas = pair::state(reader, id).map_err(|_| Unsupported)?;
            let Some(other) = WallObject::read(reader, areas.as_deref(), id)? else {
                continue;
            };
            let Some(sides) = other.held_by(world, at.xz, at.octant())? else {
                continue;
            };
            let shares = |edge| own.needed.iter().any(|side| same(side.edge, edge));
            if !sides.needed.iter().any(|side| shares(side.edge)) {
                continue;
            }
            // The original looks for others on the tiles under each area.
            let outlines: Vec<_> = areas
                .iter()
                .flat_map(|areas| areas.placement_outlines(0, 4))
                .map(|(points, ..)| world.hypothetical_outline(id, points, at.xz, at.yaw, 0))
                .collect::<Result<_, _>>()?;
            let place = self.world_box(lot, test, level)?;
            for area in &self.areas {
                if area.offset != 0 || area.intersection & NO_OBJECTS != 0 {
                    continue;
                }
                let own = world.hypothetical_outline(
                    self.owner,
                    &area.points,
                    test.local,
                    test.angle,
                    0,
                )?;
                let listed = on_tiles(&own, &outlines);
                if listed == Some(false) {
                    continue;
                }
                match other_object(world, reader, id, self, area, test, (level, place), false)? {
                    Other::Overlap { sides: true } if listed.is_some() => {
                        verdict.fail(Some((0x11, 0)), "whole_shared_wall", || about(id));
                        return Ok(());
                    }
                    Other::Overlap { sides: true } | Other::Unknown(_) => {
                        verdict.unknown("whole_shared_wall", || about(id))
                    }
                    Other::Skip | Other::Overlap { .. } => {}
                }
            }
        }
        Ok(())
    }

    /// The height of the found place over the floor of its level, when the
    /// object goes there from a search.
    pub(super) fn lift(
        &self,
        world: &SavedSearchWorld<'_>,
        lot: &LotView,
        test: &PlacementTest<'_>,
        level: i32,
    ) -> Result<f32, Unsupported> {
        const CEILING: f64 = 0.15 + 2.85;
        let product = &self.product;
        let [x, z] = test.local;
        let about = || {
            format!(
                "object={:016X} lot={:016X} level={level} local={:?} angle={}",
                self.owner, test.lot, test.local, test.angle
            )
        };
        let height = |[x, z]: [f32; 2], level| {
            let floor = lot.floor(LotPoint { x, y: 0., z }, level);
            answered("place_height", floor, about)
        };
        let turn = octant(test.angle);
        let mut lift = 0.;
        if product.cuts {
            let sides = self.wall.as_ref();
            let sides = sides.map(|wall| wall.held_by(world, test.local, turn));
            let sides = answered("place_height", sides.transpose(), about)?;
            let first = sides
                .flatten()
                .and_then(|sides| sides.needed.first().copied());
            if let Some(first) = first {
                let start = first.edge[0].map(|v| v as f32);
                lift = (height(start, level)? - height([x, z], level)?) as f32;
            }
        } else if product.hangs() {
            if turn & 1 == 0 {
                let behind = placed(
                    [x, z],
                    turn as f32 * std::f32::consts::FRAC_PI_4,
                    [0., -0.5],
                );
                lift = (height(behind, level)? - height([x, z], level)?) as f32;
            }
            if self.hung {
                let own = world.reader().and_then(|r| r.components.get(&self.owner));
                lift += own.map_or(0., |own| own.elevation);
            }
        } else if product.under_ceiling() {
            // In a basement every storey has the same height.
            if level >= 0 {
                if level == 0 && has_shell(world, test.lot)? {
                    return refuse("place_height", || format!("{} shell", about()));
                }
                let over = height([x, z], level + 1)? - height([x, z], level)?;
                lift = (over - CEILING) as f32;
            }
        } else if product.chimney() && level == 0 {
            // A part of a chimney can stand under the next one.
            return refuse("place_height", || format!("{} chimney", about()));
        }
        if self.product.stands(self.hung) {
            let platform = lot.deck.fountain(test.local, level);
            if answered("place_height", platform, about)? {
                lift += 0.1875;
            }
        }
        if self.plant {
            let plants = world
                .reader()
                .and_then(|reader| reader.tree_bounds.get(&self.owner));
            let depth = plants.and_then(|plants| plants.depth()).ok_or(Unsupported);
            lift -= answered("place_height", depth, || format!("{} plant", about()))?;
        }
        Ok(lift)
    }

    /// The model box at the tested place, in the world.
    fn world_box(
        &self,
        lot: &LotView,
        test: &PlacementTest<'_>,
        level: i32,
    ) -> Result<Option<Bounds>, Unsupported> {
        let matrix = lot.pose_matrix(test.local, test.angle, level)?;
        Ok(self
            .corners
            .map(|corners| box_in(matrix, test.height, corners)))
    }

    /// Whether the floor is whole under a rectangle: no hole in the floor
    /// mask and no cut of another object in any sector.
    fn whole_floor(
        &self,
        world: &SavedSearchWorld<'_>,
        lot: &LotView,
        id: u64,
        corners: &[[f32; 2]; 4],
        level: i32,
        about: &impl Fn() -> String,
    ) -> Result<bool, Unsupported> {
        let read = |corners: &[[f32; 2]]| {
            let sectors = sectors(lot, level, corners).ok_or(Unsupported);
            answered("whole_floor", sectors, about)
        };
        let own = read(corners)?;
        let mut whole = true;
        for &(tile, side) in &own {
            whole &= answered("whole_floor", lot.uncut(tile, level, side), about)?;
        }
        let mut cache = self.cuts.borrow_mut();
        if cache.as_ref().map(|(lot, _)| *lot) != Some(id) {
            let found = world
                .reader()
                .ok_or(Unsupported)
                .and_then(|reader| cuts(reader, world, id, self.owner));
            *cache = Some((id, answered("whole_floor", found, about)?));
        }
        for other in cache.iter().flat_map(|(_, cuts)| cuts) {
            whole &= other.level != level || !read(&other.corners)?.iter().any(|s| own.contains(s));
        }
        Ok(whole)
    }

    /// Whether the room counts as outside for an object that may stand there.
    fn exterior(
        &self,
        package: &Package,
        lot: u64,
        room: i16,
        about: impl FnOnce() -> String,
    ) -> Result<bool, Unsupported> {
        let mut cache = self.exterior.borrow_mut();
        if cache.as_ref().map(|(id, _)| *id) != Some(lot) {
            let key = lot::rooms::classification_key(lot);
            let rooms = resource(package, key)
                .and_then(|bytes| bytes.ok_or(Unsupported))
                .and_then(|bytes| ExteriorRooms::parse(&bytes).map_err(|_| Unsupported));
            *cache = Some((lot, answered("area_exterior", rooms, about)?));
        }
        Ok(cache
            .as_ref()
            .is_some_and(|(_, rooms)| rooms.contains(room)))
    }

    /// No wall or fence may stand on the tile edges along the free sides of
    /// the subject. The sides are those of one box around the areas on its
    /// own level, turned to the nearest eighth.
    fn free_edges(
        &self,
        verdict: &mut Verdict,
        world: &SavedSearchWorld<'_>,
        test: &PlacementTest<'_>,
        level: i32,
    ) -> Result<(), Unsupported> {
        const EIGHTH: f32 = std::f32::consts::FRAC_PI_4;
        // An object that goes on a wall has had its free sides tested there.
        if self.free_sides == 0 || self.wall.is_some() || self.product.either() {
            return Ok(());
        }
        let Some(corners) = self.side_box else {
            return Ok(());
        };
        let angle = (test.angle / EIGHTH).round_ties_even().rem_euclid(8.) * EIGHTH;
        let about = |what: &str| {
            format!(
                "object={:016X} lot={:016X} level={level} local={:?} angle={angle} {what}",
                self.owner, test.lot, test.local
            )
        };
        let corners = world.hypothetical_outline(self.owner, &corners, test.local, angle, 0);
        let corners = answered("whole_wall", corners, || about("outline"))?;
        // From corner to corner: left, back, right and front.
        for (bit, [from, to]) in [
            (0x40, [3, 0]),
            (0x80, [2, 3]),
            (0x100, [1, 2]),
            (0x200, [0, 1]),
        ] {
            if self.free_sides & bit == 0 {
                continue;
            }
            for edge in side_edges(corners[from], corners[to]) {
                match world.edge_wall(test.lot, edge, level) {
                    Ok(Crossing::Clear) => {}
                    Ok(Crossing::Blocked(id, code)) => {
                        let code = code.map(|code| (code, 0));
                        verdict.fail(code, "whole_wall", || about(&format!("segment={id}")));
                        return Ok(());
                    }
                    Ok(Crossing::Unread(id)) => {
                        verdict.unknown("whole_wall", || about(&format!("segment={id} unread")))
                    }
                    Err(Unsupported) => verdict.unknown("whole_wall", || about("graph")),
                }
            }
        }
        Ok(())
    }

    /// The floor that the subject cuts out has to be whole: no hole in the
    /// floor mask and no cut of another object in any sector.
    fn floor(
        &self,
        verdict: &mut Verdict,
        world: &SavedSearchWorld<'_>,
        lot: &LotView,
        test: &PlacementTest<'_>,
        level: i32,
    ) -> Result<(), Unsupported> {
        let Some(cut) = self.floor_cut else {
            return Ok(());
        };
        let about = || {
            format!(
                "object={:016X} lot={:016X} level={level} local={:?} angle={}",
                self.owner, test.lot, test.local, test.angle
            )
        };
        let corners = cut.corners().map(|v| placed(test.local, test.angle, v));
        if !self.whole_floor(world, lot, test.lot, &corners, level, &about)? {
            verdict.fail(Some((0x11, 0)), "whole_floor", about);
        }
        Ok(())
    }

    /// Sector checks: surface masks, rooms, foundations and platforms.
    fn surface(
        &self,
        verdict: &mut Verdict,
        reader: Option<&Reader>,
        check: &AreaTest,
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
        let mut unread = Default::default();
        let facts = world.area_sectors(lot, at, &check.sectors);
        let facts = facts.map_err(|sector| {
            unread = sector;
            Unsupported
        });
        let facts = answered("area_sector", facts, || {
            let (tile, side) = unread;
            detail(&format!("tile={tile:?} sector={side}"))
        })?;
        let reader = reader.ok_or(Unsupported);
        let mut cleared = None;
        let ground = self.ground(area);
        let on_post = ground & FENCE_POINT != 0
            && near_corner(test.local)
            && answered(
                "area_surface",
                post_at(world.package(), test.lot, at, test.local.map(f32::round))
                    .and_then(|post| post.map_or(Ok(false), is_fence)),
                || detail("fence"),
            )?;
        for (&(tile, side), sector) in check.sectors.iter().zip(&facts) {
            let water = self.water && (sector.in_pool || sector.pond || sector.sea);
            if !(water || on_post || surface_passes(ground, at, test.has(IN_SEA), sector)) {
                if ground & ROOF != 0 && self.on_roof {
                    verdict.unknown("area_surface", || {
                        detail(&format!("tile={tile:?} sector={side} roof"))
                    });
                    break;
                }
                let code = surface_code(ground).map(|code| (code, 0));
                verdict.fail(code, "area_surface", || {
                    detail(&format!("tile={tile:?} sector={side} {sector:?}"))
                });
                break;
            }
            let about = || detail(&format!("tile={tile:?} sector={side}"));
            if area.surface & OPEN_SKY != 0 {
                match reader.and_then(|reader| open_sky(reader, lot, tile, at, side)) {
                    Ok(true) => {}
                    Ok(false) => {
                        verdict.fail(None, "area_covered", about);
                        break;
                    }
                    Err(Unsupported) => {
                        verdict.unknown("area_covered", about);
                        break;
                    }
                }
            }
            if area.surface & CLEAR_TILE != 0 && cleared.replace(tile) != Some(tile) {
                let doors = reader
                    .and_then(|reader| doors_on(reader, world, test.lot, tile, at, self.owner));
                match doors {
                    Ok(false) => {}
                    Ok(true) => {
                        verdict.fail(None, "area_doors", about);
                        break;
                    }
                    Err(Unsupported) => {
                        verdict.unknown("area_doors", about);
                        break;
                    }
                }
            }
        }
        // One established failure decides the answer.
        if verdict.fail.is_some() {
            return Ok(());
        }
        let rooms = world.sector_rooms(test.lot, at, 0);
        for &(tile, side) in &check.sectors {
            let rooms = rooms.as_ref().map_err(|_| Unsupported);
            let room = answered("area_sector_room", rooms, || {
                detail(&format!("tile={tile:?} sector={side}"))
            })?(tile, side);
            let outside = !room_passes(area.attributes, room)
                && area.attributes & OUTSIDE != 0
                && self.product.outdoor()
                && self.exterior(world.package(), test.lot, room, || {
                    detail(&format!("room={room}"))
                })?;
            if !outside && !room_passes(area.attributes, room) {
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
        if verdict.fail.is_some() {
            return Ok(());
        }
        // Above the ground the floor under a door is not looked at.
        let level = at.wrapping_sub(area.offset);
        let raised = level > 0 && self.product.passage();
        if !(self.flat_exempt || self.uneven || raised || self.on_fence())
            && area.attributes & UNEVEN == 0
        {
            let mut unread = Default::default();
            let uneven = world.uneven_sector(lot, at, &check.sectors);
            let uneven = uneven.map_err(|sector| {
                unread = sector;
                Unsupported
            });
            let uneven = answered("area_flat", uneven, || {
                let (tile, side) = unread;
                detail(&format!("tile={tile:?} sector={side}"))
            })?;
            if let Some((tile, side)) = uneven {
                verdict.fail(Some((0x3f, 0)), "area_flat", || {
                    detail(&format!("tile={tile:?} sector={side}"))
                });
            }
        }
        // Platform sectors must match the platform under the centre.
        // A lamp on the post of a fence is not on the floor.
        let product = &self.product;
        let on_post = self.on_fence()
            && answered(
                "area_platform",
                post_at(world.package(), test.lot, level, test.local),
                || detail("fence"),
            )?
            .is_some();
        if (product.stands(self.hung) || product.passage()) && !product.chimney() && !on_post {
            let platform = test.on_one_platform(lot, level, &check.sectors);
            if !answered("area_platform", platform, || detail(""))? {
                verdict.fail(None, "area_platform", || detail(""));
            }
        }
        Ok(())
    }

    /// Whether an area may stand on a fence. One such area frees the whole
    /// object from the checks of stairs and of an even floor.
    fn on_fence(&self) -> bool {
        self.areas.iter().any(|a| a.surface & FENCE_POINT != 0)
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
        let exempt = area.wall_exemptions(&self.product);
        match world.area_wall(test.lot, shape, at, exempt) {
            Ok(Crossing::Clear) => {}
            Ok(Crossing::Blocked(edge, code)) => {
                let code = code.map(|code| (code, 0));
                verdict.fail(code, "area_wall", || detail(&format!("segment={edge}")))
            }
            Ok(Crossing::Unread(edge)) => {
                verdict.unknown("area_wall", || detail(&format!("segment={edge} unread")))
            }
            Err(Unsupported) => verdict.unknown("area_wall", || detail("graph")),
        }
        // One exemption alone does not reach the line to the holder.
        let holder = check.holder.filter(|_| exempt != [true; 2]);
        if let Some(holder) = holder.filter(|holder| holder.level == at) {
            let [left, top, right, bottom] =
                answered("area_held", bounds(&area.points).ok_or(Unsupported), || {
                    detail("outline")
                })?;
            // The middle of the outline is not turned with the object.
            let [x, z] = test.local;
            let middle = [x + (left + right) * 0.5, z + (top + bottom) * 0.5];
            match world.line_wall(test.lot, [holder.local, middle], at) {
                Ok(Crossing::Clear) => {}
                Ok(Crossing::Blocked(edge, code)) => {
                    let code = code.map(|code| (code, 0));
                    verdict.fail(code, "area_held", || detail(&format!("segment={edge}")))
                }
                Ok(Crossing::Unread(edge)) => {
                    verdict.unknown("area_held", || detail(&format!("segment={edge} unread")))
                }
                Err(Unsupported) => verdict.unknown("area_held", || detail("graph")),
            }
        }
        if hit & NO_OBJECTS == 0 {
            match (self.model, reader) {
                (Some(false), _) => {}
                (None, _) => verdict.unknown("area_object", || detail("model bounds")),
                (Some(true), None) => verdict.unknown("area_object", || detail("no reader")),
                (Some(true), Some(reader)) => self.objects(verdict, reader, check, ignore)?,
            }
        }
        if !(hit & NO_HEIGHT != 0
            || self.on_roof
            || self.clearance_exempt
            || self.model == Some(false))
        {
            self.clearance(verdict, check)?;
        }
        if hit & NO_STAIRS == 0 && !self.on_fence() {
            match self.model {
                Some(false) => {
                    verdict.fail(Some((0xe8, 0)), "area_stairs", || detail("no model bounds"))
                }
                Some(true) => {
                    let flights = self.stair_flights(world.package(), test.lot);
                    let flights = answered("area_stairs_resource", flights, || detail(""))?;
                    let corners = if self.plant {
                        self.plant_box()
                    } else {
                        self.corners
                    };
                    match corners {
                        // Without flights there is nothing to meet.
                        _ if flights.is_empty() => {}
                        // On a roof the original takes an empty box as all of
                        // space, which is not followed here.
                        Some([low, high]) if !(self.raised() && low[0] > high[0]) => {
                            self.flights(verdict, check, &flights, [low, high])?
                        }
                        _ => verdict.unknown("area_stairs", || detail("model bounds")),
                    }
                }
                None => verdict.unknown("area_stairs", || detail("model bounds")),
            }
        }
        match test.route_clear(world, at, self.owner, shape) {
            Ok(true) => {}
            Ok(false) => verdict.fail(Some((0xe8, 0)), "area_route", || detail("")),
            Err(Unsupported) => verdict.unknown("area_route", || detail("unread")),
        }
        if self.floor_cut.is_some() && area.surface & AIR == 0 {
            for &(tile, side) in &check.sectors {
                let about = || detail(&format!("tile={tile:?} sector={side}"));
                if !answered("area_floor", lot.uncut(tile, at, side), about)? {
                    verdict.fail(Some((0x2e, 0)), "area_floor", about);
                    break;
                }
            }
        }
        if area.surface & (POOL | ANYWHERE) == 0 && !self.product.under_ceiling() {
            for &(tile, _) in &check.sectors {
                let below = at.wrapping_sub(1);
                let kind = answered("area_deck", lot.foundation_kind(tile, below), || {
                    detail(&format!("tile={tile:?} below"))
                })?;
                if matches!(kind, Some(3 | 6)) {
                    // A pool below asks once whether a curved edge of any
                    // pool of the lot is under the area.
                    let limits = bounds(shape).ok_or(Unsupported);
                    let limits = answered("area_pool_table", limits, || detail("outline"))?;
                    let water = lot.meets_curved_pool(shape, limits);
                    if answered("area_pool_table", water, || detail("curves"))? {
                        // The code depends on the floor under the centre.
                        verdict.fail(None, "area_pool_table", || {
                            detail(&format!("tile={tile:?}"))
                        });
                    }
                    break;
                }
            }
        }
        Ok(())
    }

    /// The stair check of a subject by its model box, given in its own frame.
    /// A box with a height is tested against every flight, the space over it
    /// and the landings on the subject's level. For a flat one the outline of
    /// the area is.
    fn flights(
        &self,
        verdict: &mut Verdict,
        check: &AreaTest,
        flights: &[Flight],
        [low, high]: Bounds,
    ) -> Result<(), Unsupported> {
        let plan = [low[0], low[2], high[0], high[2]];
        let heights = [low[1], high[1]];
        let (test, lot) = (&check.test, check.lot);
        let landings = !test.has(STAIR_LANDINGS);
        let level = check.at.wrapping_sub(check.area.offset);
        let area = bounds(&check.shape).ok_or(Unsupported);
        let area = answered("area_stairs_outline", area, || check.detail(self.owner, ""))?;
        let raised = self.raised();
        let low = heights[1] - heights[0] < 0.1;
        let flat = !raised && !self.plant && low && !keeps(plan, area);
        let subject = turned(plan, test.local, test.angle);
        // The original takes the bounds of the turned box, so a box upside
        // down in height is tested the right way up.
        let heights = [heights[0].min(heights[1]), heights[0].max(heights[1])];
        for flight in flights {
            let about = || check.detail(self.owner, &format!("flight={flight:?}"));
            let mut hit = if flat {
                flight.crosses(&check.shape, area, level, landings)
            } else {
                landings && flight.lands_in(subject, level)
            };
            if !hit && !flat && flight.under(subject) {
                let floor = |[x, z]: [f32; 2], level| {
                    let floor = lot.floor_at(LotPoint { x, y: 0., z }, level, false)?;
                    let platform = lot.deck.fountain([x, z], level)?;
                    Ok([floor, if platform { floor + 0.1875 } else { floor }])
                };
                let base = floor(test.local, level).map(|[floor, _]| floor + test.height);
                let base = answered("area_stairs_floor", base, about)?;
                let [bottom, top] = flight.levels;
                let upper = answered("area_stairs_floor", floor(flight.ends[0], top), about)?;
                let lower = answered("area_stairs_floor", floor(flight.ends[1], bottom), about)?;
                hit = flight.meets(subject, heights.map(|y| base + y), upper, lower[1], raised);
            }
            if hit {
                verdict.fail(Some((0xe8, 0)), "area_stairs", about);
            }
        }
        Ok(())
    }

    /// The empty box of a model without geometry adds nothing to the areas.
    fn boxless(&self) -> bool {
        !self.raised()
            && self
                .corners
                .is_some_and(|[low, high]| (0..3).all(|i| low[i] > high[i]))
    }

    /// The box of a plant against stairs: as wide as its areas.
    fn plant_box(&self) -> Option<Bounds> {
        let [mut low, mut high] = self.corners?;
        let areas = self.areas.iter().flat_map(|area| area.points.iter());
        let points: Vec<_> = areas.copied().collect();
        [low[0], low[2], high[0], high[2]] = bounds(&points)?;
        Some([low, high])
    }

    fn stair_flights(&self, package: &Package, lot: u64) -> Result<Rc<[Flight]>, Unsupported> {
        let mut cache = self.stairs.borrow_mut();
        if let Some((_, flights)) = cache.as_ref().filter(|(id, _)| *id == lot) {
            return Ok(Rc::clone(flights));
        }
        let flights = Rc::from(stair_flights(package, lot)?);
        *cache = Some((lot, Rc::clone(&flights)));
        Ok(flights)
    }

    /// Calls `answer` with the roof pieces of the tested lot.
    fn with_roofs<T>(
        &self,
        check: &AreaTest,
        answer: impl FnOnce(&Pieces) -> T,
    ) -> Result<T, Unsupported> {
        let mut cache = self.roofs.borrow_mut();
        let id = check.test.lot;
        let roofs = match &mut *cache {
            Some((lot, roofs)) if *lot == id => roofs,
            cache => {
                let roofs = Pieces::read(check.world.package(), id, check.lot);
                &mut cache.insert((id, roofs.map_err(|_| Unsupported)?)).1
            }
        };
        Ok(answer(roofs))
    }

    /// Free height over the four corners of the area's box at the subject's
    /// level. Under a roof only the roof counts: it stops the subject when
    /// its surface lies 0.1 m inside the model's height range. Elsewhere the
    /// storeys above do.
    fn clearance(&self, verdict: &mut Verdict, check: &AreaTest) -> Result<(), Unsupported> {
        let detail = |what: &str| check.detail(self.owner, what);
        let Some([bottom, top]) = self.corners.map(|[low, high]| [low[1], high[1]]) else {
            verdict.unknown("area_clearance", || detail("model bounds"));
            return Ok(());
        };
        let [low, mut high] = [bottom, top].map(|y| check.test.height + y);
        if self.product.categories & STOREY_HIGH != 0 {
            high = 3.;
        }
        // A model lower than 0.2 m passes under any roof. Rounding of the
        // floor sum is kept off the boundary.
        let below_roofs = high - low >= 0.2 - 1e-4;
        let lot = check.lot;
        let level = check.at.wrapping_sub(check.area.offset);
        let limits = bounds(&check.shape).ok_or(Unsupported);
        let [left, top_z, right, bottom_z] =
            answered("area_clearance_bounds", limits, || detail(""))?;
        for [x, z] in [
            [left, top_z],
            [left, bottom_z],
            [right, bottom_z],
            [right, top_z],
        ] {
            let about =
                |what: &str| detail(&format!("{what}corner=[{x}, {z}] range={low}..{high}"));
            let point = LotPoint { x, y: 0., z };
            let storeys = || {
                let clear = storeys_clear(lot, point, level, high);
                answered("area_clearance_floor", clear, || about(""))
            };
            // The roofs are read only where they can change the answer.
            if !below_roofs && storeys()? {
                continue;
            }
            let over = self.with_roofs(check, |roofs| {
                roofs
                    .over([x, z], level)
                    .then(|| roofs.surface([x, z], level))
            });
            let clear = match answered("area_clearance_roofs", over, || about(""))? {
                None => below_roofs && storeys()?,
                Some(_) if !below_roofs => true,
                Some(roof) => {
                    let floor = lot.floor(point, level);
                    let floor = answered("area_clearance_floor", floor, || about(""))? as f32;
                    !(floor + low + 0.1..=floor + high - 0.1).contains(&roof)
                }
            };
            if !clear {
                verdict.fail(Some((0x58, 0)), "area_clearance", || about(""));
                break;
            }
        }
        Ok(())
    }

    /// The objects on the tiles of the area, then the Sims around it. The
    /// first one in the way ends the test, and the report names it.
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
        // HandToolAllowIntersection decides in managed code, asked for the
        // object's own pose after the lock is released. An allowance clears
        // the whole object.
        let level = at.wrapping_sub(check.area.offset);
        let [x, z] = test.local;
        let floor = lot.floor_at(LotPoint { x, y: 0., z }, level, false);
        answered("area_object_floor", floor, || detail(""))?;
        let matrix = lot.pose_matrix(test.local, test.angle, level);
        let matrix = answered("area_object_pose", matrix, || detail(""))?;
        let place = self
            .corners
            .map(|corners| box_in(matrix, test.height, corners));
        let ask = |id| -> Result<Option<bool>, Unsupported> {
            Ok(allowance::answer(self.owner, id, matrix))
        };
        let skip = Skip {
            but_rugs: self.floor_cut.is_some() && level == at,
            subject: Some(Stance {
                flag_words: self.flag_words(),
                at: test.local,
                angle: test.angle,
            }),
            ..test.skip()
        };
        let mut named = false;
        let hits = world.area_placement_hits(test.lot, shape, at, test.others(), skip, ignore);
        match hits {
            Ok(mut hits) => {
                // Without the order only a lone object has a name.
                let ordered =
                    hits.len() < 2 || world.sort_by_tiles(test.lot, shape, at, &mut hits).is_ok();
                for id in hits {
                    if named && ordered {
                        break;
                    }
                    let helper = test.has(PLATFORM_WALLS);
                    let other = other_object(
                        world,
                        reader,
                        id,
                        self,
                        check.area,
                        &test,
                        (at, place),
                        helper,
                    );
                    let other = answered("area_object_state", other, || {
                        detail(&format!("other={id:016X}"))
                    })?;
                    match other {
                        Other::Skip => {}
                        _ if named => {
                            verdict.unnamed();
                            break;
                        }
                        Other::Unknown(why) => verdict
                            .unknown("area_object", || detail(&format!("other={id:016X} {why}"))),
                        // A decided answer needs no exception.
                        Other::Overlap { .. } if verdict.fail.is_some() => {}
                        Other::Overlap { .. } if self.scripted && scripted(reader, id) => {
                            match ask(id)? {
                                Some(true) => {}
                                Some(false) => {
                                    named = true;
                                    let code = self.overlap_code.map(|code| (code, id));
                                    verdict.fail(code, "area_object", || {
                                        detail(&format!("other={id:016X} script"))
                                    })
                                }
                                None => verdict.unknown("area_object", || {
                                    detail(&format!("other={id:016X} script"))
                                }),
                            }
                        }
                        Other::Overlap { .. } => {
                            named = true;
                            let code = self.overlap_code.map(|code| (code, id));
                            verdict
                                .fail(code, "area_object", || detail(&format!("other={id:016X}")))
                        }
                    }
                }
            }
            Err(Unsupported) => verdict.unknown("area_object", || detail("placements")),
        }
        // A Sim has no active areas, so the tiles do not give it. All of them
        // come after the objects, from one search around the tiles.
        if named || self.raised() {
            return Ok(());
        }
        let disc = sim_disc(shape, lot.dimensions()).ok_or(Unsupported);
        let disc = answered("area_sim_disc", disc, || detail(""))?;
        let query = SimQuery::new(lot, disc, at);
        let query = answered("area_sim_floor", query, || detail(""))?;
        // A decided answer needs neither a Sim nor an exception.
        if verdict.fail.is_some() {
            return Ok(());
        }
        let mut met = Vec::new();
        for &id in world.sims() {
            if ignore(id) {
                continue;
            }
            match sim_overlap(reader, world, lot, id, &query, at, shape) {
                Ok(false) => {}
                other => met.push((id, other)),
            }
        }
        let ordered = met.len() < 2 || sort_by_index(reader, &mut met);
        for (id, overlaps) in met {
            match overlaps {
                _ if named => {
                    if !ordered {
                        verdict.unnamed();
                    }
                    break;
                }
                Err(why) => verdict.unknown("area_sim", || {
                    let gap = sight::chain_gap(reader, id);
                    let gap = gap.map_or("known".into(), |gap| gap.to_string());
                    detail(&format!("sim={id:016X} body={why} chain={gap}"))
                }),
                Ok(_) => match ask(id)? {
                    Some(true) => {}
                    Some(false) => {
                        named = true;
                        verdict.fail(Some((0x10, id)), "area_sim", || {
                            detail(&format!("sim={id:016X}"))
                        })
                    }
                    None => {
                        verdict.unknown("area_sim", || detail(&format!("sim={id:016X} script")))
                    }
                },
            }
        }
        Ok(())
    }
}

/// Puts Sims into the order in which the search around an area finds them:
/// the spatial index gives a node before its children, and within a node the
/// body that moved last comes first. Returns whether every place is known;
/// without one the order stays as it was.
fn sort_by_index<T>(reader: &Reader, sims: &mut [(u64, T)]) -> bool {
    let place = |&(id, _): &(u64, T)| {
        let RangeRecord::Measured { node, .. } = RangeRecord::new(reader, id) else {
            return None;
        };
        let listed = reader.spatial_guids.iter().position(|&guid| guid == id);
        Some((id, (node?, Reverse(listed?))))
    };
    let Some(places) = sims.iter().map(place).collect::<Option<HashMap<_, _>>>() else {
        return false;
    };
    sims.sort_by_key(|(id, _)| &places[id]);
    true
}

/// Farther from its Sim than any body reaches, in metres. The largest species
/// box of the installed table reaches less than half as far.
const FARTHEST_BODY: f32 = 4.;

/// The index record of a body.
#[derive(Debug, PartialEq)]
pub(crate) struct BodyRecord(IndexItem);

/// The body of a Sim as far as `Reader::placement_state` settles it.
#[derive(Debug, PartialEq)]
pub(crate) enum SimBody {
    /// Both queries take only the records of shown objects.
    Hidden,
    /// Its record and the position of its Transform.
    At(BodyRecord, [f32; 3]),
}

/// What is not known of a Sim's body.
#[derive(Debug, PartialEq)]
pub(crate) enum SimGap {
    Missing,
    /// The shape. The position of its Transform tells a Sim far away.
    Shape(Option<[f32; 3]>),
    Pose,
    /// The bone that holds it: a point the body stays near, and how near.
    Bone([f32; 3], f32),
}

impl SimBody {
    pub(crate) fn read(reader: &Reader, guid: u64) -> Result<Self, SimGap> {
        let state = reader.world.handle_for_guid(guid);
        let state = state.and_then(|handle| reader.world.get(handle));
        let state = state.ok_or(SimGap::Missing)?;
        if !state.spatial.query_visible {
            return Ok(Self::Hidden);
        }
        let Some(shape) = sim_shape(reader, guid) else {
            let place = state.world_transform().map(|pose| pose.position);
            return Err(SimGap::Shape(place));
        };
        match sight::sim_stand(reader, guid, shape).ok_or(SimGap::Pose)? {
            sight::SimStand::At(body, position) => Ok(Self::At(BodyRecord(body), position)),
            sight::SimStand::Near(body, point, extra) => {
                Err(SimGap::Bone(point, body.bound_squared.sqrt() + extra))
            }
        }
    }
}

/// Whether a Sim on the area's level covers a part of the area, seen from
/// above in the pose of its body: upright, tilted or lying. A held Sim counts
/// with its own body. An error names what is not known of a body near the
/// area: its shape, bone or level. An unknown pose is an error at any
/// distance, as nothing tells how far the body is.
fn sim_overlap(
    reader: &Reader,
    world: &SavedSearchWorld<'_>,
    lot: &LotView,
    guid: u64,
    query: &SimQuery,
    level: i32,
    area: &[[f32; 2]],
) -> Result<bool, &'static str> {
    let known = match world.sim_body(reader, guid) {
        Ok(known) => known,
        Err(SimGap::Missing) => return Err("missing"),
        Err(SimGap::Pose) => return Err("pose"),
        Err(SimGap::Shape(place)) => {
            let far = place.is_some_and(|[x, _, z]| query.misses([x, z], FARTHEST_BODY));
            return far.then_some(false).ok_or("shape");
        }
        Err(SimGap::Bone([x, _, z], reach)) => {
            return query.misses([x, z], reach).then_some(false).ok_or("bone");
        }
    };
    let SimBody::At(BodyRecord(body), position) = &*known else {
        return Ok(false);
    };
    if !query.finds(body) {
        return Ok(false);
    }
    let stands = world.body_level(lot, *position);
    if stands.map_err(|_| "level")? != level {
        return Ok(false);
    }
    let corners = pair::outline(body, lot);
    // A body without an outline covers nothing.
    let Some(sides) = bounds(&corners) else {
        return Ok(false);
    };
    Ok(overlap(&corners, sides, area, bounds(area).ok_or("area")?))
}

/// The original's Sim query for an area: a sphere around the whole tiles under
/// it, on the area's floor.
struct SimQuery {
    /// World `[x, z]`.
    centre: [f32; 2],
    radius: f32,
    height: f32,
}

impl SimQuery {
    /// Lift of the sphere over a pool or a platform.
    const LIFT: f32 = 2.75;

    fn new(lot: &LotView, [x, z, radius]: [f32; 3], level: i32) -> Result<Self, Unsupported> {
        let point = LotPoint { x, y: 0., z };
        let mut height = lot.floor_at(point, level, false)?;
        if lot.in_pool(point, level)? {
            height += Self::LIFT;
        }
        Ok(Self {
            centre: lot.world_xz([x, z]),
            radius,
            height,
        })
    }

    /// Whether a body somewhere within `reach` of a point stays outside.
    fn misses(&self, point: [f32; 2], reach: f32) -> bool {
        let [x, z] = self.centre;
        (point[0] - x).hypot(point[1] - z) > self.radius + reach + 1e-3
    }

    /// Whether the sphere takes a body whose place is exact: its centre, or
    /// the lower end of a human capsule however it lies, is within the radius
    /// and the body's bound.
    fn finds(&self, body: &IndexItem) -> bool {
        let [x, z] = self.centre;
        body.touches_range(true, [x, self.height, z], self.radius) == Some(true)
    }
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
    /// They also meet when they need one side of a wall.
    Overlap {
        sides: bool,
    },
}

/// Whether an OBJD is the one named `PlatformHelper`, the object that stands
/// for a platform. The installed name table gives its instance, and 0 for an
/// unknown name.
fn is_platform_helper(key: Tgi) -> bool {
    let instance = crate::resources::guid_by_name(Some("PlatformHelper"));
    key.group == 0 && key.instance != 0 && key.instance == instance
}

/// The per-object filters of the original.
#[allow(clippy::too_many_arguments)]
fn other_object(
    world: &SavedSearchWorld<'_>,
    reader: &Reader,
    id: u64,
    subject: &OwnAreas,
    area: &OwnArea,
    test: &PlacementTest<'_>,
    (level, place): (i32, Option<Bounds>),
    skip_helper: bool,
) -> Result<Other, Unsupported> {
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
    if skip_helper && is_platform_helper(key) {
        return Ok(Other::Skip);
    }
    let catalog = match world.catalog(id) {
        Ok(Some(catalog)) => catalog,
        // A product that no package has is not tested.
        Ok(None) => return Ok(Other::Skip),
        Err(_) => return Ok(Other::Unknown("catalog")),
    };
    let product = Product::words(&catalog);
    let categories = product.categories;
    let counter = product.passage();
    let hit = area.intersection;
    if hit & NO_LIKES != 0
        && subject.flag_words() == [catalog.object_flags, catalog.secondary_flags]
    {
        // Objects that stack on their like also have to stand in one pose.
        return Ok(if categories & 0x6_0000 != 0 {
            Other::Unknown("stacked")
        } else {
            Other::Skip
        });
    }
    if (hit & NO_COUNTERS != 0 && counter) || (hit & NO_WINDOWS != 0 && categories & 4 != 0) {
        return Ok(Other::Skip);
    }
    // An object in a slot counts only when the slot or its catalog says so.
    if state.transform.and_then(|t| t.parent).is_some() {
        match world.idle_in_slot(id) {
            Some(false) => {}
            Some(true) => return Ok(Other::Skip),
            None => return Ok(Other::Unknown("slot")),
        }
    }
    // One that can also stand on the floor counts as standing there when its
    // Location has a height.
    let either = product.object & 0x100_0000 != 0;
    let elevation = reader.components.get(&id).map(|own| own.elevation);
    let off_wall = either && elevation.is_some_and(|height| height != 0.);
    let own = Placed {
        product: subject.product,
        off_wall: subject.product.either(),
        octant: Some(octant(test.angle)),
    };
    let other = Placed {
        product,
        off_wall,
        octant: Placement::read(reader, id).map(Placement::octant),
    };
    let (boxes, mounted, sides) = match meeting(&own, &other, subject.stood) {
        Meeting::Never => return Ok(Other::Skip),
        Meeting::Counts {
            boxes,
            heights,
            sides,
        } => (boxes, heights, sides),
    };
    match model_box(reader, state) {
        Some(false) => return Ok(Other::Skip),
        None => return Ok(Other::Unknown("model bounds")),
        Some(true) => {}
    }
    // A pair of which one object stands on a roof or has object flag 10 may
    // be apart in height, as may any pair with such a wall object. An empty
    // model box never is.
    let raised = product.under_ceiling() || on_roof(state.location);
    let raised = raised != subject.raised();
    let flue = |own: &Product, other: &Product| own.hearth() && other.chimney();
    if flue(&subject.product, &product) || flue(&product, &subject.product) {
        // The original takes some of these pairs for parts of one chimney.
        return Ok(Other::Unknown("chimney"));
    }
    if !subject.boxless() && boxes && (raised || mounted) {
        let Some(location) = state.location else {
            return Ok(Other::Unknown("vertical"));
        };
        let on = if location.level == i32::MAX {
            0
        } else {
            location.level
        };
        if on == level {
            let (Some(subject), Some(other)) = (place, placed_box(reader, state)) else {
                return Ok(Other::Unknown("vertical"));
            };
            // Object flag 20 takes a garage door out of this rule.
            let door =
                product.object & 0x10_0000 == 0 && catalog.build_categories & 0x4000_010a != 0;
            if apart(subject, other, raised, door) {
                return Ok(Other::Skip);
            }
        }
    }
    Ok(Other::Overlap { sides })
}

/// The world box around the box of an object's model or plants in its pose.
pub(in crate::saved_native_reader) fn placed_box(
    reader: &Reader,
    object: &NativeObjectState,
) -> Option<Bounds> {
    let corners = if object.spatial.model {
        map_tag::local_bounds(reader, object).ok()?
    } else {
        plant_box(reader, object)?
    };
    let pose = reader.world.transform_pose(object.guid)?;
    let axes = [pose.x_axis(), pose.up, pose.z_axis()];
    Some(world_box(axes, pose.position, corners))
}

/// The world box of a model box at a tested place. The original takes the
/// bounds of the eight turned corners, so the sides of a turned over box do
/// not matter.
fn box_in(matrix: [[f32; 4]; 4], height: f32, [low, high]: Bounds) -> Bounds {
    let [x, y, z, at] = matrix.map(|[x, y, z, _]| [x, y, z]);
    let sorted = [
        std::array::from_fn(|i| low[i].min(high[i])),
        std::array::from_fn(|i| low[i].max(high[i])),
    ];
    world_box([x, y, z], [at[0], at[1] + height, at[2]], sorted)
}

/// The world box around a box given in the frame of these axes.
fn world_box(axes: [[f32; 3]; 3], origin: [f32; 3], [low, high]: Bounds) -> Bounds {
    let mut middle = origin;
    let mut half = [0_f32; 3];
    for (axis, (low, high)) in axes.iter().zip(low.into_iter().zip(high)) {
        for i in 0..3 {
            middle[i] += axis[i] * (low + high) * 0.5;
            half[i] += axis[i].abs() * (high - low) * 0.5;
        }
    }
    [
        std::array::from_fn(|i| middle[i] - half[i]),
        std::array::from_fn(|i| middle[i] + half[i]),
    ]
}

/// Whether the world boxes of a pair are apart, so that their areas do not
/// count. The boxes of a raised pair are compared as they are, and contact
/// is not apart. A wall object is compared by height alone, and nothing is
/// apart below a door, a window or an arch.
fn apart(subject: Bounds, other: Bounds, raised: bool, door: bool) -> bool {
    const NEAR: f32 = 1. / 65536.;
    let gaps = |i: usize| [other[0][i] - subject[1][i], subject[0][i] - other[1][i]];
    if raised {
        return (0..3).any(|i| gaps(i).iter().any(|&gap| gap > 0.));
    }
    let [below, above] = gaps(1);
    above > NEAR || (below > NEAR && !door)
}

/// Whether an object in a slot takes part in the overlap check: its catalog
/// or its slot says so. A parent without this slot, as a bone, never does.
fn slot_child_counts(
    reader: &Reader,
    child: &NativeObjectState,
    objd: Option<&[u8]>,
) -> Option<bool> {
    // Without a catalog entry the slot alone decides.
    if let Some(objd) = objd {
        if objd::slot_placement_flags(objd).ok()? & 0x800_0000 != 0 {
            return Some(true);
        }
    }
    let parent = child.transform?.parent?;
    let holder = reader
        .world
        .get(reader.world.handle_for_guid(parent.guid)?)?;
    let Some(key) = holder.slot_resource else {
        return Some(false);
    };
    let table = crate::slots::read_slot_resource(key, |bytes| Ok(lot::parse_slot_table(bytes)?));
    let flags = table
        .ok()?
        .named_slot(parent.slot_hash)
        .and_then(|slot| slot.flags);
    Some(flags.is_some_and(|flags| flags & 0x0c00_1a00 != 0))
}

/// Whether the overlap check passes over this object because it is in a slot.
pub(crate) fn idle_in_slot(reader: &Reader, id: u64) -> Option<bool> {
    let world = &reader.world;
    let state = world.get(world.handle_for_guid(id)?)?;
    if state.transform.and_then(|t| t.parent).is_none() {
        return Some(false);
    }
    let Some(key) = state.catalog.filter(|key| key.type_id == types::OBJD) else {
        return Some(true);
    };
    let data = crate::object_factory::saved_or_catalog(key).ok()?;
    Some(!slot_child_counts(reader, state, data.as_deref())?)
}

/// Whether the storeys above leave a corner free outside any roof: `high` is
/// the subject's height above its floor plus the top of its model box.
fn storeys_clear(
    lot: &LotView,
    point: LotPoint,
    level: i32,
    high: f32,
) -> Result<bool, Unsupported> {
    let tile = [point.x, point.z].map(|v| v.floor() as i32);
    if matches!(lot.foundation_kind(tile, level)?, Some(3 | 6)) || !lot.contains(point) {
        return Ok(true);
    }
    if level != 0 && high < 3. {
        // Only the low foundation under this very point limits the height.
        let side = sector_mask([point.x, point.z].map(f32::fract));
        let low = lot.deck.sector_material(tile, level, side, false)? == Some(4);
        return Ok(!low || high < 1.125);
    }
    let base = lot.floor(point, level)? as f32;
    let [_, highest] = lot.level_range();
    for i in 1..=storeys(level, high) {
        let above = level + i;
        if above > highest {
            return Ok(true);
        }
        let free = if level < 0 {
            high <= i as f32 * 3.
                || (above != 0
                    && lot.basement_tile(point, above)?
                    && !lot.floor_in_sectors(tile, above, 15)?)
        } else {
            lot.floor(point, above)? - f64::from(base) >= f64::from(high)
                || !lot.floor_in_sectors(tile, above, 15)?
        };
        if !free {
            return Ok(false);
        }
    }
    Ok(true)
}

/// How many storeys above its own a model of this height can reach.
fn storeys(level: i32, high: f32) -> i32 {
    let tall = (f64::from(high * (1. / 3.)).ceil() as i32).clamp(1, 3);
    match level {
        0.. => tall,
        _ => tall.min(-level),
    }
}

/// The lot-local box of a stair flight and the storeys at its two ends.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Flight {
    /// `[left, top, right, bottom]`.
    limits: [f32; 4],
    levels: [i32; 2],
    /// The upper end `[x, z]` and the lower one.
    ends: [[f32; 2]; 2],
    /// Direction in quarter turns times two.
    orientation: u32,
}

impl Flight {
    /// Whether the outline of a flat subject on `level` meets the part of the
    /// flight that this storey keeps clear. Each further storey takes 4 m
    /// away, and at the ground 4 m stay at most. `landings` adds a metre at
    /// an end on this level.
    fn crosses(&self, outline: &[[f32; 2]], limits: [f32; 4], level: i32, landings: bool) -> bool {
        const STOREY: f32 = 4.;
        let [bottom, top] = self.levels;
        if !(bottom..=top).contains(&level) {
            return false;
        }
        let [x0, z0, x1, z1] = self.limits;
        let mut part = [x0 + EDGE, z0 + EDGE, x1 - EDGE, z1 - EDGE];
        let near = if landings { LANDING } else { 0. };
        if limits[0] >= part[2] + near
            || limits[2] <= part[0] - near
            || limits[1] >= part[3] + near
            || limits[3] <= part[1] - near
        {
            return false;
        }
        part = [
            part[0] + EDGE,
            part[1] + EDGE,
            part[2] - EDGE,
            part[3] - EDGE,
        ];
        // The sides of `part` at the lower and the upper end, and the way up.
        let sides = match self.orientation {
            0 => Some((2, 0, -1.)),
            2 => Some((1, 3, 1.)),
            4 => Some((0, 2, 1.)),
            6 => Some((3, 1, -1.)),
            _ => None,
        };
        if let Some((low, high, up)) = sides {
            if top > bottom {
                part[low] += up * STOREY * (level - 1 - bottom).max(0) as f32;
                part[high] -= up * STOREY * (top - level - 1).max(0) as f32;
                if matches!(level, -1 | 0) && level - bottom <= 1 {
                    while (part[high] - part[low]) * up > STOREY {
                        if level == bottom {
                            part[high] -= up;
                        } else {
                            part[low] += up;
                        }
                    }
                }
            }
            if landings && level == bottom {
                part[low] -= up;
            }
            if landings && level == top {
                part[high] += up;
            }
        }
        let [x0, z0, x1, z1] = part;
        let part = [[x0, z0], [x0, z1], [x1, z1], [x1, z0]];
        bounds(&part).is_some_and(|edges| overlap(outline, limits, &part, edges))
    }

    /// Whether the box of the flight, without its outer centimetre, meets the
    /// rectangle.
    fn under(&self, [left, back, right, front]: [f32; 4]) -> bool {
        let [x0, z0, x1, z1] = self.limits;
        left <= x1 - EDGE && x0 + EDGE <= right && back <= z1 - EDGE && z0 + EDGE <= front
    }

    /// Whether a box that meets the flight from above meets its steps or the
    /// 2.5 m over its upper end. `upper` is the floor at the upper end, plain
    /// and with its platform, and `lower` the one at the lower end. A
    /// `raised` subject may not meet the box of the flight at all.
    fn meets(
        &self,
        [left, back, right, front]: [f32; 4],
        [bottom, top]: [f32; 2],
        upper: [f32; 2],
        lower: f32,
        raised: bool,
    ) -> bool {
        const RISE: f32 = 0.75;
        let [x0, z0, x1, z1] = self.limits;
        let [low, high] = [upper[1].min(lower), upper[1].max(lower)];
        if bottom <= high + 2.5 && high - 0.02 <= top {
            return true;
        }
        if bottom > high || low > top {
            return false;
        }
        if raised {
            return true;
        }
        // The original looks for corners of the common box on both sides of
        // the slope, once that box is made 0.75 m higher.
        let xs = [left.max(x0 + EDGE), right.min(x1 - EDGE)];
        let zs = [back.max(z0 + EDGE), front.min(z1 - EDGE)];
        let ys = [bottom.max(low), top.min(high) + 0.75];
        let step = |x: f32, z: f32| {
            let [end_x, end_z] = self.ends[0];
            let run = match self.orientation {
                0 | 4 => (x - end_x).abs(),
                2 | 6 => (z - end_z).abs(),
                _ => 0.,
            };
            upper[0] - run * RISE - 0.15
        };
        let above = xs
            .iter()
            .flat_map(|&x| zs.map(|z| step(x, z)))
            .flat_map(|step| ys.map(|y| step <= y));
        let count = above.filter(|&above| above).count();
        count != 0 && count != 8
    }

    /// Whether the rectangle covers a landing on this level: the metre past
    /// the end of the flight, over its width.
    fn lands_in(&self, [left, back, right, front]: [f32; 4], level: i32) -> bool {
        let [upper, lower] = self.ends;
        let step = match self.orientation {
            0 => [-LANDING, 0.],
            2 => [0., LANDING],
            4 => [LANDING, 0.],
            6 => [0., -LANDING],
            // The original leaves the landings of another direction unset.
            _ => return false,
        };
        let covers = |end: [f32; 2], other: [f32; 2], step: [f32; 2]| {
            // Across the flight a landing runs from one end to the other.
            let far: [f32; 2] = std::array::from_fn(|i| {
                if step[i] == 0. {
                    other[i]
                } else {
                    end[i] + step[i]
                }
            });
            left + EDGE < end[0].max(far[0])
                && end[0].min(far[0]) < right - EDGE
                && back + EDGE < end[1].max(far[1])
                && end[1].min(far[1]) < front - EDGE
        };
        let [bottom, top] = self.levels;
        (top == level && covers(upper, lower, step))
            || (bottom == level && covers(lower, upper, step.map(|v| -v)))
    }
}

/// The box between the two saved ends of every modular stair flight. The
/// original tests the area against the lot's flight table, which this
/// resource saves.
fn stair_flights(package: &Package, lot: u64) -> Result<Vec<Flight>, Unsupported> {
    let key = oh_dbpf::Tgi {
        type_id: lot::MODULAR_STAIRS_TYPE,
        group: 0,
        instance: lot,
    };
    let Some(bytes) = package.stream(key).map_err(|_| Unsupported)? else {
        return Ok(Vec::new());
    };
    let flights = lot::parse_modular_stairs(&bytes).map_err(|_| Unsupported)?;
    Ok(flights
        .iter()
        .map(|flight| {
            let [a, b] = [flight.from, flight.to];
            Flight {
                limits: [a.x.min(b.x), a.z.min(b.z), a.x.max(b.x), a.z.max(b.z)],
                levels: [a.level.min(b.level), a.level.max(b.level)],
                ends: [[a.x, a.z], [b.x, b.z]],
                orientation: flight.orientation,
            }
        })
        .collect())
}

/// The box of a flight and the subject's box at a landing lose this margin.
const EDGE: f32 = 0.01;

/// Bounds of a rectangle of the subject's frame at a position and angle.
fn turned([left, back, right, front]: [f32; 4], [x, z]: [f32; 2], angle: f32) -> [f32; 4] {
    let (s, c) = angle.sin_cos();
    let corners = [[left, back], [right, back], [right, front], [left, front]];
    let corners = corners.map(|[u, v]| [u * c + v * s + x, v * c - u * s + z]);
    let edge = |i: usize, pick: fn(f32, f32) -> f32| {
        let mut values = corners.iter().map(|corner| corner[i]);
        let first = values.next().unwrap_or_default();
        values.fold(first, pick)
    };
    [
        edge(0, f32::min),
        edge(1, f32::min),
        edge(0, f32::max),
        edge(1, f32::max),
    ]
}

/// Whether the model box in the subject's own frame, grown by 0.25 m, holds
/// the area. The original compares it with the area's place on the lot, so
/// this is true only beside the lot's corner.
fn keeps([left, back, right, front]: [f32; 4], area: [f32; 4]) -> bool {
    const NEAR: f32 = 0.25;
    left - NEAR <= area[0]
        && back - NEAR <= area[1]
        && area[2] <= right + NEAR
        && area[3] <= front + NEAR
}

/// How far a stair landing reaches past the end of its flight.
const LANDING: f32 = 1.;

#[cfg(test)]
mod tests {
    use super::*;

    /// Only the middle of an area lifts the sphere over a pool.
    #[test]
    fn a_pool_beside_the_middle_of_an_area_does_not_lift_the_sim_query() {
        use crate::route_search::height::foundation::tests::{mounted, package};
        let objects = oh_world::native_objects::NativeObjects::from_saved([]).unwrap();
        let package = package([11; 4], 0, 0.);
        let world = mounted(&objects, &package, None);
        let lot = world.lot(0x77).unwrap();
        let height = |high: f32| {
            let shape = [[0.2, 0.2], [high, 0.2], [high, high], [0.2, high]];
            let disc = sim_disc(&shape, lot.dimensions()).unwrap();
            SimQuery::new(lot, disc, 0).unwrap().height
        };
        assert_eq!([0.8, 1.8].map(height), [7.75, 5.]);
    }

    #[test]
    fn a_failure_without_an_established_number_says_so() {
        assert_eq!(coded(Some((2, 0)), "area=1".into()), "area=1");
        assert_eq!(coded(None, "area=1".into()), "area=1 code=unknown");
    }

    #[test]
    fn a_new_house_without_fence_posts_has_no_post() {
        let key = Tgi {
            type_id: fence_posts::TYPE,
            group: 0,
            instance: 0x77,
        };
        let package = crate::route_search::world_lot::tests::lot_package(0., [0, 0]);
        let package = package.with_overlay([(key, None)]).unwrap();
        assert!(matches!(post_at(&package, 0x77, 0, [1., 1.]), Ok(None)));
    }

    fn sector() -> AreaSector {
        AreaSector::default()
    }

    #[test]
    fn a_side_takes_the_whole_edges_of_the_tiles_it_enters() {
        // Along a grid line, within one tile and over the border of two.
        assert_eq!(side_edges([0.1, 0.9], [0.9, 0.9]), [[[1, 1], [0, 1]]]);
        assert_eq!(
            side_edges([1.4, 0.1], [0.6, 0.1]),
            [[[1, 0], [2, 0]], [[0, 0], [1, 0]]]
        );
        // Along the diagonals of three tiles, and of one the other way.
        assert_eq!(
            side_edges([0.5, 0.5], [2.5, 2.5]),
            [[[1, 1], [0, 0]], [[2, 2], [1, 1]], [[3, 3], [2, 2]]]
        );
        assert_eq!(side_edges([0.3, 0.7], [0.7, 0.3]), [[[1, 0], [0, 1]]]);
        assert!(side_edges([0.5, 0.5], [0.505, 0.5]).is_empty());
    }

    /// Rounding can carry a corner over an edge, as at 3.0500002 of a side
    /// from 1.05. No edge may be left out then.
    #[test]
    fn no_edge_of_a_long_side_is_left_out() {
        for tenth in 0..400 {
            for (low, length) in [(tenth as f32 * 0.1 + 0.05, 3.9), (tenth as f32 * 0.1, 4.7)] {
                for ends in [[low, low + length], [low + length, low]] {
                    let [from, to] = ends.map(|x| [x, 7.]);
                    let edges = side_edges(from, to);
                    for (n, [[a, _], [b, _]]) in edges.iter().enumerate() {
                        assert_eq!((a - b).abs(), 1, "{from:?} {to:?} {edges:?}");
                        assert!(n == 0 || edges[n - 1][0][0] == *b, "{edges:?}");
                    }
                }
            }
        }
    }

    #[test]
    fn the_side_box_joins_the_areas_of_the_subjects_own_level() {
        let area = |offset, [x, z]: [f32; 2]| OwnArea {
            name: 0,
            points: vec![[-x, -z], [x, -z], [x, z], [-x, z]],
            offset,
            intersection: 0,
            surface: 3,
            attributes: 3,
        };
        let areas = [area(0, [0.4, 0.1]), area(1, [2., 2.])];
        let expected = [[-0.4, 0.25], [0.4, 0.25], [0.4, -0.25], [-0.4, -0.25]];
        assert_eq!(side_box(&areas), Some(expected));
        assert_eq!(side_box(&areas[1..]), None);
    }

    #[test]
    fn one_ground_bit_takes_only_its_own_kind_of_ground() {
        let bare = sector();
        let painted = AreaSector { finish: 3, ..bare };
        let pond = AreaSector { pond: true, ..bare };
        for (mask, answers) in [(1, [true, false]), (2, [false, true])] {
            for (sector, answer) in [bare, painted].iter().zip(answers) {
                let passes = surface_passes(mask, 0, false, sector);
                assert_eq!(passes, answer, "{mask} {sector:?}");
            }
            assert!(!surface_passes(mask, 0, false, &pond));
        }
        // Fireplaces take any ground with 0x23, fountain jets with 0x3f.
        for mask in [0x20, 0x23, 0x3f] {
            assert!(known_surface(mask, false));
            assert!(surface_passes(mask, 1, false, &pond));
        }
        for mask in [0x100, 0x10003] {
            assert!(!known_surface(mask, false));
        }
        // The bit for a roof is read of an object on one only.
        assert!(known_surface(0x80, false) && !known_surface(0x80, true));
    }

    #[test]
    fn an_area_without_ground_takes_only_the_sea() {
        let bare = sector();
        let sea = AreaSector { sea: true, ..bare };
        for (in_sea, on_sea) in [(false, false), (true, true)] {
            assert!(!surface_passes(0, 0, in_sea, &bare));
            assert_eq!(surface_passes(0, 0, in_sea, &sea), on_sea);
        }
        assert!(!surface_passes(0, 0, false, &bare));
        assert!(surface_passes(0, 1, true, &sea));
    }

    #[test]
    fn ground_areas_accept_bare_dry_terrain_or_a_painted_floor() {
        let dry = sector();
        assert!(surface_passes(GROUND, 0, false, &dry));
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
            assert!(!surface_passes(GROUND, 0, false, &wet));
        }
        let painted = AreaSector {
            finish: 3,
            sea: true,
            ..dry
        };
        assert!(surface_passes(GROUND, 0, false, &painted));
        let pool = AreaSector {
            kind: Some(3),
            ..painted
        };
        assert!(!surface_passes(GROUND, 0, false, &pool));
        assert!(!surface_passes(GROUND, 1, false, &dry));
        // AllowInSea takes every sector of the sea and nothing else.
        let sea = AreaSector { sea: true, ..dry };
        assert!(surface_passes(GROUND, 0, true, &sea));
        let pond = AreaSector { pond: true, ..dry };
        assert!(!surface_passes(GROUND, 0, true, &pond));
    }

    #[test]
    fn a_model_reaches_at_most_three_storeys_and_none_past_the_ground() {
        for (level, high, count) in [
            (0, 0., 1),
            (0, 3., 1),
            (0, 3.1, 2),
            (2, 40., 3),
            (-1, 8., 1),
            (-2, 3., 1),
            (-2, 8., 2),
            (-5, 40., 3),
        ] {
            assert_eq!(storeys(level, high), count, "{level} {high}");
        }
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
            Ok(vec![Flight {
                limits: [14., 32., 14.25, 34.],
                levels: [0, 1],
                ends: [[14., 34.], [14.25, 32.]],
                orientation: 4,
            }])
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
    fn an_object_is_listed_on_the_tiles_that_it_enters() {
        let square = |[x, z]: [f32; 2], half: f32| {
            let [left, right] = [x - half, x + half];
            vec![
                [left, z - half],
                [left, z + half],
                [right, z + half],
                [right, z - half],
            ]
        };
        let own = square([1.5, 1.5], 0.3);
        for (other, answer) in [
            ([1.1, 1.1], Some(true)),
            // On the next tile, but over the edge of this one.
            ([2.1, 1.5], Some(true)),
            ([2.5, 1.5], Some(false)),
            // Up to the edge.
            ([2.2, 1.5], None),
        ] {
            assert_eq!(on_tiles(&own, &[square(other, 0.2)]), answer, "{other:?}");
        }
    }

    #[test]
    fn a_box_meets_a_flight_or_a_landing_on_its_own_level() {
        // Up towards smaller x, from the ground to level 1.
        let flight = Flight {
            limits: [13., 20., 17., 21.],
            levels: [0, 1],
            ends: [[13., 20.], [17., 21.]],
            orientation: 0,
        };
        let at = |x: f32, z: f32| turned([-0.5, -0.5, 0.5, 0.5], [x, z], 0.);
        assert!(flight.under(at(15.5, 20.5)));
        assert!(!flight.under(at(12.5, 20.5)) && !flight.under(at(15.5, 21.5)));
        // The upper landing lies past x = 13, the lower one past x = 17.
        for (x, level, answer) in [
            (12.5, 1, true),
            (12.5, 0, false),
            (11.5, 1, false),
            (17.5, 0, true),
            (17.5, 1, false),
            (18.5, 0, false),
        ] {
            assert_eq!(flight.lands_in(at(x, 20.5), level), answer, "{x} {level}");
        }
        assert!(!flight.lands_in(at(12.5, 21.5), 1));
        // Both ends on one level have both landings.
        let flat = Flight {
            levels: [0, 0],
            ..flight
        };
        assert!(flat.lands_in(at(12.5, 20.5), 0) && flat.lands_in(at(17.5, 20.5), 0));
        // Steps from 11 m down to 8 m at x = 17, on a floor at 8 m.
        let meets = |x: f32, bottom: f32, height: f32| {
            flight.meets(
                at(x, 20.5),
                [bottom, bottom + height],
                [11., 11.],
                8.,
                false,
            )
        };
        assert!(meets(15.5, 8., 1.8) && meets(16.8, 8., 1.));
        // Over the upper floor the space for a head stays free.
        assert!(meets(15.5, 11., 1.) && !meets(15.5, 13.6, 1.));
        // A storey below nothing reaches the steps.
        assert!(!meets(15.5, 5., 1.));
        // A box turned by an eighth reaches further.
        let [left, back, right, front] = turned(
            [-0.5, -0.5, 0.5, 0.5],
            [2., 3.],
            std::f32::consts::FRAC_PI_4,
        );
        let reach = std::f32::consts::FRAC_1_SQRT_2;
        for (edge, expected) in [
            (left, 2. - reach),
            (back, 3. - reach),
            (right, 2. + reach),
            (front, 3. + reach),
        ] {
            assert!((edge - expected).abs() < 1e-6);
        }
    }

    #[test]
    fn a_flat_outline_crosses_the_part_of_a_flight_its_storey_sees() {
        // 8 m up towards larger x over two storeys.
        let flight = Flight {
            limits: [10., 20., 18., 21.],
            levels: [0, 2],
            ends: [[18., 20.], [10., 21.]],
            orientation: 4,
        };
        let at = |flight: &Flight, x: f32, level, landings| {
            let area = [x - 0.1, 20.4, x + 0.1, 20.6];
            let [x0, z0, x1, z1] = area;
            let outline = [[x0, z0], [x0, z1], [x1, z1], [x1, z0]];
            flight.crosses(&outline, area, level, landings)
        };
        for (level, landings, inside, outside) in [
            (0, false, [10.2, 13.8], [9.8, 14.3]),
            (0, true, [9.2, 13.8], [8.8, 14.3]),
            // The middle storey counts as the one above the lower end only
            // on the two storeys at the ground.
            (1, true, [10.2, 17.8], [9.8, 18.3]),
            (2, true, [14.2, 18.8], [13.8, 19.2]),
            (2, false, [14.2, 17.8], [13.8, 18.3]),
        ] {
            for (xs, answer) in [(inside, true), (outside, false)] {
                for x in xs {
                    assert_eq!(at(&flight, x, level, landings), answer, "{level} {x}");
                }
            }
        }
        assert!(!at(&flight, 12., 3, true) && !at(&flight, 12., -1, true));
        // The other way up the storey above the ground keeps the far part.
        let cellar = Flight {
            limits: [10., 20., 16., 21.],
            levels: [-1, 0],
            ends: [[10., 20.], [16., 21.]],
            orientation: 0,
        };
        assert!(at(&cellar, 13.5, 0, false) && !at(&cellar, 14.3, 0, false));
        assert!(!at(&cellar, 11.7, -1, false) && at(&cellar, 12.3, -1, false));
        // Steps within one storey count as a whole.
        let steps = Flight {
            levels: [0, 0],
            ..flight
        };
        assert!(at(&steps, 17.8, 0, false) && !at(&steps, 18.8, 0, false));
        assert!(at(&steps, 18.8, 0, true) && at(&steps, 9.2, 0, true));
        assert!(!at(&steps, 19.2, 0, true));
    }

    #[test]
    fn a_box_turned_on_the_spot_keeps_its_corners_inside() {
        let (s, c) = std::f32::consts::FRAC_PI_4.sin_cos();
        let axes = [[c, 0., -s], [0., 1., 0.], [s, 0., c]];
        let [low, high] = world_box(axes, [10., 5., 20.], [[-1., 0., -1.], [1., 2., 1.]]);
        let half = 2_f32.sqrt();
        for (at, answer) in low.iter().zip([10. - half, 5., 20. - half]) {
            assert!((at - answer).abs() < 1e-5, "{low:?}");
        }
        for (at, answer) in high.iter().zip([10. + half, 7., 20. + half]) {
            assert!((at - answer).abs() < 1e-5, "{high:?}");
        }
    }

    #[test]
    fn a_world_box_turns_with_the_object() {
        // The X axis of the object points along -Z of the world.
        let axes = [[0., 0., -1.], [0., 1., 0.], [1., 0., 0.]];
        let turned = world_box(axes, [10., 5., 20.], [[1., 0., 2.], [4., 1., 7.]]);
        assert_eq!(turned, [[12., 5., 16.], [17., 6., 19.]]);
    }

    #[test]
    fn a_pair_is_apart_by_the_world_boxes() {
        let at = |x: f32, [low, high]: [f32; 2]| [[x, low, 0.], [x + 1., high, 1.]];
        let tile = at(0., [5., 6.]);
        // Heights that overlap leave the plan to decide.
        assert!(apart(tile, at(1.1, [5., 7.]), true, false));
        assert!(!apart(tile, at(1., [5., 7.]), true, false));
        // A wall object is compared by height wherever it is.
        assert!(!apart(tile, at(1.1, [5., 7.]), false, false));
        let apart =
            |tile: [f32; 2], other, raised, door| apart(at(0., tile), at(0., other), raised, door);
        let tile = [5., 6.];
        // A ceiling lamp above it, and boxes that touch.
        assert!(apart(tile, [7.4, 7.9], true, false));
        assert!(apart(tile, [3., 4.9], true, false));
        assert!(!apart(tile, [6., 7.], true, false));
        // A door from the floor up, and a wall object above or below.
        assert!(!apart(tile, [5., 7.8], false, true));
        assert!(apart(tile, [6.5, 7.8], false, false));
        assert!(!apart(tile, [6.5, 7.8], false, true));
        for door in [false, true] {
            assert!(apart(tile, [3., 4.5], false, door));
            assert!(!apart(tile, [6., 7.], false, door));
        }
    }

    #[test]
    fn air_areas_need_open_space_on_every_storey() {
        let open = sector();
        assert!(surface_passes(AIR, 1, false, &open));
        let floor = AreaSector { finish: 1, ..open };
        assert!(!surface_passes(AIR, 2, false, &floor));
        let pool = AreaSector {
            kind: Some(6),
            pool_here: true,
            ..open
        };
        assert!(!surface_passes(AIR, 1, false, &pool));
        // Bare terrain or water takes the air of the ground floor. Below it
        // earth carries neither floor nor terrain. The sea always passes.
        assert!(!surface_passes(AIR, 0, false, &open));
        let over_pool = AreaSector {
            pool_below: true,
            ..open
        };
        assert!(surface_passes(AIR, 0, false, &over_pool));
        let pond = AreaSector { pond: true, ..open };
        assert!(!surface_passes(AIR, 0, false, &pond));
        let sea = AreaSector { sea: true, ..pond };
        assert!(surface_passes(AIR, 0, false, &sea));
        assert!(surface_passes(AIR, -1, false, &open));
        assert!(!surface_passes(AIR, -1, false, &floor));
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
                let (mut fails, mut rooms) = (0, true);
                for &(tile, side) in &sectors {
                    let facts = lot.area_sector(tile, at, side, world.sea_height()).unwrap();
                    fails += usize::from(!surface_passes(mask, at, false, &facts));
                    rooms &=
                        room_passes(OUTSIDE, world.sector_room(HOME, tile, at, side, 0).unwrap());
                }
                let walls = world.area_wall(HOME, &shape, at, [false; 2]);
                row += &format!(
                    " {name:08X}:sectors={} surface_fail={fails} rooms={rooms} walls={walls:?}",
                    sectors.len()
                );
            }
            println!("{row}");
        }
    }
}
