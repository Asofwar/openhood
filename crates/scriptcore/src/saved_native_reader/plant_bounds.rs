//! The spatial index uses the group's collision reach. The World radius
//! query checks individual plant origins after culling the visual box.

use oh_formats::{lot::PlantInstance, speedtree::Collision};

#[cfg(native_stubs)]
use super::{footprints::PlantFrame, map_tag, transform_rows, READERS};

#[cfg(native_stubs)]
pub(super) struct GroupBounds {
    pub(super) reach: Option<f32>,
    cluster: Option<Cluster>,
    drops_leaves: bool,
    /// How deep the first plant stands in the ground.
    depth: Option<f32>,
}

#[cfg(native_stubs)]
struct Cluster {
    bounds: map_tag::Bounds,
    position: [f32; 3],
    rotation: [f32; 4],
    points: Box<[Centre]>,
}

#[cfg(native_stubs)]
struct Centre {
    saved: [f32; 3],
    local: [f32; 3],
    canopy_radius: i32,
}

#[cfg(native_stubs)]
pub(super) fn from_saved(
    objects: &[crate::saved_world_objects::SavedWorldObject],
    components: &oh_world::native_objects::GuidMap<super::component_queries::SavedComponents>,
) -> std::collections::HashMap<u64, GroupBounds> {
    use oh_dbpf::Tgi;
    use oh_formats::{speedtree, types};
    let mut shapes = std::collections::HashMap::new();
    objects
        .iter()
        .filter_map(|object| {
            let plants = object.plants.as_ref()?;
            let key = Tgi {
                type_id: types::SPT2,
                ..plants.model
            };
            let &(collision, model, drops_leaves) = shapes
                .entry(key)
                .or_insert_with(|| {
                    let vfs = crate::resources::player_vfs().ok()?;
                    let bytes = vfs.read(&vfs.find(&key)?).ok()?;
                    Some((
                        speedtree::collision(&bytes, key).ok(),
                        speedtree::bounds(&bytes, key).ok(),
                        speedtree::drops_leaves(&bytes, key).unwrap_or(false),
                    ))
                })
                .as_ref()?;
            let reach = collision.and_then(|shape| bound(&plants.instances, shape));
            let cluster = model.and_then(|model| {
                let tree = components.get(&object.guid)?.tree.as_ref()?;
                Cluster::new(
                    &plants.instances,
                    tree.footprint.as_deref()?,
                    model,
                    object.transform.as_ref()?,
                )
            });
            Some((
                object.guid,
                GroupBounds {
                    reach,
                    cluster,
                    drops_leaves,
                    depth: depth(&plants.instances, collision),
                },
            ))
        })
        .collect()
}

#[cfg(native_stubs)]
type Templates = std::collections::HashMap<oh_dbpf::Tgi, Option<std::rc::Rc<[u8]>>>;

