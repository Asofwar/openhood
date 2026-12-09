use std::{
    collections::{HashMap, HashSet},
    sync::Mutex,
};

use anyhow::{ensure, Context, Result};
use bevy_ecs::{component::Component, entity::Entity, world::World};
use oh_dbpf::Tgi;

/// The failure result of a native object lookup.
pub const INVALID_NATIVE_OBJECT: u32 = u32::MAX;

// Preserve handle identity across world replacements and across failed lookups on old worlds.
static NEXT_HANDLE: Mutex<u32> = Mutex::new(1);

/// An OBJN object's saved placement transform.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NativeTransform {
    /// Position in the group's saved coordinate frame.
    pub position: [f32; 3],
    /// Saved quaternion in x, y, z, w order.
    pub rotation: [f32; 4],
    /// Container attachment, when the object has one.
    pub parent: Option<NativeParent>,
}

/// Persisted fields of the native Location component.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NativeLocation {
    pub flags: u32,
    pub x: f32,
    pub z: f32,
    pub level: i32,
}

/// Saved attachment to another object, independent of its current native handle.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct NativeParent {
    /// The parent object's persisted GUID.
    pub guid: u64,
    /// Slot name hash from the placement record.
    pub slot_hash: u32,
    /// Attachment payload bytes retained with the slot.
    pub flags: [u8; 2],
}

/// Target world frame of the saved placement group.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct NativeGroupFrame {
    /// World XYZ origin.
    pub origin: [f32; 3],
    /// Heading in radians about positive Y.
    pub heading: f32,
}

/// Native components that determine which spatial shape can be restored.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct NativeSpatialComponents {
    /// The placement contains a native Physics component.
    pub physics: bool,
    /// The placement contains a native Sim component.
    pub sim: bool,
}

/// Placement state retained on a materialized entity.
#[derive(Component, Clone, Debug, PartialEq)]
pub struct NativeObjectState {
    /// Persisted 64-bit identity used by scripts and other saved objects.
    pub guid: u64,
    /// Instance of the object group that contains the placement.
    pub group: u64,
    /// Origin of the saved group coordinate frame.
    pub group_origin: [f32; 3],
    /// Heading of the saved group coordinate frame.
    pub group_heading: f32,
    /// Destination frame, if the target group frame is known.
    pub destination_frame: Option<NativeGroupFrame>,
    /// Spatial components observed in the original placement record.
    pub spatial: NativeSpatialComponents,
    /// Exact catalog resource key if the placement stores one.
    pub catalog: Option<Tgi>,
    /// Exact object preset key, when present.
    pub preset: Option<Tgi>,
    /// Exact visual proxy key, when present.
    pub visual: Option<Tgi>,
    /// Zero-based link into the original managed object graph.
    pub managed_record: Option<u32>,
    /// Saved transform if the placement contains a transform component.
    pub transform: Option<NativeTransform>,
    /// Saved Location if the placement contains that component.
    pub location: Option<NativeLocation>,
}

impl NativeObjectState {
    /// Resolves the world transform of a detached placement with a known destination.
    ///
    /// Attached placements require the parent slot, independently of the group frame.
    pub fn world_transform(&self) -> Option<NativeTransform> {
        let mut transform = self.transform?;
        let destination = self.destination_frame?;
        if transform.parent.is_some() {
            return None;
        }
        if self.group_origin == destination.origin && self.group_heading == destination.heading {
            return Some(transform);
        }

        let delta = destination.heading - self.group_heading;
        let [x, y, z] =
            std::array::from_fn(|axis| transform.position[axis] - self.group_origin[axis]);
        let (sin, cos) = delta.sin_cos();
        transform.position = [
            destination.origin[0] + cos * x + sin * z,
            destination.origin[1] + y,
            destination.origin[2] - sin * x + cos * z,
        ];

        let [x, y, z, w] = transform.rotation;
        let (sin, cos) = (delta * 0.5).sin_cos();
        transform.rotation = [
            cos * x + sin * z,
            cos * y + sin * w,
            cos * z - sin * x,
            cos * w - sin * y,
        ];

        transform
            .position
            .into_iter()
            .chain(transform.rotation)
            .all(f32::is_finite)
            .then_some(transform)
    }

