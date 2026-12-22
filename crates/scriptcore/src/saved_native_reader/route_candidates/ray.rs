//! Physical records queried by route goals while the reader is already borrowed.

pub(super) mod placement;
pub(super) mod visibility;
mod window;

use std::{
    cell::{Cell, OnceCell, RefCell},
    cmp::{Ordering, Reverse},
    collections::{HashMap, HashSet},
    sync::Arc,
};

use oh_dbpf::{Package, Tgi};
use oh_formats::{lot::PlantGroup, speedtree, types};
use oh_world::native_objects::{rotate_vector, NativeObjectState};

use super::super::{
    ambience::Shown,
    display_level,
    footprints::PlantFrame,
    index_node,
    line_of_sight::{
        self as los, IndexItem, Shape, SightHit, SightWorld, ENABLED, LINE_OF_SIGHT_MASK,
    },
    manager_of_object,
    physics_bodies::{body, BodySource, BodyState},
    sight::{
        self,
        bridge::{object_bounds, ray_state},
    },
    sim_shape, IndexNode, Reader,
};
use crate::{
    route_plan::Unsupported,
    save_handles::PuddleLot,
    scene_ray::{self, FloorLot, WallBox, WallLot},
};

type Point = [f32; 3];
type Hit = Result<Option<SightHit>, Unsupported>;
type Lift = Option<(u64, i32)>;
const SIGHT: u32 = LINE_OF_SIGHT_MASK | ENABLED;
/// The bodies a wide model's placement box is tested against.
const PLACEMENT: u32 = ENABLED | 0x70;
/// Up to this many new records go to their places one by one. Beyond it one
/// sort is cheaper.
const FEW_RECORDS: usize = 16;

/// The spatial index has one group for a tree placement, but a separate
/// collision volume for each plant. Retain the local translations and scale.
#[derive(Clone, Debug, PartialEq)]
pub(in crate::saved_native_reader) struct Tree {
    pub(in crate::saved_native_reader) key: Tgi,
    instances: Vec<(Point, f32)>,
    /// FTPT polygons also need each instance's rotation in the owner's frame.
    pub(in crate::saved_native_reader) footprint: Option<Box<[PlantFrame]>>,
}

impl Tree {
    pub(in crate::saved_native_reader) fn count(&self) -> u32 {
        self.instances.len() as u32
    }

    pub(in crate::saved_native_reader) fn from_group(group: &PlantGroup) -> Self {
        let key = Tgi {
            type_id: types::SPT2,
            ..group.model
        };
        let mut instances = Vec::with_capacity(group.instances.len());
        if let Some(first) = group.instances.first() {
            let root = &first.columns;
            let axis = |point: [f32; 4], i: usize| {
                root[i][0] * point[0] + root[i][1] * point[1] + root[i][2] * point[2]
            };
            for plant in &group.instances {
                let relative =
                    std::array::from_fn(|i| axis(plant.columns[3], i) - axis(root[3], i));
                instances.push((relative, plant.instance_factor));
            }
        }
        Self {
            key,
            instances,
            footprint: PlantFrame::group(group),
        }
    }

    fn items(&self, state: BodyState, shape: speedtree::Collision) -> Vec<IndexItem> {
        self.instances
            .iter()
            .map(|&([x, y, z], scale)| {
                let r = scale * shape.radius;
                let h = scale * shape.half_height;
                let (shape, bound_squared) = if shape.kind == 3 {
                    (Shape::Box { half: [r, h, r] }, r * r + h * h + r * r)
                } else {
                    (
                        Shape::Capsule {
                            radius: r,
                            half_height: h,
                        },
                        (h + r) * (h + r),
                    )
                };
                let offset = rotate_vector(state.rotation, [x, y + h, z]);
                IndexItem {
                    center: std::array::from_fn(|i| state.position[i] + offset[i]),
                    rotation: state.rotation,
                    bound_squared,
                    shape,
                    flags: ENABLED | 0x8_0010,
                    groups: Vec::new(),
                }
            })
            .collect()
    }
}

#[derive(Debug, PartialEq)]
struct Record {
    /// Node of the index and, within one node, the newest object first.
    place: (IndexNode, Reverse<u32>),
    owner: u64,
    lot: u64,
    level: i32,
    item: IndexItem,
}

struct Building {
    floors: PuddleLot,
    walls: Vec<WallBox>,
    /// Every edge of the lot's two wall maps TS3W searches at a sight
    /// hit, each end with its level; the walls the scene leaves out
    /// included.
    graph: Vec<[window::Vertex; 2]>,
    roofs: Vec<scene_ray::roofs::Roof>,
}

/// Build category of a window in the catalog product.
const WINDOW_CATEGORY: u32 = 0x4;

/// Lot buildings and catalog facts read from one saved package. They do
/// not change when objects move, so they outlive the object records.
#[derive(Default)]
pub(crate) struct Buildings {
    source: Option<(Arc<Package>, Option<u32>)>,
    lots: HashMap<u64, Option<Building>>,
    modes: HashMap<Tgi, Option<u32>>,
    windows: HashMap<Tgi, bool>,
    /// Unplaced objects already traced as unreadable.
    unreadable: HashSet<u64>,
    /// Bodies OpenHood cannot shape already traced as refusing a cast.
    unshaped: HashSet<u64>,
}

impl Buildings {
    /// Forgets everything read from another package or sea level.
    fn keep_for(&mut self, package: &Arc<Package>, sea_level: Option<f32>) {
        let sea_level = sea_level.map(f32::to_bits);
        let same = self
            .source
            .as_ref()
            .is_some_and(|(kept, level)| Arc::ptr_eq(kept, package) && *level == sea_level);
        if !same {
            *self = Self {
                source: Some((Arc::clone(package), sea_level)),
                ..Self::default()
            };
        }
    }
}

/// Which part of a lot's building a segment can meet.
#[derive(Clone, Copy, Debug, PartialEq)]
enum LotReach {
    /// Walls, fences, stairs and floors stand on the lot's tiles.
    Structure,
    /// Only roofs overhang this far past the lot.
    Roofs,
}

fn lot_reach(local: [Point; 2], bounds: [f32; 4]) -> Option<LotReach> {
    if sight::near_lot(local, bounds, sight::LOT_BUILD_REACH) {
        Some(LotReach::Structure)
    } else if sight::near_lot(local, bounds, sight::ROOF_REACH) {
        Some(LotReach::Roofs)
    } else {
        None
    }
}

