use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    hash::{BuildHasherDefault, Hasher},
    sync::Mutex,
};

use anyhow::{ensure, Context, Result};
use bevy_ecs::{
    component::Component, entity::Entity, event::Event, observer::Trigger, world::World,
};
use oh_dbpf::Tgi;

use crate::change_log::ChangeLog;

pub mod appearance;
pub mod attachment;
mod edit;
pub mod effect;
mod motion;
mod rigid;
mod route_pose;
mod slot_links;
pub use rigid::{rotate_vector, slot_rotation};
pub use slot_links::SlotAttachment;
pub mod vehicle;

/// A table by GUID. A frame of the world looks up tens of thousands of them, and
/// most of that time would go to the default hash. Nothing may depend on the
/// order of the entries.
pub type GuidMap<V> = HashMap<u64, V, BuildHasherDefault<GuidHasher>>;

#[derive(Default)]
pub struct GuidHasher(u64);

impl Hasher for GuidHasher {
    fn write(&mut self, bytes: &[u8]) {
        for &byte in bytes {
            self.write_u64(u64::from(byte));
        }
    }

    fn write_u64(&mut self, value: u64) {
        let mixed = self.0.rotate_left(5) ^ value;
        // The high half also has to reach the low bits, before and after.
        self.0 = (mixed ^ (mixed >> 32)).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    }

    fn finish(&self) -> u64 {
        self.0 ^ (self.0 >> 32)
    }
}

/// The failure result of a native object lookup.
pub const INVALID_NATIVE_OBJECT: u32 = u32::MAX;

/// Lighting component colour (`+0x1C..+0x24`). A new component holds
/// `-1` in every channel; the colour is not saved with the object.
#[derive(Component)]
struct LightColor([f32; 3]);

#[derive(Event)]
struct LightDimmerChanged {
    owner: u64,
    value: f32,
}

/// Squared quaternion distance (1/65536 squared) within which a detached
/// Transform keeps its rotation.
const ROTATION_TOLERANCE_SQUARED: f32 = 1. / 4_294_967_296.;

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
    /// Physics component flag for line-of-sight ray filtering, absent without that component.
    pub physics_visible_for_los: Option<bool>,
    /// The placement contains a native Sim component.
    pub sim: bool,
    /// The placement contains a native Steering component.
    pub steering: bool,
    /// Serialized Steering kind, zero for an unconfigured component.
    pub steering_kind: u32,
    /// The placement contains a native Footprint component.
    pub footprint: bool,
    /// A Slots component may be present even with a null table key.
    pub slots: bool,
    /// The placement contains a native Model component.
    pub model: bool,
    /// The placement contains a native Effect component.
    pub effect: bool,
    /// The placement contains a native Tree component.
    pub tree: bool,
    /// Bit 0 of the saved VisualState flags, which admits the object's
    /// shapes to native spatial queries.
    pub query_visible: bool,
}

/// Key update requested through the native routing API.
#[derive(Clone, Copy)]
pub enum FootprintLockChange<'a> {
    /// Replace the selector's keys verbatim, retaining the supplied order and duplicates.
    Set(u32, &'a [u64]),
    /// Insert a key in the specified set.
    Add(u32, u64),
    /// Erase a key from the specified set.
    Remove(u32, u64),
    /// Empty both sets while preserving the lock.
    Clear,
}

// Native LockType indexes must-have (0) and must-not-have (1).
#[derive(Component, Default)]
struct FootprintLock([Vec<u64>; 2]);

/// Per-instance overrides. A shared slot resource is immutable.
#[derive(Component, Default)]
struct DisabledSlots(Vec<u32>);

impl FootprintLock {
    fn rejects(&self, context: FootprintRouteContext<'_>) -> bool {
        let has_key = |key: &u64| {
            *key != 0
                && (*key == context.special_key
                    || context.keys.get(lock_key_index(context.keys, *key)) == Some(key))
        };
        !self.0[0].iter().all(has_key) || self.0[1].iter().any(has_key)
    }
}

// The native lower-bound routine is also used after Set has supplied unsorted input.
fn lock_key_index(keys: &[u64], key: u64) -> usize {
    let mut first = 0;
    let mut count = keys.len();
    while count != 0 {
        let half = count / 2;
        if keys[first + half] < key {
            first += half + 1;
            count -= half + 1;
        } else {
            count = half;
        }
    }
    first
}

/// Drop shadow requested through the native Model component.
#[derive(Component, Clone, Copy, Debug, PartialEq, Eq)]
struct DropShadow(bool);

/// Which dynamic routing contour of an owner an operation addresses.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DynamicFootprintKind {
    /// Area other agents avoid, as for a parked boat or a Sim on a surface.
    Private,
    /// Area routes are discouraged from crossing.
    Discourage {
        /// Blocks routing instead of only adding cost.
        high_impassable: bool,
        /// Also restricts object placement.
        placement: bool,
    },
}

/// A dynamic contour in the owner's Transform frame.
#[derive(Clone, Debug, PartialEq)]
pub struct DynamicContour {
    /// XZ points.
    pub points: Vec<[f32; 2]>,
    /// What the contour does.
    pub kind: DynamicFootprintKind,
    /// Levels from the owner up to the contour. `None` when it is not known.
    pub level_offset: Option<i8>,
}

/// The dynamic contours of one owner.
#[derive(Component, Default)]
struct DynamicFootprints {
    private: Option<DynamicContour>,
    discourage: Option<DynamicContour>,
}

/// Route query context used by the native obstacle-type filter.
#[derive(Clone, Copy, Default)]
pub struct FootprintRouteContext<'a> {
    /// The individually accepted nonzero key in the routing options.
    pub special_key: u64,
    /// Other credentials carried by the route.
    pub keys: &'a [u64],
    /// Owners whose obstacles the route ignores before testing locks.
    pub ignored_owners: &'a [u64],
}

#[derive(Component)]
struct SteeringDebugIdentifier(Vec<u8>);

#[derive(Component)]
struct WeatherOverride(u16);

#[derive(Component)]
struct RailIndices([u8; 2], Option<(u8, f32)>);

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
    /// Current dimmer from the owner's native Lighting component, if present.
    pub lighting_dimmer: Option<f32>,
    /// The saved placement contains the native SACS component.
    pub sacs: bool,
    /// Presence of a native Audio component in the placement.
    pub audio: bool,
    /// Exact catalog resource key if the placement stores one.
    pub catalog: Option<Tgi>,
    /// Exact object preset key, when present.
    pub preset: Option<Tgi>,
    /// Exact visual proxy key, when present.
    pub visual: Option<Tgi>,
    /// The slot table referenced by the object's native Slots component.
    pub slot_resource: Option<Tgi>,
    /// Zero-based link into the original managed object graph.
    pub managed_record: Option<u32>,
    /// Saved transform if the placement contains a transform component.
    pub transform: Option<NativeTransform>,
    /// Saved Location if the placement contains that component.
    pub location: Option<NativeLocation>,
}

/// [`NativeObjectState::managed_record`] of an object whose script no graph
/// holds: a new game creates it from the class in the world file.
pub const NEW_SCRIPT_RECORD: u32 = u32::MAX;

impl NativeObjectState {
    /// Whether the entity has the native slot component, including an empty table.
    pub fn has_slots(&self) -> bool {
        self.spatial.slots || self.slot_resource.is_some()
    }

    fn validate_frames(&self) -> Result<()> {
        ensure!(
            self.group_origin
                .into_iter()
                .chain([self.group_heading])
                .all(f32::is_finite),
            "invalid saved object group frame"
        );
        if let Some(frame) = self.destination_frame {
            ensure!(
                frame
                    .origin
                    .into_iter()
                    .chain([frame.heading])
                    .all(f32::is_finite),
                "invalid destination object group frame"
            );
        }
        if let Some(transform) = self.transform {
            ensure!(
                transform
                    .position
                    .into_iter()
                    .chain(transform.rotation)
                    .all(f32::is_finite),
                "invalid saved object transform"
            );
        }
        Ok(())
    }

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

/// Resolved position and basis of an original placement.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NativeWorldPose {
    /// World XYZ position.
    pub position: [f32; 3],
    /// World-space local Y axis.
    pub up: [f32; 3],
    x_axis: [f32; 3],
    z_axis: [f32; 3],
}

impl NativeWorldPose {
    fn from_affine(matrix: Affine) -> Self {
        Self {
            position: std::array::from_fn(|axis| matrix[axis][3]),
            up: std::array::from_fn(|axis| matrix[axis][1]),
            x_axis: std::array::from_fn(|axis| matrix[axis][0]),
            z_axis: std::array::from_fn(|axis| matrix[axis][2]),
        }
    }

    /// Maps a local affine frame into world space using this placement's full basis.
    pub fn transform_affine(&self, local: [[f32; 4]; 3]) -> [[f32; 4]; 3] {
        let world = std::array::from_fn(|axis| {
            [
                self.x_axis[axis],
                self.up[axis],
                self.z_axis[axis],
                self.position[axis],
            ]
        });
        compose(&world, &local)
    }

    /// World-space local X axis, the native transform's right row.
    pub fn x_axis(&self) -> [f32; 3] {
        self.x_axis
    }

    /// World-space local Z axis, the native transform's forward row.
    pub fn z_axis(&self) -> [f32; 3] {
        self.z_axis
    }

    /// Maps a point from the object's local coordinates to world coordinates.
    pub fn transform_point(&self, [x, y, z]: [f32; 3]) -> [f32; 3] {
        std::array::from_fn(|axis| {
            self.position[axis] + self.x_axis[axis] * x + self.up[axis] * y + self.z_axis[axis] * z
        })
    }
}

type Affine = [[f32; 4]; 3];

#[derive(Clone, Copy)]
struct SavedPose {
    matrix: Affine,
    /// The shown pose; an animated joint above the object moves it.
    transform: NativeTransform,
    /// The pose the static slot frames of every link above compose.
    body: NativeTransform,
    /// `body` at the last insertion of the physics body.
    indexed: NativeTransform,
}

type SavedChildren = HashMap<u32, Vec<(u32, Affine)>>;

/// The slot link of a saved placement as the world load reads it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LoadedLink {
    /// The child's saved group.
    pub group: u64,
    /// The child's saved local pose taken as a root of its group: where its
    /// body stands when the load skips the link.
    pub detached: Option<NativeTransform>,
}

/// Saved group, transform and detached pose of one saved placement.
struct SavedPlacement {
    group: u64,
    transform: Option<NativeTransform>,
    detached: Option<NativeTransform>,
}

struct DynamicObject {
    entity: Entity,
    // Retain the rigid transform as well as the affine basis. Reconstructing
    // a quaternion can shift a box across an inclusive sphere boundary.
    pose: Option<SavedPose>,
}

/// Owns saved and dynamically created native ECS entities for one world.
pub struct NativeObjects {
    world: World,
    by_guid: GuidMap<u32>,
    first_handle: u32,
    by_handle: Vec<Entity>,
    world_poses: Vec<Option<SavedPose>>,
    saved_children: SavedChildren,
    /// Static slot frames that bodies compose in place of an animated joint
    /// frame, by child handle.
    record_frames: HashMap<u32, Affine>,
    /// Saved placement data by saved index, unchanged by later edits.
    saved: Vec<SavedPlacement>,
    links: slot_links::Links,
    /// Saved objects that no longer look as their row in the save says.
    displaced: BTreeSet<u64>,
    /// The objects whose scene nodes took a delivered message or a step of a
    /// fade. No query depends on them, so they are not in `changes`.
    redraws: ChangeLog,
    redraw: u64,
    /// Children that a call attached after the load, by handle.
    attached: HashSet<u32>,
    dynamic: BTreeMap<u32, DynamicObject>,
    material_messages: std::collections::VecDeque<appearance::SceneMessage>,
    /// Grows on every mutating call, so callers can cache derived data.
    revision: u64,
    changes: ChangeLog,
    /// Grows when a present object changes its group.
    regroupings: u64,
}

impl NativeObjects {
    /// A copy for transfer. No borrow into the world survives a managed callback.
    pub fn inventory_appearance(&self, guid: u64) -> Option<appearance::Appearance> {
        let entity = self.entity_for_handle(self.handle_for_guid(guid)?)?;
        self.world.get::<appearance::Appearance>(entity).copied()
    }

    /// Bind or clear a design without disturbing the model's pose or parent.
    pub fn set_design_preset(&mut self, guid: u64, preset: Option<Tgi>) -> Option<()> {
        let entity = self.entity_for_handle(self.handle_for_guid(guid)?)?;
        self.world.get_mut::<NativeObjectState>(entity)?.preset = preset;
        self.touch(guid);
        Some(())
    }

    /// Restore the detached pose before resolving references to other imported
    /// objects. The parent pass uses normal slot and joint bookkeeping.
    pub fn import_detached(
        &mut self,
        guid: u64,
        pose: Option<NativeTransform>,
        preset: Option<Tgi>,
        appearance: appearance::Appearance,
    ) -> Option<()> {
        let handle = self.handle_for_guid(guid)?;
        let entity = self.dynamic.get(&handle)?.entity;
        if let Some(mut pose) =
            pose.filter(|_| self.get(handle).is_some_and(|o| o.transform.is_some()))
        {
            pose.parent = None;
            if !pose
                .position
                .iter()
                .chain(&pose.rotation)
                .all(|v| v.is_finite())
            {
                return None;
            }
            self.replace_subtree(handle, pose, SavedPose::root(pose))?;
        }
        if let Some(mut object) = self.world.get_mut::<NativeObjectState>(entity) {
            object.preset = preset;
            if appearance.model_source.is_some() {
                object.visual = appearance.model_source
            }
        }
        self.restore_appearance(guid, appearance);
        Some(())
    }

    /// A counter that grows on every call that may change the registry.
    /// Derived data computed at one revision stays valid while it is the same.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// A counter that grows whenever a present object changes its group.
    /// Moves inside a group, new objects and removals leave it alone.
    pub fn regroupings(&self) -> u64 {
        self.regroupings
    }

    /// The objects changed since `revision`. What an object passes on to its
    /// attached children counts as a change of the object alone.
    /// `None` when some step since did not name one.
    pub fn changed_since(&self, revision: u64) -> Option<HashSet<u64>> {
        self.changes.objects(revision, self.revision)
    }

    /// A key for [`Self::drawn_since`]. It grows with every change of an
    /// object and of its scene node.
    pub fn drawn(&self) -> (u64, u64) {
        (self.revision, self.redraw)
    }

    /// The objects that can look different since `key`: those of
    /// [`Self::changed_since`] and those whose scene node changed.
    pub fn drawn_since(&self, (revision, redraw): (u64, u64)) -> Option<HashSet<u64>> {
        let mut changed = self.changed_since(revision)?;
        changed.extend(self.redraws.objects(redraw, self.redraw)?);
        Some(changed)
    }

    fn redrawn(&mut self, guid: u64) {
        self.redraw = self.redraw.wrapping_add(1);
        self.redraws.note(self.redraw, Some(guid));
    }

    fn redrawn_entity(&mut self, entity: Entity) {
        if let Some(guid) = self.world.get::<NativeObjectState>(entity).map(|o| o.guid) {
            self.redrawn(guid);
        }
    }

    fn step(&mut self, object: Option<u64>) {
        self.revision = self.revision.wrapping_add(1);
        self.changes.note(self.revision, object);
    }

    /// Steps the revision for a change of `guid`.
    fn touch(&mut self, guid: u64) {
        self.step(Some(guid));
    }

    fn touch_handle(&mut self, handle: u32) {
        let guid = self.get(handle).map(|object| object.guid);
        self.step(guid);
    }

    /// Steps the revision for a change of drawing or observers only.
    fn touch_none(&mut self) {
        self.step(None);
    }

    /// Validates a complete set of persisted placements, then materializes their native entities.
    pub fn from_saved(objects: impl IntoIterator<Item = NativeObjectState>) -> Result<Self> {
        Self::from_saved_with_slots(objects, [])
    }

    /// Materializes saved placements and resolves world poses using verified static slot matrices.
    ///
    /// Slot transforms are row-major 3Р вЂњРІР‚вЂќ4 affine matrices indexed by parent GUID and slot hash.
    pub fn from_saved_with_slots(
        objects: impl IntoIterator<Item = NativeObjectState>,
        slots: impl IntoIterator<Item = ((u64, u32), [[f32; 4]; 3])>,
    ) -> Result<Self> {
        let slots = slots
            .into_iter()
            .map(|((parent, slot), matrix)| ((parent, slot, false), matrix));
        Self::from_saved_with_links(objects, slots)
    }

    /// As [`Self::from_saved_with_slots`], with frames for links to rig bones
    /// too. The flag in the key tells that the hash names a bone, not a slot.
    pub fn from_saved_with_links(
        objects: impl IntoIterator<Item = NativeObjectState>,
        slots: impl IntoIterator<Item = ((u64, u32, bool), [[f32; 4]; 3])>,
    ) -> Result<Self> {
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
            object.validate_frames()?;
        }
        let parent_order = parent_first_order(&parents)?;

