//! Placement-area queries in the lot's local frame.

use super::{LotGrids, SavedSearchWorld, Unsupported};
use crate::route_search::candidate::OCCUPYING_OBJECT;
use crate::route_search::planner::world_grid::{bounds, overlap};
#[cfg(native_stubs)]
use crate::{
    route_search::{
        world_candidate::area_queries::{SectorCache, WallCache},
        world_lot::LotView,
    },
    saved_native_reader::{
        placement::{SimBody, SimGap},
        query_cache_mode, QueryCacheMode, Reader,
    },
};
use oh_formats::objd::Routing;
#[cfg(native_stubs)]
use oh_world::native_objects::NativeObjectState;
#[cfg(native_stubs)]
use std::{cell::OnceCell, rc::Rc, sync::Arc};
use std::{cell::RefCell, collections::HashMap};

type Point = [f32; 2];

#[derive(Clone, PartialEq)]
struct Area {
    points: Vec<Point>,
    bounds: [f32; 4],
    intersection: u32,
    /// The area only discourages placement (state flag 3).
    discouraged: bool,
    /// The tiles the owner is listed on, where a test has to meet one of
    /// them before it sees the area. An error stands for a contour that could
    /// not be worked out: a test that may meet it has no answer.
    listed: Option<Result<Tiles, Unsupported>>,
}

impl Area {
    /// Whether the area only stands for a contour that was not worked out.
    fn unread(&self) -> bool {
        self.listed.as_ref().is_some_and(Result::is_err)
    }
}

/// First X and Z, then the ends past the last ones.
type Tiles = [i32; 4];

#[derive(Default, Clone, PartialEq)]
struct Projection {
    tile_exempt: bool,
    areas: Vec<Area>,
}

impl Projection {
    /// The areas for a query that needs their exact outlines.
    fn read(self) -> Result<Vec<Area>, Unsupported> {
        if self.areas.iter().any(Area::unread) {
            return Err(Unsupported);
        }
        Ok(self.areas)
    }
}

#[derive(Clone, PartialEq)]
pub(in crate::route_search) struct Placement {
    owner: u64,
    flags: u32,
    projection: Projection,
}

type Floor = Result<Vec<Placement>, Unsupported>;

/// Area flags of which one is enough to list the owner on its tiles.
#[cfg(native_stubs)]
const LISTING_AREAS: u32 = 0x11;

/// Which flags select another object's areas for an intersection test.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum OtherAreas {
    /// Placement and enabled (`0x5`).
    Placement,
    /// Routing and enabled (`0x6`): TemporaryPlacement in the tile test.
    Routing,
    /// TemporaryPlacement in an area test: routing areas, except placement
    /// areas for catalogs with the counter rule.
    Temporary,
    /// Every enabled area (`0x4`), of doors, gates and entered objects only.
    Doors,
}

/// Catalog flags of a door and a gate, and the secondary flag of an object
/// that Sims enter.
const DOORS: u32 = 0x8 | 0x20;
const ENTERED: u32 = 0x1000;

/// Placement options that leave other objects or areas out of a test.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Skip {
    /// Whole objects of the counter and door categories.
    pub(crate) doors: bool,
    /// Areas that only discourage placement.
    pub(crate) discouraged: bool,
    /// Set for a subject that cuts the floor: the stacking areas of rugs
    /// are not left out.
    pub(crate) but_rugs: bool,
    /// The tested object, for areas that leave out their like.
    pub(crate) subject: Option<Stance>,
}

/// Catalog flag words of a tested object, its position on the lot and its
/// angle there.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Stance {
    pub(crate) flag_words: [u32; 2],
    pub(crate) at: Point,
    pub(crate) angle: f32,
}

/// Whether two poses on a lot are one: positions within 2^-16 m and the same
/// angle to the bit. `None` for angles that differ by no more than the
/// rounding of their sources.
#[cfg(native_stubs)]
fn one_pose(at: Point, angle: f32, other: Point, other_angle: f32) -> Option<bool> {
    const NEAR: f32 = 1. / 65536.;
    const ROUNDING: f32 = 1e-4;
    if (0..2).any(|i| (at[i] - other[i]).abs() > NEAR) {
        return Some(false);
    }
    if angle == other_angle {
        return Some(true);
    }
    let turn = std::f32::consts::TAU;
    let apart = (angle - other_angle).rem_euclid(turn);
    (apart.min(turn - apart) > ROUNDING).then_some(false)
}

/// Whether other objects are stacked on this one, as on a rug: build
/// category 12 or secondary flag 6.
#[cfg(native_stubs)]
fn rug(catalog: &Routing) -> bool {
    catalog.build_categories & 0x1000 != 0 || catalog.secondary_flags & 0x40 != 0
}

/// The lot an object stands on. Without an entry of its own it is the lot of
/// the attachment's root, and `None` while the root is placed nowhere.
#[cfg(native_stubs)]
fn standing_lot(
    reader: &crate::saved_native_reader::Reader,
    state: &NativeObjectState,
) -> Option<u64> {
    let entry = |state: &NativeObjectState| reader.locations.get(&state.guid).map(|p| p.lot);
    if let Some(lot) = entry(state) {
        return Some(lot);
    }
    let world = &reader.world;
    let parent = |state: &&NativeObjectState| {
        let link = state.transform?.parent?;
        world.get(world.handle_for_guid(link.guid)?)
    };
    let root = std::iter::successors(Some(state), parent).last()?;
    entry(root).or_else(|| {
        let placed = root.location?.level != i32::MAX;
        placed.then_some(root.group)
    })
}

pub(in crate::route_search) type PlacementCache =
    RefCell<HashMap<(u64, i32, bool, OtherAreas), Floor>>;

#[cfg(native_stubs)]
pub(in crate::route_search) type IdleCache = RefCell<HashMap<u64, Option<bool>>>;

#[cfg(native_stubs)]
pub(in crate::route_search) type BodyCache = RefCell<HashMap<u64, Rc<SimBody>>>;

/// By the object and the flags of its Location.
#[cfg(native_stubs)]
pub(in crate::route_search) type PivotCache = RefCell<HashMap<(u64, u32), Point>>;

/// What the searches of one placement query worked out, for the next world
/// that the query builds after a script had its turn.
#[cfg(native_stubs)]
#[derive(Default)]
pub(crate) struct Learned {
    /// The mounted save it belongs to.
    save: u32,
    objects: Option<Objects>,
    /// The state of the lot's package that `walls` was read from. A search
    /// keeps its package to the end, but a pose test takes the newest one for
    /// each of its runs.
    package: u64,
    walls: Rc<WallCache>,
    /// The lots that `sectors` was read from. An edited lot comes in a new
    /// list, and holding this one keeps its address from being used again.
    lots: Option<Arc<[LotView]>>,
    sectors: Rc<SectorCache>,
    /// How often `objects` were taken over by a next world.
    reused: u32,
}