/// Why a cast was refused and the object or lot it concerns.
pub(crate) type Refusal = (&'static str, u64);

/// A search borrows an immutable reader for its whole lifetime. Cache the
/// object volumes once, and open a building only when a ray can reach it.
#[derive(Default)]
pub(crate) struct RouteScene {
    mask: u32,
    /// World and reader revisions of the bodies.
    key: (u64, u64),
    /// Bodies whose resources could not be read.
    unsettled: HashSet<u64>,
    /// Collision volumes of plant models, `None` for an unreadable one. The
    /// player's packages stay mounted, so a second read finds the same.
    plants: HashMap<Tgi, Option<speedtree::Collision>>,
    records: Vec<Record>,
    unknown: Vec<(u64, u64, i32, Point, f32)>,
    buildings: RefCell<Buildings>,
    levels: RefCell<HashMap<u64, i32>>,
    refusal: Cell<Option<Refusal>>,
    catalogued: OnceCell<Vec<Catalogued>>,
    /// Whether refusals trace extra lines (`OPENHOOD_QUERY_TRACE`).
    trace: bool,
}

/// The OBJD or OBJK key an object's catalog product is found by.
fn catalog_key(reader: &Reader, owner: u64) -> Option<Tgi> {
    reader
        .world
        .handle_for_guid(owner)
        .and_then(|handle| reader.world.get(handle))
        .and_then(|object| object.catalog)
        .filter(|key| matches!(key.type_id, types::OBJD | types::OBJK))
}

/// An object with a catalog key, its world position and its lot.
type Catalogued = (u64, Option<Point>, Option<u64>);

fn catalogued_entry(reader: &Reader, object: &NativeObjectState) -> Option<Catalogued> {
    catalog_key(reader, object.guid)?;
    let pose = reader.world.transform_pose(object.guid);
    let lot = reader.ray_lot(object.guid);
    Some((object.guid, pose.map(|pose| pose.position), lot))
}

fn shown_level(lot: u64, top: i32, raised: Lift) -> i32 {
    match raised {
        Some((id, level)) if id == lot => top.max(if level == i32::MAX { 0 } else { level }),
        _ => top,
    }
}

fn distance2(start: Point, end: Point) -> f32 {
    let [x, y, z] = std::array::from_fn(|i| end[i] - start[i]);
    z * z + y * y + x * x
}

fn first_object(
    records: &[Record],
    eye: Point,
    end: Point,
    mask: u32,
    mut level: impl FnMut(u64) -> Result<i32, Unsupported>,
) -> Hit {
    let mut result = None;
    let mut best = f32::INFINITY;
    for r in records {
        let Some((_, point)) = los::segment(eye, end, mask, std::slice::from_ref(&r.item)) else {
            continue;
        };
        let distance = distance2(eye, point);
        if distance < best && (r.level == i32::MAX || r.level <= level(r.lot)?) {
            result = Some(SightHit {
                guid: r.owner,
                point,
                flags: r.item.flags,
                floor_shape: false,
            });
            best = distance;
        }
    }
    Ok(result)
}

/// The goal query does not grant passage through doors or windows. A
/// missing floor sector is already discarded by the lot-triangle test.
struct RouteLine<F>(F);
impl<F: FnMut(Point, Point) -> Hit> SightWorld for RouteLine<F> {
    fn cast(&mut self, start: Point, end: Point) -> Result<Option<SightHit>, los::Unsupported> {
        (self.0)(start, end).map_err(|_| los::Unsupported)
    }
    fn through_wall(&mut self, _: &SightHit, _: Point) -> Result<Option<Point>, los::Unsupported> {
        Ok(None)
    }
    fn through_window(
        &mut self,
        _: &SightHit,
        _: Point,
    ) -> Result<Option<Point>, los::Unsupported> {
        Ok(None)
    }
    fn open_floor(&mut self, _: Point) -> Result<bool, los::Unsupported> {
        Ok(false)
    }
}
/// Build categories of a catalog product by its OBJD or OBJK key; `None`
/// when the catalog has no such product.
fn catalog_categories(key: Tgi) -> anyhow::Result<Option<u32>> {
    Ok(crate::catalog_products::try_object_entry(key)?.map(|product| product.build_categories))
}

/// `World_CanSeeObjectImpl` may pass windows. `catalog` reads the build
/// categories of a product, as [`catalog_categories`] does.
struct SceneSight<'a, C> {
    scene: &'a RouteScene,
    reader: &'a Reader,
    raised: Lift,
    target: u64,
    /// The target's body centre, where every pass of the line ends.
    goal: Point,
    catalog: C,
}

impl<C: FnMut(Tgi) -> anyhow::Result<Option<u32>>> SightWorld for SceneSight<'_, C> {
    fn cast(&mut self, start: Point, end: Point) -> Result<Option<SightHit>, los::Unsupported> {
        let hit = self
            .scene
            .cast(self.reader, start, end, self.raised)
            .map_err(|_| los::Unsupported)?;
        // The scene keeps floor triangles only where the lot has a floor,
        // so a floor hit is taken as closed. Trace it: TS3W tests the tile.
        if let Some(floor) = hit.as_ref().filter(|hit| hit.flags & 0x2 != 0) {
            if std::env::var_os("OPENHOOD_QUERY_TRACE").is_some() {
                eprintln!(
                    "SIGHT_FLOOR point={:?} eye={start:?} target={:016X}",
                    floor.point, self.target
                );
            }
        }
        Ok(hit)
    }
    /// The wall's tile on the hit side must list a catalog window whose
    /// box covers the hit; then the eye moves past the wall. Without one
    /// the line ends.
    fn through_wall(
        &mut self,
        hit: &SightHit,
        eye: Point,
    ) -> Result<Option<Point>, los::Unsupported> {
        let scene = self.scene;
        let fail = |_| los::Unsupported;
        let spots = scene.wall_spot(self.reader, hit.point).map_err(fail)?;
        if spots.is_empty() {
            return Ok(None);
        }
        let mut answers = Vec::with_capacity(spots.len());
        for spot in &spots {
            let answer = match scene
                .window_over(self.reader, spot, &mut self.catalog)
                .map_err(fail)?
            {
                None => None,
                Some(window) => {
                    let wall = scene.wall_direction(self.reader, spot).map_err(fail)?;
                    window::eye_past(wall, eye, self.goal, hit.point).map_err(|reason| {
                        scene.refuse(reason, window);
                        los::Unsupported
                    })?
                }
            };
            answers.push(answer);
        }
        scene.agreed(&spots, answers).map_err(fail)
    }
    /// A catalog window body standing on a lot by a wall moves the eye past
    /// that wall; every other body ends the line.
    fn through_window(
        &mut self,
        hit: &SightHit,
        eye: Point,
    ) -> Result<Option<Point>, los::Unsupported> {
        let scene = self.scene;
        let reader = self.reader;
        let fail = |_| los::Unsupported;
        if scene.lot_at(reader, hit.point).map_err(fail)?.is_none()
            || !scene
                .is_window(reader, hit.guid, &mut self.catalog)
                .map_err(fail)?
        {
            return Ok(None);
        }
        let spots = scene.wall_spot(reader, hit.point).map_err(fail)?;
        if spots.is_empty() {
            // Without a wall the original would turn the eye along an empty
            // wall; how it handles that is not analysed.
            scene.refuse("window without wall", hit.guid);
            return Err(los::Unsupported);
        }
        let mut answers = Vec::with_capacity(spots.len());
        for spot in &spots {
            let wall = scene.wall_direction(reader, spot).map_err(fail)?;
            answers.push(
                window::eye_past(wall, eye, self.goal, hit.point).map_err(|reason| {
                    scene.refuse(reason, hit.guid);
                    los::Unsupported
                })?,
            );
        }
        scene.agreed(&spots, answers).map_err(fail)
    }
    fn open_floor(&mut self, _: Point) -> Result<bool, los::Unsupported> {
        Ok(false)
    }
}

/// The wall TS3W finds at a sight hit: its lot, its ends in lot tiles
/// ordered by the side the hit lies on, and the hit in the lot frame.
struct WallSpot {
    /// Index of the lot in the routing lots.
    index: usize,
    lot: u64,
    /// The level the wall was found on.
    level: i32,
    ends: [[f32; 2]; 2],
    hit: Point,
}