        let count = u32::try_from(objects.len()).context("too many native objects")?;
        let first = reserve_native_handles(count)?;

        let mut world = World::new();
        let mut by_guid = GuidMap::with_capacity_and_hasher(objects.len(), Default::default());
        let mut by_handle = Vec::with_capacity(objects.len());
        let mut links = slot_links::Links::default();
        let mut saved = Vec::with_capacity(objects.len());
        for (handle, object) in (first..first + count).zip(objects) {
            let mut detached = None;
            if let Some(parent) = object.transform.and_then(|pose| pose.parent) {
                links.attach(object.guid, parent);
                let mut root = object.clone();
                if let Some(transform) = root.transform.as_mut() {
                    transform.parent = None;
                }
                detached = root.world_transform();
            }
            saved.push(SavedPlacement {
                group: object.group,
                transform: object.transform,
                detached,
            });
            by_guid.insert(object.guid, handle);
            by_handle.push(world.spawn(object).id());
        }
        let (world_poses, saved_children) =
            resolve_world_poses(&world, &by_handle, &by_guid, first, parent_order, slots);
        Ok(Self {
            world,
            by_guid,
            first_handle: first,
            by_handle,
            world_poses,
            saved_children,
            record_frames: HashMap::new(),
            saved,
            links,
            displaced: BTreeSet::new(),
            redraws: ChangeLog::default(),
            redraw: 0,
            attached: HashSet::new(),
            dynamic: BTreeMap::new(),
            material_messages: Default::default(),
            revision: 0,
            changes: ChangeLog::default(),
            regroupings: 0,
        })
    }

    /// Inserts a detached object using its caller-assigned GUID and a fresh native handle.
    ///
    /// Existing saved placements and their cached world poses remain unchanged.
    pub fn insert_dynamic(&mut self, object: NativeObjectState) -> Result<u32> {
        self.touch(object.guid);
        ensure!(
            object.guid != 0 && !self.by_guid.contains_key(&object.guid),
            "invalid or duplicate dynamic object GUID"
        );
        ensure!(
            object.managed_record.is_none()
                && !matches!(object.transform, Some(transform) if transform.parent.is_some()),
            "dynamic object must be detached and have no saved managed record"
        );
        object
            .validate_frames()
            .context("invalid dynamic object placement")?;
        let pose = object
            .world_transform()
            .map(SavedPose::root)
            .filter(|pose| finite_matrix(&pose.matrix));
        let handle = reserve_native_handles(1)?;
        let guid = object.guid;
        let entity = self.world.spawn(object).id();
        self.by_guid.insert(guid, handle);
        self.dynamic.insert(handle, DynamicObject { entity, pose });
        Ok(handle)
    }

    /// Handles that no object has, for the further scene nodes of one object.
    pub fn reserve_scene_nodes(&mut self, count: u32) -> Option<u32> {
        reserve_native_handles(count).ok()
    }

    /// Record the scene receivers declared by an object's catalog entry.
    pub fn configure_dynamic_receivers(
        &mut self,
        handle: u32,
        audio: bool,
        effect: bool,
        tree: bool,
        physics: bool,
    ) -> bool {
        let Some(object) = self.dynamic.get(&handle) else {
            return false;
        };
        let Some(mut state) = self.world.get_mut::<NativeObjectState>(object.entity) else {
            return false;
        };
        state.audio = audio;
        state.spatial.effect = effect;
        state.spatial.tree = tree;
        state.spatial.physics_visible_for_los = physics.then_some(true);
        self.touch_handle(handle);
        true
    }

    /// Attach the components selected by the Sim's catalog entry before its
    /// managed constructor runs. Preserve the catalog's Slots and Footprint.
    pub fn configure_dynamic_sim(
        &mut self,
        handle: u32,
        spatial: NativeSpatialComponents,
        sacs: bool,
    ) -> bool {
        let Some(object) = self.dynamic.get(&handle) else {
            return false;
        };
        let Some(mut state) = self.world.get_mut::<NativeObjectState>(object.entity) else {
            return false;
        };
        if !spatial.sim || state.spatial.sim {
            return false;
        }
        state.spatial = NativeSpatialComponents {
            slots: state.spatial.slots,
            footprint: state.spatial.footprint,
            ..spatial
        };
        state.sacs = sacs;
        self.touch_handle(handle);
        true
    }

    /// Registers a dynamic object in its selected manager and sets its world-space transform.
    pub fn place_dynamic(
        &mut self,
        handle: u32,
        group: u64,
        transform: Option<NativeTransform>,
    ) -> bool {
        let Some(entity) = self.dynamic.get(&handle).map(|entry| entry.entity) else {
            return false;
        };
        if let Some(transform) = transform {
            let Some(state) = self.get(handle) else {
                return false;
            };
            let guid = state.guid;
            let previous = state.transform.and_then(|pose| pose.parent);
            if transform.parent.is_some()
                || self
                    .replace_subtree(handle, transform, SavedPose::root(transform))
                    .is_none()
            {
                return false;
            }
            if let Some(parent) = previous {
                self.forget_link(handle, guid, parent);
                self.world
                    .entity_mut(entity)
                    .remove::<attachment::NativeSlotFrame>();
                self.reset_parent_visibility(guid);
            }
        }
        let Some(mut state) = self.world.get_mut::<NativeObjectState>(entity) else {
            return false;
        };
        let regrouped = std::mem::replace(&mut state.group, group) != group;
        self.regroupings += u64::from(regrouped);
        self.touch_handle(handle);
        true
    }

    /// Removes an object inserted dynamically. Saved and stale handles are rejected.
    pub fn remove_dynamic(&mut self, handle: u32) -> bool {
        self.touch_handle(handle);
        let Some(object) = self.dynamic.get(&handle) else {
            return false;
        };
        let Some(state) = self.world.get::<NativeObjectState>(object.entity) else {
            return false;
        };
        let guid = state.guid;
        let parent = state.transform.and_then(|pose| pose.parent);
        if self.links.has_children(guid) || !self.world.despawn(object.entity) {
            return false;
        }
        if let Some(parent) = parent {
            self.forget_link(handle, guid, parent);
        }
        self.dynamic.remove(&handle);
        self.by_guid.remove(&guid);
        true
    }

    /// Removes one saved placement without changing any other saved handles.
    ///
    /// A parent with attached children requires the caller's detach path.
    pub fn remove_saved_leaf(&mut self, handle: u32) -> bool {
        self.touch_handle(handle);
        let Some(index) = handle
            .checked_sub(self.first_handle)
            .map(|index| index as usize)
        else {
            return false;
        };
        let Some(&entity) = self.by_handle.get(index) else {
            return false;
        };
        let Some(state) = self.world.get::<NativeObjectState>(entity) else {
            return false;
        };
        let guid = state.guid;
        let parent = state.transform.and_then(|pose| pose.parent);
        if self.links.has_children(guid) || !self.world.despawn(entity) {
            return false;
        }
        if let Some(parent) = parent {
            self.forget_link(handle, guid, parent);
        }
        self.by_guid.remove(&guid);
        self.displaced.remove(&guid);
        self.world_poses[index] = None;
        true
    }

    /// Borrows the world instance that owns the native entities.
    pub fn world(&self) -> &World {
        &self.world
    }

    /// Returns the number of materialized native entities.
    pub fn len(&self) -> usize {
        self.by_guid.len()
    }

    /// Reports whether the registry contains no native entities.
    pub fn is_empty(&self) -> bool {
        self.by_guid.is_empty()
    }

    /// Resolves a GUID in this world's native handle table.
    pub fn handle_for_guid(&self, guid: u64) -> Option<u32> {
        self.by_guid.get(&guid).copied()
    }

    /// Marks a saved object whose row does not tell how it looks now. A change
    /// of its pose does the same.
    pub fn displace(&mut self, guid: u64) {
        if self.saved_order(guid).is_some() {
            self.displaced.insert(guid);
        }
    }

    /// The saved objects that have to be shown from their live state.
    pub fn displaced(&self) -> impl Iterator<Item = u64> + '_ {
        self.displaced.iter().copied()
    }

    /// Whether the row of a saved object no longer tells how it looks.
    pub fn is_displaced(&self, guid: u64) -> bool {
        self.displaced.contains(&guid)
    }

    /// Position of a saved placement in input order; `None` for an object
    /// created at runtime. Saved worlds pass placements in manager load order.
    pub fn saved_order(&self, guid: u64) -> Option<usize> {
        let index = self.handle_for_guid(guid)?.checked_sub(self.first_handle)? as usize;
        (index < self.by_handle.len()).then_some(index)
    }

    /// The group a saved placement was loaded into; `None` for an object
    /// created at runtime.
    pub fn saved_group(&self, guid: u64) -> Option<u64> {
        Some(self.saved.get(self.saved_order(guid)?)?.group)
    }

    /// The local transform a placement was saved with; `None` for an object
    /// created at runtime or saved without a Transform.
    pub fn saved_transform(&self, guid: u64) -> Option<NativeTransform> {
        self.saved.get(self.saved_order(guid)?)?.transform
    }

    /// The saved slot link of a placement while the object still holds it:
    /// the same parent, slot and local pose. A later change of group alone
    /// keeps the link. `None` for an object without a saved link, created at
    /// runtime, or attached again since, even just where it was.
    pub fn loaded_link(&self, guid: u64) -> Option<LoadedLink> {
        if self.attached_since_load(guid) {
            return None;
        }
        let saved = self.saved.get(self.saved_order(guid)?)?;
        saved.transform?.parent?;
        let current = self.get(self.handle_for_guid(guid)?)?;
        (current.transform == saved.transform).then_some(LoadedLink {
            group: saved.group,
            detached: saved.detached,
        })
    }

    /// Whether a call has attached this object to a slot or a bone, once or
    /// again, since the world was loaded.
    pub fn attached_since_load(&self, guid: u64) -> bool {
        self.handle_for_guid(guid)
            .is_some_and(|handle| self.attached.contains(&handle))
    }

    /// Borrows the state of the entity identified by a native handle.
    pub fn get(&self, handle: u32) -> Option<&NativeObjectState> {
        self.world.get(self.entity_for_handle(handle)?)
    }

    fn entity_for_handle(&self, handle: u32) -> Option<Entity> {
        let index = handle.checked_sub(self.first_handle)? as usize;
        self.by_handle
            .get(index)
            .copied()
            .or_else(|| self.dynamic.get(&handle).map(|object| object.entity))
    }

    /// A missing name on a present slot component reads as enabled.
    pub fn slot_enabled(&self, guid: u64, name: u32) -> bool {
        let Some(entity) = self
            .handle_for_guid(guid)
            .and_then(|h| self.entity_for_handle(h))
        else {
            return false;
        };
        self.world
            .get::<NativeObjectState>(entity)
            .is_some_and(NativeObjectState::has_slots)
            && !self
                .world
                .get::<DisabledSlots>(entity)
                .is_some_and(|slots| slots.0.contains(&name))
    }

    /// Sets the enabled flag of a name resolved by the caller in this owner's table.
    pub fn set_slot_enabled(&mut self, guid: u64, name: u32, enabled: bool) {
        let Some(entity) = self
            .handle_for_guid(guid)
            .and_then(|h| self.entity_for_handle(h))
        else {
            return;
        };
        if name == 0
            || !self
                .world
                .get::<NativeObjectState>(entity)
                .is_some_and(NativeObjectState::has_slots)
        {
            return;
        }
        if let Some(mut slots) = self.world.get_mut::<DisabledSlots>(entity) {
            if enabled {
                slots.0.retain(|&slot| slot != name);
            } else if !slots.0.contains(&name) {
                slots.0.push(name);
            }
        } else if !enabled {
            self.world
                .entity_mut(entity)
                .insert(DisabledSlots(vec![name]));
        }
    }

    /// Returns whether a routing geometry update may be observable, including first allocation.
    pub fn change_footprint_lock(&mut self, guid: u64, change: FootprintLockChange<'_>) -> bool {
        let Some(entity) = self
            .handle_for_guid(guid)
            .and_then(|handle| self.entity_for_handle(handle))
        else {
            return false;
        };
        if !self
            .world
            .get::<NativeObjectState>(entity)
            .is_some_and(|object| object.spatial.footprint)
        {
            return false;
        }
        let created = self.world.get::<FootprintLock>(entity).is_none();
        if created {
            if !matches!(
                change,
                FootprintLockChange::Add(..) | FootprintLockChange::Set(..)
            ) {
                return false;
            }
            self.world
                .entity_mut(entity)
                .insert(FootprintLock::default());
        }
        let mut lock = self
            .world
            .get_mut::<FootprintLock>(entity)
            .expect("existing footprint lock");
        let changed = match change {
            FootprintLockChange::Set(kind, replacement) => {
                lock.0.get_mut(kind as usize).is_some_and(|keys| {
                    if keys.as_slice() == replacement {
                        return false;
                    }
                    keys.clear();
                    keys.extend_from_slice(replacement);
                    true
                })
            }
            FootprintLockChange::Add(kind, key) => {
                lock.0.get_mut(kind as usize).is_some_and(|keys| {
                    let index = lock_key_index(keys, key);
                    if keys.get(index) == Some(&key) {
                        return false;
                    }
                    keys.insert(index, key);
                    true
                })
            }
            FootprintLockChange::Remove(kind, key) => {
                lock.0.get_mut(kind as usize).is_some_and(|keys| {
                    let index = lock_key_index(keys, key);
                    if keys.get(index) != Some(&key) {
                        return false;
                    }
                    keys.remove(index);
                    true
                })
            }
            FootprintLockChange::Clear => {
                let changed = lock.0.iter().any(|keys| !keys.is_empty());
                lock.0.iter_mut().for_each(Vec::clear);
                changed
            }
        };
        if created || changed {
            self.touch(guid);
        }
        created || changed
    }

    /// Tests membership in the same owner and lock set updated by routing mutations.
    pub fn footprint_has_lock_key(&self, guid: u64, kind: u32, key: u64) -> bool {
        let entity = self
            .handle_for_guid(guid)
            .and_then(|handle| self.entity_for_handle(handle));
        entity
            .and_then(|entity| self.world.get::<FootprintLock>(entity))
            .and_then(|lock| lock.0.get(kind as usize))
            .is_some_and(|keys| keys.get(lock_key_index(keys, key)) == Some(&key))
    }

    /// Evaluates the effective obstacle type of a registered owner-linked routing shape.
    /// A null query preserves its saved base type. A query without options uses an empty context.
    pub fn footprint_obstacle_type(
        &self,
        owner: u64,
        base_type: i8,
        context: Option<FootprintRouteContext<'_>>,
    ) -> i8 {
        let Some(context) = context else {
            return base_type;
        };
        if context.ignored_owners.contains(&owner) {
            return 0;
        }
        let Some(lock) = self.footprint_lock(owner) else {
            return base_type;
        };
        if lock.0.iter().all(Vec::is_empty) {
            return base_type;
        }
        if lock.rejects(context) {
            6
        } else {
            0
        }
    }

    /// Category-one obstruction query after geometry intersection and the caller's flag checks.
    /// A missing lock counts as obstructing, while an allocated empty lock admits the caller.
    pub fn footprint_blocks_category_one(
        &self,
        owner: u64,
        context: FootprintRouteContext<'_>,
    ) -> bool {
        self.footprint_lock(owner)
            .map_or(true, |lock| lock.rejects(context))
    }

    /// Whether the component owns an allocated lock, including one with two empty key arrays.
    pub fn has_footprint_lock(&self, owner: u64) -> bool {
        self.footprint_lock(owner).is_some()
    }

    /// Returns whether the object's Physics shape participates in line-of-sight rays.
    pub fn visible_for_los(&self, owner: u64) -> bool {
        self.handle_for_guid(owner)
            .and_then(|handle| self.get(handle)?.spatial.physics_visible_for_los)
            .unwrap_or(false)
    }

    /// Updates Physics ray visibility. An existing object without Physics is already invisible.
    pub fn set_visible_for_los(&mut self, owner: u64, visible: bool) -> bool {
        self.touch(owner);
        let Some(entity) = self
            .handle_for_guid(owner)
            .and_then(|h| self.entity_for_handle(h))
        else {
            return false;
        };
        let Some(mut state) = self.world.get_mut::<NativeObjectState>(entity) else {
            return false;
        };
        match state.spatial.physics_visible_for_los {
            Some(flag) => {
                if flag != visible {
                    state.spatial.physics_visible_for_los = Some(visible);
                }
                true
            }
            None => !visible,
        }
    }

    /// Returns the Lighting component's dimmer or zero for a missing component.
    pub fn light_dimmer(&self, owner: u64) -> f32 {
        self.handle_for_guid(owner)
            .and_then(|handle| self.get(handle)?.lighting_dimmer)
            .unwrap_or(0.0)
    }

    /// Stores the value before delivering the native dimmer notification, even when it is unchanged.
    pub fn set_light_dimmer(&mut self, owner: u64, value: f32) {
        self.touch(owner);
        let Some(entity) = self
            .handle_for_guid(owner)
            .and_then(|h| self.entity_for_handle(h))
        else {
            return;
        };
        let Some(mut object) = self.world.get_mut::<NativeObjectState>(entity) else {
            return;
        };
        if object.lighting_dimmer.is_none() {
            return;
        }
        object.lighting_dimmer = Some(value);
        self.world.trigger(LightDimmerChanged { owner, value });
    }

    /// `World_LightSetColorImpl` stores the colour and reports whether the
    /// change message is sent. Keep the current colour if the difference
    /// is within 2^-16 per channel.
    pub fn set_light_color(&mut self, owner: u64, color: [f32; 3]) -> bool {
        self.touch(owner);
        let Some(entity) = self
            .handle_for_guid(owner)
            .and_then(|h| self.entity_for_handle(h))
        else {
            return false;
        };
        if !self
            .world
            .get::<NativeObjectState>(entity)
            .is_some_and(|object| object.lighting_dimmer.is_some())
        {
            return false;
        }
        let current = self
            .world
            .get::<LightColor>(entity)
            .map_or([-1.0; 3], |color| color.0);
        let same = current.iter().all(|value| *value >= 0.0)
            && current
                .iter()
                .zip(color)
                .all(|(old, new)| (old - new).abs() <= 1.0 / 65536.0);
        if same {
            return false;
        }
        self.world.entity_mut(entity).insert(LightColor(color));
        true
    }

    pub fn light_color(&self, owner: u64) -> Option<[f32; 3]> {
        let entity = self.entity_for_handle(self.handle_for_guid(owner)?)?;
        self.world
            .get::<NativeObjectState>(entity)?
            .lighting_dimmer?;
        Some(
            self.world
                .get::<LightColor>(entity)
                .map_or([-1.0; 3], |color| color.0),
        )
    }

    /// Receives synchronous dimmer notifications for the scene attached to this world.
    pub fn observe_light_dimmer(
        &mut self,
        mut observer: impl FnMut(u64, f32) + Send + Sync + 'static,
    ) {
        self.touch_none();
        self.world
            .add_observer(move |trigger: Trigger<LightDimmerChanged>| {
                observer(trigger.event().owner, trigger.event().value);
            });
        self.world.flush();
    }

    /// Records a drop shadow request on an object with a Model component.
    ///
    /// Returns whether the request was accepted.
    pub fn set_drop_shadow(&mut self, guid: u64, enabled: bool) -> bool {
        self.touch(guid);
        let Some(entity) = self
            .handle_for_guid(guid)
            .and_then(|handle| self.entity_for_handle(handle))
        else {
            return false;
        };
        if !self
            .world
            .get::<NativeObjectState>(entity)
            .is_some_and(|object| object.spatial.model)
        {
            return false;
        }
        self.world.entity_mut(entity).insert(DropShadow(enabled));
        true
    }

    /// The last drop shadow request, or `None` when the object definition's flag stands.
    pub fn drop_shadow(&self, guid: u64) -> Option<bool> {
        let entity = self.entity_for_handle(self.handle_for_guid(guid)?)?;
        self.world.get::<DropShadow>(entity).map(|shadow| shadow.0)
    }

    /// Stores a world-space contour of at least three vertices in the owner's frame.
    ///
    /// Discourage contours need the owner's Footprint component. Returns whether
    /// the contour was stored.
    pub fn add_dynamic_footprint(
        &mut self,
        owner: u64,
        kind: DynamicFootprintKind,
        vertices: &[[f32; 3]],
        level_offset: Option<i8>,
    ) -> bool {
        self.touch(owner);
        if vertices.len() < 3 || vertices.iter().flatten().any(|value| !value.is_finite()) {
            return false;
        }
        let Some(entity) = self.dynamic_footprint_owner(owner, kind) else {
            return false;
        };
        let Some(pose) = self.transform_pose(owner) else {
            return false;
        };
        let points = vertices
            .iter()
            .map(|vertex| {
                let offset: [f32; 3] = std::array::from_fn(|i| vertex[i] - pose.position[i]);
                let dot = |axis: [f32; 3]| axis.iter().zip(offset).map(|(a, b)| a * b).sum();
                [dot(pose.x_axis), dot(pose.z_axis)]
            })
            .collect();
        let mut entity = self.world.entity_mut(entity);
        if entity.get::<DynamicFootprints>().is_none() {
            entity.insert(DynamicFootprints::default());
        }
        let mut footprints = entity
            .get_mut::<DynamicFootprints>()
            .expect("inserted dynamic footprints");
        let contour = Some(DynamicContour {
            points,
            kind,
            level_offset,
        });
        match kind {
            DynamicFootprintKind::Private => footprints.private = contour,
            DynamicFootprintKind::Discourage { .. } => footprints.discourage = contour,
        }
        true
    }

    /// Clears a dynamic contour. `None` when the owner could not hold one,
    /// otherwise whether a contour was stored.
    pub fn remove_dynamic_footprint(
        &mut self,
        owner: u64,
        kind: DynamicFootprintKind,
    ) -> Option<bool> {
        self.touch(owner);
        let entity = self.dynamic_footprint_owner(owner, kind)?;
        let Some(mut footprints) = self.world.get_mut::<DynamicFootprints>(entity) else {
            return Some(false);
        };
        Some(match kind {
            DynamicFootprintKind::Private => footprints.private.take().is_some(),
            DynamicFootprintKind::Discourage { .. } => footprints.discourage.take().is_some(),
        })
    }

    /// The stored contour of the owner.
    pub fn dynamic_footprint(&self, owner: u64, private: bool) -> Option<&DynamicContour> {
        let entity = self.entity_for_handle(self.handle_for_guid(owner)?)?;
        let footprints = self.world.get::<DynamicFootprints>(entity)?;
        if private {
            footprints.private.as_ref()
        } else {
            footprints.discourage.as_ref()
        }
    }

    fn dynamic_footprint_owner(&self, owner: u64, kind: DynamicFootprintKind) -> Option<Entity> {
        let entity = self.entity_for_handle(self.handle_for_guid(owner)?)?;
        let object = self.world.get::<NativeObjectState>(entity)?;
        (kind == DynamicFootprintKind::Private || object.spatial.footprint).then_some(entity)
    }

    fn footprint_lock(&self, owner: u64) -> Option<&FootprintLock> {
        let entity = self.entity_for_handle(self.handle_for_guid(owner)?)?;
        self.world.get::<FootprintLock>(entity)
    }

    /// Steering records the original low bytes before path selection clamps either station.
    pub fn set_rail_indices(&mut self, id: u64, indices: [u8; 2]) {
        let Some(entity) = self
            .handle_for_guid(id)
            .and_then(|h| self.entity_for_handle(h))
        else {
            return;
        };
        if self
            .world
            .get::<NativeObjectState>(entity)
            .is_some_and(|o| o.spatial.steering)
        {
            self.world
                .entity_mut(entity)
                .insert(RailIndices(indices, None));
        }
    }

    pub fn rail_indices(&self, id: u64) -> Option<[u8; 2]> {
        let entity = self.entity_for_handle(self.handle_for_guid(id)?)?;
        self.world.get::<RailIndices>(entity).map(|r| r.0)
    }

    /// Section and local elapsed time are independent of route distance.
    pub fn rail_clock(&self, id: u64) -> Option<(u8, f32)> {
        let entity = self.entity_for_handle(self.handle_for_guid(id)?)?;
        self.world.get::<RailIndices>(entity)?.1
    }

    pub fn save_rail_clock(&mut self, id: u64, clock: Option<(u8, f32)>) {
        let Some(entity) = self
            .handle_for_guid(id)
            .and_then(|h| self.entity_for_handle(h))
        else {
            return;
        };
        if let Some(mut train) = self.world.get_mut::<RailIndices>(entity) {
            train.1 = clock;
        }
    }

    /// Route effects resolve the override at the next animation event. The
    /// setter stores the complete mask, even for combinations unknown here.
    pub fn force_weather(&mut self, guid: u64, weather: u16) {
        let Some(entity) = self
            .handle_for_guid(guid)
            .and_then(|h| self.entity_for_handle(h))
        else {
            return;
        };
        if !self
            .world
            .get::<NativeObjectState>(entity)
            .is_some_and(|obj| obj.spatial.steering)
        {
            return;
        }
        if weather == 0 {
            self.world.entity_mut(entity).remove::<WeatherOverride>();
        } else {
            self.world
                .entity_mut(entity)
                .insert(WeatherOverride(weather));
        }
    }

    /// The surface layer is consulted only when Steering has no forced weather.
    pub fn steering_weather(&self, guid: u64, surface: impl FnOnce() -> u16) -> u16 {
        self.handle_for_guid(guid)
            .and_then(|h| self.entity_for_handle(h))
            .and_then(|entity| self.world.get::<WeatherOverride>(entity))
            .map_or_else(surface, |v| v.0)
    }

    /// Replaces the diagnostic label of the object's native Steering component.
    pub fn set_steering_debug_identifier(&mut self, guid: u64, identifier: Vec<u8>) {
        self.touch(guid);
        let Some(entity) = self
            .handle_for_guid(guid)
            .and_then(|handle| self.entity_for_handle(handle))
        else {
            return;
        };
        if self
            .world
            .get::<NativeObjectState>(entity)
            .is_some_and(|object| object.spatial.steering)
        {
            self.world
                .entity_mut(entity)
                .insert(SteeringDebugIdentifier(identifier));
        }
    }

    /// Borrows the last assigned diagnostic label of the object's Steering component.
    pub fn steering_debug_identifier(&self, guid: u64) -> Option<&[u8]> {
        let entity = self.entity_for_handle(self.handle_for_guid(guid)?)?;
        self.world
            .get::<SteeringDebugIdentifier>(entity)
            .map(|identifier| identifier.0.as_slice())
    }

    /// Records the lot-local coordinates and floor computed for a live, detached object.
    pub fn set_dynamic_location(&mut self, handle: u32, local: [f32; 2], level: i32) -> bool {
        self.touch_handle(handle);
        let Some(dynamic) = self.dynamic.get(&handle) else {
            return false;
        };
        let Some(mut state) = self.world.get_mut::<NativeObjectState>(dynamic.entity) else {
            return false;
        };
        let Some(location) = state.location.as_mut() else {
            return false;
        };
        [location.x, location.z] = local;
        location.level = level;
        true
    }

    /// An explicit floor opening override persists across a spatial move.
    pub fn set_floor_cutout_enabled(&mut self, handle: u32, enabled: bool) {
        let Some(entity) = self.entity_for_handle(handle) else {
            return;
        };
        {
            let Some(mut object) = self.world.get_mut::<NativeObjectState>(entity) else {
                return;
            };
            let Some(location) = object.location.as_mut() else {
                return;
            };
            const DISABLED: u32 = 1 << 11;
            if (location.flags & DISABLED == 0) == enabled {
                return;
            }
            location.flags ^= DISABLED;
        }
        self.touch_handle(handle);
    }

    /// Sets bits in the Location flags of a dynamic object that has a Location.
    pub fn set_dynamic_location_flags(&mut self, handle: u32, bits: u32) -> bool {
        self.touch_handle(handle);
        let Some(dynamic) = self.dynamic.get(&handle) else {
            return false;
        };
        let Some(mut state) = self.world.get_mut::<NativeObjectState>(dynamic.entity) else {
            return false;
        };
        let Some(location) = state.location.as_mut() else {
            return false;
        };
        location.flags |= bits;
        true
    }

    /// Moves the detached Transform of an already materialized dynamic object in world space.
    pub fn set_dynamic_position(&mut self, handle: u32, position: [f32; 3]) -> bool {
        let Some(entity) = self.dynamic.get(&handle).map(|entry| entry.entity) else {
            return false;
        };
        let Some(mut transform) = self
            .get(handle)
            .and_then(NativeObjectState::world_transform)
        else {
            return false;
        };
        if !position.into_iter().all(f32::is_finite) {
            return false;
        }
        let changed = transform.position != position;
        if motion::translated(transform.position, position) {
            transform.position = position;
            if self
                .replace_subtree(handle, transform, SavedPose::root(transform))
                .is_none()
            {
                return false;
            }
        }
        if changed {
            let mut state = self
                .world
                .get_mut::<NativeObjectState>(entity)
                .expect("dynamic position");
            if let Some(location) = &mut state.location {
                location.flags &= !0x80;
            }
            self.touch_handle(handle);
        }
        true
    }

    /// Sets the rotation of an already materialized dynamic object without a
    /// parent, as the native detached Transform does: a rotation within
    /// 1/65536 of the current one in quaternion space (after aligning the
    /// sign of `w`) is not a change. The stored quaternion is the one given.
    /// Returns whether the object accepted the call and whether it turned.
    pub fn set_dynamic_rotation(&mut self, handle: u32, rotation: [f32; 4]) -> Option<bool> {
        let dynamic = self.dynamic.get(&handle)?;
        let mut transform = self
            .world
            .get::<NativeObjectState>(dynamic.entity)?
            .world_transform()?;
        if !rotation.into_iter().all(f32::is_finite) {
            return None;
        }
        if !motion::turned(transform.rotation, rotation) {
            return Some(false);
        }
        transform.rotation = rotation;
        self.replace_subtree(handle, transform, SavedPose::root(transform))?;
        Some(true)
    }

    /// Current rigid Transform pose, before converting to an affine basis.
    /// It composes the static slot frames, not an animated joint.
    /// Available on saved placements with a fully resolved static slot chain.
    pub fn saved_world_transform(&self, guid: u64) -> Option<NativeTransform> {
        let index = (self.handle_for_guid(guid)? - self.first_handle) as usize;
        self.world_poses.get(index)?.map(|pose| pose.body)
    }

    /// World rotation and translation of both loaded and runtime objects.
    /// Keep the quaternion in its original frame for the no-orientation queries.
    pub fn current_rigid_transform(&self, guid: u64) -> Option<NativeTransform> {
        if let Some(pose) = self.saved_world_transform(guid) {
            return Some(pose);
        }
        let (local, parent) = self.edit_frame(guid)?;
        Some(parent.map_or(local, |frame| frame.compose_child(local)))
    }

    /// The world pose the Transform component reports: composed through the
    /// static slot frames. It differs from [`Self::world_pose`], the shown
    /// one, only below an animated joint.
    pub fn transform_pose(&self, guid: u64) -> Option<NativeWorldPose> {
        let handle = self.handle_for_guid(guid)?;
        if let Some(object) = self.dynamic.get(&handle) {
            if let Some(slot) = self.world.get::<attachment::NativeSlotFrame>(object.entity) {
                return self.attached_effect_transform(self.get(handle)?.transform?, slot);
            }
        }
        match self.pose_for_handle(handle) {
            Some(pose) if pose.body != pose.transform => {
                Some(NativeWorldPose::from_affine(affine(pose.body)))
            }
            _ => self.world_pose(guid),
        }
    }

    /// Returns the current world pose, if the placement chain is supported.
    pub fn world_pose(&self, guid: u64) -> Option<NativeWorldPose> {
        let handle = self.handle_for_guid(guid)?;
        let index = (handle - self.first_handle) as usize;
        match self.world_poses.get(index) {
            Some(pose) => pose.map(|p| NativeWorldPose::from_affine(p.matrix)),
            None => {
                let object = self.dynamic.get(&handle)?;
                if let Some(slot) = self.world.get::<attachment::NativeSlotFrame>(object.entity) {
                    return self.attached_effect_pose(self.get(handle)?.transform?, slot);
                }
                object
                    .pose
                    .map(|pose| NativeWorldPose::from_affine(pose.matrix))
            }
        }
    }

    /// Borrows saved placements in input order, followed by dynamic objects in insertion order.
    pub fn iter(&self) -> impl Iterator<Item = &NativeObjectState> {
        self.by_handle
            .iter()
            .copied()
            .chain(self.dynamic.values().map(|object| object.entity))
            .filter_map(|entity| self.world.get(entity))
    }
}