#[cfg(native_stubs)]
struct Objects {
    state: crate::saved_native_reader::PlacementState,
    placements: Rc<PlacementCache>,
    idle: Rc<IdleCache>,
    sims: Rc<OnceCell<Vec<u64>>>,
    bodies: Rc<BodyCache>,
    pivots: Rc<PivotCache>,
}

impl LotGrids {
    fn touches_grid(&self, limits: [f32; 4], level: i32) -> bool {
        let [x, z, end_x, end_z] = self.tiles(limits);
        (self.lowest..=self.highest).contains(&level) && x < end_x && z < end_z
    }

    /// The tiles of the lot under a rectangle.
    fn tiles(&self, [x, z, end_x, end_z]: [f32; 4]) -> Tiles {
        let [width, depth] = [self.width, self.depth].map(|size| size as f32);
        [
            x.floor().clamp(0., width) as i32,
            z.floor().clamp(0., depth) as i32,
            end_x.ceil().clamp(0., width) as i32,
            end_z.ceil().clamp(0., depth) as i32,
        ]
    }
}

/// Build categories as the catalog keeps them in memory.
fn categories(catalog: &Routing) -> u32 {
    crate::special_lot_placement::CatalogPlacement {
        object_flags: catalog.object_flags,
        build_categories: catalog.build_categories,
        ..Default::default()
    }
    .categories()
}

/// Counters, doors and their relatives. Object flag 20 is the counter rule,
/// which some options treat apart from the build categories.
fn in_doorway(catalog: &Routing) -> bool {
    catalog.object_flags & 0x10_0000 == 0 && categories(catalog) & 0x4000_010a != 0
}

fn yaw([_, axis, _, w]: [f32; 4]) -> f32 {
    if w.abs() <= 1. {
        let angle = 2. * w.acos();
        if 1. - w * w >= 1. / 65536. && axis < 0. {
            -angle
        } else {
            angle
        }
    } else {
        0.
    }
}

/// The component keeps whole thousandths of a turn. The scale and its
/// inverse are stored independently, both as single-precision values.
pub(crate) fn lot_angle(rotation: [f32; 4], heading: f32) -> f32 {
    ((yaw(rotation) - heading) * f32::from_bits(0x431f_27aa)).round_ties_even()
        * f32::from_bits(0x3bcd_e32f)
}

/// Diagonal equipment is detected by comparing the nearest eighth and
/// quarter turns, each rounded separately.
fn diagonal_angle(angle: f32) -> bool {
    let eighths = (angle / f32::from_bits(0x3f49_0fda)).round_ties_even() as i32;
    let positive = if angle < 0. {
        angle + (angle * f32::from_bits(0xbe22_f984)).ceil() * f32::from_bits(0x40c9_0fda)
    } else {
        angle
    };
    let quarters = (positive / f32::from_bits(0x3fc9_0fda)).round_ties_even() as i32;
    eighths & 7 != quarters.wrapping_mul(2) & 7
}

/// How far from its Location the game measures an object that stands with
/// `angle` on its lot, in the object's own X and Z. Only diagonal objects on
/// a wall are moved.
#[cfg(native_stubs)]
pub(crate) fn wall_pivot(
    catalog: Routing,
    location_flags: u32,
    cutouts: usize,
    model_width: f32,
    angle: f32,
) -> Point {
    if diagonal_angle(angle) {
        pivot(catalog, location_flags, cutouts, model_width)
    } else {
        [0.; 2]
    }
}

fn pivot(catalog: Routing, location_flags: u32, cutouts: usize, model_width: f32) -> Point {
    if catalog.object_flags & 0x100 != 0
        || (cutouts == 0 && catalog.wall_placement & 0x400f == 0 && location_flags & 4 == 0)
    {
        return [0.; 2];
    }
    let reversed = catalog.build_categories & 0x10000 != 0;
    let extra = if cutouts != 0 {
        cutouts & !1 == 4
    } else {
        catalog.wall_placement & 0x10000 != 0 && (reversed || (model_width - 0.0002).ceil() == 2.)
    };
    [
        if extra { 0.20710678 } else { 0. },
        if reversed { -0.5 } else { 0.5 },
    ]
}

fn project(points: &[Point], [x, z]: Point, angle: f32, [u, v]: Point) -> Vec<Point> {
    let (sin, cos) = f64::from(angle).sin_cos();
    let (s, c) = (sin as f32, cos as f32);
    let origin = [s * v + c * u + x, z - s * u + c * v];
    points
        .iter()
        .map(|&[x, z]| [x * c + z * s + origin[0], z * c - x * s + origin[1]])
        .collect()
}