/// Footprint area flags of the areas TS3W lists an object's tiles by.
const LISTING_AREAS: u32 = 0x11;

fn to_object(
    cast: impl FnMut(Point, Point) -> Hit,
    eye: Point,
    owner: u64,
    end: Point,
    ignored: &[u64],
) -> Result<(bool, u64), Unsupported> {
    los::cast_to_object(&mut RouteLine(cast), eye, owner, end, ignored, false)
        .map_err(|_| Unsupported)
}

impl Reader {
    pub(in crate::saved_native_reader) fn shape_for_ray(
        &self,
        guid: u64,
    ) -> Result<Option<IndexItem>, Unsupported> {
        let Some(object) = self
            .world
            .handle_for_guid(guid)
            .and_then(|h| self.world.get(h))
        else {
            return Ok(None);
        };
        let spatial = object.spatial;
        if spatial.physics_visible_for_los.is_none() {
            return Ok(None);
        }
        if let Some(shape) = sim_shape(self, guid) {
            return Ok(Some(
                sight::sim_record(self, guid, shape).ok_or(Unsupported)?.0,
            ));
        }
        if spatial.sim {
            return Err(Unsupported);
        }
        let bounds = if spatial.model {
            object_bounds(self, object)?.ok_or(Unsupported)?
        } else if spatial.effect {
            [[0.; 3], [5.; 3]]
        } else {
            return Ok(None);
        };
        let state = ray_state(self, guid).ok_or(Unsupported)?;
        Ok(body(
            BodySource::Model {
                bounds,
                steering: spatial.steering,
            },
            state,
        ))
    }

    pub(crate) fn route_body_center(&self, object: u64) -> Result<Option<Point>, Unsupported> {
        if let Some(item) = self.shape_for_ray(object)? {
            return Ok(Some(item.center));
        }
        Ok(sight::tree_record(self, object).map(|(position, _)| position))
    }

    fn ray_lot(&self, guid: u64) -> Option<u64> {
        self.locations
            .get(&guid)
            .map(|at| at.lot)
            .or_else(|| manager_of_object(self, guid))
    }

    pub(crate) fn route_scene(&self) -> RouteScene {
        self.scene_for(SIGHT)
    }

    fn scene_for(&self, mask: u32) -> RouteScene {
        let mut scene = RouteScene {
            mask,
            key: self.query_key(),
            trace: std::env::var_os("OPENHOOD_QUERY_TRACE").is_some(),
            ..RouteScene::default()
        };
        for object in self.world.iter() {
            scene.add_body(self, object);
        }
        scene.records.sort_by(|a, b| a.place.cmp(&b.place));
        scene
    }
}

impl RouteScene {
    /// Appends what the scene keeps of one object.
    fn add_body(&mut self, reader: &Reader, object: &NativeObjectState) {
        let owner = object.guid;
        if !object.spatial.query_visible
            || object.spatial.physics_visible_for_los.is_none()
            || (self.mask == SIGHT && !reader.world.visible_for_los(owner))
            || (self.mask & 0x40 == 0
                && (object.spatial.sim || reader.spatial_shapes.contains_key(&owner)))
        {
            return;
        }
        let Some(lot) = reader.ray_lot(owner) else {
            return;
        };
        let Some(handle) = reader.world.handle_for_guid(owner) else {
            return;
        };
        if !sight::settled_bounds(reader, object) {
            self.unsettled.insert(owner);
        }
        let level = object.location.map_or(i32::MAX, |loc| loc.level);
        let records = &mut self.records;
        let plants = &mut self.plants;
        let mut add = |item: IndexItem| {
            let reach = item.bound_squared.sqrt();
            // The index refuses a record without a node, and both the rays
            // and the box query of a wide placement only walk the index. A
            // model without geometry is one such record: its empty box makes
            // the reach infinite.
            if let Some(node) = index_node(item.center, reach) {
                records.push(Record {
                    place: (node, Reverse(handle)),
                    owner,
                    lot,
                    level,
                    item,
                });
            }
        };
        match reader.shape_for_ray(owner) {
            Ok(Some(item)) => {
                add(item);
                return;
            }
            Ok(None) if object.spatial.tree => {
                if let (Some(tree), Some(state)) = (
                    reader
                        .components
                        .get(&owner)
                        .and_then(|c| c.tree.as_deref()),
                    ray_state(reader, owner),
                ) {
                    let mut collision = plants.get(&tree.key).copied();
                    if collision.is_none() {
                        if let Ok(vfs) = crate::resources::player_vfs() {
                            let bytes = vfs.find(&tree.key).and_then(|at| vfs.read(&at).ok());
                            let shape =
                                bytes.and_then(|bytes| speedtree::collision(&bytes, tree.key).ok());
                            plants.insert(tree.key, shape);
                            collision = Some(shape);
                        }
                    }
                    if let Some(shape) = collision.flatten() {
                        tree.items(state, shape).into_iter().for_each(add);
                        return;
                    }
                }
            }
            Ok(None) => return,
            Err(_) => {}
        }
        // The next read of its resources may succeed without a change.
        self.unsettled.insert(owner);
        if let Some(pose) = reader.world.transform_pose(owner) {
            let reach = reader
                .tree_bounds
                .get(&owner)
                .and_then(|group| group.reach)
                .unwrap_or(sight::UNSHAPED_REACH);
            self.unknown.push((owner, lot, level, pose.position, reach));
        } else if let Some(transform) = object.transform {
            self.unknown
                .push((owner, lot, level, transform.position, sight::UNSHAPED_REACH));
        }
    }

    /// Brings the bodies up to the present revisions by building only the
    /// changed objects again. `false` when some change did not name its
    /// object: then the scene has to be built afresh.
    fn refresh(&mut self, reader: &Reader) -> bool {
        let key = reader.query_key();
        if self.key == key {
            return true;
        }
        let Some(changed) = reader.changed_since(self.key, &self.unsettled) else {
            return false;
        };
        let mut changed: Vec<u64> = changed.into_iter().collect();
        changed.sort_unstable();
        let other = |guid: &u64| changed.binary_search(guid).is_err();
        self.records.retain(|record| other(&record.owner));
        self.unknown.retain(|body| other(&body.0));
        if let Some(catalogued) = self.catalogued.get_mut() {
            catalogued.retain(|entry| other(&entry.0));
        }

        let mut built = Self {
            mask: self.mask,
            plants: std::mem::take(&mut self.plants),
            ..Self::default()
        };
        // The world lists its objects by handle, and so do these lists.
        let handle = |guid: u64| reader.world.handle_for_guid(guid);
        for &guid in &changed {
            let Some(object) = handle(guid).and_then(|handle| reader.world.get(handle)) else {
                continue;
            };
            built.add_body(reader, object);
            if let Some(catalogued) = self.catalogued.get_mut() {
                if let Some(entry) = catalogued_entry(reader, object) {
                    let at = catalogued.partition_point(|kept| handle(kept.0) < handle(guid));
                    catalogued.insert(at, entry);
                }
            }
        }
        for body in built.unknown {
            let at = self
                .unknown
                .partition_point(|kept| handle(kept.0) < handle(body.0));
            self.unknown.insert(at, body);
        }
        if built.records.len() > FEW_RECORDS {
            self.records.append(&mut built.records);
            self.records.sort_by(|a, b| a.place.cmp(&b.place));
        } else {
            for record in built.records {
                let at = self
                    .records
                    .partition_point(|kept| kept.place <= record.place);
                self.records.insert(at, record);
            }
        }
        self.unsettled = built.unsettled;
        self.plants = built.plants;
        self.key = key;
        #[cfg(test)]
        self.assert_rebuilt(reader);
        true
    }