impl NativeObjects {
    /// The objects whose handle is at least `first`, in the order of handles.
    /// A new object always gets a higher handle than all before it.
    pub fn iter_from(&self, first: u32) -> impl Iterator<Item = (u32, &NativeObjectState)> {
        let skipped = first.saturating_sub(self.first_handle) as usize;
        // Skipping in the slice keeps a look for new objects free of the old ones.
        let rest = self.by_handle.get(skipped..).unwrap_or_default();
        let saved = (first.max(self.first_handle)..).zip(rest);
        let dynamic = self.dynamic.range(first..);
        saved
            .map(|(handle, entity)| (handle, *entity))
            .chain(dynamic.map(|(handle, object)| (*handle, object.entity)))
            .filter_map(|(handle, entity)| Some((handle, self.world.get(entity)?)))
    }
}

fn reserve_native_handles(count: u32) -> Result<u32> {
    let mut next = NEXT_HANDLE
        .lock()
        .map_err(|_| anyhow::anyhow!("native object handle allocator lock was poisoned"))?;
    let first = *next;
    *next = first
        .checked_add(count)
        .context("native object handles exhausted")?;
    Ok(first)
}

fn parent_first_order(parents: &HashMap<u64, Option<u64>>) -> Result<Vec<u64>> {
    let mut validated = HashSet::with_capacity(parents.len());
    let mut pending = HashSet::new();
    let mut path = Vec::new();
    let mut ordered = Vec::with_capacity(parents.len());
    for &guid in parents.keys() {
        let mut next = Some(guid);
        while let Some(current) = next {
            if validated.contains(&current) {
                break;
            }
            ensure!(pending.insert(current), "cyclic saved object parent links");
            path.push(current);
            next = *parents
                .get(&current)
                .context("saved object parent is missing")?;
        }
        validated.extend(pending.drain());
        ordered.extend(path.drain(..).rev());
    }
    Ok(ordered)
}

