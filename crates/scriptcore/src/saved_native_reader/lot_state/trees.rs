//! An owner of a SpeedTree group represents several independent placements.
//! Joining keeps the first owner in manager order. Splitting reserves one new
//! object per instance before retiring the old group.
use super::super::{
    destroy_dynamic_in, destroy_saved_in, lot_roster, manager_of_object, object_clone,
    plant_bounds, route_candidates::Tree, transform_rows, Reader, SavedPlacedLocation, READERS,
};
use crate::save_handles::LotRooms;
use oh_dbpf::Tgi;
use oh_formats::{
    lot::{PlantGroup, PlantInstance},
    types,
};
use oh_world::native_objects::{slot_rotation, NativeTransform};
use std::collections::BTreeMap;

type Matrix = [[f32; 4]; 4];
type Instance = (Matrix, f32);
type Bucket = (Tgi, i32, i32, i32);
const ENTRY: &str = "World_LotClusterTreesImpl";

fn xyz([x, y, z, _]: [f32; 4]) -> [f32; 3] {
    [x, y, z]
}

fn transform(columns: Matrix) -> NativeTransform {
    NativeTransform {
        position: xyz(columns[3]),
        rotation: slot_rotation(xyz(columns[0]), xyz(columns[1]), xyz(columns[2])),
        parent: None,
    }
}

/// Preserve the original matrices exactly when an owner has not moved.
/// Otherwise express each placement relative to the first, then apply the
/// owner's current world-space rigid transform. Size is a separate field.
fn rebase(instances: &mut [Instance], current: Matrix) {
    let Some(&(first, _)) = instances.first() else {
        return;
    };
    if first == current {
        return;
    }
    let origin = xyz(first[3]);
    for (columns, _) in instances.iter_mut() {
        for (axis, column) in columns.iter_mut().enumerate() {
            let mut point = xyz(*column);
            if axis == 3 {
                point = std::array::from_fn(|i| point[i] - origin[i]);
            }
            let local: [f32; 3] = std::array::from_fn(|i| {
                first[i][0] * point[0] + first[i][1] * point[1] + first[i][2] * point[2]
            });
            for i in 0..3 {
                let offset = if axis == 3 { current[3][i] } else { 0. };
                column[i] = offset
                    + local[0] * current[0][i]
                    + local[1] * current[1][i]
                    + local[2] * current[2][i];
            }
        }
    }
    instances[0].0 = current;
}

fn cell(value: f32, low: f32, high: f32) -> i32 {
    if high > low {
        ((value - low) / (high - low)) as i32
    } else {
        0
    }
}

struct Owner {
    guid: u64,
    bucket: Bucket,
    instances: Vec<Instance>,
}

fn read(reader: &Reader, guid: u64) -> Option<Owner> {
    let object = reader.world.get(reader.world.handle_for_guid(guid)?)?;
    if !object.spatial.tree
        || object.transform?.parent.is_some()
        || reader.world.children(guid).next().is_some()
    {
        return None;
    }
    let components = reader.components.get(&guid);
    let model = match components.and_then(|c| c.tree.as_ref()) {
        Some(tree) => tree.key,
        None => {
            let source = crate::catalog_products::object_entry(object.catalog?)?.speedtree?;
            Tgi {
                type_id: types::SPT2,
                ..source
            }
        }
    };
    let current = transform_rows(reader.world.world_pose(guid)?);
    let [x, _, z, _] = current[3];
    let [x0, z0, x1, z1] = reader
        .routing
        .as_ref()
        .and_then(|r| r.extents)
        .unwrap_or([0.; 4]);
    let level = object
        .location
        .map_or(0, |l| if l.level == i32::MAX { 0 } else { l.level });
    let mut instances = components
        .and_then(|c| c.transfer.as_ref())
        .map(|s| s.plants.clone())
        .unwrap_or_default();
    if instances.is_empty() {
        instances.push((current, 1.));
    } else {
        rebase(&mut instances, current);
    }
    Some(Owner {
        guid,
        bucket: (model, level, cell(x, x0, x1), cell(z, z0, z1)),
        instances,
    })
}

fn update(reader: &mut Reader, owner: &Owner) {
    let guid = owner.guid;
    let plants = PlantGroup {
        model: owner.bucket.0,
        object_id_low: guid as u32,
        instances: owner
            .instances
            .iter()
            .map(|&(columns, instance_factor)| PlantInstance {
                columns,
                instance_factor,
            })
            .collect(),
    };
    let tree = Tree::from_group(&plants);
    let pose = reader.world.current_rigid_transform(guid);
    if let Some(bounds) = plant_bounds::imported(&plants, &tree, pose) {
        reader.tree_bounds.insert(guid, bounds);
    } else {
        reader.tree_bounds.remove(&guid);
    }
    let components = reader.components.entry(guid).or_default();
    components.tree = Some(Box::new(tree));
    components
        .transfer
        .get_or_insert_with(Default::default)
        .plants
        .clone_from(&owner.instances);
    if let Some(routing) = &mut reader.routing {
        routing.mark_shapes_stale(guid)
    }
    reader.query_revision = reader.query_revision.wrapping_add(1);
}

/// Drop the old footprint before leaving its manager. No managed callback
/// runs while the reader owns the object table.
fn retire(reader: &mut Reader, guid: u64) -> Option<bool> {
    if let Some(routing) = reader.routing.as_mut() {
        if routing.has_owner(guid) && !routing.remove_owner_shapes(guid) {
            return None;
        }
    }
    reader.footprint_lag.remove(&guid);
    if reader.dynamic.contains_key(&guid) {
        destroy_dynamic_in(reader, guid)
    } else {
        destroy_saved_in(reader, guid).ok().flatten()
    }
}