impl SavedSearchWorld<'_> {
    /// Share what earlier worlds of the same search read. What depends on
    /// objects is dropped when anything about them may have changed.
    #[cfg(native_stubs)]
    pub(crate) fn share(&mut self, learned: &mut Learned) {
        self.share_as(learned, query_cache_mode());
    }

    #[cfg(native_stubs)]
    pub(crate) fn share_as(&mut self, learned: &mut Learned, mode: QueryCacheMode) {
        let Some(reader) = self.reader else {
            return;
        };
        let (save, state) = reader.placement_state();
        if mode == QueryCacheMode::Off {
            reader.resources().forget();
        }
        if learned.save != save || mode == QueryCacheMode::Off {
            *learned = Learned {
                save,
                ..Learned::default()
            };
        }
        let package = crate::save_resource_scope::revision();
        if std::mem::replace(&mut learned.package, package) != package {
            learned.walls = Rc::default();
        }
        self.candidate.walls = Rc::clone(&learned.walls);
        let same = |lots: &Arc<[LotView]>| Arc::ptr_eq(lots, &self.lots);
        if !learned.lots.as_ref().is_some_and(same) {
            learned.lots = Some(Arc::clone(&self.lots));
            learned.sectors = Rc::default();
        }
        self.candidate.sectors = Rc::clone(&learned.sectors);
        let mut kept = learned.objects.take().filter(|kept| kept.state == state);
        if let (Some(objects), QueryCacheMode::Check) = (&kept, mode) {
            // A script can refuse thousands of places, so the checks of one
            // search get rarer the longer it runs.
            learned.reused += 1;
            if learned.reused.is_power_of_two() {
                if let Some(difference) = self.stale(objects) {
                    eprintln!("query cache mismatch in a placement search: {difference}");
                    kept = None;
                }
            }
        }
        if let Some(objects) = &kept {
            // What could not be read is tried again after each question.
            objects
                .placements
                .borrow_mut()
                .retain(|_, floor| floor.is_ok());
            objects.idle.borrow_mut().retain(|_, idle| idle.is_some());
        }
        let objects = learned.objects.insert(kept.unwrap_or_else(|| Objects {
            state,
            placements: Rc::clone(&self.candidate.placements),
            idle: Rc::clone(&self.candidate.idle),
            sims: Rc::clone(&self.candidate.sims),
            bodies: Rc::clone(&self.candidate.bodies),
            pivots: Rc::clone(&self.candidate.pivots),
        }));
        self.candidate.placements = Rc::clone(&objects.placements);
        self.candidate.idle = Rc::clone(&objects.idle);
        self.candidate.sims = Rc::clone(&objects.sims);
        self.candidate.bodies = Rc::clone(&objects.bodies);
        self.candidate.pivots = Rc::clone(&objects.pivots);
    }

    /// The first thing in `kept` that reads differently now.
    #[cfg(native_stubs)]
    fn stale(&self, kept: &Objects) -> Option<String> {
        self.reader?.resources().forget();
        for (&(lot, level, categories_only, other), old) in &*kept.placements.borrow() {
            let new = self.collect_placements(lot, level, categories_only, other);
            if *old == new {
                continue;
            }
            let object = match (old, &new) {
                (Ok(old), Ok(new)) => (0..old.len().max(new.len()))
                    .map(|i| [old.get(i), new.get(i)])
                    .find(|[old, new]| old != new)
                    .map(|pair| pair.map(|entry| entry.map(|entry| entry.owner))),
                _ => None,
            };
            return Some(format!(
                "lot={lot:016X} level={level} other={other:?} first={object:X?} cached={:?} fresh={:?}",
                old.as_ref().map(Vec::len),
                new.as_ref().map(Vec::len)
            ));
        }
        let idle = kept.idle.borrow();
        let idle = idle
            .iter()
            .find(|(&object, &old)| old != self.idle_in_slot(object));
        if let Some((object, old)) = idle {
            return Some(format!("idle={object:016X} cached={old:?}"));
        }
        let reader = self.reader?;
        for (&sim, old) in &*kept.bodies.borrow() {
            let new = SimBody::read(reader, sim);
            if new.as_ref() != Ok(&**old) {
                return Some(format!("sim={sim:016X} cached={old:?} fresh={new:?}"));
            }
        }
        for (&(object, flags), old) in &*kept.pivots.borrow() {
            let new = self.read_pivot(object, flags);
            if new != Ok(*old) {
                return Some(format!("pivot={object:016X} cached={old:?} fresh={new:?}"));
            }
        }
        let old = kept.sims.get()?;
        let new = self.sims();
        (old != new).then(|| format!("sims cached={} fresh={}", old.len(), new.len()))
    }

    /// The Sims among the objects, in the order of the registry.
    #[cfg(native_stubs)]
    pub(crate) fn sims(&self) -> &[u64] {
        self.candidate.sims.get_or_init(|| {
            let sims = self.objects.iter().filter(|object| object.spatial.sim);
            sims.map(|object| object.guid).collect()
        })
    }

    /// The body of a Sim. One that is known exactly is read once; what is not
    /// known of the others may depend on more than the registry.
    #[cfg(native_stubs)]
    pub(crate) fn sim_body(&self, reader: &Reader, sim: u64) -> Result<Rc<SimBody>, SimGap> {
        if let Some(body) = self.candidate.bodies.borrow().get(&sim) {
            return Ok(Rc::clone(body));
        }
        let body = Rc::new(SimBody::read(reader, sim)?);
        let mut bodies = self.candidate.bodies.borrow_mut();
        bodies.insert(sim, Rc::clone(&body));
        Ok(body)
    }

    /// `placement::idle_in_slot`, asked once for every object.
    #[cfg(native_stubs)]
    pub(crate) fn idle_in_slot(&self, object: u64) -> Option<bool> {
        let reader = self.reader?;
        *self
            .candidate
            .idle
            .borrow_mut()
            .entry(object)
            .or_insert_with(|| crate::saved_native_reader::placement::idle_in_slot(reader, object))
    }

    /// A placed object stores compact yaw relative to its own lot. When
    /// moving from a different group the search uses the world pose directly.
    #[cfg(native_stubs)]
    pub(crate) fn placement_angle(
        &self,
        object: u64,
        lot: u64,
        heading: f32,
    ) -> Result<f32, Unsupported> {
        let state = self
            .objects
            .handle_for_guid(object)
            .and_then(|handle| self.objects.get(handle))
            .ok_or(Unsupported)?;
        let location = state.location.ok_or(Unsupported)?;
        let group = self
            .reader
            .and_then(|r| r.locations.get(&object))
            .map_or(state.group, |p| p.lot);
        let Some(transform) = self.objects.current_rigid_transform(object) else {
            return Ok(0.);
        };
        Ok(if group == lot && location.level != i32::MAX {
            lot_angle(transform.rotation, heading)
        } else {
            yaw(transform.rotation) - heading
        })
    }

    /// Read the specified definition at a lot-local corner or centre.
    #[cfg(native_stubs)]
    pub(crate) fn placement_room(
        &self,
        lot: u64,
        level: i32,
        point: Point,
        kind: u32,
    ) -> Result<u16, Unsupported> {
        self.grids(lot)?.region(kind, point, level)
    }

    #[cfg(native_stubs)]
    fn diagonal_pivot(&self, object: u64, flags: u32) -> Result<Point, Unsupported> {
        if let Some(&pivot) = self.candidate.pivots.borrow().get(&(object, flags)) {
            return Ok(pivot);
        }
        let pivot = self.read_pivot(object, flags)?;
        let mut pivots = self.candidate.pivots.borrow_mut();
        pivots.insert((object, flags), pivot);
        Ok(pivot)
    }

    /// The answer takes the whole catalog entry of the object.
    #[cfg(native_stubs)]
    fn read_pivot(&self, object: u64, flags: u32) -> Result<Point, Unsupported> {
        let Some(catalog) = self.catalog(object)? else {
            return Ok([0.; 2]);
        };
        if catalog.object_flags & 0x100 != 0 {
            return Ok([0.; 2]);
        }
        let state = self
            .objects
            .handle_for_guid(object)
            .and_then(|h| self.objects.get(h))
            .ok_or(Unsupported)?;
        let key = state.catalog.ok_or(Unsupported)?;
        let data = crate::object_factory::saved_or_catalog(key)
            .map_err(|_| Unsupported)?
            .ok_or(Unsupported)?;
        let cuts = oh_formats::objd::wall_cutouts(&data)
            .map_err(|_| Unsupported)?
            .len();
        let width = if cuts == 0
            && catalog.wall_placement & 0x10000 != 0
            && catalog.build_categories & 0x10000 == 0
            && (catalog.wall_placement & 0x400f != 0 || flags & 4 != 0)
        {
            self.reader.ok_or(Unsupported)?.route_model_width(object)?
        } else {
            0.
        };
        Ok(pivot(catalog, flags, cuts, width))
    }

    /// The areas of a placed object with the one a script gave it, which the
    /// game keeps in the same component. The game also registers an object
    /// that gets or loses such an area; here its own areas stay as they were.
    #[cfg(native_stubs)]
    fn placed_areas(
        &self,
        object: u64,
        level: i32,
        mask: u32,
        registered_only: bool,
    ) -> Result<Projection, Unsupported> {
        let mut projection = self.resource_areas(object, level, mask, registered_only)?;
        if let Some((area, tile_exempt)) = self.script_area(object, level, mask) {
            projection.areas.push(area);
            projection.tile_exempt |= tile_exempt;
        }
        Ok(projection)
    }

    /// The area of a script and whether its owner is exempt from the test of
    /// a whole tile. A Sim is left out: other objects meet its body, not its
    /// areas.
    #[cfg(native_stubs)]
    fn script_area(&self, object: u64, level: i32, mask: u32) -> Option<(Area, bool)> {
        use oh_world::native_objects::DynamicFootprintKind::Discourage;
        let contour = self.objects.dynamic_footprint(object, false)?;
        let Discourage {
            high_impassable,
            placement,
        } = contour.kind
        else {
            return None;
        };
        let flags = 6 | u32::from(placement) | if high_impassable { 0 } else { 8 };
        let state = self.objects.get(self.objects.handle_for_guid(object)?)?;
        if state.spatial.sim || flags & mask != mask {
            return None;
        }
        let location = state.location.filter(|loc| loc.level != i32::MAX)?;
        let area = |points: Vec<Point>, listed| {
            Some(Area {
                bounds: bounds(&points)?,
                points,
                intersection: 0,
                discouraged: !high_impassable,
                listed: Some(listed),
            })
        };
        match self.listed_contour(state, location, contour, flags, level) {
            Ok(None) => None,
            Ok(Some((points, tiles, exempt))) => Some((area(points, Ok(tiles))?, exempt)),
            Err(Unsupported) => {
                // However it is turned, it stays in this square. The pivot
                // of a diagonal object lies up to 0.55 m from its place.
                let far = contour.points.iter().map(|[x, z]| x.hypot(*z));
                let far = far.fold(0., f32::max) + 0.55;
                let [x, z] = [location.x, location.z];
                let square = [[-far, -far], [far, -far], [far, far], [-far, far]];
                let square = square.map(|[dx, dz]| [x + dx, z + dz]).to_vec();
                Some((area(square, Err(Unsupported))?, false))
            }
        }
    }

    /// The outline of a contour with `flags` on its lot, the tiles its owner
    /// is listed on and whether the owner is exempt from the test of a whole
    /// tile. `None` when nothing meets the contour on `level`.
    #[cfg(native_stubs)]
    fn listed_contour(
        &self,
        state: &NativeObjectState,
        location: oh_world::native_objects::NativeLocation,
        contour: &oh_world::native_objects::DynamicContour,
        flags: u32,
        level: i32,
    ) -> Result<Option<(Vec<Point>, Tiles, bool)>, Unsupported> {
        use crate::saved_native_reader::footprints::pair;
        let object = state.guid;
        let offset = i32::from(contour.level_offset.ok_or(Unsupported)?);
        if level.wrapping_sub(location.level) != offset {
            return Ok(None);
        }
        let reader = self.reader.ok_or(Unsupported)?;
        let own = pair::state(reader, object)?;
        if own.is_none() && reader.footprints.contains_key(&object) {
            // The outlines of a generated footprint are not in its state.
            return Err(Unsupported);
        }
        let own = own.as_deref();
        let (angle, pivot) = self.area_frame(state, location, own.and_then(|own| own.angle))?;
        let place = |points: &[Point]| project(points, [location.x, location.z], angle, pivot);
        let points = place(&contour.points);
        let listing = own
            .into_iter()
            .flat_map(|own| own.outlines_with_any(LISTING_AREAS))
            .map(|(points, offset)| (place(points), i32::from(offset)))
            .chain((flags & LISTING_AREAS != 0).then(|| (points.clone(), offset)));
        let Some(listed) = self.listed_tiles(state, location, offset, place, listing)? else {
            return Ok(None);
        };
        let exempt = own.is_some_and(|own| own.allows_tile_overlap());
        Ok(Some((points, listed, exempt)))
    }

    /// The tiles whose lists hold an object on the level `offset` above its
    /// own: one rectangle around the tiles under its model box, or the tile
    /// it stands on without a model, and the tiles under each of `areas`.
    /// `None` when that level lists it nowhere.
    #[cfg(native_stubs)]
    fn listed_tiles(
        &self,
        state: &NativeObjectState,
        location: oh_world::native_objects::NativeLocation,
        offset: i32,
        place: impl Fn(&[Point]) -> Vec<Point>,
        areas: impl Iterator<Item = (Vec<Point>, i32)>,
    ) -> Result<Option<Tiles>, Unsupported> {
        // Only what lies further inside a tile lists the object there.
        const INSET: f32 = 0.025;
        let under = |points: &[Point]| {
            let [x, z, end_x, end_z] = bounds(points).ok_or(Unsupported)?;
            let first = [x, z].map(|v| (v + INSET).floor() as i32);
            let end = [end_x, end_z].map(|v| (v - INSET).ceil() as i32);
            Ok([first[0], first[1], end[0], end[1]])
        };
        let mut tiles = if state.spatial.model {
            let reader = self.reader.ok_or(Unsupported)?;
            let [low, high] = crate::saved_native_reader::map_tag::local_bounds(reader, state)
                .map_err(|_| Unsupported)?;
            // The box of a model without geometry lists the object nowhere.
            if low[0] > high[0] || low[2] > high[2] {
                None
            } else {
                let [x, z, end_x, end_z] = under(&place(&[
                    [low[0], low[2]],
                    [high[0], low[2]],
                    [high[0], high[2]],
                    [low[0], high[2]],
                ]))?;
                Some([x, z, end_x.max(x + 1), end_z.max(z + 1)])
            }
        } else {
            let [x, z] = [location.x, location.z].map(|v| v.floor() as i32);
            Some([x, z, x + 1, z + 1])
        };
        let mut levels = [0; 2];
        for (points, offset) in areas.filter(|(points, _)| !points.is_empty()) {
            let [x, z, end_x, end_z] = under(&points)?;
            if x == end_x || z == end_z {
                continue;
            }
            tiles = Some(match tiles {
                Some([a, b, c, d]) => [a.min(x), b.min(z), c.max(end_x), d.max(end_z)],
                None => [x, z, end_x, end_z],
            });
            levels = [levels[0].min(offset), levels[1].max(offset)];
        }
        if (levels[0]..=levels[1]).contains(&offset) {
            return Ok(tiles);
        }
        // This flag lists an object on further levels above, by a number of
        // the catalog that is not read here.
        let catalog = self.catalog(state.guid)?;
        if offset > 0 && catalog.is_some_and(|entry| entry.object_flags & 0x400_0000 != 0) {
            return Err(Unsupported);
        }
        Ok(None)
    }

    /// The angle and the pivot of an object's areas on its lot. `kept` is the
    /// angle its footprint component holds.
    #[cfg(native_stubs)]
    fn area_frame(
        &self,
        state: &NativeObjectState,
        location: oh_world::native_objects::NativeLocation,
        kept: Option<f32>,
    ) -> Result<(f32, Point), Unsupported> {
        let angle = if crate::saved_native_reader::keeps_angle(location) {
            kept.unwrap_or(0.)
        } else {
            let transform = self
                .objects
                .current_rigid_transform(state.guid)
                .ok_or(Unsupported)?;
            // The frame of the object's group is that of the world once
            // something has moved it, so the lot tells the heading.
            let lot = self.reader.and_then(|reader| standing_lot(reader, state));
            let heading = match lot.and_then(|lot| self.lot(lot)) {
                Some(lot) => lot.heading,
                None => state.destination_frame.ok_or(Unsupported)?.heading,
            };
            lot_angle(transform.rotation, heading)
        };
        if ![angle, location.x, location.z]
            .into_iter()
            .all(f32::is_finite)
        {
            return Err(Unsupported);
        }
        let pivot = if diagonal_angle(angle) {
            self.diagonal_pivot(state.guid, location.flags)?
        } else {
            [0.; 2]
        };
        Ok((angle, pivot))
    }

    #[cfg(native_stubs)]
    fn resource_areas(
        &self,
        object: u64,
        level: i32,
        mask: u32,
        registered_only: bool,
    ) -> Result<Projection, Unsupported> {
        use crate::{footprints, saved_native_reader::footprints::ObjectFootprint};
        let reader = self.reader.ok_or(Unsupported)?;
        let Some(state) = self
            .objects
            .handle_for_guid(object)
            .and_then(|h| self.objects.get(h))
        else {
            return Ok(Projection::default());
        };
        let Some(location) = state.location.filter(|loc| loc.level != i32::MAX) else {
            return Ok(Projection::default());
        };
        let delta = level.wrapping_sub(location.level);
        if i8::try_from(delta).is_err() {
            return Ok(Projection::default());
        }
        let pending;
        let footprint = match reader.footprints.get(&object) {
            Some(ObjectFootprint::Saved(saved)) => {
                let saved_active = saved.states.iter().flatten().any(|f| f & mask == mask);
                // A lane that a script opened; no saved flag shows it.
                let lanes = reader.lanes.get(&object).filter(|_| mask == 5);
                if registered_only && !saved.registered || !saved_active && lanes.is_none() {
                    return Ok(Projection::default());
                }
                if let Some(lanes) = lanes {
                    lanes
                } else {
                    let loaded =
                        footprints::load_from(&reader.resources().footprints, saved.clone());
                    match loaded.map_err(|_| Unsupported)? {
                        Some(state) => pending = state,
                        None => {
                            return self.generated_projection(state, level, mask, &saved.states)
                        }
                    }
                    &pending
                }
            }
            Some(ObjectFootprint::Created(keys, registered)) => {
                if registered_only && !registered {
                    return Ok(Projection::default());
                }
                pending = footprints::load_created_from(&reader.resources().footprints, *keys)
                    .map_err(|_| Unsupported)?
                    .ok_or(Unsupported)?;
                &pending
            }
            Some(ObjectFootprint::Loaded(data)) => data,
            None if !state.spatial.footprint => return Ok(Projection::default()),
            None | Some(ObjectFootprint::Unavailable) => return Err(Unsupported),
        };
        if registered_only && !footprint.registered {
            return Ok(Projection::default());
        }
        let mut areas = footprint.placement_outlines(delta, mask).peekable();
        if areas.peek().is_none() {
            return Ok(Projection::default());
        }
        let (angle, offset) = self.area_frame(state, location, footprint.angle)?;
        Ok(Projection {
            tile_exempt: !state.spatial.sim && footprint.allows_tile_overlap(),
            areas: areas
                .flat_map(|(points, intersection, discouraged)| {
                    crate::saved_native_reader::footprints::instances(reader, object, points)
                        .map(move |p| (p, intersection, discouraged))
                })
                .filter_map(|(points, intersection, discouraged)| {
                    let points = project(&points, [location.x, location.z], angle, offset);
                    Some(Area {
                        bounds: bounds(&points)?,
                        points,
                        intersection,
                        discouraged,
                        listed: None,
                    })
                })
                .collect(),
        })
    }

    /// The areas of stairs, platforms, pools and built fountains, which the
    /// game generates. Every generator gives its routing areas intersection
    /// mask 8. Placement areas appear in no saved shape, so one saved active
    /// has no answer unless it is a lane. Without one nothing exempts the object
    /// from a tile.
    #[cfg(native_stubs)]
    fn generated_projection(
        &self,
        state: &oh_world::native_objects::NativeObjectState,
        level: i32,
        mask: u32,
        [placed, slots]: &[Vec<u32>; 2],
    ) -> Result<Projection, Unsupported> {
        let active = |words: &[u32], mask| words.iter().any(|word| word & mask == mask);
        if active(slots, mask) {
            return Err(Unsupported);
        }
        // A lane left open in the save is closed after the load.
        if active(placed, 5) && !self.has_lanes(state.guid)? {
            return Err(Unsupported);
        }
        if mask == 5 {
            return Ok(Projection::default());
        }
        if mask != 6 {
            return Err(Unsupported);
        }
        let reader = self.reader.ok_or(Unsupported)?;
        let object = state.guid;
        let lot = reader
            .locations
            .get(&object)
            .map_or(state.group, |entry| entry.lot);
        let areas = reader
            .routing
            .as_ref()
            .and_then(|routing| routing.generated_areas(lot, object, level, placed))
            .ok_or(Unsupported)?;
        let areas = areas.into_iter().filter_map(|(points, discouraged)| {
            Some(Area {
                bounds: bounds(points)?,
                points: points.to_vec(),
                intersection: 8,
                discouraged,
                listed: None,
            })
        });
        Ok(Projection {
            tile_exempt: false,
            areas: areas.collect(),
        })
    }

    #[cfg(native_stubs)]
    pub(crate) fn hypothetical_outline(
        &self,
        object: u64,
        points: &[Point],
        origin: Point,
        angle: f32,
        flags: u32,
    ) -> Result<Vec<Point>, Unsupported> {
        let offset = if diagonal_angle(angle) {
            self.diagonal_pivot(object, flags)?
        } else {
            [0.; 2]
        };
        Ok(project(points, origin, angle, offset))
    }

    #[cfg(native_stubs)]
    pub(crate) fn pair_outlines(
        &self,
        object: u64,
        level: i32,
    ) -> Result<Vec<(Vec<Point>, u32)>, Unsupported> {
        Ok(self
            .projection(object, level, 5, true)?
            .read()?
            .into_iter()
            .map(|a| (a.points, a.intersection))
            .collect())
    }

    pub(crate) fn placement_outlines(
        &self,
        object: u64,
        level: i32,
        mask: u32,
    ) -> Result<Vec<Vec<Point>>, Unsupported> {
        Ok(self
            .projection(object, level, mask, false)?
            .read()?
            .into_iter()
            .map(|area| area.points)
            .collect())
    }

    fn projection(
        &self,
        object: u64,
        level: i32,
        mask: u32,
        registered_only: bool,
    ) -> Result<Projection, Unsupported> {
        #[cfg(native_stubs)]
        if self.reader.is_some() {
            return self.placed_areas(object, level, mask, registered_only);
        }
        let _ = (level, mask, registered_only);
        if self
            .objects
            .handle_for_guid(object)
            .and_then(|h| self.objects.get(h))
            .is_some_and(|state| state.spatial.footprint && state.location.is_some())
        {
            Err(Unsupported)
        } else {
            Ok(Projection::default())
        }
    }

    fn collect_placements(
        &self,
        lot: u64,
        level: i32,
        categories_only: bool,
        other: OtherAreas,
    ) -> Floor {
        let mut result = Vec::new();
        for state in self.objects.iter() {
            let Some(location) = state.location.filter(|loc| loc.level != i32::MAX) else {
                continue;
            };
            let group = Some(state.group);
            #[cfg(native_stubs)]
            let group = match self.reader {
                Some(reader) => standing_lot(reader, state),
                None => group,
            };
            if group != Some(lot) || i8::try_from(level.wrapping_sub(location.level)).is_err() {
                continue;
            }
            let has_footprint = state.spatial.footprint;
            #[cfg(native_stubs)]
            let has_footprint = has_footprint
                || self
                    .reader
                    .is_some_and(|r| r.footprints.contains_key(&state.guid));
            if !has_footprint {
                continue;
            }
            // Only these categories can affect the candidate. Rejecting the
            // others here avoids loading their FTPT resources on every floor.
            let flags = if categories_only {
                let Some(entry) = self
                    .catalog(state.guid)?
                    .filter(|c| c.build_categories & OCCUPYING_OBJECT != 0)
                else {
                    continue;
                };
                entry.build_categories
            } else {
                0
            };
            if other == OtherAreas::Doors
                && !self.catalog(state.guid)?.is_some_and(|c| {
                    c.object_flags & DOORS != 0 || c.secondary_flags & ENTERED != 0
                })
            {
                continue;
            }
            let mask = match other {
                OtherAreas::Placement => 5,
                OtherAreas::Doors => 4,
                OtherAreas::Routing => 6,
                OtherAreas::Temporary => {
                    let catalog = self.catalog(state.guid)?;
                    if catalog.is_some_and(|catalog| in_doorway(&catalog)) {
                        5
                    } else {
                        6
                    }
                }
            };
            let projection = self.projection(state.guid, level, mask, true);
            // One unread object leaves the whole floor unanswered, so the
            // trace names it.
            #[cfg(native_stubs)]
            let projection = projection.inspect_err(|_| {
                crate::saved_native_reader::placement::trace("placed_object", || {
                    format!(
                        "object={:016X} lot={lot:016X} level={level} mask={mask:#x} catalog={:?}",
                        state.guid,
                        state.catalog.map(|key| key.instance)
                    )
                });
            });
            let projection = projection?;
            if !projection.areas.is_empty() {
                result.push(Placement {
                    owner: state.guid,
                    flags,
                    projection,
                });
            }
        }
        Ok(result)
    }

    pub(super) fn occupying_categories(
        &self,
        lot: u64,
        polygon: &[Point],
        level: i32,
    ) -> Result<Vec<u32>, Unsupported> {
        self.intersections(lot, polygon, level, true, OtherAreas::Placement, |p, _| {
            Ok(Some(p.flags))
        })
    }

    /// Portal checks observe every registered placement, irrespective of OBJD.
    pub(crate) fn lot_placement_ids(
        &self,
        lot: u64,
        polygon: &[Point],
        level: i32,
    ) -> Result<Vec<u64>, Unsupported> {
        self.intersections(lot, polygon, level, false, OtherAreas::Placement, |p, _| {
            Ok(Some(p.owner))
        })
    }

    /// The doors, gates and entered objects with any enabled area there.
    #[cfg(native_stubs)]
    pub(crate) fn doors(
        &self,
        lot: u64,
        polygon: &[Point],
        level: i32,
    ) -> Result<Vec<u64>, Unsupported> {
        self.intersections(lot, polygon, level, false, OtherAreas::Doors, |p, _| {
            Ok(Some(p.owner))
        })
    }

    /// Those of `objects` whose placement areas reach into a polygon, in
    /// their order, and those whose areas are not known.
    #[cfg(native_stubs)]
    pub(crate) fn placed_among(
        &self,
        lot: u64,
        polygon: &[Point],
        level: i32,
        objects: &[u64],
    ) -> Result<[Vec<u64>; 2], Unsupported> {
        let limits = bounds(polygon).ok_or(Unsupported)?;
        let reader = self.reader.ok_or(Unsupported)?;
        let [mut placed, mut unknown] = [vec![], vec![]];
        for &object in objects {
            let handle = self.objects.handle_for_guid(object);
            let Some(state) = handle.and_then(|handle| self.objects.get(handle)) else {
                continue;
            };
            if standing_lot(reader, state) != Some(lot) {
                continue;
            }
            let Ok(found) = self.projection(object, level, 5, true) else {
                unknown.push(object);
                continue;
            };
            let mut areas = found.areas.iter();
            if areas.any(|area| overlap(polygon, limits, &area.points, area.bounds)) {
                placed.push(object);
            }
        }
        Ok([placed, unknown])
    }

    /// The early tile test exempts a whole object. Once the facing is known
    /// each area is compared separately against the Sim's actual outline.
    #[cfg(native_stubs)]
    pub(crate) fn sim_placement_blocked(
        &self,
        lot: u64,
        polygon: &[Point],
        level: i32,
        whole_tile: bool,
        other: OtherAreas,
        ignore: impl Fn(u64) -> bool,
    ) -> Result<bool, Unsupported> {
        Ok(self
            .sim_placement_blocker(
                lot,
                polygon,
                level,
                whole_tile,
                other,
                Skip::default(),
                ignore,
            )?
            .is_some())
    }

    /// Retain the owner's complete ID for the placement error data.
    #[cfg(native_stubs)]
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn sim_placement_blocker(
        &self,
        lot: u64,
        polygon: &[Point],
        level: i32,
        whole_tile: bool,
        other: OtherAreas,
        skip: Skip,
        ignore: impl Fn(u64) -> bool,
    ) -> Result<Option<u64>, Unsupported> {
        let hits = self.intersections(lot, polygon, level, false, other, |object, area| {
            if ignore(object.owner) {
                return Ok(None);
            }
            if whole_tile {
                // Only active placement areas exempt their object, also
                // when `other` selects the routing areas for the overlap.
                return Ok((!object.projection.tile_exempt).then_some(object.owner));
            }
            if self.lacks_product(object.owner)
                || self.skipped(object, area, skip)?
                || self.idle_in_slot(object.owner).ok_or(Unsupported)?
            {
                return Ok(None);
            }
            let mask = area.intersection;
            if mask & 4 != 0 {
                return Ok(None);
            }
            if mask & 0x300 != 0 {
                let catalog = self.catalog(object.owner)?.ok_or(Unsupported)?;
                if mask & 0x100 != 0
                    && (catalog.object_flags & 0x10_0000 != 0
                        || catalog.build_categories & 0x4000_010a != 0)
                    || mask & 0x200 != 0 && catalog.build_categories & 4 != 0
                {
                    return Ok(None);
                }
            }
            Ok(Some(object.owner))
        })?;
        Ok(hits.into_iter().next())
    }

    #[cfg(native_stubs)]
    /// Owners of this lot's registered areas selected by `other` on `level`
    /// that overlap `polygon`, in placement order. Areas that exempt
    /// themselves from intersections, those stacked on their like, the two
    /// catalog exemptions and what `skip` names are left out.
    pub(crate) fn area_placement_hits(
        &self,
        lot: u64,
        polygon: &[Point],
        level: i32,
        other: OtherAreas,
        skip: Skip,
        ignore: impl Fn(u64) -> bool,
    ) -> Result<Vec<u64>, Unsupported> {
        self.intersections(lot, polygon, level, false, other, |object, area| {
            let mask = area.intersection;
            if ignore(object.owner)
                || self.lacks_product(object.owner)
                || self.skipped(object, area, skip)?
            {
                return Ok(None);
            }
            if mask & 0x80 != 0 && self.stacked(object.owner, skip.subject)? {
                return Ok(None);
            }
            if mask & 4 != 0
                && !(skip.but_rugs && self.catalog(object.owner)?.is_some_and(|c| rug(&c)))
            {
                return Ok(None);
            }
            if mask & 0x300 != 0 {
                let catalog = self.catalog(object.owner)?.ok_or(Unsupported)?;
                let categories = categories(&catalog);
                if mask & 0x100 != 0
                    && (catalog.object_flags & 0x10_0000 != 0 || categories & 0x4000_010a != 0)
                    || mask & 0x200 != 0 && categories & 4 != 0
                {
                    return Ok(None);
                }
            }
            Ok(Some(object.owner))
        })
    }

    /// Puts the objects in the order in which TS3W meets them under a polygon
    /// on `level`: by the tiles under it, row after row, and on one tile by
    /// the order in which they entered its list. `objects` comes in the order
    /// of the registry, which is that of the save.
    #[cfg(native_stubs)]
    pub(crate) fn sort_by_tiles(
        &self,
        lot: u64,
        polygon: &[Point],
        level: i32,
        objects: &mut [u64],
    ) -> Result<(), Unsupported> {
        let under = self.grids(lot)?.tiles(bounds(polygon).ok_or(Unsupported)?);
        let mut places = HashMap::new();
        for &id in &*objects {
            places.insert(id, self.first_tile(id, level, under)?);
        }
        let reader = self.reader.ok_or(Unsupported)?;
        objects.sort_by_key(|id| (places[id], reader.listed.get(id)));
        Ok(())
    }

    /// Row and column of the first of these tiles that lists the object.
    #[cfg(native_stubs)]
    fn first_tile(&self, id: u64, level: i32, under: Tiles) -> Result<[i32; 2], Unsupported> {
        let state = self.objects.handle_for_guid(id);
        let state = state.and_then(|handle| self.objects.get(handle));
        let state = state.ok_or(Unsupported)?;
        // The body of a boat without a Sim's component comes from a search
        // around each tile, and an outline of a script lists its owner only
        // from the next registration on. Neither is followed here.
        if state.spatial.steering || self.objects.dynamic_footprint(id, false).is_some() {
            return Err(Unsupported);
        }
        let location = state.location.ok_or(Unsupported)?;
        let reader = self.reader.ok_or(Unsupported)?;
        let own = crate::saved_native_reader::footprints::pair::state(reader, id)?;
        let own = own.as_deref().ok_or(Unsupported)?;
        let (angle, pivot) = self.area_frame(state, location, own.angle)?;
        let place = |points: &[Point]| project(points, [location.x, location.z], angle, pivot);
        let areas = own
            .outlines_with_any(LISTING_AREAS)
            .map(|(points, offset)| (place(points), i32::from(offset)));
        let offset = level.wrapping_sub(location.level);
        let tiles = self.listed_tiles(state, location, offset, place, areas)?;
        let [x, z, end_x, end_z] = tiles.ok_or(Unsupported)?;
        let [low_x, low_z, high_x, high_z] = under;
        let first = [z.max(low_z), x.max(low_x)];
        let inside = first[0] < end_z.min(high_z) && first[1] < end_x.min(high_x);
        inside.then_some(first).ok_or(Unsupported)
    }

    /// Whether a placed object and the tested one are of a kind that stacks,
    /// told by the flag words and build category 17, and stand in one pose.
    #[cfg(native_stubs)]
    fn stacked(&self, other: u64, subject: Option<Stance>) -> Result<bool, Unsupported> {
        let (Some(subject), Some(catalog)) = (subject, self.catalog(other)?) else {
            return Ok(false);
        };
        if subject.flag_words != [catalog.object_flags, catalog.secondary_flags]
            || categories(&catalog) & 0x2_0000 == 0
        {
            return Ok(false);
        }
        let state = self.objects.handle_for_guid(other);
        let state = state.and_then(|handle| self.objects.get(handle));
        let state = state.ok_or(Unsupported)?;
        let location = state.location.ok_or(Unsupported)?;
        let reader = self.reader.ok_or(Unsupported)?;
        let kept = crate::saved_native_reader::footprints::pair::state(reader, other)?;
        let kept = kept.as_deref().and_then(|footprint| footprint.angle);
        let (angle, _) = self.area_frame(state, location, kept)?;
        let place = [location.x, location.z];
        one_pose(subject.at, subject.angle, place, angle).ok_or_else(|| {
            crate::saved_native_reader::placement::trace("stacked_pose", || {
                format!(
                    "object={other:016X} angle={angle} subject={}",
                    subject.angle
                )
            });
            Unsupported
        })
    }

    #[cfg(native_stubs)]
    fn skipped(&self, object: &Placement, area: &Area, skip: Skip) -> Result<bool, Unsupported> {
        Ok(skip.discouraged && area.discouraged
            || skip.doors
                && self
                    .catalog(object.owner)?
                    .is_some_and(|catalog| in_doorway(&catalog)))
    }

    fn intersections<T>(
        &self,
        lot: u64,
        polygon: &[Point],
        level: i32,
        categories_only: bool,
        other: OtherAreas,
        select: impl Fn(&Placement, &Area) -> Result<Option<T>, Unsupported>,
    ) -> Result<Vec<T>, Unsupported> {
        let limits = bounds(polygon).ok_or(Unsupported)?;
        let grids = self.grids(lot)?;
        if !grids.touches_grid(limits, level) {
            return Ok(vec![]);
        }
        let near = |[x, z, end_x, end_z]: Tiles| {
            let [low_x, low_z, high_x, high_z] = grids.tiles(limits);
            low_x.max(x) < high_x.min(end_x) && low_z.max(z) < high_z.min(end_z)
        };
        let mut cache = self.candidate.placements.borrow_mut();
        let objects = cache
            .entry((lot, level, categories_only, other))
            .or_insert_with(|| self.collect_placements(lot, level, categories_only, other))
            .as_ref()
            .map_err(|_| Unsupported)?;
        let mut hits = Vec::new();
        for object in objects {
            for area in &object.projection.areas {
                let listed = area.listed.as_ref();
                if listed.map_or(true, |tiles| {
                    tiles.as_ref().map_or(true, |&tiles| near(tiles))
                }) && overlap(polygon, limits, &area.points, area.bounds)
                {
                    if let Some(hit) = select(object, area)? {
                        if area.unread() {
                            #[cfg(native_stubs)]
                            crate::saved_native_reader::placement::trace("unread_contour", || {
                                format!("object={:016X} lot={lot:016X} level={level}", object.owner)
                            });
                            return Err(Unsupported);
                        }
                        hits.push(hit);
                        break;
                    }
                }
            }
        }
        Ok(hits)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::route_search::{candidate::CandidateWorld, world_lot::tests::lot_package};
    use oh_world::native_objects::NativeObjects;

    #[test]
    fn occupied_square_reports_one_word_per_object_even_for_multiple_contacts() {
        let objects = NativeObjects::from_saved([]).unwrap();
        let package = lot_package(0.0, [0, 0]);
        let ground = |_: f32, _: f32| Some(0.);
        let world = SavedSearchWorld::new(&objects, &package, [0x77], None, &ground).unwrap();
        let body = vec![[0.1, 0.1], [0.1, 0.9], [0.9, 0.9], [0.9, 0.1]];
        let area = Area {
            bounds: bounds(&body).unwrap(),
            points: body,
            intersection: 0,
            discouraged: false,
            listed: None,
        };
        let mut placed = vec![
            Placement {
                owner: 5,
                flags: 0x10000,
                projection: Projection {
                    tile_exempt: false,
                    areas: vec![area.clone(), area.clone()],
                },
            },
            Placement {
                owner: 6,
                flags: 0x40000,
                projection: Projection {
                    tile_exempt: false,
                    areas: vec![area.clone()],
                },
            },
        ];
        world
            .candidate
            .placements
            .borrow_mut()
            .insert((0x77, 0, true, OtherAreas::Placement), Ok(placed.clone()));
        placed.push(Placement {
            owner: 7,
            flags: 0,
            projection: Projection {
                tile_exempt: false,
                areas: vec![area],
            },
        });
        world
            .candidate
            .placements
            .borrow_mut()
            .insert((0x77, 0, false, OtherAreas::Placement), Ok(placed));
        let square = [[0.49, 0.49], [0.51, 0.49], [0.51, 0.51], [0.49, 0.51]];
        assert_eq!(
            world.lot_object_flags(0x77, &square, 0),
            Ok(vec![0x10000, 0x40000])
        );
        assert_eq!(world.lot_placement_ids(0x77, &square, 0), Ok(vec![5, 6, 7]));
        let elsewhere = square.map(|[x, z]| [1. + x, z]);
        assert_eq!(world.lot_object_flags(0x77, &elsewhere, 0), Ok(vec![]));
        assert_eq!(world.lot_object_flags(0x77, &square, -1), Ok(vec![]));
    }

    #[test]
    fn lot_clips_the_square_before_fetching_placements() {
        let lot = LotGrids {
            lowest: -1,
            highest: 1,
            width: 2,
            depth: 3,
            ..Default::default()
        };
        assert!(lot.touches_grid([1.99, 2.99, 2.01, 3.01], -1));
        assert!(lot.touches_grid([-0.01, -0.01, 0.01, 0.01], 1));
        assert!(!lot.touches_grid([2., 0., 2.02, 1.], 0));
        assert!(!lot.touches_grid([1., -0.01, 2., 0.], 0));
        assert!(!lot.touches_grid([0., 0., 1., 1.], 2));
    }

    #[test]
    fn location_yaw_is_signed_relative_to_the_group_and_quantized() {
        let half = std::f32::consts::FRAC_PI_4;
        let (s, c) = half.sin_cos();
        let angle = lot_angle([0., -s, 0., c], 0.);
        assert_eq!(angle, -250.0 * f32::from_bits(0x3bcd_e32f));
        assert_eq!(lot_angle([0., s, 0., c], 2. * half), 0.);
        assert_eq!(lot_angle([0., 0., 0., 1.1], 0.), 0.);
        let local = project(&[[1., 0.], [0., 1.]], [3., 4.], angle, [0., 0.]);
        assert!((local[0][1] - 5.).abs() < 1.0e-5);
        assert!((local[1][0] - 2.).abs() < 1.0e-5);
    }

    #[test]
    fn enabled_wall_offsets_distinguish_even_and_diagonal_placements() {
        let diagonal = std::f32::consts::FRAC_PI_4;
        assert!(!diagonal_angle(diagonal * 2.));
        assert!(!diagonal_angle(-diagonal * 2.));
        assert!(diagonal_angle(diagonal));
        assert!(diagonal_angle(-diagonal));
        let catalog = oh_formats::objd::Routing {
            wall_placement: 1,
            ..Default::default()
        };
        assert_eq!(pivot(catalog, 0, 0, 0.), [0., 0.5]);
        assert_eq!(pivot(catalog, 0, 4, 0.), [0.20710678, 0.5]);
        // Only a model two tiles wide shifts along the wall. An empty
        // model box has a width of negative infinity.
        let wide = oh_formats::objd::Routing {
            wall_placement: 0x1_0001,
            ..catalog
        };
        assert_eq!(pivot(wide, 0, 0, 2.), [0.20710678, 0.5]);
        assert_eq!(pivot(wide, 0, 0, f32::NEG_INFINITY), [0., 0.5]);
        let opposite = oh_formats::objd::Routing {
            build_categories: 0x10000,
            ..catalog
        };
        assert_eq!(pivot(opposite, 0, 2, 0.), [0., -0.5]);
        let fixed = oh_formats::objd::Routing {
            object_flags: 0x100,
            ..catalog
        };
        assert_eq!(pivot(fixed, 4, 4, 0.), [0., 0.]);
        assert_eq!(
            project(&[[0., 0.]], [3., 4.], 0., [0.25, -0.5]),
            [[3.25, 3.5]]
        );
    }
}