fn resolve_world_poses(
    world: &World,
    entities: &[Entity],
    by_guid: &GuidMap<u32>,
    first: u32,
    parent_order: Vec<u64>,
    slots: impl IntoIterator<Item = ((u64, u32, bool), Affine)>,
) -> (Vec<Option<SavedPose>>, SavedChildren) {
    let mut by_slot = HashMap::new();
    for (key, matrix) in slots {
        by_slot
            .entry(key)
            .and_modify(|entry| *entry = None)
            .or_insert_with(|| finite_matrix(&matrix).then_some(matrix));
    }

    let index_for = |guid: u64| (by_guid[&guid] - first) as usize;
    let mut poses: Vec<Option<SavedPose>> = vec![None; entities.len()];
    let mut children = SavedChildren::new();
    for guid in parent_order {
        let index = index_for(guid);
        let object: &NativeObjectState = world.get(entities[index]).expect("native object entity");
        poses[index] = object
            .transform
            .and_then(|local| {
                let Some(parent) = local.parent else {
                    return object.world_transform().map(SavedPose::root);
                };
                // The second saved byte asks for a slot on a rig bone; the
                // first only registers the child as the slot's holder.
                let bone = parent.flags[1] != 0;
                let slot = by_slot
                    .get(&(parent.guid, parent.slot_hash, bone))?
                    .as_ref()?;
                // An unresolved ancestor can leave its own slot when its parent
                // is destroyed. Keep the static edges below it for that update.
                let pose = poses[index_for(parent.guid)].map(|holder| holder.child(slot, local));
                if pose
                    .as_ref()
                    .map_or(true, |pose| finite_matrix(&pose.matrix))
                {
                    children
                        .entry(by_guid[&parent.guid])
                        .or_default()
                        .push((by_guid[&guid], *slot));
                }
                pose
            })
            .filter(|pose| finite_matrix(&pose.matrix));
    }
    (poses, children)
}

fn finite_matrix(matrix: &Affine) -> bool {
    matrix.iter().flatten().all(|value| value.is_finite())
}

fn affine(transform: NativeTransform) -> Affine {
    let [x, y, z, w] = transform.rotation;
    let [px, py, pz] = transform.position;
    [
        [
            1.0 - 2.0 * (y * y + z * z),
            2.0 * (x * y - z * w),
            2.0 * (x * z + y * w),
            px,
        ],
        [
            2.0 * (x * y + z * w),
            1.0 - 2.0 * (x * x + z * z),
            2.0 * (y * z - x * w),
            py,
        ],
        [
            2.0 * (x * z - y * w),
            2.0 * (y * z + x * w),
            1.0 - 2.0 * (x * x + y * y),
            pz,
        ],
    ]
}

fn compose(parent: &Affine, local: &Affine) -> Affine {
    std::array::from_fn(|row| {
        std::array::from_fn(|column| {
            let value = parent[row][0] * local[0][column]
                + parent[row][1] * local[1][column]
                + parent[row][2] * local[2][column];
            if column == 3 {
                value + parent[row][3]
            } else {
                value
            }
        })
    })
}

#[cfg(test)]
mod tests {
    mod slot_links;

    use super::*;
    use std::hash::BuildHasher;

    mod route_pose;

    #[test]
    fn distinguishes_missing_objects_and_physics_for_line_of_sight() -> Result<()> {
        let mut curtain = object(17, None);
        curtain.spatial.physics_visible_for_los = Some(true);
        let mut world = NativeObjects::from_saved([curtain, object(18, None)])?;
        assert!(world.visible_for_los(17));
        assert!(world.set_visible_for_los(17, false));
        assert!(world.set_visible_for_los(17, false));
        assert!(!world.visible_for_los(17));
        assert!(world.set_visible_for_los(17, true));
        assert!(world.visible_for_los(17));
        assert!(world.set_visible_for_los(18, false));
        assert!(!world.set_visible_for_los(18, true));
        assert!(!world.visible_for_los(18));
        assert!(!world.set_visible_for_los(19, false));
        assert!(!world.visible_for_los(19));
        Ok(())
    }

    #[test]
    fn new_objects_follow_the_last_handle_seen() -> Result<()> {
        let mut world = NativeObjects::from_saved([object(17, None), object(18, None)])?;
        let from = |world: &NativeObjects, first| -> Vec<_> {
            let objects = world.iter_from(first);
            objects
                .map(|(handle, object)| (handle, object.guid))
                .collect()
        };
        let guids = |rows: &[(u32, u64)]| rows.iter().map(|row| row.1).collect::<Vec<_>>();
        let all = from(&world, 0);
        assert_eq!(guids(&all), [17, 18]);
        assert_eq!(guids(&from(&world, all[1].0)), [18]);
        let next = all[1].0 + 1;
        assert_eq!(from(&world, next), []);
        let first = world.insert_dynamic(object(19, None))?;
        let second = world.insert_dynamic(object(20, None))?;
        assert_eq!(from(&world, next), [(first, 19), (second, 20)]);
        assert!(world.remove_dynamic(first));
        assert_eq!(from(&world, next), [(second, 20)]);
        assert_eq!(from(&world, second + 1), []);
        Ok(())
    }

    #[test]
    fn lighting_dimmer_round_trips_and_notifies_even_on_an_equal_write() -> Result<()> {
        use std::sync::Arc;
        let mut light = object(17, None);
        light.lighting_dimmer = Some(1.5);
        let mut world = NativeObjects::from_saved([light, object(18, None)])?;
        let writes = Arc::new(Mutex::new(Vec::new()));
        let captured = writes.clone();
        world.observe_light_dimmer(move |owner, value| {
            captured.lock().unwrap().push((owner, value))
        });
        assert_eq!(world.light_dimmer(17), 1.5);
        world.set_light_dimmer(17, 1.5);
        world.set_light_dimmer(17, -3.0);
        world.set_light_dimmer(18, 4.0);
        world.set_light_dimmer(19, 4.0);
        assert_eq!(world.light_dimmer(17), -3.0);
        assert_eq!(world.light_dimmer(18), 0.0);
        assert_eq!(world.light_dimmer(19), 0.0);
        assert_eq!(*writes.lock().unwrap(), [(17, 1.5), (17, -3.0)]);
        Ok(())
    }

    #[test]
    fn light_color_starts_unset_and_skips_a_matching_write() -> Result<()> {
        let mut light = object(17, None);
        light.lighting_dimmer = Some(1.0);
        let mut world = NativeObjects::from_saved([light, object(18, None)])?;
        assert_eq!(world.light_color(17), Some([-1.0; 3]));
        assert!(world.set_light_color(17, [0.5, 0.25, 1.0]));
        assert!(!world.set_light_color(17, [0.5, 0.25, 1.0 + 1.0 / 131072.0]));
        assert!(world.set_light_color(17, [0.5, 0.25, 0.9]));
        assert_eq!(world.light_color(17), Some([0.5, 0.25, 0.9]));
        assert!(world.set_light_color(17, [-1.0, 0.0, 0.0]));
        assert!(world.set_light_color(17, [-1.0, 0.0, 0.0]));
        assert!(!world.set_light_color(18, [1.0; 3]));
        assert_eq!(world.light_color(18), None);
        Ok(())
    }

    #[test]
    fn only_an_effect_takes_a_color_scale() -> Result<()> {
        use effect::Effect;
        let mut world = NativeObjects::from_saved([object(17, None), object(18, None)])?;
        assert!(world.insert_effect(17, Effect::new("fx".into())));
        assert_eq!(world.set_effect_color_scale(17, [1.0, 0.5, 0.0]), Some(()));
        assert_eq!(
            world.effect(17).and_then(|fx| fx.color_scale),
            Some([1.0, 0.5, 0.0])
        );
        assert_eq!(world.set_effect_color_scale(18, [1.0; 3]), None);
        assert_eq!(world.set_effect_color_scale(19, [1.0; 3]), None);
        Ok(())
    }

    #[test]
    fn bulk_footprint_keys_preserve_sequence_for_native_lower_bound() -> Result<()> {
        use FootprintLockChange::{Add, Remove, Set};
        let mut door = object(1, None);
        door.spatial.footprint = true;
        let mut world = NativeObjects::from_saved([door])?;
        let ctx = FootprintRouteContext::default();
        assert!(!world.has_footprint_lock(1));
        assert!(world.footprint_blocks_category_one(1, ctx));
        let initial = world.revision();
        assert!(!world.change_footprint_lock(1, Remove(0, 1)));
        assert_eq!(world.revision(), initial);
        assert!(world.change_footprint_lock(1, Set(8, &[])));
        assert_ne!(world.revision(), initial);
        assert!(world.has_footprint_lock(1));
        assert!(!world.footprint_blocks_category_one(1, ctx));
        assert!(world.change_footprint_lock(1, Set(0, &[7, 2, 2])));
        assert!(!world.change_footprint_lock(1, Set(0, &[7, 2, 2])));
        assert!(!world.footprint_has_lock_key(1, 0, 7));
        assert!(!world.footprint_has_lock_key(1, 0, 2));
        assert!(!world.change_footprint_lock(1, Remove(0, 7)));
        assert!(world.change_footprint_lock(1, Add(0, 7)));
        assert!(world.footprint_has_lock_key(1, 0, 7));
        assert!(world.footprint_blocks_category_one(1, ctx));
        assert!(!world.footprint_blocks_category_one(
            1,
            FootprintRouteContext {
                keys: &[2, 7],
                ..ctx
            }
        ));
        assert!(world.change_footprint_lock(1, Set(0, &[2, 2])));
        assert!(world.change_footprint_lock(1, Remove(0, 2)));
        assert!(world.footprint_has_lock_key(1, 0, 2));
        assert!(world.change_footprint_lock(1, Set(0, &[])));
        assert!(!world.footprint_blocks_category_one(1, ctx));
        Ok(())
    }

    #[test]
    fn registered_footprint_obstacle_uses_route_credentials_and_owner_exceptions() -> Result<()> {
        use FootprintLockChange::{Add, Clear, Remove};
        let owner = 0x880f_00e0_9464_10b0;
        let mut door = object(owner, None);
        door.spatial.footprint = true;
        let mut objects = NativeObjects::from_saved([door])?;
        let context = FootprintRouteContext {
            special_key: owner,
            keys: &[0, 7],
            ignored_owners: &[],
        };
        assert_eq!(
            objects.footprint_obstacle_type(owner, -1, Some(context)),
            -1
        );
        objects.change_footprint_lock(owner, Add(0, owner));
        objects.change_footprint_lock(owner, Add(0, 7));
        assert_eq!(objects.footprint_obstacle_type(owner, 4, None), 4);
        assert_eq!(objects.footprint_obstacle_type(owner, 4, Some(context)), 0);
        assert_eq!(
            objects.footprint_obstacle_type(owner, 4, Some(Default::default())),
            6
        );
        objects.change_footprint_lock(owner, Add(1, 0));
        assert_eq!(objects.footprint_obstacle_type(owner, 4, Some(context)), 0);
        objects.change_footprint_lock(owner, Add(1, 7));
        assert_eq!(objects.footprint_obstacle_type(owner, 4, Some(context)), 6);
        assert_eq!(
            objects.footprint_obstacle_type(
                owner,
                4,
                Some(FootprintRouteContext {
                    ignored_owners: &[owner],
                    ..context
                })
            ),
            0
        );
        objects.change_footprint_lock(owner, Remove(1, 7));
        objects.change_footprint_lock(owner, Add(0, 0));
        assert_eq!(objects.footprint_obstacle_type(owner, 4, Some(context)), 6);
        objects.change_footprint_lock(owner, Clear);
        assert_eq!(objects.footprint_obstacle_type(owner, 4, Some(context)), 4);
        Ok(())
    }

    #[test]
    fn set_model_compares_with_the_model_component_key() -> Result<()> {
        use appearance::Appearance;
        let key = |instance| Tgi {
            type_id: 0x0166_1233,
            group: 1,
            instance,
        };
        let mut world = NativeObjects::from_saved([object(1, None), object(2, None)])?;
        world.restore_appearance(
            1,
            Appearance {
                model_source: Some(key(5)),
                bounds_source: None,
                ..Appearance::from_catalog(true, true)
            },
        );
        world.restore_appearance(2, Appearance::from_catalog(false, true));
        let proxy = |instance| Tgi {
            type_id: 0x7368_84f1,
            ..key(instance)
        };
        assert_eq!(
            world.set_model_source(1, key(5), Some(proxy(5))),
            Some(false)
        );
        assert_eq!(world.model_bounds_source(1), None);
        assert_eq!(
            world.set_model_source(1, key(6), Some(proxy(6))),
            Some(true)
        );
        assert_eq!(world.saved_model_source(1), Some(key(6)));
        assert_eq!(world.model_bounds_source(1), Some(proxy(6)));
        // Unreadable bounds keep the previous ones.
        assert_eq!(world.set_model_source(1, key(7), None), Some(true));
        assert_eq!(world.saved_model_source(1), Some(key(7)));
        assert_eq!(world.model_bounds_source(1), Some(proxy(6)));
        assert_eq!(world.set_model_source(2, key(6), None), None);
        assert_eq!(world.set_model_source(3, key(6), None), None);
        Ok(())
    }

    #[test]
    fn scene_messages_reuse_the_created_model_and_detach_in_fifo_order() -> Result<()> {
        use appearance::Appearance;
        let mut world = NativeObjects::from_saved([object(1, None)])?;
        let handle = world.insert_dynamic(object(2, None))?;
        let appearance = Appearance::from_catalog(true, false);
        world.restore_appearance(1, appearance);
        world.restore_appearance(2, appearance);
        assert!(world.model_draw_state(1).unwrap().in_default_scene);
        assert!(!world.model_draw_state(2).unwrap().in_default_scene);
        assert!(!world.configure_dynamic_receivers(
            world.handle_for_guid(1).unwrap(),
            true,
            true,
            true,
            true
        ));
        assert!(world.configure_dynamic_receivers(handle, true, false, true, true));
        assert_eq!(
            world.get(handle).unwrap().spatial.physics_visible_for_los,
            Some(true)
        );
        let object = world.get(handle).unwrap();
        assert!(object.audio && object.spatial.tree && !object.spatial.effect);
        assert!(world.queue_model_scene_entry(2));
        assert!(!world.model_draw_state(2).unwrap().in_default_scene);
        world.advance_material_blends(0.);
        assert!(world.model_draw_state(2).unwrap().in_default_scene);
        assert!(world.queue_model_scene_entry(2));
        assert!(world.queue_model_scene_exit(2));
        world.advance_material_blends(0.);
        let draw = world.model_draw_state(2).unwrap();
        assert!(!draw.in_default_scene);
        assert_eq!(draw.revision, 3);
        assert!(world.queue_model_scene_entry(2));
        world.advance_material_blends(0.);
        assert!(world.model_draw_state(2).unwrap().in_default_scene);
        assert_eq!(world.handle_for_guid(2), Some(handle));
        Ok(())
    }

    #[test]
    fn color_tint_preserves_alpha_and_queues_only_changed_packed_colors() -> Result<()> {
        use appearance::{Appearance, ColorMessage, Command};
        let mut world = NativeObjects::from_saved([object(1, None), object(2, Some(1))])?;
        world.restore_appearance(1, Appearance::from_saved(Some(0), Some((0, 0x8000_ff00))));
        world.restore_appearance(2, Appearance::from_catalog(false, false));
        let tint = |rgb| Command::ColorTint {
            rgb,
            duration: 0.,
            explicit: false,
        };
        for owner in [1, 2, 3] {
            let change = world.update_appearance(owner, tint([0., 1., 0.]));
            assert_eq!(change, Default::default());
        }
        assert!(world.material_messages.is_empty());
        let change = world.update_appearance(1, tint([1.1, 0.5, -0.1]));
        assert_eq!(
            change.tint,
            Some(ColorMessage {
                start_argb: 0x8000_0000,
                target_argb: 0x80ff_8000,
                duration: 0.,
                force: false
            })
        );
        assert_eq!(world.visual_argb(1), Some(0x80ff_8000));
        assert_eq!(world.scene_argb(1), Some(0x8000_ff00));
        world.advance_material_blends(0.);
        assert_eq!(world.scene_argb(1), Some(0x80ff_8000));
        assert_eq!(world.model_draw_state(1).unwrap().revision, 1);
        assert_eq!(world.scene_argb(2), None);
        Ok(())
    }