fn join(reader: &mut Reader, lot: u64, owners: Vec<Owner>) -> Vec<u64> {
    let mut groups: BTreeMap<Bucket, Owner> = BTreeMap::new();
    let mut removals = Vec::new();
    let mut changed = std::collections::BTreeSet::new();
    for owner in owners {
        match groups.entry(owner.bucket) {
            std::collections::btree_map::Entry::Vacant(entry) => {
                entry.insert(owner);
            }
            std::collections::btree_map::Entry::Occupied(mut entry) => {
                let Some(proxy) = retire(reader, owner.guid) else {
                    continue;
                };
                if proxy {
                    removals.push(owner.guid)
                }
                changed.insert(owner.bucket);
                entry.get_mut().instances.extend(owner.instances);
            }
        }
    }
    if !changed.is_empty() {
        for key in changed {
            update(reader, &groups[&key])
        }
        super::worth::invalidate(reader, lot);
    }
    removals
}

fn place(reader: &mut Reader, lot: u64, owner: &Owner, rooms: &LotRooms) -> Option<()> {
    let guid = owner.guid;
    let pose = transform(owner.instances.first()?.0);
    let handle = reader.world.handle_for_guid(guid)?;
    if !reader.world.place_dynamic(handle, lot, Some(pose)) {
        return None;
    }
    // Cloning copied the original owner's room. Each plant may instead
    // belong to a different sector, even if its level is unchanged.
    let level = owner.bucket.1;
    let (local, room) = rooms.locate(pose.position, level);
    if reader.world.get(handle)?.location.is_some()
        && !reader.world.set_dynamic_location(handle, local, level)
    {
        return None;
    }
    reader
        .locations
        .insert(guid, SavedPlacedLocation { lot, level, room });
    update(reader, owner);
    Some(())
}

fn expand(world: u32, lot: u64, owner: Owner, rooms: &LotRooms) {
    let mut created = Vec::with_capacity(owner.instances.len());
    // The catalog proxy constructor can re-enter the simulation.
    for &row in &owner.instances {
        let guid = object_clone::clone_object(owner.guid);
        if guid == 0 {
            break;
        }
        created.push(Owner {
            guid,
            bucket: owner.bucket,
            instances: vec![row],
        });
    }
    let commit = || -> Option<bool> {
        if created.len() != owner.instances.len() {
            return None;
        }
        let mut readers = READERS.lock().ok()?;
        let reader = readers
            .active
            .as_mut()
            .filter(|r| r.handle == world && r.lot_ids.contains(&lot))?;
        if manager_of_object(reader, owner.guid) != Some(lot) {
            return None;
        }
        let source = read(reader, owner.guid)?;
        if source.bucket != owner.bucket || source.instances != owner.instances {
            return None;
        }
        for single in &created {
            place(reader, lot, single, rooms)?
        }
        let proxy = retire(reader, owner.guid)?;
        super::worth::invalidate(reader, lot);
        Some(proxy)
    };
    match commit() {
        Some(true) => {
            super::super::finish_destroyed_sounds(&[owner.guid]);
            crate::object_factory::remove_managed_proxy(owner.guid, ENTRY)
        }
        Some(false) => {}
        None => {
            for single in created.into_iter().rev() {
                crate::object_factory::destroy(single.guid);
            }
        }
    }
}

pub(crate) fn cluster(lot: u64, enabled: bool) {
    let (world, owners) = {
        let Ok(mut readers) = READERS.lock() else {
            return;
        };
        let Some(reader) = readers.active.as_mut().filter(|r| r.lot_ids.contains(&lot)) else {
            return;
        };
        let owners = lot_roster::contents(reader, lot)
            .into_iter()
            .filter_map(|guid| read(reader, guid))
            .collect();
        if enabled {
            let removed = join(reader, lot, owners);
            drop(readers);
            super::super::finish_destroyed_sounds(&removed);
            for guid in removed {
                crate::object_factory::remove_managed_proxy(guid, ENTRY)
            }
            return;
        }
        (reader.handle, owners)
    };
    let mut groups = owners
        .into_iter()
        .filter(|o| o.instances.len() > 1)
        .peekable();
    if groups.peek().is_none() {
        return;
    }
    let Some(rooms) = crate::save_resource_scope::active_package()
        .ok()
        .flatten()
        .and_then(|package| LotRooms::read(&package, lot))
    else {
        super::super::record_unimplemented(ENTRY);
        return;
    };
    for owner in groups {
        expand(world, lot, owner, &rooms);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn frame(x: f32, z: f32) -> Matrix {
        [
            [1., 0., 0., 0.],
            [0., 1., 0., 0.],
            [0., 0., 1., 0.],
            [x, 1., z, 1.],
        ]
    }
    #[test]
    fn group_motion_preserves_individual_scale_and_orientation() {
        let mut plants = [(frame(10., 12.), 0.9), (frame(12., 15.), 1.2)];
        let mut rotated = frame(50., 20.);
        rotated[0] = [0., 0., -1., 0.];
        rotated[2] = [1., 0., 0., 0.];
        rebase(&mut plants, rotated);
        assert_eq!(plants[0], (rotated, 0.9));
        assert_eq!(plants[1].0[3], [53., 1., 18., 1.]);
        assert_eq!(plants[1].1, 1.2);
        let old = plants;
        rebase(&mut plants, rotated);
        assert_eq!(plants, old);
    }
    #[test]
    fn cells_follow_world_extent_for_offshore_lots() {
        assert_eq!(cell(100., 0., 1024.), 0);
        assert_eq!(cell(1024., 0., 1024.), 1);
        assert_eq!(cell(2000., 0., 1024.), 1);
    }
}