    /// Resolves the world position of a detached placement with a known destination.
    pub fn world_position(&self) -> Option<[f32; 3]> {
        self.world_transform().map(|transform| transform.position)
    }
}

/// Owns the native ECS entities for one restored world.
pub struct NativeObjects {
    world: World,
    by_guid: HashMap<u64, u32>,
    first_handle: u32,
    by_handle: Vec<Entity>,
}

impl NativeObjects {
    /// Validates a complete set of persisted placements, then materializes their native entities.
    pub fn from_saved(objects: impl IntoIterator<Item = NativeObjectState>) -> Result<Self> {
        let objects: Vec<_> = objects.into_iter().collect();
        let mut parents = HashMap::with_capacity(objects.len());
        for object in &objects {
            let parent = object
                .transform
                .and_then(|transform| transform.parent.map(|parent| parent.guid));
            ensure!(
                object.guid != 0 && parents.insert(object.guid, parent).is_none(),
                "invalid or duplicate saved object GUID"
            );
            ensure!(
                object
                    .group_origin
                    .into_iter()
                    .chain([object.group_heading])
                    .all(f32::is_finite),
                "invalid saved object group frame"
            );
            if let Some(frame) = object.destination_frame {
                ensure!(
                    frame
                        .origin
                        .into_iter()
                        .chain([frame.heading])
                        .all(f32::is_finite),
                    "invalid destination object group frame"
                );
            }
            if let Some(transform) = object.transform {
                ensure!(
                    transform
                        .position
                        .into_iter()
                        .chain(transform.rotation)
                        .all(f32::is_finite),
                    "invalid saved object transform"
                );
            }
        }
        validate_parents(&parents)?;

        let count = u32::try_from(objects.len()).context("too many native objects")?;
        let first = {
            let mut next = NEXT_HANDLE
                .lock()
                .map_err(|_| anyhow::anyhow!("native object handle allocator lock was poisoned"))?;
            let first = *next;
            *next = first
                .checked_add(count)
                .context("native object handles exhausted")?;
            first
        };

        let mut world = World::new();
        let mut by_guid = HashMap::with_capacity(objects.len());
        let mut by_handle = Vec::with_capacity(objects.len());
        for (handle, object) in (first..first + count).zip(objects) {
            by_guid.insert(object.guid, handle);
            by_handle.push(world.spawn(object).id());
        }
        Ok(Self {
            world,
            by_guid,
            first_handle: first,
            by_handle,
        })
    }

    /// Borrows the world instance that owns the native entities.
    pub fn world(&self) -> &World {
        &self.world
    }

    /// Returns the number of materialized native entities.
    pub fn len(&self) -> usize {
        self.by_handle.len()
    }

    /// Reports whether the registry contains no native entities.
    pub fn is_empty(&self) -> bool {
        self.by_handle.is_empty()
    }

    /// Resolves a saved GUID in this world's native handle table.
    pub fn handle_for_guid(&self, guid: u64) -> Option<u32> {
        self.by_guid.get(&guid).copied()
    }

    /// Borrows the state of the entity identified by a native handle.
    pub fn get(&self, handle: u32) -> Option<&NativeObjectState> {
        let index = handle.checked_sub(self.first_handle)? as usize;
        self.world.get(*self.by_handle.get(index)?)
    }

    /// Borrows saved placements in their original input order.
    pub fn iter(&self) -> impl Iterator<Item = &NativeObjectState> {
        self.by_handle
            .iter()
            .filter_map(|&entity| self.world.get(entity))
    }
}