    #[test]
    fn a_transparent_parent_hides_its_children_only_when_it_passes_the_fade_on() -> Result<()> {
        use appearance::{Appearance, Command};
        let objects = [object(1, None), object(2, Some(1)), object(3, Some(2))];
        let mut world = NativeObjects::from_saved(objects)?;
        for owner in [1, 2, 3] {
            world.restore_appearance(owner, Appearance::from_catalog(true, true));
        }
        let fade = |world: &mut NativeObjects, owner, target| {
            let duration = 0.;
            world.update_appearance(owner, Command::Opacity { target, duration });
            world.advance_material_blends(0.);
        };
        let transparent =
            |world: &NativeObjects| [1, 2, 3].map(|owner| world.is_transparent(owner));
        fade(&mut world, 1, 0.);
        assert_eq!(transparent(&world), [true, false, false]);
        world.propagate_fade(1, true);
        // The second link does not pass a fade on, so the third model stays.
        assert_eq!(transparent(&world), [true, true, false]);
        world.propagate_fade(2, true);
        assert_eq!(transparent(&world), [true; 3]);
        // The never-fade flag keeps a model opaque, but not one at zero.
        world.set_never_fade(1, true);
        assert_eq!(transparent(&world), [true; 3]);
        fade(&mut world, 1, 1. / 255.);
        assert_eq!(transparent(&world), [false; 3]);
        assert_eq!(world.model_opacity(99), None);
        assert!(!world.is_transparent(99));
        Ok(())
    }

    #[test]
    fn explicit_opacity_restarts_even_if_the_packed_target_matches() -> Result<()> {
        use appearance::{Appearance, Command, OpacityMessage};
        let mut world = NativeObjects::from_saved([object(1, None)])?;
        world.restore_appearance(1, Appearance::from_saved(Some(0), Some((0, 0xff12_3456))));
        let fade = |duration| Command::OpacityTransition {
            start: 0.,
            duration,
            target: 1.,
        };
        assert_eq!(world.update_appearance(1, fade(2.)).opacity_start, Some(0));
        assert_eq!(world.visual_argb(1), Some(0xff12_3456));
        world.advance_material_blends(0.);
        assert_eq!(
            world.model_draw_state(1).unwrap().opacity,
            Some(OpacityMessage {
                duration: 2.,
                force: true,
                start_argb: 0x0012_3456,
                target_argb: 0xff12_3456,
            })
        );
        assert_eq!(world.scene_argb(1), Some(0x0012_3456));
        world.advance_material_blends(1.);
        assert_eq!(world.scene_argb(1), Some(0x8012_3456));
        world.update_appearance(1, fade(2.));
        world.advance_material_blends(0.);
        assert_eq!(world.scene_argb(1), Some(0x0012_3456));
        world.update_appearance(1, fade(0.));
        world.advance_material_blends(0.);
        assert_eq!(world.scene_argb(1), Some(0xff12_3456));
        Ok(())
    }

    #[test]
    fn color_tint_retargets_from_the_current_scene_color_and_keeps_opacity() -> Result<()> {
        use appearance::{Appearance, Command};
        let mut world = NativeObjects::from_saved([object(1, None)])?;
        world.restore_appearance(1, Appearance::from_saved(Some(0), Some((0, 0xff00_0000))));
        let tint = |rgb, duration, explicit| Command::ColorTint {
            rgb,
            duration,
            explicit,
        };
        world.update_appearance(1, tint([1., 0., 0.], 2., false));
        world.update_appearance(
            1,
            Command::Opacity {
                target: 0.,
                duration: 4.,
            },
        );
        world.advance_material_blends(1.);
        assert_eq!(world.scene_argb(1), Some(0xbf80_0000));
        world.update_appearance(1, tint([0., 0., 1.], 1., false));
        world.advance_material_blends(0.5);
        assert_eq!(world.scene_argb(1), Some(0x9f40_0080));
        world.advance_material_blends(0.5);
        assert_eq!(world.scene_argb(1), Some(0x8000_00ff));
        world.advance_material_blends(2.);
        assert_eq!(world.scene_argb(1), Some(0x0000_00ff));
        let changed = world
            .update_appearance(1, tint([0., 1., 0.], 1., true))
            .tint
            .unwrap();
        assert!(changed.force);
        assert_eq!(changed.start_argb, changed.target_argb);
        world.advance_material_blends(0.);
        assert_eq!(world.scene_argb(1), Some(0x0000_ff00));
        world.advance_material_blends(2.);
        assert_eq!(world.scene_argb(1), Some(0x0000_ff00));
        Ok(())
    }

    #[test]
    fn color_tint_obeys_scene_thresholds_and_expires_with_the_model() -> Result<()> {
        use appearance::{Appearance, Command};
        let mut world = NativeObjects::from_saved([object(1, None)])?;
        let appearance = Appearance::from_saved(Some(0), Some((0, 0xff00_0000)));
        world.restore_appearance(1, appearance);
        let tint = |rgb, duration| Command::ColorTint {
            rgb,
            duration,
            explicit: false,
        };
        world.update_appearance(1, tint([1., 0., 0.], 0.01));
        world.advance_material_blends(0.);
        assert_eq!(world.scene_argb(1), Some(0xff00_0000));
        world.advance_material_blends(0.00998);
        assert_eq!(world.scene_argb(1), Some(0xffff_0000));
        world.update_appearance(1, tint([1., 1., 253. / 255.], 0.009));
        world.advance_material_blends(0.);
        assert_eq!(world.visual_argb(1), Some(0xffff_fffd));
        assert_eq!(world.scene_argb(1), Some(u32::MAX));
        world.update_appearance(1, tint([0., 1., 0.], 0.));
        assert!(world.remove_saved_leaf(world.handle_for_guid(1).unwrap()));
        world.insert_dynamic(object(1, None))?;
        world.restore_appearance(1, appearance);
        world.advance_material_blends(1.);
        assert_eq!(world.scene_argb(1), Some(0xff00_0000));
        assert_eq!(world.model_draw_state(1).unwrap().revision, 0);
        Ok(())
    }

    #[test]
    fn scratch_object_rebuilds_only_the_requested_model_even_on_repeat() -> Result<()> {
        use appearance::{Appearance, FROSTED_GLASS, SCRATCH_FIXUP};
        let mut world = NativeObjects::from_saved([object(1, None), object(2, Some(1))])?;
        for guid in [1, 2] {
            world.restore_appearance(guid, Appearance::from_catalog(true, true));
        }
        assert!(world.set_visual_fixup(1, FROSTED_GLASS, vec![], false));
        world.queue_scratch_object(1, true);
        world.queue_scratch_object(1, true);
        assert!(world
            .model_draw_state(1)
            .unwrap()
            .scratch_overlay()
            .is_none());
        world.advance_material_blends(0.);
        let draw = world.model_draw_state(1).unwrap();
        assert_eq!(draw.revision, 3);
        assert_eq!(draw.visual_overrides.len(), 2);
        assert!(draw.visual_overrides.contains_key(&SCRATCH_FIXUP));
        let [diffuse, specular] = draw.scratch_overlay().unwrap();
        assert_eq!(
            [diffuse.parameter, specular.parameter],
            [0x4837_2e62, 0x31fd_8f0a]
        );
        assert_ne!(diffuse.texture, specular.texture);
        assert_eq!(world.model_draw_state(2).unwrap().revision, 0);

        assert!(world.reset_visual_overrides(1));
        let draw = world.model_draw_state(1).unwrap();
        assert_eq!(draw.scratch_overlay(), Some([diffuse, specular]));
        assert!(!draw.visual_overrides.contains_key(&FROSTED_GLASS));
        assert!(world.set_visual_fixup(1, FROSTED_GLASS, vec![], false));
        for enabled in [false, true, false, false] {
            world.queue_scratch_object(1, enabled);
        }
        world.advance_material_blends(0.);
        let draw = world.model_draw_state(1).unwrap();
        assert_eq!(draw.revision, 9);
        assert!(draw.scratch_overlay().is_none());
        assert!(draw.visual_overrides.contains_key(&FROSTED_GLASS));
        Ok(())
    }

    #[test]
    fn scratch_object_requires_visual_state_and_a_surviving_model() -> Result<()> {
        use appearance::Appearance;
        let mut world = NativeObjects::from_saved((1..=3).map(|id| object(id, None)))?;
        world.restore_appearance(1, Appearance::from_catalog(true, false));
        world.restore_appearance(2, Appearance::from_catalog(false, true));
        world.restore_appearance(3, Appearance::from_catalog(true, true));
        for guid in [1, 2, 3, 4] {
            world.queue_scratch_object(guid, true);
        }
        assert!(world.remove_saved_leaf(world.handle_for_guid(3).unwrap()));
        world.insert_dynamic(object(3, None))?;
        world.restore_appearance(3, Appearance::from_catalog(true, true));
        world.advance_material_blends(0.);
        assert_eq!(world.model_draw_state(1).unwrap().revision, 0);
        assert!(world.model_draw_state(2).is_none());
        assert_eq!(world.model_draw_state(3).unwrap().revision, 0);
        Ok(())
    }

    #[test]
    fn scene_entry_expires_with_the_original_entity() -> Result<()> {
        use appearance::Appearance;
        let mut world = NativeObjects::from_saved([object(1, None)])?;
        assert!(!world.queue_model_scene_entry(1));
        let appearance = Appearance::from_catalog(true, true);
        world.restore_appearance(1, appearance);
        assert!(world.queue_model_scene_entry(1));
        let handle = world.handle_for_guid(1).unwrap();
        assert!(world.remove_saved_leaf(handle));
        world.insert_dynamic(object(1, None))?;
        world.restore_appearance(1, appearance);
        world.advance_material_blends(0.);
        assert_eq!(world.model_draw_state(1).unwrap().revision, 0);
        Ok(())
    }

    #[test]
    fn scene_pump_delivers_city_hall_blend_and_publishes_dirty_weight() -> Result<()> {
        use appearance::{Appearance, Command};
        let guid = 0x2a9e0050b9d0a980;
        let default = 0x2ea8fb98;
        let mut world = NativeObjects::from_saved([object(guid, None)])?;
        world.restore_appearance(
            guid,
            Appearance::from_saved(Some(default), Some((0, u32::MAX))),
        );
        for duration in [1., 0.] {
            let change = world.update_appearance(
                guid,
                Command::Material {
                    name: default,
                    duration,
                    transition: true,
                },
            );
            assert!(!change.material);
        }
        assert_eq!(world.model_draw_state(guid).unwrap().blend_weight, None);
        world.advance_material_blends(0.005);
        assert_eq!(
            world.model_draw_state(guid).unwrap().blend_weight,
            Some(0.5)
        );
        world.advance_material_blends(0.005);
        let draw = world.model_draw_state(guid).unwrap();
        assert_eq!((draw.blend_weight, draw.revision), (Some(1.), 2));
        world.advance_material_blends(1.);
        assert_eq!(world.model_draw_state(guid).unwrap().revision, 2);
        Ok(())
    }

    #[test]
    fn a_restored_look_is_drawn_although_a_script_selects_it_again() -> Result<()> {
        use appearance::{Appearance, CatalogMaterials, Command};
        use oh_formats::rcol::{mlod::GeometryVariant, MaterialVariant};
        let base = GeometryVariant {
            lod: Tgi {
                type_id: 0x01d1_0f34,
                group: 0,
                instance: 1,
            },
            name: 0,
            group: 0,
            indices: vec![0, 1, 2],
        };
        let hidden = GeometryVariant {
            name: 5,
            indices: Vec::new(),
            ..base.clone()
        };
        let burnt = MaterialVariant {
            lod: base.lod,
            group: 0,
            name: 7,
            material: base.lod,
            textures: Vec::new(),
        };
        let mut world = NativeObjects::from_saved([1, 2, 3, 4].map(|guid| object(guid, None)))?;
        for (guid, material, name) in [(1, 0, 5), (2, 0, 0), (3, 7, 0), (4, 7, 5)] {
            world.restore_appearance(
                guid,
                Appearance::from_saved(Some(material), Some((name, u32::MAX))),
            );
            world.bind_catalog_materials(
                guid,
                CatalogMaterials {
                    materials: vec![burnt.clone()].into(),
                    geometry: vec![hidden.clone()].into(),
                    base_geometry: vec![base.clone()].into(),
                },
            );
        }
        assert_eq!(world.saved_look_owners(), [1, 3, 4]);
        let again = || Command::Material {
            name: 7,
            duration: 0.,
            transition: false,
        };
        assert!(!world.update_appearance(1, Command::Geometry(5)).geometry);
        assert!(!world.update_appearance(3, again()).material);
        for guid in 1..=4 {
            world.queue_saved_look(guid);
        }
        world.advance_material_blends(0.);
        let drawn = |guid| {
            let state = world.model_draw_state(guid).unwrap();
            (state.bound_materials.len(), state.bound_geometry.as_slice())
        };
        let hidden = std::slice::from_ref(&hidden);
        assert_eq!(drawn(1), (0, hidden));
        assert_eq!(drawn(2), (0, [].as_slice()));
        assert_eq!(drawn(3), (1, [].as_slice()));
        assert_eq!(drawn(4), (1, hidden));
        // A copy draws the same material and the geometry of the catalog.
        world.copy_model_components(4, 2);
        assert!(!world.update_appearance(2, again()).material);
        world.advance_material_blends(0.);
        let copy = world.model_draw_state(2).unwrap();
        assert_eq!(copy.bound_materials, [burnt]);
        assert!(copy.bound_geometry.is_empty());
        Ok(())
    }

    #[test]
    fn direct_material_needs_no_texture_override_for_an_unknown_name() -> Result<()> {
        use appearance::{Appearance, CatalogMaterials, Command};
        let guid = 46;
        let mut world = NativeObjects::from_saved([object(guid, None)])?;
        world.restore_appearance(guid, Appearance::from_catalog(true, true));
        world.bind_catalog_materials(
            guid,
            CatalogMaterials {
                materials: vec![].into(),
                geometry: vec![].into(),
                base_geometry: vec![].into(),
            },
        );
        let name = 32;
        assert!(world.can_bind_material(guid, name, |_| panic!("direct MATD")));
        let change = world.update_appearance(
            guid,
            Command::Material {
                name,
                transition: true,
                duration: 0.,
            },
        );
        assert!(change.material);
        world.advance_material_blends(0.01);
        let draw = world.model_draw_state(guid).unwrap();
        assert!(draw.bound_materials.is_empty());
        assert_eq!(draw.blend_weight, Some(1.));
        Ok(())
    }

    #[test]
    fn named_material_falls_back_to_each_mesh_base_after_a_previous_selection() -> Result<()> {
        use appearance::{Appearance, CatalogMaterials, Command};
        use oh_formats::rcol::{MaterialVariant, TextureBinding, DIFFUSE_MAP};

        let guid = 45;
        let key = |instance| Tgi {
            type_id: 1,
            group: 0,
            instance,
        };
        let variant = |lod, group, name, id| MaterialVariant {
            lod: key(lod),
            group,
            name,
            material: key(id),
            textures: vec![TextureBinding {
                parameter: DIFFUSE_MAP,
                texture: key(id),
            }],
        };
        let mut world = NativeObjects::from_saved([object(guid, None)])?;
        world.restore_appearance(guid, Appearance::from_catalog(true, true));
        let first = variant(1, 0, 7, 11);
        let other = variant(1, 1, 7, 12);
        let far = variant(2, 0, 7, 13);
        let burnt = variant(1, 1, 9, 14);
        let command = |name| Command::Material {
            name,
            transition: true,
            duration: 0.,
        };
        assert!(!world.can_bind_material(guid, 7, |_| true));
        world.bind_catalog_materials(
            guid,
            CatalogMaterials {
                materials: vec![
                    first.clone(),
                    other.clone(),
                    far.clone(),
                    burnt.clone(),
                    variant(1, 0, 7, 99),
                    variant(1, 0, 0, 100),
                ]
                .into(),
                geometry: vec![].into(),
                base_geometry: vec![].into(),
            },
        );
        assert!(!world.can_bind_material(guid, 7, |tex| tex != key(12)));
        assert!(world.can_bind_material(guid, 7, |tex| tex.instance < 90));
        world.update_appearance(guid, command(7));
        world.advance_material_blends(0.01);
        assert_eq!(
            world.model_draw_state(guid).unwrap().bound_materials,
            [first, other, far]
        );
        world.update_appearance(guid, command(9));
        world.advance_material_blends(0.01);
        assert_eq!(
            world.model_draw_state(guid).unwrap().bound_materials,
            [burnt]
        );
        for fallback in [99, 0] {
            assert!(world.can_bind_material(guid, fallback, |_| panic!("base is already loaded")));
            world.update_appearance(guid, command(fallback));
            world.advance_material_blends(0.01);
            assert!(world
                .model_draw_state(guid)
                .unwrap()
                .bound_materials
                .is_empty());
            world.update_appearance(guid, command(9));
            world.advance_material_blends(0.01);
        }
        Ok(())
    }

