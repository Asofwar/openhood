//! Physical records queried by route goals while the reader is already borrowed.

pub(super) mod placement;
pub(super) mod visibility;

use std::{cell::RefCell, cmp::Reverse, collections::HashMap};

use oh_dbpf::Tgi;
use oh_formats::{lot::PlantGroup, speedtree, types};
use oh_world::native_objects::rotate_vector;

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
        bridge::{model_bounds, ray_state},
    },
    sim_shape, Reader,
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

struct Record {
    owner: u64,
    lot: u64,
    level: i32,
    item: IndexItem,
}

struct Building {
    floors: PuddleLot,
    walls: Vec<WallBox>,
    roofs: Vec<scene_ray::roofs::Roof>,
}

/// A search borrows an immutable reader for its whole lifetime. Cache the
/// object volumes once, and open a building only when a ray can reach it.
#[derive(Default)]
pub(crate) struct RouteScene {
    mask: u32,
    records: Vec<Record>,
    unknown: Vec<(u64, u64, i32, Point, f32)>,
    lots: RefCell<HashMap<u64, Option<Building>>>,
    modes: RefCell<HashMap<Tgi, Option<u32>>>,
    levels: RefCell<HashMap<u64, i32>>,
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
    fn through_door(&mut self, _: &SightHit, _: Point) -> Result<Option<Point>, los::Unsupported> {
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
            self.world
                .model_bounds_source(guid)
                .or(object.visual)
                .and_then(model_bounds)
                .ok_or(Unsupported)?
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
            ..RouteScene::default()
        };
        let mut indexed = Vec::new();
        let mut plants = HashMap::new();
        for (order, object) in self.world.iter().enumerate() {
            let owner = object.guid;
            if !object.spatial.query_visible
                || object.spatial.physics_visible_for_los.is_none()
                || (mask == SIGHT && !self.world.visible_for_los(owner))
                || (mask & 0x40 == 0
                    && (object.spatial.sim || self.spatial_shapes.contains_key(&owner)))
            {
                continue;
            }
            let Some(lot) = self.ray_lot(owner) else {
                continue;
            };
            let level = object.location.map_or(i32::MAX, |loc| loc.level);
            let mut add = |item: IndexItem| {
                let Some(node) = index_node(item.center, item.bound_squared.sqrt()) else {
                    return;
                };
                indexed.push((
                    node,
                    Reverse(order),
                    Record {
                        owner,
                        lot,
                        level,
                        item,
                    },
                ));
            };
            match self.shape_for_ray(owner) {
                Ok(Some(item)) => {
                    add(item);
                    continue;
                }
                Ok(None) if object.spatial.tree => {
                    if let (Some(tree), Some(state)) = (
                        self.components.get(&owner).and_then(|c| c.tree.as_deref()),
                        ray_state(self, owner),
                    ) {
                        let collision = plants.entry(tree.key).or_insert_with(|| {
                            let vfs = crate::resources::player_vfs().ok()?;
                            let bytes = vfs.read(&vfs.get(&tree.key)?).ok()?;
                            speedtree::collision(&bytes, tree.key).ok()
                        });
                        if let Some(shape) = *collision {
                            for item in tree.items(state, shape) {
                                add(item)
                            }
                            continue;
                        }
                    }
                }
                Ok(None) => continue,
                Err(_) => {}
            }
            if let Some(pose) = self.world.world_pose(owner) {
                let reach = self
                    .tree_bounds
                    .get(&owner)
                    .and_then(|group| group.reach)
                    .unwrap_or(sight::UNSHAPED_REACH);
                scene
                    .unknown
                    .push((owner, lot, level, pose.position, reach));
            } else if let Some(transform) = object.transform {
                scene
                    .unknown
                    .push((owner, lot, level, transform.position, sight::UNSHAPED_REACH));
            }
        }
        indexed.sort_by(|a, b| (&a.0, a.1).cmp(&(&b.0, b.1)));
        scene.records = indexed.into_iter().map(|(_, _, record)| record).collect();
        scene
    }
}