    /// Records why the current query is refused.
    fn refuse(&self, reason: &'static str, about: u64) -> Unsupported {
        self.refusal.set(Some((reason, about)));
        Unsupported
    }

    /// The reason of the last refusal since [`Self::begin_query`].
    pub(crate) fn refusal(&self) -> Option<Refusal> {
        self.refusal.get()
    }

    /// Where the scene keeps a body it cannot shape.
    #[cfg(test)]
    pub(crate) fn unknown_at(&self, guid: u64) -> Option<Point> {
        let found = self.unknown.iter().find(|&&(owner, ..)| owner == guid)?;
        Some(found.3)
    }

    /// Where the window list keeps an object.
    #[cfg(test)]
    pub(crate) fn listed_at(&self, guid: u64) -> Option<Point> {
        let listed = self.catalogued.get()?;
        listed.iter().find(|entry| entry.0 == guid)?.1
    }

    /// Display levels can change without moving an object.
    pub(crate) fn begin_query(&mut self) {
        self.levels.get_mut().clear();
        self.refusal.set(None);
    }

    pub(crate) fn with_buildings(self, buildings: Buildings) -> Self {
        Self {
            buildings: RefCell::new(buildings),
            ..self
        }
    }

    pub(crate) fn into_buildings(self) -> Buildings {
        self.buildings.into_inner()
    }

    fn top(&self, reader: &Reader, lot: u64, raised: Lift) -> Result<i32, Unsupported> {
        if lot == reader.global_object_group || !reader.lot_ids.contains(&lot) {
            return Ok(i32::MAX);
        }
        let mut levels = self.levels.borrow_mut();
        let level = match levels.entry(lot) {
            std::collections::hash_map::Entry::Occupied(current) => *current.get(),
            std::collections::hash_map::Entry::Vacant(slot) => {
                let package = crate::save_resource_scope::active_package()
                    .ok()
                    .flatten()
                    .ok_or_else(|| self.refuse("no saved package", lot))?;
                *slot.insert(
                    crate::display_levels::with_lot(
                        lot,
                        || display_level::load(&package, lot),
                        |display| display.current,
                    )
                    .ok_or_else(|| self.refuse("display level", lot))?,
                )
            }
        };
        Ok(shown_level(lot, level, raised))
    }

    fn cast(&self, reader: &Reader, eye: Point, end: Point, raised: Lift) -> Hit {
        if !eye.into_iter().chain(end).all(f32::is_finite) {
            return Err(self.refuse("non-finite segment", 0));
        }
        let Some(mut ray) = scene_ray::Ray::view(eye, end) else {
            return Ok(None);
        };
        let routing = reader
            .routing
            .as_ref()
            .ok_or_else(|| self.refuse("no routing", 0))?;
        let level = |lot| self.top(reader, lot, raised);
        let mut best = first_object(&self.records, eye, end, self.mask, level)?;
        ray.length = distance2(eye, best.as_ref().map_or(end, |hit| hit.point)).sqrt();
        let mut limit = ray.length;
        let mut uncertain = (f32::INFINITY, 0);
        let mut consider = |distance: f32, flags: u32, guid: u64| {
            if distance > 0. && distance < limit {
                best = Some(SightHit {
                    guid,
                    point: ray.at(distance),
                    flags,
                    floor_shape: false,
                });
                limit = distance;
            }
        };
        if self.mask & 1 != 0 {
            if let Some(t) = scene_ray::terrain_hit(ray, &routing.heightmap) {
                consider(t, 1, 0);
            }
        }
        let mut buildings = self.buildings.borrow_mut();
        for lot in &routing.lots {
            let local = [eye, end].map(|point| lot.world_to_local(point));
            let Some(reach) = lot_reach(local, lot.local_bounds()) else {
                continue;
            };
            let id = lot.id();
            let package = crate::save_resource_scope::active_package()
                .ok()
                .flatten()
                .ok_or_else(|| self.refuse("no saved package", id))?;
            buildings.keep_for(&package, routing.sea_level);
            let Buildings { lots, modes, .. } = &mut *buildings;
            let entry = match lots.entry(id) {
                std::collections::hash_map::Entry::Occupied(slot) => slot.into_mut(),
                std::collections::hash_map::Entry::Vacant(slot) => {
                    let building = crate::save_handles::puddle_lot(package, id, routing.sea_level)
                        .map_err(|_| self.refuse("lot floors", id))?;
                    slot.insert(match building {
                        None => None,
                        Some(floors) => {
                            let (walls, roofs) = floors
                                .building_surfaces(modes, true)
                                .map_err(|_| self.refuse("lot walls and roofs", id))?;
                            let graph = floors
                                .wall_graph_edges()
                                .map_err(|_| self.refuse("lot walls and roofs", id))?;
                            Some(Building {
                                floors,
                                walls,
                                graph,
                                roofs,
                            })
                        }
                    })
                }
            };
            let Some(building) = entry else { continue };
            let shown_level = level(id)?;
            let top = Some(shown_level);
            let shown = Shown {
                floors: &building.floors,
                top,
            };
            if reach == LotReach::Structure {
                if self.mask & 2 != 0 {
                    if let Some(t) = scene_ray::lot_hit_ahead(ray, &shown) {
                        consider(t, 2, 0);
                    }
                }
                let walls = WallLot {
                    frame: shown.frame(),
                    walls: &building.walls,
                    top,
                };
                // A wall the line starts in is not met, as by TS3W's index.
                match scene_ray::index_wall_hit(eye, end, [&walls]) {
                    Ok(Some(t)) => consider(t * distance2(eye, end).sqrt(), 4, 0),
                    Ok(None) => {}
                    Err(scene_ray::WallDoubt) => return Err(self.refuse("wall at eye", id)),
                }
            }
            let roofs = scene_ray::roofs::intersections(
                ray,
                shown.frame(),
                shown.dimensions(),
                &building.roofs,
                shown_level,
                reach == LotReach::Roofs,
            );
            if roofs.uncertain < uncertain.0 {
                uncertain = (roofs.uncertain, id);
            }
            if let Some((distance, id)) = roofs.hit {
                consider(distance, 0x9_0008, id);
            }
        }
        // The unknown bodies may trace, which borrows the buildings again.
        drop(buildings);
        if uncertain.0 < limit {
            return Err(self.refuse("roof uncertain", uncertain.1));
        }
        let reached = best.as_ref().map_or(end, |hit| hit.point);
        for &(owner, lot, floor, at, reach) in &self.unknown {
            // A body at a non-finite position may stand anywhere.
            let distance = sight::segment_distance_squared([eye, reached], at);
            if distance.partial_cmp(&(reach * reach)) != Some(Ordering::Greater)
                && (floor == i32::MAX || floor <= level(lot)?)
            {
                self.trace_unknown(reader, owner, (lot, floor), at, reach);
                return Err(self.refuse("unknown body", owner));
            }
        }
        Ok(best)
    }