    #[test]
    fn catalog_draw_queue_binds_selected_triangles_and_shader_textures() -> Result<()> {
        use appearance::{Appearance, CatalogMaterials, Command};
        use oh_formats::rcol::{mlod::GeometryVariant, MaterialVariant, TextureBinding};
        let guid = 41;
        let tex = Tgi {
            type_id: 1,
            group: 0,
            instance: 9,
        };
        let material = MaterialVariant {
            lod: tex,
            name: 7,
            group: 0,
            material: Tgi { type_id: 2, ..tex },
            textures: vec![TextureBinding {
                parameter: oh_formats::rcol::DIFFUSE_MAP,
                texture: tex,
            }],
        };
        let geometry = GeometryVariant {
            lod: tex,
            name: 5,
            group: 0,
            indices: vec![3, 2, 1],
        };
        let mut world = NativeObjects::from_saved([object(guid, None)])?;
        world.restore_appearance(guid, Appearance::from_catalog(true, true));
        let base = GeometryVariant {
            name: 0,
            indices: vec![1, 2, 3],
            ..geometry.clone()
        };
        world.bind_catalog_materials(
            guid,
            CatalogMaterials {
                materials: vec![material.clone()].into(),
                geometry: vec![geometry.clone()].into(),
                base_geometry: vec![base.clone()].into(),
            },
        );
        assert!(world.can_bind_geometry(guid, 5));
        assert!(world.can_bind_geometry(guid, 77));
        assert!(!world.can_bind_material(guid, 7, |_| false));
        assert!(world.can_bind_material(guid, 7, |key| key == tex));
        world.update_appearance(guid, Command::Geometry(5));
        world.update_appearance(
            guid,
            Command::Material {
                name: 7,
                transition: true,
                duration: 0.,
            },
        );
        let opacity = world.update_appearance(
            guid,
            Command::Opacity {
                target: 1.,
                duration: 0.,
            },
        );
        assert_eq!(opacity.opacity, None);
        assert!(world
            .model_draw_state(guid)
            .unwrap()
            .bound_geometry
            .is_empty());
        world.advance_material_blends(0.01);
        let draw = world.model_draw_state(guid).unwrap();
        assert_eq!(draw.bound_geometry, [geometry]);
        assert_eq!(draw.bound_materials, [material]);
        assert_eq!(draw.blend_weight, Some(1.));
        world.update_appearance(guid, Command::Geometry(77));
        world.advance_material_blends(0.);
        assert_eq!(world.model_draw_state(guid).unwrap().bound_geometry, [base]);
        let fade = world.update_appearance(
            guid,
            Command::Opacity {
                target: 0.5,
                duration: 2.,
            },
        );
        assert_eq!(fade.opacity, Some(2.));
        assert_eq!(world.model_draw_state(guid).unwrap().opacity, None);
        world.advance_material_blends(0.);
        assert_eq!(
            world.model_draw_state(guid).unwrap().opacity,
            Some(super::appearance::OpacityMessage {
                duration: 2.,
                force: false,
                start_argb: 0x00ff_ffff,
                target_argb: 0x80ff_ffff,
            })
        );
        // A new model cannot use the old LOD's triangles or material table.
        let new_key = Tgi {
            type_id: 0x0166_1233,
            ..tex
        };
        assert_eq!(world.set_model_source(guid, new_key, None), Some(true));
        assert!(world.catalog_bindings(guid).is_none());
        assert!(!world.can_bind_material(guid, 7, |_| true));
        let draw = world.model_draw_state(guid).unwrap();
        assert!(draw.bound_materials.is_empty());
        assert!(draw.bound_geometry.is_empty());
        assert!(draw.opacity.is_some());
        Ok(())
    }

    #[test]
    fn snow_reaches_children_only_when_the_aggregate_changes() -> Result<()> {
        use super::appearance::Appearance;
        let mut world = NativeObjects::from_saved([object(1, None), object(2, Some(1))])?;
        for guid in [1, 2] {
            world.restore_appearance(guid, Appearance::from_catalog(true, true));
        }
        world.restore_snow_reasons(1, Some(false), false);
        assert_eq!(world.set_leaf_snow(1, false, true), Some(true));
        assert_eq!(world.set_leaf_snow(1, false, true), Some(false));
        assert_eq!(world.snow_blocked(1), Some(true));
        // The child keeps its own catalog reason and takes the parent's aggregate.
        assert_eq!(
            world.inherit_parent_snow(2, Some(false), true, true),
            Some(true)
        );
        assert_eq!(world.snow_blocked(2), Some(true));
        assert_eq!(world.set_leaf_snow(1, true, true), Some(true));
        assert_eq!(
            world.inherit_parent_snow(2, Some(true), false, true),
            Some(false)
        );
        assert_eq!(world.snow_blocked(2), Some(true));
        assert_eq!(
            world.inherit_parent_snow(2, Some(false), false, true),
            Some(true)
        );
        assert_eq!(world.snow_blocked(2), Some(false));
        // An effect child keeps the catalog reason it already has.
        assert_eq!(world.inherit_parent_snow(2, None, true, true), Some(true));
        assert_eq!(world.inherit_parent_snow(2, None, false, true), Some(true));
        world.exclude_snow_scene(2);
        assert_eq!(
            world.inherit_parent_snow(2, Some(false), true, true),
            Some(false)
        );
        assert_eq!(world.snow_blocked(9), None);
        Ok(())
    }

    #[test]
    fn a_ghost_state_is_kept_in_visual_state() -> Result<()> {
        use super::appearance::Appearance;
        let mut world = NativeObjects::from_saved([object(5, None), object(6, None)])?;
        world.restore_appearance(5, Appearance::from_catalog(true, true));
        world.restore_appearance(6, Appearance::from_catalog(true, false));
        assert!(world.set_ghost_state(5, 23, 0x2010));
        assert!(!world.set_ghost_state(6, 23, 0x2010));
        assert_eq!(world.ghost_state(5), Some([23, 0x2010]));
        assert_eq!(world.ghost_state(6), None);
        Ok(())
    }

    #[test]
    fn suppressing_the_model_keeps_other_visibility_gates_open() -> Result<()> {
        use appearance::Appearance;
        let mut world = NativeObjects::from_saved([object(1, None), object(2, Some(1))])?;
        world.restore_appearance(
            1,
            Appearance::from_catalog(true, true).with_saved_visibility(0x8811),
        );
        world.restore_appearance(2, Appearance::from_catalog(true, true));
        assert!(world.model_draw_state(1).unwrap().do_not_draw);
        assert_eq!(world.set_model_suppressed(1, false), Some(true));
        assert_eq!(world.set_model_suppressed(1, false), Some(false));
        assert!(world.model_draw_state(1).unwrap().do_not_draw);
        world.advance_material_blends(0.);
        assert!(!world.model_draw_state(1).unwrap().do_not_draw);
        world.set_model_suppressed(1, true);
        world.set_on_active_lot(1, true);
        world.advance_material_blends(0.);
        assert!(world.model_draw_state(1).unwrap().do_not_draw);
        assert!(!world.object_hidden(1));
        assert!(!world.model_draw_state(2).unwrap().hidden);
        assert!(!world.model_draw_state(2).unwrap().do_not_draw);
        assert_eq!(world.set_model_suppressed(22, true), None);
        Ok(())
    }

    #[test]
    fn the_active_lot_bit_lives_in_visual_state() -> Result<()> {
        use super::appearance::Appearance;
        let mut world = NativeObjects::from_saved([object(5, None), object(6, None)])?;
        world.restore_appearance(5, Appearance::from_catalog(true, true));
        world.restore_appearance(6, Appearance::from_catalog(true, false));
        assert_eq!(world.on_active_lot(5), Some(false));
        assert_eq!(world.set_on_active_lot(5, true), Some(true));
        assert_eq!(world.set_on_active_lot(5, true), Some(false));
        assert_eq!(world.on_active_lot(5), Some(true));
        assert_eq!(world.set_on_active_lot(6, true), None);
        assert_eq!(world.set_on_active_lot(7, true), None);
        Ok(())
    }

    #[test]
    fn alien_and_tan_fixups_are_stored_on_the_model() -> Result<()> {
        use super::appearance::{Appearance, ALIEN_FIXUP, FROSTED_GLASS, TAN_FIXUP};
        let owner = 78;
        let mut world = NativeObjects::from_saved([object(owner, None)])?;
        assert!(!world.set_visual_fixup(owner, ALIEN_FIXUP, vec![], false));
        world.restore_appearance(owner, Appearance::from_catalog(true, true));
        assert!(world.set_visual_fixup(owner, ALIEN_FIXUP, vec![], false));
        assert!(world.set_visual_fixup(owner, TAN_FIXUP, vec![0.5; 9], true));
        assert!(world.set_visual_fixup(owner, TAN_FIXUP, vec![0.25; 9], true));
        assert!(world.set_visual_fixup(owner, FROSTED_GLASS, vec![], false));
        let draw = world.model_draw_state(owner).unwrap();
        assert!(draw.tan_fixup_female);
        assert_eq!(
            draw.visual_overrides.iter().collect::<Vec<_>>(),
            [
                (&ALIEN_FIXUP, &vec![]),
                (&FROSTED_GLASS, &vec![]),
                (&TAN_FIXUP, &vec![0.25; 9])
            ]
        );
        assert!(world.remove_visual_override(owner, 6));
        assert!(world.remove_visual_override(owner, 8));
        assert!(world.remove_visual_override(owner, 10));
        assert!(world
            .model_draw_state(owner)
            .unwrap()
            .visual_overrides
            .is_empty());
        Ok(())
    }

    #[test]
    fn vehicle_visual_commands_update_the_selected_model_properties() -> Result<()> {
        use super::appearance::{Appearance, ModelDrawState};
        let owner = 77;
        let mut world = NativeObjects::from_saved([object(owner, None)])?;
        assert!(!world.remove_visual_override(owner, 8));
        world.restore_appearance(owner, Appearance::from_catalog(true, true));
        let entity = world
            .entity_for_handle(world.handle_for_guid(owner).unwrap())
            .unwrap();
        {
            let mut draw = world.world.get_mut::<ModelDrawState>(entity).unwrap();
            draw.visual_overrides.insert(0x0d64_6e03, vec![]);
            draw.visual_overrides.insert(0x2463_ae7d, vec![2.]);
        }
        world.propagate_fade(owner, true);
        world.propagate_fade(owner, true);
        assert_eq!(world.model_draw_state(owner).unwrap().revision, 1);
        assert!(world.set_never_fade(owner, true));
        assert!(!world.set_never_fade(owner, true));
        assert!(world.model_draw_state(owner).unwrap().never_fade);
        assert!(world.set_never_fade(owner, false));
        assert_eq!(world.model_draw_state(owner).unwrap().revision, 3);
        assert!(!world.set_never_fade(owner + 1, true));
        assert!(world.remove_visual_override(owner, 8));
        assert!(!world.restore_snow_reasons(owner, Some(false), false));
        world.set_leaf_snow(owner, false, true);
        let draw = world.model_draw_state(owner).unwrap();
        assert!(draw.propagate_fade);
        assert_eq!(
            draw.visual_overrides.keys().copied().collect::<Vec<_>>(),
            [0x2463_ae7d]
        );
        assert_eq!(draw.shader_switches.get(&0x7bfe_f7db), Some(&true));
        assert_eq!(draw.shader_switches.get(&0x38dd_71a4), Some(&true));
        assert!(world.restore_snow_reasons(owner, Some(false), true));
        world.set_leaf_snow(owner, true, true);
        assert_eq!(
            world
                .model_draw_state(owner)
                .unwrap()
                .shader_switches
                .get(&0x7bfe_f7db),
            Some(&true)
        );
        // Without a definition the loaded catalog reason stays.
        assert!(world.restore_snow_reasons(owner, Some(true), false));
        assert!(world.restore_snow_reasons(owner, None, false));
        assert!(!world.restore_snow_reasons(owner, Some(false), false));
        world.set_leaf_snow(owner, false, true);
        world.set_leaf_snow(owner, true, true);
        assert_eq!(
            world
                .model_draw_state(owner)
                .unwrap()
                .shader_switches
                .get(&0x7bfe_f7db),
            Some(&false)
        );
        Ok(())
    }

    #[test]
    fn drop_shadow_requests_need_a_model_component() -> Result<()> {
        let mut modeled = object(1, None);
        modeled.spatial.model = true;
        let mut world = NativeObjects::from_saved([modeled, object(2, None)])?;
        assert_eq!(world.drop_shadow(1), None);
        assert!(world.set_drop_shadow(1, false));
        assert_eq!(world.drop_shadow(1), Some(false));
        assert!(world.set_drop_shadow(1, true));
        assert_eq!(world.drop_shadow(1), Some(true));
        assert!(!world.set_drop_shadow(2, false));
        assert!(!world.set_drop_shadow(9, false));
        assert_eq!(world.drop_shadow(2), None);
        Ok(())
    }

    #[test]
    fn dynamic_footprints_are_stored_in_the_owner_frame() -> Result<()> {
        use super::DynamicFootprintKind::{Discourage, Private};

        let half = std::f32::consts::FRAC_1_SQRT_2;
        let mut owner = object(1, None);
        owner.transform.as_mut().unwrap().rotation = [0.0, half, 0.0, half];
        let mut plain = object(2, None);
        plain.spatial.footprint = false;
        owner.spatial.footprint = true;
        let mut world = NativeObjects::from_saved([owner, plain])?;
        let discourage = Discourage {
            high_impassable: true,
            placement: false,
        };
        // Owner at (1, 2, 3) turned a quarter about Y: local +Z points to world +X.
        let square = [
            [2.0, 0.0, 3.0],
            [1.0, 0.0, 4.0],
            [0.0, 0.0, 3.0],
            [1.0, 0.0, 2.0],
        ];
        assert!(!world.add_dynamic_footprint(1, discourage, &square[..2], None));
        assert!(!world.add_dynamic_footprint(9, discourage, &square, None));
        assert!(!world.add_dynamic_footprint(2, discourage, &square, None));
        assert!(world.add_dynamic_footprint(2, Private, &square, None));
        assert!(world.add_dynamic_footprint(1, discourage, &square, Some(-1)));
        let contour = world.dynamic_footprint(1, false).context("contour")?;
        assert_eq!((contour.kind, contour.level_offset), (discourage, Some(-1)));
        let expected = [[0.0, 1.0], [-1.0, 0.0], [0.0, -1.0], [1.0, 0.0]];
        for (point, expected) in contour.points.iter().zip(expected) {
            assert!(
                point
                    .iter()
                    .zip(expected)
                    .all(|(a, b)| (a - b).abs() < 1e-5),
                "{point:?}"
            );
        }
        assert!(world.dynamic_footprint(1, true).is_none());
        assert_eq!(world.remove_dynamic_footprint(1, discourage), Some(true));
        assert_eq!(world.remove_dynamic_footprint(1, discourage), Some(false));
        assert!(world.dynamic_footprint(1, false).is_none());
        assert_eq!(world.remove_dynamic_footprint(2, discourage), None);
        assert_eq!(world.remove_dynamic_footprint(2, Private), Some(true));
        assert_eq!(world.remove_dynamic_footprint(9, Private), None);
        Ok(())
    }

    #[test]
    fn disabled_slots_are_per_owner_and_disappear_with_the_entity() -> Result<()> {
        let mut owner = object(51, None);
        owner.slot_resource = owner.catalog;
        let mut other = owner.clone();
        other.guid = 52;
        let mut empty = object(53, None);
        empty.spatial.slots = true;
        let mut world = NativeObjects::from_saved([owner, other, empty, object(54, None)])?;
        assert!(world.slot_enabled(51, 33));
        assert!(world.slot_enabled(53, 0));
        assert!(!world.slot_enabled(54, 33));
        assert!(!world.slot_enabled(99, 33));
        world.set_slot_enabled(51, 33, false);
        world.set_slot_enabled(51, 33, false);
        world.set_slot_enabled(51, 0, false);
        assert!(world.slot_enabled(51, 0));
        assert!(!world.slot_enabled(51, 33));
        assert!(world.slot_enabled(51, 34));
        assert!(world.slot_enabled(52, 33));
        world.set_slot_enabled(51, 33, true);
        assert!(world.slot_enabled(51, 33));
        let mut created = object(55, None);
        created.slot_resource = created.catalog;
        let handle = world.insert_dynamic(created.clone())?;
        world.set_slot_enabled(55, 33, false);
        assert!(!world.slot_enabled(55, 33));
        assert!(world.remove_dynamic(handle));
        world.insert_dynamic(created)?;
        assert!(world.slot_enabled(55, 33));
        Ok(())
    }