impl RouteScene {
    fn top(&self, reader: &Reader, lot: u64, raised: Lift) -> Result<i32, Unsupported> {
        if lot == reader.global_object_group || !reader.lot_ids.contains(&lot) {
            return Ok(i32::MAX);
        }
        let mut levels = self.levels.borrow_mut();
        let level = match levels.entry(lot) {
            std::collections::hash_map::Entry::Occupied(current) => *current.get(),
            std::collections::hash_map::Entry::Vacant(slot) => {
                let package = crate::save_resource_scope::active_package()
                    .map_err(|_| Unsupported)?
                    .ok_or(Unsupported)?;
                *slot.insert(
                    crate::display_levels::with_lot(
                        lot,
                        || display_level::load(&package, lot),
                        |display| display.current,
                    )
                    .ok_or(Unsupported)?,
                )
            }
        };
        Ok(shown_level(lot, level, raised))
    }

    fn cast(&self, reader: &Reader, eye: Point, end: Point, raised: Lift) -> Hit {
        if !eye.into_iter().chain(end).all(f32::is_finite) {
            return Err(Unsupported);
        }
        let Some(mut ray) = scene_ray::Ray::view(eye, end) else {
            return Ok(None);
        };
        let routing = reader.routing.as_ref().ok_or(Unsupported)?;
        let level = |lot| self.top(reader, lot, raised);
        let mut best = first_object(&self.records, eye, end, self.mask, level)?;
        ray.length = distance2(eye, best.as_ref().map_or(end, |hit| hit.point)).sqrt();
        let mut limit = ray.length;
        let mut uncertain = f32::INFINITY;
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
        for lot in &routing.lots {
            let local = [eye, end].map(|point| lot.world_to_local(point));
            if !sight::near_lot(local, lot.local_bounds(), sight::LOT_BUILD_REACH) {
                continue;
            }
            let id = lot.id();
            let mut lots = self.lots.borrow_mut();
            let entry = match lots.entry(id) {
                std::collections::hash_map::Entry::Occupied(slot) => slot.into_mut(),
                std::collections::hash_map::Entry::Vacant(slot) => {
                    let package = crate::save_resource_scope::active_package()
                        .map_err(|_| Unsupported)?
                        .ok_or(Unsupported)?;
                    let building = crate::save_handles::puddle_lot(package, id, routing.sea_level)
                        .map_err(|_| Unsupported)?;
                    slot.insert(match building {
                        None => None,
                        Some(floors) => {
                            let (walls, roofs) = floors
                                .building_surfaces(&mut self.modes.borrow_mut(), true)
                                .map_err(|_| Unsupported)?;
                            Some(Building {
                                floors,
                                walls,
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
            if let Some(t) = scene_ray::wall_hit(eye, end, [&walls]) {
                consider(t * distance2(eye, end).sqrt(), 4, 0);
            }
            let roofs = scene_ray::roofs::intersections(
                ray,
                shown.frame(),
                shown.dimensions(),
                &building.roofs,
                shown_level,
            );
            uncertain = uncertain.min(roofs.uncertain);
            if let Some((distance, id)) = roofs.hit {
                consider(distance, 0x9_0008, id);
            }
        }
        if uncertain < limit {
            return Err(Unsupported);
        }
        let reached = best.as_ref().map_or(end, |hit| hit.point);
        for &(_, lot, floor, at, reach) in &self.unknown {
            if sight::segment_distance_squared([eye, reached], at) <= reach * reach
                && (floor == i32::MAX || floor <= level(lot)?)
            {
                return Err(Unsupported);
            }
        }
        Ok(best)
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

    pub(crate) fn to_object(
        &self,
        reader: &Reader,
        eye: Point,
        target: u64,
        ignored: &[u64],
    ) -> Result<(bool, u64), Unsupported> {
        let Some(location) = reader
            .world
            .handle_for_guid(target)
            .and_then(|h| reader.world.get(h))
            .and_then(|state| state.location)
        else {
            return Ok((false, 0));
        };
        let Some(lot) = reader
            .ray_lot(target)
            .filter(|lot| *lot == reader.global_object_group || reader.lot_ids.contains(lot))
        else {
            return Ok((false, 0));
        };
        let Some(center) = reader.route_body_center(target)? else {
            return Ok((false, 0));
        };
        let raised = Some((lot, location.level));
        to_object(
            |eye, end| self.cast(reader, eye, end, raised),
            eye,
            target,
            center,
            ignored,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
