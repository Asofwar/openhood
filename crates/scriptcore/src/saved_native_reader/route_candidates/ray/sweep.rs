//! Sight lines past every opening of the mounted save, and past the windows
//! and doors of the catalog put into its walls, for tests on the installed
//! game.

use std::cell::OnceCell;
use std::collections::{BTreeMap, BTreeSet};

use super::{
    catalog_product, catalogued_entry, distance2, los, object_bounds, Building, Catalogued, Lift,
    Product, Reader, Record, RouteScene, SceneSight, SightHit, SightWorld, SIGHT,
};

use crate::object_factory::catalog_parts;
use crate::route_search::world_candidate::wall_pivot;
use crate::saved_native_reader::{
    keeps_angle, publish_object, set_object_rotation, stage_catalog_object, y_rotation,
    CatalogAnimation, SavedPlacedLocation, DETACHED_POSITION, READERS,
};
use crate::scene_ray::FloorLot;
use oh_dbpf::Tgi;
use oh_formats::{objd, types};

type Point = [f32; 3];
type Flat = [f32; 2];
/// Whether a line gets to its goal, or the refusal and what it is about.
type Answer = Result<bool, (&'static str, u64)>;

/// How the lines past a set of openings ended.
#[derive(Default, Debug)]
pub(crate) struct Tally {
    /// Openings by the kind of their wall.
    pub(crate) openings: BTreeMap<&'static str, usize>,
    /// Windows with a free line straight through their middle and windows
    /// without one, by the kind of their wall.
    pub(crate) windows: BTreeMap<&'static str, [usize; 2]>,
    /// Openings without a readable model box or pose.
    pub(crate) unboxed: BTreeSet<u64>,
    /// Lines that reached their goal.
    pub(crate) seen: usize,
    /// Lines that something ended.
    pub(crate) closed: usize,
    /// The refusals: how many lines, by which openings, and the first ones.
    pub(crate) refused: BTreeMap<&'static str, (usize, BTreeSet<u64>, String)>,
}

/// Lines past an opening with this model box, in its own frame: through the
/// middle, the frame and the wall beside it, from both sides, straight,
/// slanted and almost along the wall, level and falling; and along the wall
/// in its plane, on its faces and beside it.
fn lines([low, high]: [Point; 2], every: bool) -> Vec<[Point; 2]> {
    let plane = (low[2] + high[2]) / 2.;
    let across = |axis: usize, part: f32| low[axis] + (high[axis] - low[axis]) * part;
    let mut xs = vec![low[0] + 0.02, across(0, 0.5), high[0] + 0.02];
    let mut ys = vec![low[1] + 0.02, across(1, 0.5)];
    let mut slants = vec![0f32, 45., -82.];
    let mut faces = vec![0., 0.075, -0.1];
    if every {
        xs.extend([low[0] - 0.3, low[0] - 0.02, across(0, 0.25)]);
        xs.extend([across(0, 0.75), high[0] - 0.02, high[0] + 0.3]);
        ys.extend([low[1] - 0.2, high[1] - 0.02, high[1] + 0.2]);
        slants.extend([-45., 82.]);
        faces.extend([0.05, 0.1, -0.05, -0.075]);
    }
    let mut lines = Vec::new();
    for x in xs {
        for &y in &ys {
            for side in [1f32, -1.] {
                for slant in &slants {
                    for fall in [0f32, 0.35] {
                        let (sin, cos) = slant.to_radians().sin_cos();
                        let way = [sin * 1.6, -fall * 1.6, cos * side * 1.6];
                        let at = [x, y, plane];
                        lines.push([
                            std::array::from_fn(|i| at[i] - way[i]),
                            std::array::from_fn(|i| at[i] + way[i]),
                        ]);
                    }
                }
            }
            for face in &faces {
                for way in [1.6f32, -1.6] {
                    let z = plane + face;
                    lines.push([[x - way, y, z], [x + way, y, z]]);
                }
            }
        }
    }
    lines
}

/// Lines from eyes in and beside every wall of the save: at its ends and in
/// between, in the middle of its thickness, on its faces and just outside
/// them, and at the height of its foot and top, a hair under and over them.
/// Returns how many there are and the refusals with their first case.
pub(crate) fn wall_eyes() -> (usize, BTreeMap<String, (usize, String)>) {
    const HAIR: [f32; 5] = [-6e-4, -1e-5, 0., 1e-5, 6e-4];
    const GOALS: [Point; 5] = [
        [1.3, -0.9, 0.7],
        [-0.8, 0.4, 1.6],
        [0., -1.2, 0.],
        [1.5, 0., -0.2],
        [-1.1, -0.3, -1.4],
    ];
    let readers = READERS.lock().unwrap();
    let reader = readers.active.as_ref().unwrap();
    let mut scene = reader.scene_for(SIGHT);
    scene.records.clear();
    scene.unknown.clear();
    let (mut lines, mut refused) = (0, BTreeMap::new());
    for lot in &reader.routing.as_ref().unwrap().lots {
        // A line anywhere above the lot opens its building.
        let [start, end] = [[1.5, 0., 1.5], [2.5, 1., 2.5]].map(|at| lot.local_to_world(at));
        let _ = scene.cast(reader, start, end, None);
        let walls = match scene.buildings.borrow().lots.get(&lot.id()) {
            Some(Some(building)) => building.walls.clone(),
            _ => continue,
        };
        for (index, wall) in walls.iter().enumerate() {
            let run = [wall.b[0] - wall.a[0], wall.b[1] - wall.a[1]];
            let length = run[0].hypot(run[1]);
            let heights = HAIR
                .iter()
                .flat_map(|hair| [wall.bottom + hair, wall.top + hair]);
            for (n, height) in heights.enumerate() {
                let along = [0., 0.001, 0.5, 0.999, 1.][(n + index) % 5];
                let across = [0., 0.0749, 0.075, 0.0751, -0.04][(n * 2 + index) % 5];
                let eye = lot.local_to_world([
                    wall.a[0] + run[0] * along - run[1] / length * across,
                    height,
                    wall.a[1] + run[1] * along + run[0] / length * across,
                ]);
                for way in GOALS {
                    let goal = std::array::from_fn(|i| eye[i] + way[i]);
                    let raised = Some((lot.id(), wall.level));
                    lines += 1;
                    scene.begin_query();
                    if scene.cast(reader, eye, goal, raised).is_err() {
                        let (rule, about) = scene.refusal().unwrap_or(("none", 0));
                        let entry = refused.entry(rule.to_owned()).or_insert_with(|| {
                            (
                                0,
                                format!("{about:016X} eye={eye:?} goal={goal:?} {wall:?}"),
                            )
                        });
                        entry.0 += 1;
                    }
                }
            }
        }
    }
    (lines, refused)
}

/// The part of `records` that comes within `reach` of `center` in the plane.
fn records_near(records: &[Record], center: Point, reach: f32) -> Vec<Record> {
    let flat = |[x, _, z]: Point| [x, 0., z];
    records
        .iter()
        .filter(|r| {
            let apart = distance2(flat(center), flat(r.item.center)).sqrt();
            apart <= r.item.bound_squared.sqrt() + reach
        })
        .map(|r| Record {
            place: r.place.clone(),
            item: r.item.clone(),
            ..*r
        })
        .collect()
}

/// The catalogued objects a wall of `lot` may list.
fn catalogued_on(reader: &Reader, lot: u64) -> Vec<Catalogued> {
    reader
        .world
        .iter()
        .filter_map(|object| catalogued_entry(reader, object))
        .filter(|entry| entry.1.is_none() || entry.2 == Some(lot))
        .collect()
}

/// A sight world that remembers whether its last cast met nothing.
struct Watched<W> {
    world: W,
    free: bool,
}

impl<W: SightWorld> SightWorld for Watched<W> {
    fn cast(&mut self, start: Point, end: Point) -> Result<Option<SightHit>, los::Unsupported> {
        let hit = self.world.cast(start, end)?;
        self.free = hit.is_none() && start.iter().all(|v| v.is_finite());
        Ok(hit)
    }
    fn through_wall(
        &mut self,
        hit: &SightHit,
        eye: Point,
    ) -> Result<Option<Point>, los::Unsupported> {
        self.world.through_wall(hit, eye)
    }
    fn through_window(
        &mut self,
        hit: &SightHit,
        eye: Point,
    ) -> Result<Option<Point>, los::Unsupported> {
        self.world.through_window(hit, eye)
    }
    fn open_floor(&mut self, point: Point) -> Result<bool, los::Unsupported> {
        self.world.open_floor(point)
    }
}

/// Casts one line of `World_CanSeeObjectImpl` through windows. Nothing
/// carries the target's GUID, so the line goes on up to its goal; `true`
/// when it gets there.
fn cast(scene: &mut RouteScene, reader: &Reader, raised: Lift, [eye, goal]: [Point; 2]) -> Answer {
    scene.begin_query();
    let target = u64::MAX;
    let mut world = Watched {
        world: SceneSight {
            scene,
            reader,
            raised,
            target,
            goal,
            catalog: catalog_product,
        },
        free: false,
    };
    let answer = los::cast_to_object(&mut world, eye, target, goal, &[], true);
    match answer {
        Ok(_) => Ok(world.free),
        Err(_) => Err(scene.refusal().unwrap_or(("pass limit", 0))),
    }
}

/// Casts the lines past one opening, as for a target on its level.
fn pass(
    scene: &mut RouteScene,
    reader: &Reader,
    guid: u64,
    (kind, raised): (&'static str, Lift),
    every: bool,
    to: &mut Tally,
) {
    let object = reader
        .world
        .handle_for_guid(guid)
        .and_then(|handle| reader.world.get(handle))
        .expect("an opening of the reader");
    let bounds = object_bounds(reader, object).ok().flatten();
    let (Some(bounds), Some(pose)) = (bounds, reader.world.transform_pose(guid)) else {
        to.unboxed.insert(guid);
        return;
    };
    let placed = |line: [Point; 2]| line.map(|point| pose.transform_point(point));
    *to.openings.entry(kind).or_default() += 1;
    let middle: Point = std::array::from_fn(|i| (bounds[0][i] + bounds[1][i]) / 2.);
    let through = [-0.5, 0.5].map(|z| [middle[0], middle[1], middle[2] + z]);
    let open = matches!(cast(scene, reader, raised, placed(through)), Ok(true));
    let window = object
        .catalog
        .and_then(crate::catalog_products::object_entry)
        .is_some_and(|product| product.is_window());
    if window {
        to.windows.entry(kind).or_default()[usize::from(!open)] += 1;
    }
    for line in lines(bounds, every).into_iter().map(placed) {
        match cast(scene, reader, raised, line) {
            Ok(true) => to.seen += 1,
            Ok(false) => to.closed += 1,
            Err((reason, about)) => {
                let (count, openings, first) = to.refused.entry(reason).or_default();
                *count += 1;
                openings.insert(guid);
                if *count <= 3 {
                    *first += &format!("\n    {guid:016X} about {about:016X} line={line:?}");
                }
            }
        }
    }
}

/// Lines past every window, door and arch of the save.
pub(crate) fn saved_openings() -> Tally {
    let readers = READERS.lock().unwrap();
    let reader = readers.active.as_ref().unwrap();
    let mut scene = reader.scene_for(SIGHT);
    let records = std::mem::take(&mut scene.records);
    let mut lots: BTreeMap<u64, Vec<(u64, i32)>> = BTreeMap::new();
    for object in reader.world.iter() {
        let product = object
            .catalog
            .and_then(crate::catalog_products::object_entry);
        if product.is_some_and(|product| product.fills_opening()) {
            let level = object.location.map_or(0, |at| at.level);
            let lot = reader.ray_lot(object.guid).unwrap_or(0);
            lots.entry(lot).or_default().push((object.guid, level));
        }
    }
    let mut tally = Tally::default();
    for (lot, openings) in lots {
        scene.catalogued = OnceCell::from(catalogued_on(reader, lot));
        for (guid, level) in openings {
            if let Some(pose) = reader.world.transform_pose(guid) {
                scene.records = records_near(&records, pose.position, 4.);
            }
            let place = ("saved", Some((lot, level)));
            pass(&mut scene, reader, guid, place, true, &mut tally);
        }
    }
    tally
}

/// Turns saved windows whose component keeps their angle a quarter in place,
/// at most `most` of them, each with a free line straight through its middle.
/// Returns for each one whether that line is still free.
pub(crate) fn turned_windows(most: usize) -> Vec<(u64, Answer)> {
    let lines = {
        let readers = READERS.lock().unwrap();
        let reader = readers.active.as_ref().unwrap();
        let mut scene = reader.scene_for(SIGHT);
        let mut lines = Vec::new();
        for object in reader.world.iter() {
            let Some(at) = object.location.filter(|&at| keeps_angle(at)) else {
                continue;
            };
            let product = object
                .catalog
                .and_then(crate::catalog_products::object_entry);
            if !product.is_some_and(|product| product.is_window()) {
                continue;
            }
            let bounds = object_bounds(reader, object).ok().flatten();
            let pose = reader.world.transform_pose(object.guid);
            let (Some([low, high]), Some(pose)) = (bounds, pose) else {
                continue;
            };
            let [x, y, z] = std::array::from_fn(|i| (low[i] + high[i]) / 2.);
            // The turned body must stand clear of the line.
            if (x.abs() - z.abs()).abs() < (high[2] - low[2]) / 2. + 0.1 {
                continue;
            }
            let line = [-0.5, 0.5].map(|side| pose.transform_point([x, y, z + side]));
            let raised = reader.ray_lot(object.guid).map(|lot| (lot, at.level));
            if cast(&mut scene, reader, raised, line) == Ok(true) {
                let [from, to] = [[0.; 3], [1., 0., 0.]].map(|at| pose.transform_point(at));
                let angle = (from[2] - to[2]).atan2(to[0] - from[0]);
                lines.push((object.guid, angle, raised, line));
                if lines.len() == most {
                    break;
                }
            }
        }
        lines
    };
    for &(guid, angle, ..) in &lines {
        set_object_rotation(guid, angle + std::f32::consts::FRAC_PI_2);
    }
    let readers = READERS.lock().unwrap();
    let reader = readers.active.as_ref().unwrap();
    let mut scene = reader.scene_for(SIGHT);
    lines
        .into_iter()
        .map(|(guid, _, raised, line)| (guid, cast(&mut scene, reader, raised, line)))
        .collect()
}

/// A free run of wall for an opening.
struct Host {
    /// Index of the lot in the routing lots.
    index: usize,
    level: i32,
    /// The run from the opening's left end, one point per edge end.
    ends: Vec<Flat>,
}

/// Runs of `width` wall edges by the kind of the wall, one per kind: the
/// first of each that no opening stands near.
fn hosts(
    building: &Building,
    index: usize,
    width: usize,
    taken: &[(i32, Flat)],
    found: &mut BTreeMap<&'static str, Host>,
) {
    for (map, edges) in building.graph.iter().enumerate() {
        for &[(a, level), (b, end_level)] in edges {
            let step = [b[0] - a[0], b[1] - a[1]];
            let diagonal = step[0] != 0. && step[1] != 0.;
            let ends: Vec<Flat> = (0..=width)
                .map(|i| [a[0] + step[0] * i as f32, a[1] + step[1] * i as f32])
                .collect();
            let joined = |a: Flat, b: Flat| {
                let (a, b) = ((a, level), (b, level));
                edges.iter().any(|&edge| edge == [a, b] || edge == [b, a])
            };
            let near = |&(at, [x, z]): &(i32, Flat)| {
                at == level
                    && ends
                        .iter()
                        .any(|end| (end[0] - x).abs() < 1.6 && (end[1] - z).abs() < 1.6)
            };
            if level != end_level
                || !ends.windows(2).all(|w| joined(w[0], w[1]))
                || taken.iter().any(near)
            {
                continue;
            }
            let wall = building.walls.iter().find(|wall| {
                wall.level == level && ([wall.a, wall.b] == [a, b] || [wall.a, wall.b] == [b, a])
            });
            // An edge without a wall body stops no line.
            if map == 0 && wall.is_none() {
                continue;
            }
            let low = wall.is_some_and(|wall| wall.top - wall.bottom < 2.);
            let kind = match (map, low, level, diagonal) {
                (1, _, _, false) => "foundation",
                (1, _, _, true) => "diagonal foundation",
                (_, true, _, false) => "half wall",
                (_, true, _, true) => "diagonal half wall",
                (_, _, 0, false) => "ground",
                (_, _, 0, true) => "diagonal ground",
                (_, _, 1.., false) => "upper",
                (_, _, 1.., true) => "diagonal upper",
                (.., false) => "basement",
                (.., true) => "diagonal basement",
            };
            found.entry(kind).or_insert(Host { index, level, ends });
        }
    }
}

/// Where the opening stands in its host: its Location, its angle on the lot
/// and the offset of its pose from the Location, in its own frame.
fn stand(host: &Host, product: Product, bounds: [Point; 2], back: bool) -> (Flat, f32, Flat) {
    let mut ends = host.ends.clone();
    if back {
        ends.reverse();
    }
    let [a, b] = [ends[0], ends[1]];
    let step = [b[0] - a[0], b[1] - a[1]];
    let angle = (-step[1]).atan2(step[0]);
    if step[0] != 0. && step[1] != 0. {
        let at = [(a[0] + b[0]) / 2., (a[1] + b[1]) / 2.];
        let width = bounds[1][0] - bounds[0][0];
        let pivot = wall_pivot(product.routing, 0, product.cutouts, width, angle);
        return (at, angle, pivot);
    }
    // The left end of the opening is half a tile left of the Location and
    // half a tile behind it.
    let [x, z] = step;
    let at = [a[0] + (x - z) / 2., a[1] + (z + x) / 2.];
    (at, angle, [0.; 2])
}

/// The openings a player can buy, staged outside every lot: each with its
/// GUID, its product and its width in tiles.
fn staged_products() -> Vec<(u64, Tgi, usize)> {
    let vfs = crate::resources::player_vfs().unwrap();
    let mut keys: Vec<Tgi> = vfs.iter_type(types::OBJD).map(|row| row.tgi()).collect();
    keys.sort_unstable();
    keys.dedup();
    let mut staged = Vec::new();
    for key in keys {
        let Some(product) = crate::catalog_products::object_entry(key) else {
            continue;
        };
        if !product.fills_opening() || !product.show_in_catalog {
            continue;
        }
        let model = product.model_link.and_then(|link| {
            let objk = vfs.read(&vfs.get(&link)?).ok()?;
            objd::parse_objk(&objk).ok()?;
            Some(catalog_parts(&objk, false, false, None).ok()?.0)
        });
        let Some(model) = model else {
            eprintln!("no model for {key} {}", product.internal_name);
            continue;
        };
        let object = stage_catalog_object(key, model, CatalogAnimation::default()).unwrap();
        let guid = object.guid;
        assert!(publish_object(object));
        let cuts = &product.wall_cutouts;
        let left = cuts.iter().map(|cut| cut.start[0].min(cut.end[0]));
        let right = cuts.iter().map(|cut| cut.start[0].max(cut.end[0]));
        let width = right.fold(0f32, f32::max) - left.fold(0f32, f32::min);
        staged.push((guid, key, (width.round() as usize).max(1)));
    }
    staged
}

/// Lines past every window, door and arch of the catalog, facing both ways
/// in one free wall of each kind the save has.
pub(crate) fn catalog_openings() -> Tally {
    let staged = staged_products();
    let mut readers = READERS.lock().unwrap();
    let reader = readers.active.as_mut().unwrap();
    let mut scene = reader.scene_for(SIGHT);
    let records = std::mem::take(&mut scene.records);
    let lots = &reader.routing.as_ref().unwrap().lots;
    let mut widths: BTreeMap<usize, BTreeMap<&'static str, Host>> = staged
        .iter()
        .map(|&(.., width)| (width, BTreeMap::new()))
        .collect();
    for (index, lot) in lots.iter().enumerate() {
        // A line anywhere above the lot opens its building.
        let start = lot.local_to_world([1.5, 0., 1.5]);
        let end = lot.local_to_world([2.5, 1., 2.5]);
        let _ = scene.cast(reader, start, end, None);
        let buildings = scene.buildings.borrow();
        let Some(Some(building)) = buildings.lots.get(&lot.id()) else {
            continue;
        };
        let taken: Vec<(i32, Flat)> = reader
            .world
            .iter()
            .filter(|object| reader.ray_lot(object.guid) == Some(lot.id()))
            .filter(|object| {
                let product = object
                    .catalog
                    .and_then(crate::catalog_products::object_entry);
                product.is_some_and(|product| product.fills_opening())
            })
            .filter_map(|object| object.location.map(|at| (at.level, [at.x, at.z])))
            .collect();
        for (&width, found) in &mut widths {
            hosts(building, index, width, &taken, found);
        }
    }
    let mut tally = Tally::default();
    for (width, hosts) in &widths {
        for (kind, host) in hosts {
            let lot = &reader.routing.as_ref().unwrap().lots[host.index];
            let id = lot.id();
            let middle = lot.local_to_world([host.ends[0][0], 0., host.ends[0][1]]);
            let [from, to] = [[0.; 3], [1., 0., 0.]].map(|at| lot.local_to_world(at));
            let heading = (from[2] - to[2]).atan2(to[0] - from[0]);
            let floor = |[x, z]: Flat| {
                let buildings = scene.buildings.borrow();
                let building = buildings.lots[&id].as_ref()?;
                Some(building.floors.floor(host.level, [x, z])? as f32)
            };
            let floor = floor([host.ends[0][0].floor() + 0.5, host.ends[0][1].floor() + 0.5])
                .or_else(|| floor(host.ends[0]));
            let Some(floor) = floor else {
                eprintln!("no floor by a {kind} wall of {id:016X}");
                continue;
            };
            let nearby = records_near(&records, middle, 16.);
            let listed: Vec<Catalogued> = catalogued_on(reader, id);
            let mut places = Vec::new();
            for &(guid, key, _) in staged.iter().filter(|product| product.2 == *width) {
                let handle = reader.world.handle_for_guid(guid).unwrap();
                let object = reader.world.get(handle).unwrap();
                let bounds = object_bounds(reader, object).ok().flatten();
                let (Some(bounds), Ok(Some(product))) = (bounds, catalog_product(key)) else {
                    tally.unboxed.insert(guid);
                    continue;
                };
                for back in [false, true] {
                    let (at, angle, pivot) = stand(host, product, bounds, back);
                    let axes = super::turned_axes(angle);
                    let local = [
                        at[0] + axes[0][0] * pivot[0] + axes[2][0] * pivot[1],
                        floor,
                        at[1] + axes[0][2] * pivot[0] + axes[2][2] * pivot[1],
                    ];
                    let position = lot.local_to_world(local);
                    places.push((guid, handle, at, position, y_rotation(heading + angle)));
                }
            }
            for (guid, handle, at, position, rotation) in places {
                let world = &mut reader.world;
                assert!(world.set_dynamic_position(handle, position));
                assert!(world.set_dynamic_rotation(handle, rotation).is_some());
                assert!(world.set_dynamic_location(handle, at, host.level));
                let placed = SavedPlacedLocation {
                    lot: id,
                    level: host.level,
                    room: None,
                };
                reader.locations.insert(guid, placed);
                reader.list_again(guid);
                scene.records = records_near(&nearby, position, 4.);
                let object = reader.world.get(handle).unwrap();
                scene.add_body(reader, object);
                scene.records.sort_by(|a, b| a.place.cmp(&b.place));
                let mut listed = listed.clone();
                listed.retain(|entry| entry.0 != guid);
                listed.extend(catalogued_entry(reader, object));
                scene.catalogued = OnceCell::from(listed);
                let place = (*kind, Some((id, host.level)));
                pass(&mut scene, reader, guid, place, false, &mut tally);
                reader.locations.remove(&guid);
                assert!(reader.world.set_dynamic_position(handle, DETACHED_POSITION));
            }
        }
    }
    tally
}