    fn object(guid: u64, parent: Option<u64>) -> NativeObjectState {
        NativeObjectState {
            guid,
            group: 10,
            group_origin: [0.; 3],
            group_heading: 0.,
            destination_frame: Some(NativeGroupFrame::default()),
            spatial: NativeSpatialComponents::default(),
            lighting_dimmer: None,
            sacs: false,
            audio: false,
            catalog: Some(Tgi {
                type_id: 1,
                group: 2,
                instance: 3,
            }),
            preset: None,
            visual: None,
            slot_resource: None,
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
    fn saved_motion_keeps_world_frame_tolerances_and_location_flags() -> Result<()> {
        let mut saved = object(1, None);
        saved.destination_frame = Some(NativeGroupFrame {
            origin: [1., 0., 1.],
            heading: 0.,
        });
        saved.location = Some(NativeLocation {
            flags: 0xc0,
            x: 2.,
            z: 4.,
            level: 1,
        });
        let mut world = NativeObjects::from_saved([saved])?;
        let handle = world.handle_for_guid(1).unwrap();
        let flags = |scene: &NativeObjects| scene.get(handle).unwrap().location.unwrap().flags;
        let position = [2., 2., 4.];
        assert_eq!(world.set_saved_position(1, position), Some(false));
        assert_eq!(flags(&world), 0xc0);
        let mut tiny = position;
        tiny[0] += 1. / 65536.;
        let revision = world.revision();
        assert_eq!(world.set_saved_position(1, tiny), Some(false));
        assert!(world.revision() > revision);
        assert_eq!(flags(&world), 0x40);
        assert_eq!(world.world_pose(1).unwrap().position, position);
        assert_eq!(world.set_saved_rotation(1, [0., 0., 0., -1.]), Some(false));
        assert_eq!(flags(&world), 0x50);
        assert_eq!(world.set_saved_rotation(1, [0., 1., 0., 0.]), Some(true));
        assert_eq!(world.set_saved_position(1, [3., 4., 5.]), Some(true));
        let pose = world.saved_world_transform(1).unwrap();
        assert_eq!(pose.position, [3., 4., 5.]);
        assert_eq!(pose.rotation, [0., 1., 0., 0.]);
        assert_eq!(world.get(handle).unwrap().world_transform(), Some(pose));
        assert_eq!(world.set_saved_rotation(1, [f32::NAN; 4]), None);
        assert_eq!(world.set_saved_position(1, [f32::INFINITY; 3]), None);
        assert_eq!(world.saved_world_transform(1), Some(pose));
        Ok(())
    }

    #[test]
    fn saved_spatial_position_accumulates_small_translations_until_reinsertion() -> Result<()> {
        let mut world = NativeObjects::from_saved([object(1, None)])?;
        assert_eq!(world.set_saved_position(1, [0.; 3]), Some(true));
        assert_eq!(world.set_saved_position(1, [0.006; 3]), Some(true));
        assert_eq!(world.set_saved_position(1, [0.01; 3]), Some(true));
        assert_eq!(world.world_pose(1).unwrap().position, [0.01; 3]);
        assert_eq!(world.saved_spatial_transform(1).unwrap().position, [0.; 3]);
        assert_eq!(world.set_saved_position(1, [0.012, 0., 0.]), Some(true));
        assert_eq!(
            world.saved_spatial_transform(1).unwrap().position,
            [0.012, 0., 0.]
        );
        assert_eq!(world.set_saved_position(1, [0.01; 3]), Some(true));
        assert_eq!(world.set_saved_rotation(1, [0., 1., 0., 0.]), Some(true));
        assert_eq!(
            world.saved_spatial_transform(1).unwrap().position,
            [0.01; 3]
        );
        Ok(())
    }

    #[test]
    fn created_body_accumulates_position_changes_and_keeps_the_supplied_rotation() -> Result<()> {
        let mut world = NativeObjects::from_saved([])?;
        let handle = world.insert_dynamic(object(3, None))?;
        assert!(world.set_dynamic_position(handle, [0.; 3]));
        for offset in [0.006, 0.01] {
            assert!(world.set_dynamic_position(handle, [offset; 3]));
            assert_eq!(world.spatial_transform(3).unwrap().position, [0.; 3]);
        }
        assert_eq!(world.world_pose(3).unwrap().position, [0.01; 3]);
        assert!(world.set_dynamic_position(handle, [0.012, 0., 0.]));
        assert_eq!(
            world.spatial_transform(3).unwrap().position,
            [0.012, 0., 0.]
        );
        let rotation = [0., 0.375_f32.sin(), 0., 0.375_f32.cos()];
        assert!(world.set_dynamic_position(handle, [0.009, 0., 0.]));
        assert_eq!(world.set_dynamic_rotation(handle, rotation), Some(true));
        let body = world.spatial_transform(3).unwrap();
        assert_eq!(body.position, [0.009, 0., 0.]);
        assert_eq!(body.rotation, rotation);
        assert!(world.remove_dynamic(handle));
        assert!(world.spatial_transform(3).is_none());
        Ok(())
    }

    #[test]
    fn saved_motion_moves_static_descendants_and_their_bodies_until_detached() -> Result<()> {
        let child = |id, parent| {
            let mut state = object(id, Some(parent));
            state
                .transform
                .as_mut()
                .unwrap()
                .parent
                .as_mut()
                .unwrap()
                .flags = [1, 0];
            state
        };
        let slot = [[1., 0., 0., 0.], [0., 1., 0., 1.], [0., 0., 1., 0.]];
        let mut world = NativeObjects::from_saved_with_slots(
            [child(3, 2), object(1, None), child(2, 1)],
            [((1, 4), slot), ((2, 4), slot)],
        )?;
        assert_eq!(world.set_saved_position(2, [0.; 3]), None);
        let original = world.saved_spatial_transform(3).unwrap();
        assert_eq!(world.set_saved_position(1, [0.; 3]), Some(true));
        assert_eq!(world.set_saved_rotation(1, [0., 1., 0., 0.]), Some(true));
        let grandchild = world.saved_world_transform(3).unwrap();
        assert_eq!(grandchild.position, [-2., 6., -6.]);
        assert_eq!(world.world_pose(3).unwrap().position, grandchild.position);
        // Each parent update re-inserts the descendants' bodies.
        assert_ne!(original, grandchild);
        assert_eq!(world.saved_spatial_transform(3), Some(grandchild));
        let detached = world.saved_world_transform(2).unwrap();
        world
            .replace_saved_transform(2, detached, detached)
            .unwrap();
        assert_eq!(world.set_saved_position(1, [10.; 3]), Some(true));
        assert_eq!(world.saved_world_transform(2), Some(detached));
        assert_eq!(world.saved_world_transform(3), Some(grandchild));
        Ok(())
    }

    #[test]
    fn effect_slot_attachment_preserves_offsets_and_bone_following() -> Result<()> {
        use super::{attachment::NativeSlotFrame, effect::Effect};

        let mut world = NativeObjects::from_saved([object(1, None)])?;
        let effect = world.insert_dynamic(object(2, None))?;
        assert!(world.insert_effect(2, Effect::new("fixture".into())));
        let mut child = NativeTransform {
            position: [1., 2., 3.],
            rotation: [0., 0., 0., 1.],
            parent: Some(NativeParent {
                guid: 1,
                slot_hash: 7,
                flags: [1, 0],
            }),
        };
        let frame = NativeSlotFrame {
            matrix: [[1., 0., 0., 2.], [0., 1., 0., 3.], [0., 0., 1., 4.]],
            record: [[1., 0., 0., 2.], [0., 1., 0., 3.], [0., 0., 1., 4.]],
            bone_hash: 0,
            resting_bone_frame: None,
        };
        assert!(world.attach_effect_to_saved_slot(2, child, frame));
        assert_eq!(world.get(effect).unwrap().transform, Some(child));
        assert_eq!(world.world_pose(2).unwrap().position, [4., 7., 10.]);

        child.position = [0.; 3];
        assert!(!world.attach_effect_to_saved_slot(2, child, frame));
        assert_eq!(world.world_pose(2).unwrap().position, [3., 5., 7.]);
        child.parent.as_mut().unwrap().slot_hash = 8;
        assert!(world.attach_effect_to_saved_slot(
            2,
            child,
            NativeSlotFrame {
                bone_hash: 8,
                ..frame
            }
        ));
        assert_eq!(world.get(effect).unwrap().transform, Some(child));
        assert!(world.world_pose(2).is_none());
        assert!(!world.attach_effect_to_saved_slot(
            2,
            child,
            NativeSlotFrame {
                bone_hash: 8,
                resting_bone_frame: Some([[2., 0., 0., 5.], [0., 1., 0., 0.], [0., 0., 1., 0.]]),
                ..frame
            }
        ));
        assert_eq!(world.world_pose(2).unwrap().position, [10., 5., 7.]);
        world.invalidate_resting_attachment_bones(1);
        assert!(world.world_pose(2).is_none());
        let before = world.revision();
        let bone = [[1., 0., 0., 4.], [0., 0., -1., 3.], [0., 1., 0., 0.]];
        world.update_effect_bone(2, |parent, hash, frame| {
            assert_eq!((parent, hash, *frame), (1, 8, None));
            *frame = Some(bone);
        });
        assert_eq!(world.world_pose(2).unwrap().position, [7., 1., 6.]);
        world.update_effect_bone(2, |_, _, frame| *frame = Some([[f32::NAN; 4]; 3]));
        assert!(world.world_pose(2).is_none());
        // The Transform keeps the frame of the row, so no query needs to know.
        assert_eq!(world.transform_pose(2).unwrap().position, [3., 5., 7.]);
        assert_eq!(world.revision(), before);
        let frame = world.edit_frame(2).unwrap().1.unwrap();
        assert_eq!(frame.position, [3., 5., 7.]);
        // A detached effect stays there, also when its bone cannot be read.
        assert_eq!(world.detach_from_parent(2), Some(true));
        assert_eq!(world.world_pose(2).unwrap().position, [3., 5., 7.]);
        assert!(world.remove_dynamic(effect));
        assert!(world.handle_for_guid(2).is_none());
        Ok(())
    }

    #[test]
    fn weather_override_has_the_same_lifetime_as_steering() -> Result<()> {
        let mut native = NativeObjects::from_saved([object(1, None)])?;
        let mut actor = object(2, None);
        actor.spatial.steering = true;
        let handle = native.insert_dynamic(actor.clone())?;
        native.force_weather(1, 4);
        assert_eq!(native.steering_weather(1, || 1), 1);
        native.force_weather(2, 2);
        assert_eq!(native.steering_weather(2, || panic!()), 2);
        native.force_weather(2, 0);
        assert_eq!(native.steering_weather(2, || 4), 4);
        native.force_weather(2, u16::MAX);
        assert!(native.remove_dynamic(handle));
        native.insert_dynamic(actor)?;
        assert_eq!(native.steering_weather(2, || 0), 0);
        Ok(())
    }

    #[test]
    fn steering_debug_identifier_follows_the_native_entity() -> Result<()> {
        let mut saved = object(1, None);
        saved.spatial.steering = true;
        let mut native = NativeObjects::from_saved([saved])?;
        let mut dynamic = object(2, None);
        dynamic.spatial.steering = true;
        let handle = native.insert_dynamic(dynamic.clone())?;
        native.insert_dynamic(object(3, None))?;

        native.set_steering_debug_identifier(1, b"saved".to_vec());
        native.set_steering_debug_identifier(2, b"first".to_vec());
        native.set_steering_debug_identifier(2, b"second".to_vec());
        native.set_steering_debug_identifier(3, b"unavailable".to_vec());
        native.set_steering_debug_identifier(0, b"invalid".to_vec());
        assert_eq!(native.steering_debug_identifier(1), Some(b"saved".as_ref()));
        assert_eq!(
            native.steering_debug_identifier(2),
            Some(b"second".as_ref())
        );
        assert_eq!(native.steering_debug_identifier(3), None);
        assert_eq!(native.steering_debug_identifier(0), None);

        native.set_steering_debug_identifier(2, Vec::new());
        assert_eq!(native.steering_debug_identifier(2), Some([].as_ref()));
        assert!(native.remove_dynamic(handle));
        native.insert_dynamic(dynamic)?;
        assert_eq!(native.steering_debug_identifier(2), None);
        Ok(())
    }

    #[test]
    fn steering_options_and_avoidance_values_follow_the_component_lifetime() -> Result<()> {
        use super::vehicle::VehicleRouteUpdate::{
            AdvancedAvoidance, AvoidanceRange, AvoidanceSmoothing, HandleObstructions,
            SteeringOption,
        };
        let mut world = NativeObjects::from_saved([object(5, None)])?;
        let mut sim = object(6, None);
        sim.spatial.steering = true;
        let handle = world.insert_dynamic(sim.clone())?;
        let defaults = world.vehicle_route_settings(6).unwrap().clone();
        assert_eq!(defaults.steering_options, 0);
        assert!(defaults.avoidance.handle_obstructions);
        assert_eq!(defaults.avoidance.range_scale, 1.);
        assert_eq!(defaults.avoidance.smoothing, 0.);
        assert!(!defaults.avoidance.advanced);
        for update in [
            SteeringOption(3, true),
            SteeringOption(1, false),
            SteeringOption(4, true),
            SteeringOption(0x8000_0000, true),
            AvoidanceRange(-3.5),
            AvoidanceSmoothing(-1.),
            AdvancedAvoidance(true),
            HandleObstructions(false),
        ] {
            world.update_vehicle_route(6, update);
        }
        let set = world.vehicle_route_settings(6).unwrap();
        assert_eq!(set.steering_options, 0x8000_0002);
        assert_eq!(set.avoidance.range_scale, -3.5);
        assert_eq!(set.avoidance.smoothing, 0.);
        assert!(set.avoidance.advanced);
        assert!(!set.avoidance.handle_obstructions);
        for (input, result) in [(1.25, 1.), (0.25, 0.25)] {
            world.update_vehicle_route(6, AvoidanceSmoothing(input));
            assert_eq!(
                world.vehicle_route_settings(6).unwrap().avoidance.smoothing,
                result
            );
        }
        world.update_vehicle_route(5, AdvancedAvoidance(true));
        assert!(world.vehicle_route_settings(5).is_none());
        assert!(world.remove_dynamic(handle));
        world.insert_dynamic(sim)?;
        assert_eq!(world.vehicle_route_settings(6), Some(&defaults));
        Ok(())
    }

    #[test]
    fn vehicle_route_settings_follow_the_steering_component() -> Result<()> {
        use super::vehicle::{RouteSoundSpec, VehicleRouteUpdate};

        let mut saved = object(1, None);
        saved.spatial.steering = true;
        let mut world = NativeObjects::from_saved([saved, object(3, None)])?;
        let mut dynamic = object(2, None);
        dynamic.spatial.steering = true;
        let handle = world.insert_dynamic(dynamic.clone())?;

        let defaults = world.vehicle_route_settings(1).unwrap().clone();
        assert_eq!(defaults.speed, 5.0);
        assert_eq!(defaults.acceleration, 5.0);
        assert_eq!(defaults.fade_priority, 0);
        assert!(!defaults.is_player_object);
        assert_eq!(defaults.audio, RouteSoundSpec::default());

        let pickup = RouteSoundSpec {
            start_loop: "veh_start_loop_pickup".encode_utf16().collect(),
            stop: "veh_stop_pickup".encode_utf16().collect(),
        };
        world.update_vehicle_route(2, VehicleRouteUpdate::Speed(35.0));
        world.update_vehicle_route(2, VehicleRouteUpdate::Acceleration(9.0));
        world.update_vehicle_route(2, VehicleRouteUpdate::FadePriority(10));
        world.update_vehicle_route(2, VehicleRouteUpdate::PlayerObject(true));
        world.update_vehicle_route(2, VehicleRouteUpdate::Sound(pickup.clone()));
        let configured = world.vehicle_route_settings(2).unwrap();
        assert_eq!(configured.speed, 35.0);
        assert_eq!(configured.acceleration, 9.0);
        assert_eq!(configured.fade_priority, 10);
        assert!(configured.is_player_object);
        assert_eq!(configured.audio, pickup);
        assert_eq!(world.vehicle_route_settings(1), Some(&defaults));

        let mut released = configured.clone();
        released.is_player_object = false;
        world.update_vehicle_route(2, VehicleRouteUpdate::PlayerObject(false));
        assert_eq!(world.vehicle_route_settings(2), Some(&released));
        world.update_vehicle_route(2, VehicleRouteUpdate::PlayerObject(true));
        world.update_vehicle_route(2, VehicleRouteUpdate::Sound(RouteSoundSpec::default()));
        assert_eq!(
            world.vehicle_route_settings(2).unwrap().audio,
            RouteSoundSpec::default()
        );
        for guid in [0, 3] {
            world.update_vehicle_route(guid, VehicleRouteUpdate::Speed(35.0));
            world.update_vehicle_route(guid, VehicleRouteUpdate::PlayerObject(true));
            assert!(world.vehicle_route_settings(guid).is_none());
        }
        assert!(world.remove_dynamic(handle));
        world.insert_dynamic(dynamic)?;
        assert_eq!(world.vehicle_route_settings(2), Some(&defaults));
        Ok(())
    }

    #[test]
    fn dynamic_position_updates_world_pose_and_respects_translation_tolerance() -> Result<()> {
        let mut scene = NativeObjects::from_saved([object(50, None)])?;
        let mut moved = object(51, None);
        let start = [0., 3., 4.];
        let rotation = [0., 1., 0., 0.];
        moved.transform = Some(NativeTransform {
            position: start,
            rotation,
            parent: None,
        });
        moved.location = Some(NativeLocation {
            x: 0.,
            z: 0.,
            level: 0,
            flags: 0x82,
        });
        let handle = scene.insert_dynamic(moved)?;
        assert!(scene.set_dynamic_position(handle, start));
        assert_eq!(scene.get(handle).unwrap().location.unwrap().flags, 0x82);
        assert!(scene.set_dynamic_position(handle, [1. / 65536., 3., 4.]));
        assert_eq!(scene.world_pose(51).unwrap().position, start);
        assert_eq!(scene.get(handle).unwrap().location.unwrap().flags, 2);
        let end = [5., 6., 7.];
        assert!(scene.set_dynamic_position(handle, end));
        let pose = scene.world_pose(51).unwrap();
        assert_eq!(pose.position, end);
        assert_eq!(pose.transform_point([0., 0., 1.]), [5., 6., 6.]);
        assert_eq!(
            scene.get(handle).unwrap().transform.unwrap().rotation,
            rotation
        );
        assert!(!scene.set_dynamic_position(handle, [f32::NAN, 1., 2.]));
        assert_eq!(scene.world_pose(51).unwrap().position, end);
        assert!(!scene.set_dynamic_position(scene.handle_for_guid(50).unwrap(), end));
        assert!(scene.remove_dynamic(handle));
        assert!(!scene.set_dynamic_position(handle, end));
        Ok(())
    }

    #[test]
    fn dynamic_rotation_keeps_turns_within_the_quaternion_tolerance() -> Result<()> {
        let mut scene = NativeObjects::from_saved([object(50, None)])?;
        let mut turned = object(52, None);
        turned.transform = Some(NativeTransform {
            position: [5., 6., 7.],
            rotation: [0., 0., 0., 1.],
            parent: None,
        });
        let handle = scene.insert_dynamic(turned)?;
        // The opposite quaternion is the same rotation.
        assert_eq!(
            scene.set_dynamic_rotation(handle, [0., -0., 0., -1.]),
            Some(false)
        );
        assert_eq!(
            scene.set_dynamic_rotation(handle, [0., 1. / 131_072., 0., 1.]),
            Some(false)
        );
        assert_eq!(
            scene.get(handle).unwrap().transform.unwrap().rotation,
            [0., 0., 0., 1.]
        );
        let half = std::f32::consts::FRAC_1_SQRT_2;
        assert_eq!(
            scene.set_dynamic_rotation(handle, [0., half, 0., half]),
            Some(true)
        );
        let pose = scene.world_pose(52).unwrap();
        assert_eq!(pose.position, [5., 6., 7.]);
        let forward = pose.transform_point([0., 0., 1.]);
        assert!((forward[0] - 6.).abs() < 1e-6 && (forward[2] - 7.).abs() < 1e-6);
        assert_eq!(
            scene.set_dynamic_rotation(handle, [f32::NAN, 0., 0., 1.]),
            None
        );
        assert_eq!(
            scene.set_dynamic_rotation(scene.handle_for_guid(50).unwrap(), [0., 0., 0., 1.]),
            None
        );
        Ok(())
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
    fn dynamically_inserted_objects_can_be_rolled_back_without_reusing_handles() -> Result<()> {
        let parent = object(20, None);
        let child = object(21, Some(parent.guid));
        let mut scene = NativeObjects::from_saved([child.clone(), parent.clone()])?;
        let saved_handle = scene
            .handle_for_guid(parent.guid)
            .context("parent handle")?;
        let saved_pose = scene.world_pose(parent.guid);

        // Reserving a range for another world leaves a gap in this world's handles.
        let other = NativeObjects::from_saved([object(100, None)])?;
        let foreign = other.handle_for_guid(100).context("other world handle")?;
        let added = object(22, None);
        let first = scene.insert_dynamic(added.clone())?;
        assert!(first > foreign && first != INVALID_NATIVE_OBJECT);
        assert_eq!(scene.handle_for_guid(added.guid), Some(first));
        assert_eq!(scene.get(first), Some(&added));
        assert_eq!(
            scene.world_pose(added.guid).map(|pose| pose.position),
            added.world_position(),
        );
        assert_eq!(scene.world().entities().len(), 3);
        assert!(scene.iter().eq([&child, &parent, &added]));
        assert!(!scene.remove_dynamic(saved_handle));
        assert!(!scene.remove_dynamic(foreign));
        assert_eq!(scene.get(foreign), None);

        let later = object(23, None);
        let later_handle = scene.insert_dynamic(later.clone())?;
        assert!(scene.iter().eq([&child, &parent, &added, &later]));
        assert!(scene.remove_dynamic(first));
        assert!(!scene.remove_dynamic(first));
        assert_eq!(scene.get(first), None);
        assert_eq!(scene.world_pose(added.guid), None);
        assert_eq!(scene.handle_for_guid(added.guid), None);
        assert_eq!(scene.world_pose(parent.guid), saved_pose);
        assert_eq!(scene.get(saved_handle), Some(&parent));
        assert_eq!(scene.world().entities().len(), 3);
        assert_eq!(scene.len(), 3);
        assert_eq!(scene.get(later_handle), Some(&later));
        assert!(scene.iter().eq([&child, &parent, &later]));

        let second = scene.insert_dynamic(added)?;
        assert!(second > later_handle);
        assert_eq!(scene.get(first), None);
        assert!(scene.get(second).is_some());

        let mut empty = NativeObjects::from_saved([])?;
        let unique = empty.insert_dynamic(object(23, None))?;
        assert!(!empty.is_empty());
        assert!(empty.remove_dynamic(unique));
        assert!(empty.is_empty());
        Ok(())
    }

    #[test]
    fn saved_leaf_removal_is_idempotent_and_preserves_other_handles() -> Result<()> {
        let parent = object(71, None);
        let child = object(72, Some(parent.guid));
        let sibling = object(73, None);
        let mut scene = NativeObjects::from_saved([parent, child, sibling])?;
        let parent = scene.handle_for_guid(71).context("parent handle")?;
        let child = scene.handle_for_guid(72).context("child handle")?;
        let sibling = scene.handle_for_guid(73).context("sibling handle")?;
        assert!(!scene.remove_saved_leaf(parent));
        assert!(scene.remove_saved_leaf(child));
        assert!(!scene.remove_saved_leaf(child));
        assert!(scene.get(child).is_none() && scene.world_pose(72).is_none());
        assert_eq!(scene.handle_for_guid(73), Some(sibling));
        assert!(scene.iter().map(|object| object.guid).eq([71, 73]));
        Ok(())
    }

    #[test]
    fn dynamic_insert_rejects_invalid_identity_and_preserves_the_registry() -> Result<()> {
        let saved = object(1, None);
        let mut scene = NativeObjects::from_saved([saved.clone()])?;
        let mut managed = object(7, None);
        managed.managed_record = Some(9);
        let mut bad_transform = object(8, None);
        bad_transform.transform.as_mut().unwrap().position[0] = f32::NAN;
        for invalid in [
            object(0, None),
            saved.clone(),
            object(5, Some(saved.guid)),
            managed,
            bad_transform,
        ] {
            assert!(scene.insert_dynamic(invalid).is_err());
        }
        assert_eq!(scene.len(), 1);
        assert_eq!(scene.world().entities().len(), 1);
        assert!(scene.iter().eq([&saved]));
        Ok(())
    }

    #[test]
    fn sim_components_bind_once_to_the_reserved_dynamic_handle() -> Result<()> {
        let mut scene = NativeObjects::from_saved([object(50, None)])?;
        let saved = scene.handle_for_guid(50).unwrap();
        let mut state = object(51, None);
        state.spatial = NativeSpatialComponents {
            slots: true,
            footprint: true,
            ..Default::default()
        };
        let handle = scene.insert_dynamic(state)?;
        let components = NativeSpatialComponents {
            sim: true,
            model: true,
            steering: true,
            steering_kind: 1,
            ..Default::default()
        };
        assert!(!scene.configure_dynamic_sim(saved, components, true));
        let before = scene.revision();
        assert!(scene.configure_dynamic_sim(handle, components, true));
        assert_ne!(before, scene.revision());
        let sim = scene.get(handle).unwrap();
        assert!(sim.sacs && sim.spatial.slots && sim.spatial.sim && sim.spatial.model);
        assert!(sim.spatial.footprint);
        assert_eq!(sim.spatial.steering_kind, 1);
        assert!(scene.change_footprint_lock(51, FootprintLockChange::Add(0, 51)));
        assert!(scene.footprint_has_lock_key(51, 0, 51));
        assert!(!scene.configure_dynamic_sim(handle, components, false));
        assert!(scene.remove_dynamic(handle));
        assert!(!scene.footprint_has_lock_key(51, 0, 51));
        assert!(!scene.configure_dynamic_sim(handle, components, true));
        Ok(())
    }

    #[test]
    fn dynamic_registration_keeps_selected_manager_and_world_pose_together() -> Result<()> {
        let mut state = object(51, None);
        state.transform = None;
        state.destination_frame = None;
        let guid = state.guid;
        let mut scene = NativeObjects::from_saved([object(50, None)])?;
        let handle = scene.insert_dynamic(state)?;
        let transform = NativeTransform {
            position: [33.0, 12.0, 18.0],
            rotation: [0.0, 1.0, 0.0, 0.0],
            parent: None,
        };
        assert!(scene.place_dynamic(handle, 5, Some(transform)));
        assert_eq!(scene.get(handle).unwrap().group, 5);
        assert_eq!(
            scene.get(handle).unwrap().world_transform(),
            Some(transform)
        );
        let pose = scene.world_pose(guid).unwrap();
        assert_eq!(pose.transform_point([0.0, 0.0, 1.0]), [33.0, 12.0, 17.0]);

        let invalid = NativeTransform {
            position: [0.0, 0.0, f32::NAN],
            ..transform
        };
        assert!(!scene.place_dynamic(handle, 6, Some(invalid)));
        assert_eq!(scene.get(handle).unwrap().group, 5);
        assert_eq!(scene.world_pose(guid), Some(pose));
        assert!(!scene.place_dynamic(scene.handle_for_guid(50).unwrap(), 6, None));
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
    fn composes_static_slots_in_parent_and_child_order() -> Result<()> {
        let mut root = object(1, None);
        let q = std::f32::consts::FRAC_1_SQRT_2;
        root.transform.as_mut().unwrap().rotation = [0.0, q, 0.0, q];
        let mut child = object(2, Some(1));
        let local = child.transform.as_mut().unwrap();
        local.parent.as_mut().unwrap().flags = [1, 0];
        local.position = [0.0, 1.0, 0.0];
        local.rotation = [q, 0.0, 0.0, q];
        let mut grandchild = object(3, Some(2));
        let local = grandchild.transform.as_mut().unwrap();
        // A child that is not the slot's holder binds the same way.
        local.parent.as_mut().unwrap().flags = [0, 0];
        local.position = [0.0, 1.0, 0.0];
        let mut dynamic = object(4, Some(1));
        dynamic
            .transform
            .as_mut()
            .unwrap()
            .parent
            .as_mut()
            .unwrap()
            .flags = [1, 1];

        let slot = [
            [0.0, -1.0, 0.0, 3.0],
            [1.0, 0.0, 0.0, 2.0],
            [0.0, 0.0, 1.0, 1.0],
        ];
        let offset = [
            [1.0, 0.0, 0.0, 0.0],
            [0.0, 1.0, 0.0, 0.0],
            [0.0, 0.0, 1.0, 1.0],
        ];
        let objects = [grandchild, dynamic, child, root];
        let world = NativeObjects::from_saved_with_slots(
            objects.clone(),
            [((1, 4), slot), ((2, 4), offset)],
        )?;
        let assert_vector = |actual: [f32; 3], expected: [f32; 3]| {
            for (actual, expected) in actual.into_iter().zip(expected) {
                assert!((actual - expected).abs() < 1e-6, "{actual} != {expected}");
            }
        };
        let child = world.world_pose(2).context("child pose")?;
        let rigid = world.saved_world_transform(2).context("child transform")?;
        assert_vector(rigid.position, [2., 4., 1.]);
        assert_vector(rotate_vector(rigid.rotation, [0., 1., 0.]), [1., 0., 0.]);
        assert!(rigid.parent.is_none());
        let nested = world.saved_world_transform(3).context("nested transform")?;
        assert_vector(nested.position, [3., 4., 0.]);
        assert_eq!(nested.rotation, rigid.rotation);
        assert!(world.saved_world_transform(4).is_none());
        assert_vector(child.position, [2.0, 4.0, 1.0]);
        assert_vector(child.up, [1.0, 0.0, 0.0]);
        assert_vector(child.transform_point([0.0, 1.0, 1.0]), [3.0, 4.0, 0.0]);
        let grandchild = world.world_pose(3).context("grandchild pose")?;
        assert_vector(grandchild.position, [3.0, 4.0, 0.0]);
        assert_vector(grandchild.up, child.up);
        assert!(world.world_pose(4).is_none());
        assert!(world.world_pose(999).is_none());

        let unknown = NativeObjects::from_saved(objects.clone())?;
        assert!(unknown.world_pose(2).is_none());
        assert!(unknown.world_pose(3).is_none());

        let ambiguous = NativeObjects::from_saved_with_slots(
            objects.clone(),
            [((1, 4), slot), ((1, 4), slot), ((2, 4), offset)],
        )?;
        assert!(ambiguous.world_pose(2).is_none());
        assert!(ambiguous.saved_world_transform(2).is_none());
        assert!(ambiguous.world_pose(3).is_none());

        let mut invalid = slot;
        invalid[1][2] = f32::NAN;
        let nonfinite = NativeObjects::from_saved_with_slots(objects, [((1, 4), invalid)])?;
        assert!(nonfinite.world_pose(2).is_none());
        Ok(())
    }

    #[test]
    fn resolves_deep_static_slot_chains_without_recursion() -> Result<()> {
        const COUNT: u64 = 16_384;
        let objects = (1..=COUNT).rev().map(|id| {
            let mut saved = object(id, id.checked_sub(1).filter(|&parent| parent != 0));
            let transform = saved.transform.as_mut().unwrap();
            transform.position = [1.0, 0.0, 0.0];
            if let Some(parent) = &mut transform.parent {
                parent.flags = [1, 0];
            }
            saved
        });
        let identity = [
            [1.0, 0.0, 0.0, 0.0],
            [0.0, 1.0, 0.0, 0.0],
            [0.0, 0.0, 1.0, 0.0],
        ];
        let slots = (1..COUNT).map(|parent| ((parent, 4), identity));
        let world = NativeObjects::from_saved_with_slots(objects, slots)?;
        let last = world.world_pose(COUNT).context("deep chain pose")?;
        assert_eq!(last.position, [COUNT as f32, 0.0, 0.0]);
        assert_eq!(last.up, [0.0, 1.0, 0.0]);
        Ok(())
    }

    #[test]
    fn guids_that_differ_anywhere_spread_over_the_table() {
        // A table takes the place from the low bits and a tag from the top seven.
        const COUNT: u64 = 4096;
        for shift in [0, 8, 16, 32, 44, 52] {
            let hash = |i: u64| BuildHasherDefault::<GuidHasher>::default().hash_one(i << shift);
            let places: HashSet<u64> = (0..COUNT).map(|i| hash(i) % COUNT).collect();
            let tags: HashSet<u64> = (0..COUNT).map(|i| hash(i) >> 57).collect();
            assert!(places.len() > 2000, "shift {shift}: {}", places.len());
            assert_eq!(tags.len(), 128, "shift {shift}");
        }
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