#[cfg(native_stubs)]
thread_local! {
    static TEMPLATES: std::cell::RefCell<Option<Templates>> =
        const { std::cell::RefCell::new(None) };
    #[cfg(test)]
    pub(super) static TEMPLATE_READS: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

/// Keeps every template read during `run`, so that an edit of many plants
/// reads the file of each kind once.
#[cfg(native_stubs)]
pub(super) fn with_templates<T>(run: impl FnOnce() -> T) -> T {
    struct Restore(Option<Templates>);
    impl Drop for Restore {
        fn drop(&mut self) {
            TEMPLATES.set(self.0.take());
        }
    }
    let _restore = Restore(TEMPLATES.replace(Some(Templates::new())));
    run()
}

/// The template of a plant, `None` when it cannot be read.
#[cfg(native_stubs)]
pub(super) fn template(key: oh_dbpf::Tgi) -> Option<std::rc::Rc<[u8]>> {
    let known = TEMPLATES.with_borrow(|kept| kept.as_ref()?.get(&key).cloned());
    if let Some(known) = known {
        return known;
    }
    #[cfg(test)]
    TEMPLATE_READS.set(TEMPLATE_READS.get() + 1);
    let read = crate::object_factory::saved_or_catalog(key).ok().flatten();
    let read = read.map(|data| std::rc::Rc::from(&*data));
    TEMPLATES.with_borrow_mut(|kept| {
        if let Some(kept) = kept {
            kept.insert(key, read.clone());
        }
    });
    read
}

#[cfg(native_stubs)]
pub(super) fn imported(
    plants: &oh_formats::lot::PlantGroup,
    tree: &super::route_candidates::Tree,
    pose: Option<oh_world::native_objects::NativeTransform>,
) -> Option<GroupBounds> {
    use oh_formats::{speedtree, types};
    let key = oh_dbpf::Tgi {
        type_id: types::SPT2,
        ..plants.model
    };
    let bytes = template(key)?;
    let collision = speedtree::collision(&bytes, key).ok();
    let reach = collision.and_then(|shape| bound(&plants.instances, shape));
    let cluster = pose.and_then(|pose| {
        Cluster::new(
            &plants.instances,
            tree.footprint.as_deref()?,
            speedtree::bounds(&bytes, key).ok()?,
            &oh_formats::lot::PlacementTransform {
                position: pose.position,
                rotation: pose.rotation,
                parent: None,
            },
        )
    });
    Some(GroupBounds {
        reach,
        cluster,
        drops_leaves: speedtree::drops_leaves(&bytes, key).unwrap_or(false),
        depth: depth(&plants.instances, collision),
    })
}

#[cfg(native_stubs)]
impl GroupBounds {
    pub(super) fn local_bounds(&self) -> Option<map_tag::Bounds> {
        self.cluster.as_ref().map(|cluster| cluster.bounds)
    }

    /// A group of which only this depth is known.
    #[cfg(test)]
    pub(super) fn of_depth(depth: f32) -> Self {
        Self {
            reach: None,
            cluster: None,
            drops_leaves: false,
            depth: Some(depth),
        }
    }

    /// A group of which only this box is known.
    #[cfg(test)]
    pub(super) fn of_box(bounds: map_tag::Bounds) -> Self {
        let cluster = Cluster {
            bounds,
            position: [0.; 3],
            rotation: [0., 0., 0., 1.],
            points: Box::default(),
        };
        Self {
            cluster: Some(cluster),
            ..Self::of_depth(0.)
        }
    }

    /// How far under the ground a search puts the origin of the group.
    pub(super) fn depth(&self) -> Option<f32> {
        self.depth
    }

    /// Use the authored translation until an edit moves the group, just
    /// as the tree radius query does. Each instance has its own scale.
    pub(super) fn leaf_centres(
        &self,
        world: &oh_world::native_objects::NativeObjects,
        owner: u64,
        mut emit: impl FnMut([f32; 3], i32),
    ) {
        if !self.drops_leaves {
            return;
        }
        let (Some(cluster), Some(pose)) = (&self.cluster, world.world_pose(owner)) else {
            return;
        };
        let unchanged = world.saved_world_transform(owner).is_some_and(|saved| {
            saved.position == cluster.position && saved.rotation == cluster.rotation
        });
        for point in &cluster.points {
            let centre = if unchanged {
                point.saved
            } else {
                pose.transform_point(point.local)
            };
            emit(centre, point.canopy_radius);
        }
    }
}

#[cfg(native_stubs)]
impl Cluster {
    fn new(
        plants: &[PlantInstance],
        frames: &[PlantFrame],
        model: map_tag::Bounds,
        owner: &oh_formats::lot::PlacementTransform,
    ) -> Option<Self> {
        let first = plants.first()?;
        if plants.len() > 1 && frames.len() != plants.len() {
            return None;
        }
        let mut bounds = [[f32::MAX; 3], [f32::MIN; 3]];
        let mut points = Vec::with_capacity(plants.len());
        for (index, plant) in plants.iter().enumerate() {
            let [x, y, z, _] = plant.columns[3];
            // Single placements have no extra footprint frame.
            let [u, v] = frames.get(index).map_or([0.; 2], |frame| frame.origin);
            let local = [u, y - first.columns[3][1], v];
            for (axis, value) in local.into_iter().enumerate() {
                bounds[0][axis] = bounds[0][axis].min(value);
                bounds[1][axis] = bounds[1][axis].max(value);
            }
            points.push(Centre {
                saved: [x, y, z],
                local,
                canopy_radius: (0.25
                    * ((model[1][0] - model[0][0]) + (model[1][2] - model[0][2]))
                    * plant.instance_factor)
                    .round() as i32,
            });
        }
        // Native group culling uses the first plant's scale on both corners.
        for (corner, extent) in bounds.iter_mut().zip(model) {
            for (edge, size) in corner.iter_mut().zip(extent) {
                *edge += size * first.instance_factor;
            }
        }
        Some(Self {
            bounds,
            position: owner.position,
            rotation: owner.rotation,
            points: points.into_boxed_slice(),
        })
    }

    fn count(&self, pose: [[f32; 4]; 4], unchanged: bool, point: [f32; 3], radius: f32) -> u32 {
        let [right, up, forward, origin] = pose;
        let world = |[x, y, z]: [f32; 3]| {
            std::array::from_fn(|i| x * right[i] + y * up[i] + z * forward[i] + origin[i])
        };
        let [low, high] = map_tag::transformed(self.bounds, world);
        if ![0, 2]
            .into_iter()
            .all(|i| low[i] - radius <= point[i] && point[i] <= high[i] + radius)
        {
            return 0;
        }
        let squared = radius * radius;
        self.points
            .iter()
            .filter(|centre| {
                // A round trip through the owner's axes changes some boundary hits.
                let [x, _, z] = if unchanged {
                    centre.saved
                } else {
                    world(centre.local)
                };
                let dx = point[0] - x;
                let dz = point[2] - z;
                dx * dx + dz * dz < squared
            })
            .count() as u32
    }
}

/// Missing owners count as zero. A non-tree owner counts as one, even
/// when it has no renderable mesh. No bounds or SPT2 payload are needed.
#[cfg(native_stubs)]
pub(crate) fn tree_count(owner: u64) -> u32 {
    let Ok(readers) = READERS.lock() else {
        return 0;
    };
    let Some(reader) = readers.active.as_ref() else {
        return 0;
    };
    let Some(object) = reader
        .world
        .handle_for_guid(owner)
        .and_then(|h| reader.world.get(h))
    else {
        return 0;
    };
    if !object.spatial.tree {
        return 1;
    }
    reader
        .components
        .get(&owner)
        .and_then(|c| c.tree.as_ref())
        .map_or(0, |t| t.count())
}

/// Count the plants of one Tree component inside a horizontal open circle.
#[cfg(native_stubs)]
pub(crate) fn trees_in_radius(owner: u64, point: [f32; 3], radius: f32) -> u32 {
    let Ok(mut readers) = READERS.lock() else {
        return 0;
    };
    let Some(reader) = readers.active.as_mut() else {
        return 0;
    };
    let world = &reader.world;
    let Some(object) = world.handle_for_guid(owner).and_then(|h| world.get(h)) else {
        return 0;
    };
    if !object.spatial.tree {
        return 0;
    }
    let cluster = reader
        .tree_bounds
        .get(&owner)
        .and_then(|group| group.cluster.as_ref());
    let (Some(cluster), Some(pose)) = (cluster, world.transform_pose(owner)) else {
        super::record_unimplemented_in(reader, "World_TreesWithinRadialRangeImpl");
        return 0;
    };
    // The first centre can differ from its owner's saved translation by a few ULPs.
    let unchanged = world
        .saved_world_transform(owner)
        .is_some_and(|pose| pose.position == cluster.position && pose.rotation == cluster.rotation);
    cluster.count(transform_rows(pose), unchanged, point, radius)
}

/// How deep the plants of a record stand in the ground, `None` when their
/// model cannot be read.
#[cfg(native_stubs)]
pub(crate) fn planted_depth(plants: &oh_formats::lot::PlantGroup) -> Option<f32> {
    let key = oh_dbpf::Tgi {
        type_id: oh_formats::types::SPT2,
        ..plants.model
    };
    let vfs = crate::resources::player_vfs().ok()?;
    let bytes = vfs.read(&vfs.find(&key)?).ok()?;
    let shape = oh_formats::speedtree::collision(&bytes, key).ok();
    depth(&plants.instances, shape)
}

/// The first plant's scale applies to the depth of its model.
#[cfg(native_stubs)]
fn depth(plants: &[PlantInstance], shape: Option<Collision>) -> Option<f32> {
    let depth = plants.first()?.instance_factor * shape?.depth;
    depth.is_finite().then_some(depth)
}

fn bound(plants: &[PlantInstance], shape: Collision) -> Option<f32> {
    let root = &plants.first()?.columns;
    let project = |point: [f32; 4], axis: usize| {
        (root[axis][0] * point[0] + root[axis][1] * point[1]) + root[axis][2] * point[2]
    };
    let length = |x: f32, y: f32, z: f32| ((z * z + y * y) + x * x).sqrt();
    let mut outer = 0_f32;
    for plant in plants {
        // Transform each translation into the first instance's frame.
        let offset = |i| project(plant.columns[3], i) - project(root[3], i);
        let height = plant.instance_factor * shape.half_height;
        let radius = plant.instance_factor * shape.radius;
        let distance = length(offset(0), offset(1) + height, offset(2));
        let extent = if shape.kind == 3 {
            distance + length(radius, height, radius)
        } else {
            // The capsule stores its squared bound. Recover its radius
            // before adding the distance to the centre.
            let r = height + radius;
            (f64::from(distance) + f64::from(r * r).sqrt()) as f32
        };
        if !extent.is_finite() || plant.instance_factor < 0.0 {
            return None;
        }
        outer = outer.max(extent);
    }
    Some(outer)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plant(x: f32, y: f32, z: f32, instance_factor: f32) -> PlantInstance {
        PlantInstance {
            // Quarter turn about Y.
            columns: [
                [0., 0., -1., 0.],
                [0., 1., 0., 0.],
                [1., 0., 0., 0.],
                [x, y, z, 1.],
            ],
            instance_factor,
        }
    }

    #[test]
    #[cfg(native_stubs)]
    fn radial_counts_use_world_centres_and_an_open_horizontal_circle() {
        use super::super::footprints::PlantFrame;
        use oh_dbpf::Tgi;
        use oh_formats::lot::PlantGroup;

        let group = PlantGroup {
            model: Tgi {
                type_id: 1,
                group: 0,
                instance: 2,
            },
            object_id_low: 3,
            instances: vec![plant(270., 70., 160., 0.5), plant(273., 69., 164., 4.)],
        };
        let frames = PlantFrame::group(&group).unwrap();
        let cluster = Cluster::new(
            &group.instances,
            &frames,
            [[-2., 0., -4.], [2., 5., 4.]],
            &oh_formats::lot::PlacementTransform {
                position: [270., 70., 160.],
                rotation: [0., 0., 0., 1.],
                parent: None,
            },
        )
        .unwrap();
        let pose = [
            [0., 0., -1., 0.],
            [0., 1., 0., 0.],
            [1., 0., 0., 0.],
            [270., 70., 160., 1.],
        ];
        let count = |p, r| cluster.count(pose, true, p, r);
        assert_eq!(count([270., -800., 160.], 5.), 1);
        assert_eq!(count([270., 70., 160.], 5.001), 2);
        assert_eq!(count([273., 900., 164.], 0.001), 1);
        assert_eq!(count([270., 70., 160.], 0.), 0);
        assert_eq!(count([270., 70., 160.], f32::NAN), 0);
        assert_eq!(count([f32::NAN, 70., 160.], 2.), 0);
        // The signed radius shrinks the broad phase before the squared test.
        assert_eq!(count([270., 70., 160.], -1.), 1);
        assert_eq!(count([270., 70., 160.], -1.1), 0);
        let moved = [
            [1., 0., 0., 0.],
            [0., 1., 0., 0.],
            [0., 0., 1., 0.],
            [10., 0., 20., 1.],
        ];
        assert_eq!(cluster.count(moved, false, [6., 0., 23.], 0.01), 1);
        assert_eq!(cluster.count(moved, false, [273., 0., 164.], 1.), 0);
    }

    #[cfg(native_stubs)]
    #[test]
    #[ignore = "requires the Aurora Skies P01 save, game directory and boot scratch"]
    fn saved_tree_centres_match_the_radius_query_in_every_group() -> anyhow::Result<()> {
        use crate::saved_native_reader::{SavedNativeReader, TEST_WORLD};
        use anyhow::Context;
        use oh_world::native_objects::{
            NativeGroupFrame, NativeObjectState, NativeObjects, NativeTransform,
        };

        let _serial = TEST_WORLD
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let path = std::env::var_os("OPENHOOD_BOOT_SAVE").context("missing P01 save slot")?;
        let slot = crate::save_slot::IndexedSaveSlot::open(std::path::Path::new(&path))?;
        let bytes = slot.active_world_objects()?;
        let graph = oh_formats::save_objects::parse(&bytes)?;
        let mut saved = crate::saved_world_objects::parse(slot.active_world(), &graph)?;
        saved.objects.retain(|object| object.spatial.tree);
        let owners = saved.objects.iter().map(|object| {
            let pose = object.transform.as_ref().expect("missing tree transform");
            assert!(pose.parent.is_none());
            NativeObjectState {
                guid: object.guid,
                group: object.group_id,
                group_origin: [0.; 3],
                group_heading: 0.,
                destination_frame: Some(NativeGroupFrame::default()),
                spatial: object.spatial,
                lighting_dimmer: None,
                sacs: false,
                audio: false,
                catalog: object.catalog,
                preset: None,
                visual: object.visual,
                slot_resource: None,
                managed_record: None,
                location: object.location,
                transform: Some(NativeTransform {
                    position: pose.position,
                    rotation: pose.rotation,
                    parent: None,
                }),
            }
        });
        let reader = SavedNativeReader::mount(
            NativeObjects::from_saved(owners)?,
            [],
            vec![],
            0,
            vec![],
            Default::default(),
            None,
        )?;
        reader.set_components(&saved.objects)?;
        assert_eq!(trees_in_radius(0, [0.; 3], 10.), 0);
        let mut tested = 0;
        for owner in &saved.objects {
            let plants = &owner
                .plants
                .as_ref()
                .context("missing tree placements")?
                .instances;
            assert_eq!(tree_count(owner.guid) as usize, plants.len());
            for centre in plants {
                let [x, y, z, _] = centre.columns[3];
                for r in [0.125, 10.] {
                    let expected = plants
                        .iter()
                        .filter(|p| {
                            let [a, _, b, _] = p.columns[3];
                            (x - a).powi(2) + (z - b).powi(2) < r * r
                        })
                        .count();
                    assert_eq!(
                        trees_in_radius(owner.guid, [x, y, z], r) as usize,
                        expected,
                        "group {:016X}",
                        owner.guid
                    );
                }
                tested += 1;
            }
        }
        assert!(tested > saved.objects.len());
        Ok(())
    }

    #[test]
    fn bound_includes_each_scaled_capsule_at_its_relative_height() {
        let shape = Collision {
            depth: 0.,
            half_height: 2.,
            radius: 0.5,
            kind: 2,
        };
        let root = plant(270., 70., 160., 0.5);
        assert_eq!(bound(std::slice::from_ref(&root), shape), Some(2.25));
        let other = plant(273., 69., 164., 0.5);
        assert_eq!(bound(&[root, other], shape), Some(6.25));
        assert_eq!(bound(&[], shape), None);
    }

    #[test]
    #[cfg(native_stubs)]
    fn the_first_plant_scales_the_depth_of_the_group() {
        let shape = Collision {
            depth: 0.6,
            half_height: 2.,
            radius: 0.5,
            kind: 2,
        };
        let plants = [plant(270., 70., 160., 0.5), plant(273., 69., 164., 2.)];
        assert_eq!(depth(&plants, Some(shape)), Some(0.3));
        assert_eq!(depth(&plants, None), None);
        assert_eq!(depth(&[], Some(shape)), None);
    }

    #[test]
    fn box_uses_the_half_diagonal_instead_of_a_capsule() {
        let shape = Collision {
            depth: 0.,
            half_height: 1.,
            radius: 2.,
            kind: 3,
        };
        let plants = [plant(500., 11., 660., 1.), plant(500., 8., 656., 3.)];
        assert_eq!(bound(&plants[..1], shape), Some(4.));
        assert_eq!(bound(&plants, shape), Some(13.));
    }
}