fn validate_parents(parents: &HashMap<u64, Option<u64>>) -> Result<()> {
    let mut validated = HashSet::with_capacity(parents.len());
    let mut pending = HashSet::new();
    for &guid in parents.keys() {
        let mut next = Some(guid);
        while let Some(current) = next {
            if validated.contains(&current) {
                break;
            }
            ensure!(pending.insert(current), "cyclic saved object parent links");
            next = *parents
                .get(&current)
                .context("saved object parent is missing")?;
        }
        validated.extend(pending.drain());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn object(guid: u64, parent: Option<u64>) -> NativeObjectState {
        NativeObjectState {
            guid,
            group: 10,
            group_origin: [0.; 3],
            group_heading: 0.,
            destination_frame: Some(NativeGroupFrame::default()),
            spatial: NativeSpatialComponents::default(),
            catalog: Some(Tgi {
                type_id: 1,
                group: 2,
                instance: 3,
            }),
            preset: None,
            visual: None,
            managed_record: None,
            location: None,
            transform: Some(NativeTransform {
                position: [1.0, 2.0, 3.0],
                rotation: [0.0, 0.0, 0.0, 1.0],
                parent: parent.map(|guid| NativeParent {
                    guid,
                    slot_hash: 4,
                    flags: [5, 6],
                }),
            }),
        }
    }

    #[test]
    fn materializes_placements_and_rejects_stale_handles() -> Result<()> {
        let guid = 0x1234_5678_0000_0000;
        let parent = object(guid, None);
        let mut child = object(guid + 1, Some(parent.guid));
        child.group += 1;
        let scene = NativeObjects::from_saved([child.clone(), parent.clone()])?;
        let child_handle = scene.handle_for_guid(child.guid).context("child handle")?;
        let parent_handle = scene
            .handle_for_guid(parent.guid)
            .context("parent handle")?;

        assert_eq!(scene.len(), 2);
        assert!(scene.iter().eq([&child, &parent]));
        assert_eq!(scene.world().entities().len(), 2);
        assert_ne!(child_handle, parent_handle);
        assert_ne!(child_handle, 0);
        assert_ne!(child_handle, INVALID_NATIVE_OBJECT);
        assert_eq!(scene.get(child_handle), Some(&child));
        assert_eq!(scene.get(parent_handle), Some(&parent));
        assert_eq!(scene.get(INVALID_NATIVE_OBJECT), None);

        let replacement = NativeObjects::from_saved([parent])?;
        assert_eq!(replacement.get(parent_handle), None);
        assert!(replacement.handle_for_guid(guid).is_some());
        Ok(())
    }

    #[test]
    fn projects_detached_placements_only_from_known_frames() {
        let mut placed = object(1, None);
        placed.group_origin = [10.0, 20.0, 30.0];
        placed.group_heading = 0.25;
        placed.transform.as_mut().unwrap().position = [12.0, 22.0, 33.0];
        placed.destination_frame = Some(NativeGroupFrame {
            origin: placed.group_origin,
            heading: placed.group_heading,
        });
        assert_eq!(placed.world_transform(), placed.transform);

        placed.destination_frame = Some(NativeGroupFrame {
            origin: [100.0, 200.0, 300.0],
            heading: placed.group_heading + std::f32::consts::FRAC_PI_2,
        });
        let moved = placed.world_transform().unwrap();
        assert_eq!(moved.position, [103.0, 202.0, 298.0]);
        assert_eq!(placed.world_position(), Some(moved.position));
        let quarter_turn_component = std::f32::consts::FRAC_1_SQRT_2;
        for (actual, expected) in moved.rotation.into_iter().zip([
            0.0,
            quarter_turn_component,
            0.0,
            quarter_turn_component,
        ]) {
            assert!((actual - expected).abs() < 1e-6);
        }

        placed.transform.as_mut().unwrap().rotation =
            [quarter_turn_component, 0.0, 0.0, quarter_turn_component];
        let rotated = placed.world_transform().unwrap().rotation;
        for (actual, expected) in rotated.into_iter().zip([0.5, 0.5, -0.5, 0.5]) {
            assert!((actual - expected).abs() < 1e-6);
        }

        placed.destination_frame = None;
        assert_eq!(placed.world_transform(), None);
        assert_eq!(object(2, Some(1)).world_position(), None);
    }

    #[test]
    fn rejects_invalid_placement_graphs() {
        assert!(NativeObjects::from_saved([object(0, None)]).is_err());
        assert!(NativeObjects::from_saved([object(1, None), object(1, None)]).is_err());
        assert!(NativeObjects::from_saved([object(1, Some(2))]).is_err());
        assert!(NativeObjects::from_saved([object(1, Some(2)), object(2, Some(1))]).is_err());

        let mut nonfinite = object(1, None);
        nonfinite.transform.as_mut().unwrap().rotation[2] = f32::NAN;
        assert!(NativeObjects::from_saved([nonfinite]).is_err());
    }
}