    /// Whether the object's catalog product is a window. An object without
    /// an OBJD or OBJK key, or whose key the catalog lacks, is none. A
    /// catalog that cannot be read refuses and is asked again next time.
    fn is_window(
        &self,
        reader: &Reader,
        owner: u64,
        catalog: &mut impl FnMut(Tgi) -> anyhow::Result<Option<u32>>,
    ) -> Result<bool, Unsupported> {
        self.window_product(reader, owner, catalog)
            .map_err(|_| self.refuse("window catalog", owner))
    }

    /// [`Self::is_window`] without refusing; only readable answers are kept.
    fn window_product(
        &self,
        reader: &Reader,
        owner: u64,
        catalog: &mut impl FnMut(Tgi) -> anyhow::Result<Option<u32>>,
    ) -> anyhow::Result<bool> {
        let Some(key) = catalog_key(reader, owner) else {
            return Ok(false);
        };
        if let Some(&window) = self.buildings.borrow().windows.get(&key) {
            return Ok(window);
        }
        let window = catalog(key)?.is_some_and(|categories| categories & WINDOW_CATEGORY != 0);
        self.buildings.borrow_mut().windows.insert(key, window);
        Ok(window)
    }

    /// Whether the object's catalog product is already known to be no
    /// window.
    fn known_no_window(&self, reader: &Reader, owner: u64) -> bool {
        catalog_key(reader, owner).map_or(true, |key| {
            self.buildings.borrow().windows.get(&key) == Some(&false)
        })
    }

    /// Traces, once per object, an unplaced product whose catalog cannot be
    /// read and which is therefore taken to be no window.
    fn trace_unreadable(&self, guid: u64, error: &anyhow::Error) {
        if std::env::var_os("OPENHOOD_QUERY_TRACE").is_some()
            && self.buildings.borrow_mut().unreadable.insert(guid)
        {
            eprintln!("SIGHT_UNPLACED_UNREADABLE guid={guid:016X} error={error:#}");
        }
    }

    /// Traces, once per object, a body OpenHood cannot shape the first time
    /// it refuses a cast: where the scene keeps it, how far it may reach,
    /// and what the object is.
    fn trace_unknown(
        &self,
        reader: &Reader,
        owner: u64,
        at: (u64, i32),
        center: Point,
        reach: f32,
    ) {
        if !self.trace || !self.buildings.borrow_mut().unshaped.insert(owner) {
            return;
        }
        let object = reader
            .world
            .handle_for_guid(owner)
            .and_then(|handle| reader.world.get(handle));
        let spatial = object.map(|object| object.spatial);
        let catalog = object.and_then(|object| object.catalog);
        let pose = reader.world.transform_pose(owner).map(|pose| pose.position);
        let (lot, level) = at;
        eprintln!(
            "SIGHT_UNKNOWN_BODY guid={owner:016X} lot={lot:016X} level={level} \
             center={center:?} reach={reach} pose={pose:?} catalog={catalog:?} \
             spatial={spatial:?}"
        );
    }

    /// The objects a window can be among, read once per scene.
    fn catalogued(&self, reader: &Reader) -> &[Catalogued] {
        self.catalogued.get_or_init(|| {
            reader
                .world
                .iter()
                .filter_map(|object| catalogued_entry(reader, object))
                .collect()
        })
    }

    /// The lot whose tiles hold a world point, with the point in its frame.
    /// Only lots with a building can hold walls or windows.
    fn lot_at(&self, reader: &Reader, point: Point) -> Result<Option<(usize, Point)>, Unsupported> {
        let routing = reader
            .routing
            .as_ref()
            .ok_or_else(|| self.refuse("no routing", 0))?;
        let buildings = self.buildings.borrow();
        let mut found = None;
        for (index, lot) in routing.lots.iter().enumerate() {
            let Some(Some(building)) = buildings.lots.get(&lot.id()) else {
                continue;
            };
            let local = lot.world_to_local(point);
            let [width, depth] = building.floors.dimensions().map(|n| n as f32);
            if (0. ..=width).contains(&local[0])
                && (0. ..=depth).contains(&local[2])
                && found.replace((index, local)).is_some()
            {
                return Err(self.refuse("lot overlap", lot.id()));
            }
        }
        Ok(found)
    }

    /// The walls TS3W may test for a window at a sight hit, as
    /// [`window::nearest_walls`] finds them on the level the hit stands
    /// on or the nearest level below with one. Empty off every lot and on a
    /// lot without walls at that level or below.
    fn wall_spot(&self, reader: &Reader, point: Point) -> Result<Vec<WallSpot>, Unsupported> {
        let Some((index, hit)) = self.lot_at(reader, point)? else {
            return Ok(Vec::new());
        };
        let routing = reader
            .routing
            .as_ref()
            .ok_or_else(|| self.refuse("no routing", 0))?;
        let lot = &routing.lots[index];
        let id = lot.id();
        let buildings = self.buildings.borrow();
        let Some(Some(building)) = buildings.lots.get(&id) else {
            return Ok(Vec::new());
        };
        let floors = &building.floors;
        let terrain = routing
            .heightmap
            .sample_height(point[0], point[2])
            .map(|height| lot.world_to_local([point[0], height, point[2]])[1]);
        let level = window::point_level(
            floors.levels(),
            hit[1],
            |level| floors.floor(level, [hit[0], hit[2]]).map(|h| h as f32),
            terrain,
        )
        .map_err(|reason| self.refuse(reason, id))?;
        // Without a wall around the point TS3W searches the level below,
        // down to the lowest one.
        for level in (floors.levels()[0]..=level).rev() {
            let walls = window::nearest_walls([hit[0], hit[2]], level, &building.graph)
                .map_err(|reason| self.refuse(reason, id))?;
            if !walls.is_empty() {
                return Ok(walls
                    .into_iter()
                    .map(|ends| WallSpot {
                        index,
                        lot: id,
                        level,
                        ends,
                        hit,
                    })
                    .collect());
            }
        }
        Ok(Vec::new())
    }

    /// The one answer every wall TS3W may have found gives; a refusal of
    /// the wall search when they differ.
    fn agreed<T: PartialEq + Copy>(
        &self,
        spots: &[WallSpot],
        answers: Vec<T>,
    ) -> Result<T, Unsupported> {
        let lot = spots.first().map_or(0, |spot| spot.lot);
        match answers.split_first() {
            Some((&first, rest)) if rest.iter().all(|&answer| answer == first) => Ok(first),
            _ => Err(self.refuse("wall search", lot)),
        }
    }

    /// The world direction from the first end of the spot's wall to the
    /// second.
    fn wall_direction(&self, reader: &Reader, spot: &WallSpot) -> Result<Point, Unsupported> {
        let routing = reader
            .routing
            .as_ref()
            .ok_or_else(|| self.refuse("no routing", 0))?;
        let lot = &routing.lots[spot.index];
        let [a, b] = spot.ends.map(|[x, z]| lot.local_to_world([x, 0., z]));
        Ok(std::array::from_fn(|i| b[i] - a[i]))
    }

    /// The lot-local box TS3W tests a window by: the bounds of its model
    /// turned like the object and placed on the floor of its Location.
    fn window_box(
        &self,
        reader: &Reader,
        spot: &WallSpot,
        guid: u64,
        position: Point,
    ) -> Result<[Point; 2], &'static str> {
        let (bounds, axes, origin) = self.window_frame(reader, spot, guid, position)?;
        Ok(window::placed_box(bounds, axes, origin))
    }

    /// The model bounds of a window, its lot-local axes and the point its
    /// box stands on: its Location on the floor of its level.
    fn window_frame(
        &self,
        reader: &Reader,
        spot: &WallSpot,
        guid: u64,
        position: Point,
    ) -> Result<([Point; 2], [Point; 3], Point), &'static str> {
        let routing = reader.routing.as_ref().ok_or("no routing")?;
        let lot = &routing.lots[spot.index];
        let object = reader
            .world
            .handle_for_guid(guid)
            .and_then(|handle| reader.world.get(handle))
            .ok_or("window object")?;
        if !object.spatial.model {
            return Err("window model");
        }
        let bounds = object_bounds(reader, object)
            .ok()
            .flatten()
            .ok_or("window bounds")?;
        let location = object.location.ok_or("window location")?;
        let pose = reader.world.transform_pose(guid).ok_or("window pose")?;
        let origin = lot.world_to_local(position);
        let axis = |v: Point| {
            let end = lot.world_to_local(std::array::from_fn(|i| position[i] + v[i]));
            std::array::from_fn::<f32, 3, _>(|i| end[i] - origin[i])
        };
        let axes = [axis(pose.x_axis()), axis(pose.up), axis(pose.z_axis())];
        // The box turns by the Location's angle alone: a tilted or scaled
        // pose may not match it.
        let unit = |v: Point| ((v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt() - 1.).abs() < 1e-3;
        if !axes.iter().all(|&v| unit(v)) || (axes[1][1] - 1.).abs() > 1e-3 {
            return Err("window pose");
        }
        let buildings = self.buildings.borrow();
        let Some(Some(building)) = buildings.lots.get(&spot.lot) else {
            return Err("window floor");
        };
        let floor = building
            .floors
            .floor(location.level, [location.x, location.z])
            .ok_or("window floor")?;
        Ok((bounds, axes, [location.x, floor as f32, location.z]))
    }

    /// Whether TS3W lists an object of the spot's lot on `tile` at the
    /// spot's level, as [`window::listing`] decides from its box and the
    /// outlines of its footprint. An object without a Footprint component
    /// or with its footprint switched off is in no list.
    fn listing(
        &self,
        reader: &Reader,
        spot: &WallSpot,
        guid: u64,
        position: Point,
        tile: [i32; 2],
    ) -> window::Listing {
        use crate::saved_native_reader::footprints::{pair, ObjectFootprint};
        let Some(object) = reader
            .world
            .handle_for_guid(guid)
            .and_then(|handle| reader.world.get(handle))
        else {
            return window::Listing::Doubtful;
        };
        let Some(location) = object.location else {
            return window::Listing::Doubtful;
        };
        let state = match pair::state(reader, guid) {
            Ok(Some(state)) => state,
            Ok(None) if !object.spatial.footprint => return window::Listing::Absent,
            Ok(None) | Err(_) => return window::Listing::Doubtful,
        };
        let registered = match reader.footprints.get(&guid) {
            Some(ObjectFootprint::Created(_, active)) => *active,
            _ => state.registered,
        };
        if !registered {
            return window::Listing::Absent;
        }
        let Ok((bounds, axes, origin)) = self.window_frame(reader, spot, guid, position) else {
            return window::Listing::Doubtful;
        };
        let placed = window::placed_box(bounds, axes, origin);
        let model = [[placed[0][0], placed[0][2]], [placed[1][0], placed[1][2]]];
        let areas = state
            .outlines_with_any(LISTING_AREAS)
            .map(|(points, offset)| {
                let local = points
                    .iter()
                    .map(|&[x, z]| {
                        [
                            origin[0] + axes[0][0] * x + axes[2][0] * z,
                            origin[2] + axes[0][2] * x + axes[2][2] * z,
                        ]
                    })
                    .collect();
                (local, offset)
            });
        window::listing(
            tile,
            spot.level,
            ([location.x, location.z], location.level),
            Some(model),
            areas,
        )
    }

    /// The window TS3W tests at the spot, as [`window::tile_window`]
    /// decides: `Some` when it lets the line through.
    ///
    /// TS3W lists objects on the tiles of the lot they were added to.
    /// OpenHood takes the objects whose Location lot is the spot's lot.
    fn window_over(
        &self,
        reader: &Reader,
        spot: &WallSpot,
        catalog: &mut impl FnMut(Tgi) -> anyhow::Result<Option<u32>>,
    ) -> Result<Option<u64>, Unsupported> {
        let point = window::wall_point(spot.ends, [spot.hit[0], spot.hit[2]]);
        let tile = window::wall_tile(spot.ends);
        let mut objects = Vec::new();
        for &(guid, position, lot) in self.catalogued(reader) {
            let Some(position) = position else {
                objects.push((guid, window::Placement::Unplaced, window::Listing::Doubtful));
                continue;
            };
            if lot != Some(spot.lot) || self.known_no_window(reader, guid) {
                continue;
            }
            // Only an object the tile may list has its catalog read, and an
            // unreadable one refuses only then, in `tile_window`.
            let listing = self.listing(reader, spot, guid, position, tile);
            if listing == window::Listing::Absent
                || matches!(self.window_product(reader, guid, catalog), Ok(false))
            {
                continue;
            }
            let placement = self
                .window_box(reader, spot, guid, position)
                .map_or_else(window::Placement::Unbuildable, window::Placement::Box);
            objects.push((guid, placement, listing));
        }
        let is_window = |guid, placed| {
            if placed {
                return self.is_window(reader, guid, catalog);
            }
            // Only a readable window without a pose may stand here; an
            // unreadable product anywhere else must not refuse every wall.
            // Risk: if it is an unplaced window, the wall reads as closed.
            Ok(self
                .window_product(reader, guid, catalog)
                .unwrap_or_else(|error| {
                    self.trace_unreadable(guid, &error);
                    false
                }))
        };
        window::tile_window(point, spot.hit[1], objects, is_window).map_err(|refusal| match refusal
        {
            Some((reason, guid)) => self.refuse(reason, guid),
            None => Unsupported,
        })
    }

    pub(crate) fn first_hit(
        &self,
        reader: &Reader,
        start: Point,
        end: Point,
    ) -> Result<Option<(u64, Point)>, Unsupported> {
        Ok(self
            .cast(reader, start, end, None)?
            .map(|hit| (hit.guid, hit.point)))
    }

    /// The target's body centre and the display level its lot shows while
    /// the line looks for it; `None` when it has no body or Location.
    fn target(&self, reader: &Reader, target: u64) -> Result<Option<(Point, Lift)>, Unsupported> {
        let Some(location) = reader
            .world
            .handle_for_guid(target)
            .and_then(|h| reader.world.get(h))
            .and_then(|state| state.location)
        else {
            return Ok(None);
        };
        let Some(lot) = reader
            .ray_lot(target)
            .filter(|lot| *lot == reader.global_object_group || reader.lot_ids.contains(lot))
        else {
            return Ok(None);
        };
        let center = reader
            .route_body_center(target)
            .map_err(|_| self.refuse("target body", target))?;
        Ok(center.map(|center| (center, Some((lot, location.level)))))
    }

    pub(crate) fn to_object(
        &self,
        reader: &Reader,
        eye: Point,
        target: u64,
        ignored: &[u64],
    ) -> Result<(bool, u64), Unsupported> {
        let Some((center, raised)) = self.target(reader, target)? else {
            return Ok((false, 0));
        };
        to_object(
            |eye, end| self.cast(reader, eye, end, raised),
            eye,
            target,
            center,
            ignored,
        )
    }

    /// `World_CanSeeObjectImpl`: an empty ignore list, and windows let the
    /// line through when `pass_through` asks for it.
    pub(crate) fn sees(
        &self,
        reader: &Reader,
        eye: Point,
        target: u64,
        pass_through: bool,
    ) -> Result<bool, Unsupported> {
        let Some((center, raised)) = self.target(reader, target)? else {
            return Ok(false);
        };
        let mut world = SceneSight {
            scene: self,
            reader,
            raised,
            target,
            goal: center,
            catalog: catalog_categories,
        };
        los::can_see(&mut world, eye, target, center, &[], pass_through).map_err(|_| {
            if self.refusal.get().is_none() {
                self.refuse("pass limit", target);
            }
            Unsupported
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::saved_native_reader::{sight::bridge_tests, READERS};

    fn sample(owner: u64, level: i32, x: f32) -> Record {
        let item = body(
            BodySource::Model {
                bounds: [[-0.5; 3], [0.5; 3]],
                steering: false,
            },
            BodyState {
                position: [x, 2., 3.],
                rotation: [0., 0., 0., 1.],
                shown: true,
                visible_for_los: true,
            },
        )
        .unwrap();
        Record {
            place: (IndexNode(Vec::new()), Reverse(0)),
            owner,
            lot: 7,
            level,
            item,
        }
    }

    #[test]
    fn tree_collisions_use_each_instance_scale_and_offset() {
        let trees = Tree {
            key: Tgi {
                type_id: types::SPT2,
                group: 0,
                instance: 1,
            },
            instances: vec![([0.; 3], 1.), ([2., 1., -3.], 0.5)],
            footprint: None,
        };
        let pose = BodyState {
            position: [10., 2., 30.],
            rotation: [0., 0., 0., 1.],
            shown: true,
            visible_for_los: true,
        };
        let mut shape = speedtree::Collision {
            half_height: 4.,
            radius: 1.,
            kind: 3,
        };
        let boxes = trees.items(pose, shape);
        assert_eq!(boxes[0].center, [10., 6., 30.]);
        assert_eq!(boxes[1].center, [12., 5., 27.]);
        assert_eq!(
            boxes[1].shape,
            Shape::Box {
                half: [0.5, 2., 0.5]
            }
        );
        shape.kind = 1;
        let capsules = trees.items(pose, shape);
        assert_eq!(
            capsules[1].shape,
            Shape::Capsule {
                radius: 0.5,
                half_height: 2.
            }
        );
        assert_eq!(capsules[1].bound_squared, 6.25);
    }

    #[test]
    fn roof_overhangs_reach_farther_than_the_lot_structure() {
        let bounds = [-0.5, -0.5, 40.5, 40.5];
        let beside = [[20., 2., -1.2], [22., 2., -1.2]];
        assert_eq!(lot_reach(beside, bounds), Some(LotReach::Structure));
        let street = [[20., 2., -6.], [22., 2., -6.]];
        assert_eq!(lot_reach(street, bounds), Some(LotReach::Roofs));
        let far = [[20., 2., -12.], [22., 2., -12.]];
        assert_eq!(lot_reach(far, bounds), None);
    }

    #[test]
    fn buildings_survive_object_moves_but_not_a_new_package() {
        use crate::saved_native_reader::routes::direct_test::flat_ground;
        let first = Arc::new(flat_ground().0);
        let mut buildings = Buildings::default();
        buildings.keep_for(&first, Some(1.));
        buildings.lots.insert(7, None);
        buildings.keep_for(&first, Some(1.));
        assert!(buildings.lots.contains_key(&7));
        buildings.keep_for(&first, Some(2.));
        assert!(buildings.lots.is_empty());
        buildings.lots.insert(7, None);
        buildings.keep_for(&Arc::new(flat_ground().0), Some(2.));
        assert!(buildings.lots.is_empty());
    }

    #[test]
    fn every_wall_the_search_may_find_must_give_the_same_answer() {
        let scene = RouteScene::default();
        let spot = |x| WallSpot {
            index: 0,
            lot: 9,
            level: 0,
            ends: [[x, 0.], [x, 1.]],
            hit: [0.; 3],
        };
        let spots = [spot(1.), spot(2.)];
        assert_eq!(scene.agreed(&spots, vec![None::<Point>, None]), Ok(None));
        assert_eq!(scene.refusal(), None);
        let past = Some([1., 2., 3.]);
        assert_eq!(scene.agreed(&spots, vec![past, past]), Ok(past));
        assert!(scene.agreed(&spots, vec![past, None]).is_err());
        assert_eq!(scene.refusal(), Some(("wall search", 9)));
    }

    /// Objects carry catalog keys by instance: 1 a window, 2 a chair, 3 a
    /// product whose catalog read fails.
    fn catalogued(guid: u64, position: Option<Point>, instance: u64) -> NativeObjectState {
        let mut object = bridge_tests::object(guid, position.unwrap_or_default(), false);
        if position.is_none() {
            object.transform = None;
        }
        object.catalog = Some(Tgi {
            type_id: types::OBJD,
            group: 0,
            instance,
        });
        object
    }

    fn categories(key: Tgi) -> anyhow::Result<Option<u32>> {
        match key.instance {
            1 => Ok(Some(WINDOW_CATEGORY)),
            2 => Ok(Some(0x800)),
            _ => Err(anyhow::anyhow!("unreadable product")),
        }
    }

    /// Asks the sight world whether a wall hit at `point`, or a hit on the
    /// body `owner`, lets the line through; returns whether the passage was
    /// refused and the recorded refusal.
    fn passage(
        objects: Vec<NativeObjectState>,
        hits: &[(Point, Option<u64>)],
    ) -> Vec<(bool, Option<Refusal>, bool)> {
        bridge_tests::mounted(objects, &[], |_| {
            let readers = READERS.lock().unwrap();
            let reader = readers.active.as_ref().unwrap();
            let scene = reader.scene_for(SIGHT);
            let mut world = SceneSight {
                scene: &scene,
                reader,
                raised: None,
                target: 0,
                goal: [0.; 3],
                catalog: categories,
            };
            hits.iter()
                .map(|&(point, owner)| {
                    scene.refusal.set(None);
                    let hit = SightHit {
                        guid: owner.unwrap_or(0),
                        point,
                        flags: if owner.is_some() { 0x8_0010 } else { 0x4 },
                        floor_shape: false,
                    };
                    let passed = match owner {
                        Some(_) => world.through_window(&hit, [0.; 3]),
                        None => world.through_wall(&hit, [0.; 3]),
                    };
                    let unreadable = Tgi {
                        type_id: types::OBJD,
                        group: 0,
                        instance: 3,
                    };
                    let cached = scene.buildings.borrow().windows.contains_key(&unreadable);
                    (passed.is_err(), scene.refusal(), cached)
                })
                .collect()
        })
    }

    #[test]
    fn an_unknown_body_refuses_and_traces_once() {
        bridge_tests::mounted(Vec::new(), &[], |_| {
            let readers = READERS.lock().unwrap();
            let reader = readers.active.as_ref().unwrap();
            let mut scene = reader.scene_for(SIGHT);
            scene.trace = true;
            scene
                .unknown
                .push((77, 0, i32::MAX, [f32::NAN, 2., 30.], sight::UNSHAPED_REACH));
            for _ in 0..2 {
                scene.begin_query();
                assert!(scene
                    .cast(reader, [30., 2., 30.], [40., 2., 30.], None)
                    .is_err());
                assert_eq!(scene.refusal(), Some(("unknown body", 77)));
            }
            assert!(scene.buildings.borrow().unshaped.contains(&77));
        });
    }

    #[test]
    fn a_body_the_index_cannot_hold_stops_no_ray_and_no_placement() {
        // A model without geometry has an empty box, from the largest float
        // down to its negative, so its body reaches infinitely far. The
        // second model stands below the index. The index takes neither, and
        // rays only walk the index.
        let proxy = |instance| Tgi {
            type_id: types::VPXY,
            group: 1,
            instance,
        };
        let empty = proxy(0x39_0001);
        sight::bridge::remember_bounds(empty, [[f32::MAX; 3], [-f32::MAX; 3]]);
        let mut jig = bridge_tests::object(77, [35., 2., 30.], false);
        jig.visual = Some(empty);
        let mut buried = bridge_tests::object(78, [36., -20., 30.], false);
        buried.visual = Some(proxy(0));
        let mut chair = bridge_tests::object(79, [38., 2., 30.], false);
        chair.visual = Some(proxy(0));
        bridge_tests::mounted(vec![jig, buried, chair], &[], |_| {
            let readers = READERS.lock().unwrap();
            let reader = readers.active.as_ref().unwrap();
            let reach = reader.shape_for_ray(77).unwrap().unwrap().bound_squared;
            assert_eq!(reach, f32::INFINITY);
            let mut scene = reader.scene_for(SIGHT);
            let held: Vec<u64> = scene.records.iter().map(|record| record.owner).collect();
            assert_eq!(held, [79]);
            assert!(scene.unknown.is_empty());
            // The box query of a wide placement walks the same index.
            let cube = [[-1.; 3], [1.; 3]];
            let upright = [0., 0., 0., 1.];
            let boxes = placement::PlacementBodies::new(reader, 0, &[]);
            assert_eq!(boxes.occupied([35., 2., 30.], cube, upright), Ok(false));
            assert_eq!(boxes.occupied([38., 2., 30.], cube, upright), Ok(true));
            scene.begin_query();
            let hit = scene
                .cast(reader, [30., 2.5, 30.], [40., 2.5, 30.], None)
                .unwrap();
            assert_eq!(hit.map(|hit| hit.guid), Some(79));
            assert_eq!(scene.refusal(), None);
        });
    }

    #[test]
    fn off_every_lot_walls_and_window_bodies_end_the_line_unread() {
        // TS3W looks for the lot under the hit before anything else.
        let objects = vec![
            catalogued(30, Some([35., 2., 30.]), 1),
            catalogued(33, Some([20., 2., 30.]), 3),
            catalogued(34, None, 1),
        ];
        let hits = [
            ([35.5, 2., 30.], None),
            ([35., 2., 30.], Some(30)),
            ([20., 2., 30.], Some(33)),
        ];
        assert_eq!(passage(objects, &hits), [(false, None, false); 3]);
    }

    #[test]
    fn a_window_hit_without_a_catalog_window_ends_the_line() {
        // A chair (kind 0x10) is hit; the window test finds no window.
        struct Chair;
        impl SightWorld for Chair {
            fn cast(&mut self, _: Point, _: Point) -> Result<Option<SightHit>, los::Unsupported> {
                Ok(Some(SightHit {
                    guid: 3,
                    point: [1., 2., 3.],
                    flags: ENABLED | 0x8_0010,
                    floor_shape: false,
                }))
            }
            fn through_wall(
                &mut self,
                _: &SightHit,
                _: Point,
            ) -> Result<Option<Point>, los::Unsupported> {
                Ok(None)
            }
            fn through_window(
                &mut self,
                _: &SightHit,
                _: Point,
            ) -> Result<Option<Point>, los::Unsupported> {
                Ok(None)
            }
            fn open_floor(&mut self, _: Point) -> Result<bool, los::Unsupported> {
                Ok(false)
            }
        }
        let seen = los::cast_to_object(&mut Chair, [0., 2., 3.], 9, [5., 2., 3.], &[], true);
        assert_eq!(seen, Ok((false, 3)));
    }

    #[test]
    fn a_target_may_raise_its_lot_but_not_the_neighbours() {
        assert_eq!(shown_level(7, 0, Some((7, 2))), 2);
        assert_eq!(shown_level(8, 0, Some((7, 2))), 0);
        assert_eq!(shown_level(7, 3, Some((7, 2))), 3);
        assert_eq!(shown_level(7, -1, Some((7, i32::MAX))), 0);
        assert_eq!(shown_level(7, -1, None), -1);
    }

    #[test]
    fn first_hit_honours_visibility_height_and_segment_length() {
        let mut hidden = sample(10, 0, 1.);
        hidden.item.flags &= !ENABLED;
        let records = [sample(2, 0, 4.), sample(1, 1, 2.), hidden];
        let eye = [0., 2., 3.];
        let end = [7., 2., 3.];
        let hit = first_object(&records, eye, end, SIGHT, |_| Ok(0))
            .unwrap()
            .unwrap();
        assert_eq!((hit.guid, hit.point), (2, [3.5, 2., 3.]));
        let hit = first_object(&records, eye, end, SIGHT, |_| Ok(1))
            .unwrap()
            .unwrap();
        assert_eq!((hit.guid, hit.point), (1, [1.5, 2., 3.]));
        assert_eq!(
            first_object(&records, eye, [1.5, 2., 3.], SIGHT, |_| Ok(1)).unwrap(),
            None
        );
    }

    #[test]
    fn a_point_ray_accepts_shown_models_without_los_but_skips_sim_bodies() {
        let mut model = sample(1, 0, 4.);
        model.item.flags = ENABLED | 0x10;
        let mut sim = sample(2, 0, 2.);
        sim.item.flags = ENABLED | 0x8_0040;
        let records = [model, sim];
        let first = |mask| {
            first_object(&records, [0., 2., 3.], [5., 2., 3.], mask, |_| Ok(0))
                .unwrap()
                .unwrap()
                .guid
        };
        assert_eq!(first(visibility::POINT), 1);
        assert_eq!(first(SIGHT), 2);
    }

    #[test]
    fn a_segment_may_hit_the_same_lot_twice_after_skipping_an_object() {
        let records = [sample(20, 1, 2.), sample(5, 0, 6.)];
        let mut trace = |eye, end| first_object(&records, eye, end, SIGHT, |_| Ok(1));
        assert_eq!(
            to_object(&mut trace, [0., 2., 3.], 5, [6., 2., 3.], &[]),
            Ok((false, 20))
        );
        assert_eq!(
            to_object(&mut trace, [0., 2., 3.], 5, [6., 2., 3.], &[20]),
            Ok((true, 0))
        );
    }
}
