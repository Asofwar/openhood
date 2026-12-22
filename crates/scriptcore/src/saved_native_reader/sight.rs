//! Physics bodies of saved objects, and `World_CanSeeObjectImpl` over the
//! sight scene of [`super::route_candidates::RouteScene`].
#![cfg_attr(not(native_stubs), allow(dead_code))]

/// Horizontal reach of walls, fences, stairs and floors past the padded lot
/// bounds. Wall boxes extend 0.075 m on each side of a tile edge. The other
/// shapes stand on the lot's tiles.
pub(super) const LOT_BUILD_REACH: f32 = 1.0;
/// Horizontal reach of roof collision fields past the padded lot bounds.
/// The fields follow the roof mesh, including its overhang.
pub(super) const ROOF_REACH: f32 = 10.0;
/// Bounds a Model component starts with.
pub(crate) const INITIAL_MODEL_BOUNDS: [[f32; 3]; 2] = [[-0.5, 0.0, -0.5], [0.5, 1.0, 0.5]];
/// Reach of a body OpenHood cannot shape: pets and models without bounds.
pub(super) const UNSHAPED_REACH: f32 = 50.0;
/// Distance a body must clear past a query radius to count as out of it,
/// so that float rounding at the edge leaves the answer open.
pub(super) const RANGE_MARGIN: f64 = 1e-3;

/// Whether `point` lies farther than `radius + extra` from `query`, by more
/// than the rounding margin.
pub(super) fn clears_range(point: [f32; 3], query: [f32; 3], radius: f32, extra: f32) -> bool {
    let distance = (0..3)
        .map(|axis| (f64::from(point[axis]) - f64::from(query[axis])).powi(2))
        .sum::<f64>();
    let limit = f64::from(radius) + f64::from(extra) + RANGE_MARGIN;
    distance > limit * limit
}

/// What `Query_GetObjectsInRange` can answer for an object without a
/// restored Sim shape and without a model box record.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum UnshapedReach {
    /// The object or its pose is unknown: the answer stays open.
    Unknown,
    /// The object has no body: never in range.
    Absent,
    /// Out of range whenever the query clears `extra` past the point.
    Point([f32; 3], f32),
}

impl UnshapedReach {
    /// `Some(false)` when out of range, `None` when it may be in range.
    pub(crate) fn in_range(self, query: [f32; 3], radius: f32) -> Option<bool> {
        match self {
            Self::Unknown => None,
            Self::Absent => Some(false),
            Self::Point(point, extra) => clears_range(point, query, radius, extra).then_some(false),
        }
    }

    /// The reach sphere the query index files the object under.
    pub(crate) fn reach(self) -> super::query_index::Reach {
        use super::query_index::Reach;
        match self {
            Self::Unknown => Reach::Always,
            Self::Absent => Reach::Never,
            Self::Point(centre, extra) => Reach::Sphere { centre, extra },
        }
    }
}

/// Squared distance from a point to the segment.
pub(super) fn segment_distance_squared(segment: [[f32; 3]; 2], point: [f32; 3]) -> f32 {
    let [start, end] = segment;
    let along: [f32; 3] = std::array::from_fn(|axis| end[axis] - start[axis]);
    let offset: [f32; 3] = std::array::from_fn(|axis| point[axis] - start[axis]);
    let length = along.iter().map(|value| value * value).sum::<f32>();
    let t = if length > 0.0 {
        (along.iter().zip(offset).map(|(a, o)| a * o).sum::<f32>() / length).clamp(0.0, 1.0)
    } else {
        0.0
    };
    (0..3)
        .map(|axis| (offset[axis] - along[axis] * t).powi(2))
        .sum()
}

/// Whether the lot-local segment comes within `reach` of the padded lot
/// bounds `[min x, min z, max x, max z]` horizontally.
pub(super) fn near_lot(local: [[f32; 3]; 2], bounds: [f32; 4], reach: f32) -> bool {
    let [start, end] = local;
    let [min_x, min_z, max_x, max_z] = bounds;
    start[0].max(end[0]) >= min_x - reach
        && start[0].min(end[0]) <= max_x + reach
        && start[2].max(end[2]) >= min_z - reach
        && start[2].min(end[2]) <= max_z + reach
}

/// Why a model key has no readable VPXY bounds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum BoundsFailure {
    /// The player resources could not be mounted.
    Vfs,
    /// No proxy has the key or its instance.
    Missing,
    /// No exact key, and the instance has proxies under differing keys.
    Ambiguous,
    /// The chosen proxy could not be read.
    Read,
    /// The proxy holds no bounds OpenHood can parse.
    Parse,
}

impl BoundsFailure {
    /// A mount or read failure may clear later, so its answer is not kept.
    pub(super) fn transient(self) -> bool {
        matches!(self, Self::Vfs | Self::Read)
    }

    pub(super) fn name(self) -> &'static str {
        match self {
            Self::Vfs => "vfs",
            Self::Missing => "missing",
            Self::Ambiguous => "ambiguous",
            Self::Read => "read",
            Self::Parse => "parse",
        }
    }
}

/// Pick the proxy for a model key and read its bounds: the exact key first,
/// otherwise the instance's proxy when every copy shares one key.
pub(super) fn resolve_bounds<E: Copy, K: PartialEq, R: AsRef<[u8]>, X>(
    exact: Option<E>,
    matches: &[E],
    key_of: impl Fn(&E) -> K,
    read: impl FnOnce(E) -> Result<R, X>,
) -> Result<[[f32; 3]; 2], BoundsFailure> {
    let entry = match (exact, matches.first()) {
        (Some(entry), _) => entry,
        (None, None) => return Err(BoundsFailure::Missing),
        (None, Some(first)) => {
            if !matches.iter().all(|other| key_of(other) == key_of(first)) {
                return Err(BoundsFailure::Ambiguous);
            }
            *first
        }
    };
    let bytes = read(entry).map_err(|_| BoundsFailure::Read)?;
    oh_formats::objd::parse_vpxy_bounds(bytes.as_ref()).map_err(|_| BoundsFailure::Parse)
}

/// How far a child's record may lag its composed pose per link: a body moves
/// only past the reinsert tolerance of 0.01 on some axis.
pub(super) const LINK_LAG: f32 = 0.02;
/// How far an animation may shift a rig's root from its rest place, as when
/// a Sim sits or lies down. Added to a bone's reach in case the bone slot's
/// matrix comes from the current frame rather than the rest pose.
pub(super) const ROOT_SHIFT: f32 = 2.0;

/// Upper bound of how far the bone with `hash` stands from its rig's root:
/// the lengths of the rest translations along its chain, each scaled by the
/// largest stretch of the bones above it. Rotations keep lengths, so any
/// pose that only turns the chain's bones stays within it. `None` for a
/// missing bone, a broken chain or a non-finite value.
pub(super) fn chain_reach(bones: &[oh_formats::rig::Bone<'_>], hash: u32) -> Option<f32> {
    let stretch = |bone: &oh_formats::rig::Bone<'_>| {
        let diagonal = bone.scale.iter().fold(1f32, |most, v| most.max(v.abs()));
        let shear = bone.scale_shear.map_or(0., |rows| {
            rows.iter().flatten().map(|v| v * v).sum::<f32>().sqrt()
        });
        diagonal.max(shear)
    };
    let mut index = bones.iter().position(|bone| bone.hash == hash)?;
    let mut reach = 0f32;
    for _ in 0..bones.len() {
        let bone = &bones[index];
        let length = bone.translation.iter().map(|v| v * v).sum::<f32>().sqrt();
        // The translation moves in the frame of the bones above it.
        reach += length;
        let Some(parent) = bone.parent else {
            return reach.is_finite().then_some(reach);
        };
        index = parent;
        reach *= stretch(bones.get(index)?);
    }
    None
}

#[cfg(native_stubs)]
pub(super) mod bridge {
    use super::super::line_of_sight::IndexItem;
    use super::super::physics_bodies::{body, rotation_from_axes, BodySource, BodyState};
    use super::super::{
        record_unimplemented_in, route_candidates::refused_sight, with_query_cache, Reader,
        SavedSpatialShape, READERS,
    };
    use super::*;
    use crate::route_plan::Unsupported;
    use oh_dbpf::Tgi;
    use oh_world::native_objects::{NativeObjectState, NativeParent};
    use std::collections::HashMap;
    use std::sync::{Mutex, OnceLock};

    const ENTRY: &str = "World_CanSeeObjectImpl";

    fn state(reader: &Reader, guid: u64) -> Option<BodyState> {
        let pose = reader.world.world_pose(guid)?;
        let object = reader.world.get(reader.world.handle_for_guid(guid)?)?;
        Some(BodyState {
            position: pose.position,
            rotation: rotation_from_axes(pose.x_axis(), pose.up, pose.z_axis()),
            shown: object.spatial.query_visible,
            visible_for_los: reader.world.visible_for_los(guid),
        })
    }

    /// Static slot chains compose the parent, slot and child as rigid
    /// transforms. The fallback basis lacks the original rounding.
    fn query_state(reader: &Reader, guid: u64) -> Option<(BodyState, bool)> {
        let object = reader.world.get(reader.world.handle_for_guid(guid)?)?;
        let attached_body = || {
            follows_static_frames(reader, guid)
                .then(|| reader.world.body_insertion(guid))
                .flatten()
        };
        if let Some(transform) = reader.world.spatial_transform(guid).or_else(attached_body) {
            let state = BodyState {
                position: transform.position,
                rotation: transform.rotation,
                shown: object.spatial.query_visible,
                visible_for_los: reader.world.visible_for_los(guid),
            };
            return Some((state, true));
        }
        state(reader, guid).map(|state| (state, false))
    }

    /// Whether every link from the object to its root has a known static
    /// frame. A bone's frame is not established, nor is that of an animated
    /// slot attached without its static frame.
    fn follows_static_frames(reader: &Reader, guid: u64) -> bool {
        let world = &reader.world;
        let mut child = guid;
        for _ in 0..world.len() {
            let Some(object) = world.handle_for_guid(child).and_then(|h| world.get(h)) else {
                return false;
            };
            let Some(parent) = object.transform.and_then(|t| t.parent) else {
                return true;
            };
            if !static_link(reader, child, parent) {
                return false;
            }
            child = parent.guid;
        }
        false
    }

    /// Whether the body of `child` composes a known static frame of `parent`.
    fn static_link(reader: &Reader, child: u64, parent: NativeParent) -> bool {
        parent.flags[1] == 0
            && (reader.world.has_record_frame(child) || !reader.slot_joints.contains_key(&child))
    }

    /// The index record of a Sim's body and whether its centre is exact.
    pub(crate) fn sim_record(
        reader: &Reader,
        guid: u64,
        shape: SavedSpatialShape,
    ) -> Option<(IndexItem, bool)> {
        let (state, exact) = query_state(reader, guid)?;
        Some((body(sim_source(shape), state)?, exact))
    }

    /// Where a Sim's body stands: its record and the position of its
    /// Transform, or a point the record's origin stays near.
    pub(crate) enum SimStand {
        At(IndexItem, [f32; 3]),
        Near(IndexItem, [f32; 3], f32),
    }

    /// The body a held Sim keeps in the index: its own, posed by the static
    /// frame of its slot over the holder's Transform. Below an animated link
    /// only the reach of that link is known.
    pub(crate) fn sim_stand(
        reader: &Reader,
        guid: u64,
        shape: SavedSpatialShape,
    ) -> Option<SimStand> {
        let world = &reader.world;
        let (item, exact) = sim_record(reader, guid, shape)?;
        let animated = animated_chain(reader, guid)?;
        if !animated && exact {
            let shown = || {
                let object = world.get(world.handle_for_guid(guid)?)?;
                world
                    .saved_world_transform(guid)
                    .or_else(|| object.world_transform())
            };
            let own = world.has_record_frame(guid);
            let pose = (!own).then(shown).flatten();
            let pose = pose.or_else(|| world.body_insertion(guid))?;
            return Some(SimStand::At(item, pose.position));
        }
        if !animated && loaded_chain(reader, guid) == Ok(LoadedChain::Linked) {
            // A slot without a joint shows the child at its static frame.
            if let Some(pose) = world.body_insertion(guid) {
                let object = world.get(world.handle_for_guid(guid)?)?;
                let state = BodyState {
                    position: pose.position,
                    rotation: pose.rotation,
                    shown: object.spatial.query_visible,
                    visible_for_los: world.visible_for_los(guid),
                };
                let item = body(sim_source(shape), state)?;
                return Some(SimStand::At(item, pose.position));
            }
        }
        let reach = if animated {
            joint_reach(reader, guid, item.center, 0.)?
        } else {
            unshaped_reach(reader, guid)
        };
        match reach {
            UnshapedReach::Point(point, extra) => Some(SimStand::Near(item, point, extra)),
            _ => None,
        }
    }

    /// Whether the pose OpenHood keeps for an object can differ from its
    /// record because of an animated link: its own link to a bone, or a link
    /// to a bone or a joint above it. `None` for a broken chain.
    fn animated_chain(reader: &Reader, guid: u64) -> Option<bool> {
        let world = &reader.world;
        let mut current = guid;
        for depth in 0..world.len() {
            let object = world.get(world.handle_for_guid(current)?)?;
            let Some(parent) = object.transform.and_then(|t| t.parent) else {
                return Some(false);
            };
            let joint =
                || world.has_record_frame(current) || reader.slot_joints.contains_key(&current);
            if parent.flags[1] != 0 || (depth > 0 && joint()) {
                return Some(true);
            }
            current = parent.guid;
        }
        None
    }

    fn sim_source(shape: SavedSpatialShape) -> BodySource {
        match shape {
            SavedSpatialShape::Human => BodySource::Human,
            SavedSpatialShape::Species(species) => BodySource::Species {
                centre: species.centre,
                half: species.half,
            },
        }
    }

    /// The index record of a plant (Tree component, no Sim or Model): its
    /// centre is the object's world position, and whether that is exact.
    /// Objects with an effect component build an effect body first and are
    /// left to [`unshaped_reach`].
    pub(crate) fn tree_record(reader: &Reader, guid: u64) -> Option<([f32; 3], bool)> {
        let object = reader.world.get(reader.world.handle_for_guid(guid)?)?;
        let spatial = &object.spatial;
        if !spatial.tree || spatial.sim || spatial.model || spatial.effect {
            return None;
        }
        let (state, exact) = query_state(reader, guid)?;
        Some((state.position, exact))
    }

    type CachedBounds = Option<[[f32; 3]; 2]>;

    fn bounds_cache() -> &'static Mutex<HashMap<Tgi, CachedBounds>> {
        static CACHE: OnceLock<Mutex<HashMap<Tgi, CachedBounds>>> = OnceLock::new();
        CACHE.get_or_init(Default::default)
    }

    /// Gives a model key the bounds of a proxy a test cannot mount.
    #[cfg(test)]
    pub(in crate::saved_native_reader) fn remember_bounds(key: Tgi, bounds: [[f32; 3]; 2]) {
        bounds_cache().lock().unwrap().insert(key, Some(bounds));
    }

    /// VPXY bounds by model key; `None` when the proxy cannot be read.
    ///
    /// Saved keys name group 0 while the installed proxies sit in group 1,
    /// so a key without an exact match takes the proxy of its instance when
    /// all mounted copies share one key.
    /// A null key keeps the Model component's initial bounds. A failed mount
    /// or read is not cached, so a later query tries again.
    pub(in crate::saved_native_reader) fn model_bounds(key: Tgi) -> Option<[[f32; 3]; 2]> {
        if key.instance == 0 {
            return Some(INITIAL_MODEL_BOUNDS);
        }
        let cache = bounds_cache();
        if let Some(found) = cache.lock().ok()?.get(&key) {
            return *found;
        }
        let bounds = crate::resources::player_vfs()
            .map_err(|_| BoundsFailure::Vfs)
            .and_then(|vfs| {
                resolve_bounds(
                    vfs.find(&key),
                    &vfs.instance_matches(key.type_id, key.instance),
                    |entry| entry.tgi(),
                    |entry| vfs.read(&entry),
                )
            });
        if let Err(failure) = bounds {
            if std::env::var_os("OPENHOOD_QUERY_TRACE").is_some() {
                eprintln!("QUERY_FAIL bounds key={key:?} reason={}", failure.name());
            }
        }
        let bounds = match bounds {
            Ok(bounds) => Some(bounds),
            Err(failure) if failure.transient() => return None,
            Err(_) => None,
        };
        cache.lock().ok()?.insert(key, bounds);
        bounds
    }

    /// The local box the scene queries measure an object with a Model
    /// component by. A placement carries its own, which can differ from the
    /// box of the catalog model. A Sim's component never takes the model its
    /// catalog names, so without another box it keeps the initial one.
    /// `Ok(None)` for an object that names no model and has no stored box.
    pub(in crate::saved_native_reader) fn object_bounds(
        reader: &Reader,
        object: &NativeObjectState,
    ) -> Result<Option<[[f32; 3]; 2]>, Unsupported> {
        let world = &reader.world;
        if world.saved_model_bounds(object.guid).is_some() {
            if let Ok(bounds) = super::super::map_tag::local_bounds(reader, object) {
                return Ok(Some(bounds));
            }
        }
        let source = world.model_bounds_source(object.guid);
        if object.spatial.sim && source.is_none() {
            return Ok(Some(INITIAL_MODEL_BOUNDS));
        }
        source
            .or(object.visual)
            .map(|key| model_bounds(key).ok_or(Unsupported))
            .transpose()
    }

    pub(in crate::saved_native_reader) fn ray_state(
        reader: &Reader,
        guid: u64,
    ) -> Option<BodyState> {
        query_state(reader, guid).map(|(body, _)| body)
    }

    /// Whether the body of an object without a restored Sim shape can lie
    /// within `radius` of `query` for `Query_GetObjectsInRange`. The query
    /// with the bound flag off measures from the record's centre and from the
    /// centre moved down by the shape's offset. A model box has no offset.
    /// `Some(false)` when the body is out of range or
    /// absent, `None` when it may be in range or cannot be built.
    pub(crate) fn unshaped_in_range(
        reader: &Reader,
        guid: u64,
        query: [f32; 3],
        radius: f32,
    ) -> Option<bool> {
        unshaped_reach(reader, guid).in_range(query, radius)
    }

    /// The body [`unshaped_in_range`] measures, independent of the query.
    pub(crate) fn unshaped_reach(reader: &Reader, guid: u64) -> UnshapedReach {
        let Some(object) = reader
            .world
            .handle_for_guid(guid)
            .and_then(|handle| reader.world.get(handle))
        else {
            return UnshapedReach::Unknown;
        };
        let sim = object.spatial.sim || reader.spatial_shapes.contains_key(&guid);
        let spatial = &object.spatial;
        if !sim && !spatial.model && !spatial.effect && !spatial.tree {
            // An object with no Sim, Model, effect or Tree component gets no
            // record, wherever it stands.
            return UnshapedReach::Absent;
        }
        let chain = loaded_chain(reader, guid);
        let state = match chain {
            Ok(LoadedChain::Unlinked) => unlinked_state(reader, object),
            Ok(LoadedChain::Above) | Err(ChainGap::Skipped { .. }) => {
                return UnshapedReach::Unknown
            }
            Ok(LoadedChain::Linked) => query_state(reader, guid).map(|(state, _)| state),
            _ => state(reader, guid),
        };
        let Some(state) = state else {
            return UnshapedReach::Unknown;
        };
        let reach = visible_reach(reader, guid, object, state);
        match (chain, reach) {
            (Err(ChainGap::Joint { .. }), UnshapedReach::Point(centre, extra)) => {
                joint_reach(reader, guid, centre, extra).unwrap_or(UnshapedReach::Unknown)
            }
            _ => reach,
        }
    }

    /// The reach of an object's body at the pose `state`.
    fn visible_reach(
        reader: &Reader,
        guid: u64,
        object: &NativeObjectState,
        state: BodyState,
    ) -> UnshapedReach {
        let sim = object.spatial.sim || reader.spatial_shapes.contains_key(&guid);
        let spatial = &object.spatial;
        if sim {
            let shape = super::super::sim_shape(reader, guid);
            if let Some(item) = shape.and_then(|shape| body(sim_source(shape), state)) {
                return UnshapedReach::Point(item.center, 0.0);
            }
        }
        if sim || (!spatial.model && !spatial.effect) {
            // A Sim without a restored shape, or a plant [`tree_record`]
            // could not place.
            return UnshapedReach::Point(state.position, UNSHAPED_REACH);
        }
        let Ok(Some(bounds)) = object_bounds(reader, object) else {
            return UnshapedReach::Point(state.position, UNSHAPED_REACH);
        };
        let source = BodySource::Model {
            bounds,
            steering: false,
        };
        match body(source, state) {
            Some(item) => UnshapedReach::Point(item.center, 0.0),
            None => UnshapedReach::Absent,
        }
    }

    /// Widens the reach of a body whose chain crosses a joint link OpenHood
    /// cannot place. Above each such link the chain is walked to the first
    /// object whose record is known. Every link adds how far a child's
    /// record can stand from its parent's: a static frame keeps the shown
    /// distance, a slot's own static frame and a bone add the frame's reach
    /// and the local offset. `centre` and `extra` are measured at the shown
    /// pose; the box centre keeps its offset from the object's origin.
    fn joint_reach(
        reader: &Reader,
        guid: u64,
        centre: [f32; 3],
        extra: f32,
    ) -> Option<UnshapedReach> {
        let world = &reader.world;
        let mut reach = extra + distance(centre, state(reader, guid)?.position);
        let mut current = guid;
        for _ in 0..world.len() {
            match loaded_chain(reader, current) {
                Ok(LoadedChain::Linked) if animated_chain(reader, current)? => {}
                Ok(LoadedChain::Linked) => {
                    let (anchor, _) = query_state(reader, current)?;
                    return Some(UnshapedReach::Point(anchor.position, reach));
                }
                Ok(LoadedChain::Unlinked) => {
                    let object = world.get(world.handle_for_guid(current)?)?;
                    let anchor = unlinked_state(reader, object)?;
                    return Some(UnshapedReach::Point(anchor.position, reach));
                }
                Err(ChainGap::Joint { .. }) => {}
                _ => return None,
            }
            let (parent, hop) = link_reach(reader, current)?;
            reach += hop;
            current = parent;
        }
        None
    }

    /// The parent of `guid` and how far `guid`'s record can stand from the
    /// parent's record.
    fn link_reach(reader: &Reader, guid: u64) -> Option<(u64, f32)> {
        let world = &reader.world;
        let local = world.get(world.handle_for_guid(guid)?)?.transform?;
        let parent = local.parent?;
        let offset = length(local.position);
        let frame = if let Some(record) = world.record_frame(guid) {
            length([record[0][3], record[1][3], record[2][3]])
        } else if reader.slot_joints.contains_key(&guid) && parent.flags[1] == 0 {
            // An animated slot without a static frame of its own.
            return None;
        } else if parent.flags[1] != 0 {
            // The bone's frame comes from the parent's rig once; see Queries.md.
            let &(rig, _) = reader.animation_rigs.get(&parent.guid)?;
            bone_reach(rig, parent.slot_hash)? + ROOT_SHIFT
        } else {
            let shown = distance(
                state(reader, guid)?.position,
                state(reader, parent.guid)?.position,
            );
            return Some((parent.guid, shown + LINK_LAG));
        };
        Some((parent.guid, frame + offset + LINK_LAG))
    }

    fn length(v: [f32; 3]) -> f32 {
        v.iter().map(|x| x * x).sum::<f32>().sqrt()
    }

    fn distance(a: [f32; 3], b: [f32; 3]) -> f32 {
        length(std::array::from_fn(|axis| a[axis] - b[axis]))
    }

    type BoneReaches = Mutex<HashMap<(Tgi, u32), Option<f32>>>;

    fn bone_reaches() -> &'static BoneReaches {
        static CACHE: OnceLock<BoneReaches> = OnceLock::new();
        CACHE.get_or_init(Default::default)
    }

    /// [`chain_reach`] of a bone in the rig `rig`. A failed read is not
    /// cached, so a later query tries again.
    fn bone_reach(rig: Tgi, bone: u32) -> Option<f32> {
        if let Some(found) = bone_reaches().lock().ok()?.get(&(rig, bone)) {
            return *found;
        }
        let data = crate::object_factory::saved_or_catalog(rig).ok()?;
        let reach =
            data.and_then(|data| chain_reach(&oh_formats::rig::parse(&data).ok()?.bones, bone));
        bone_reaches().lock().ok()?.insert((rig, bone), reach);
        reach
    }

    #[cfg(test)]
    pub(crate) fn seed_bone_reach(rig: Tgi, bone: u32, reach: f32) {
        if let Ok(mut cache) = bone_reaches().lock() {
            cache.insert((rig, bone), Some(reach));
        }
    }

    /// The index record of a saved object's model box, as built when the
    /// object joins its group on load: the box centre and bounding radius.
    /// `None` when the object has no such record or OpenHood cannot build
    /// it. A Sim, an object without a Model component and models without
    /// readable bounds give `None`.
    ///
    /// Each manager restores the slot links of its objects before any of
    /// them joins it, so a child's record stands at the parent's world pose
    /// times the slot's static frame times the child's local pose, which
    /// `saved_world_transform` composes. A link whose parent loads with a
    /// later manager is skipped, and the child's record stands at its saved
    /// local pose taken as a world pose. A skipped link higher in the chain
    /// gives `None`. A link attached after the load stands at its last
    /// insertion, as [`loaded_chain`] describes.
    pub(crate) fn model_box_record(reader: &Reader, guid: u64) -> Option<([f32; 3], f32, bool)> {
        let object = reader.world.get(reader.world.handle_for_guid(guid)?)?;
        if object.spatial.sim || !object.spatial.model || reader.spatial_shapes.contains_key(&guid)
        {
            return None;
        }
        let chain = loaded_chain(reader, guid).ok()?;
        let bounds = object_bounds(reader, object).ok()??;
        let source = BodySource::Model {
            bounds,
            steering: object.spatial.steering,
        };
        let (state, exact) = match chain {
            LoadedChain::Linked => query_state(reader, guid)?,
            LoadedChain::Unlinked => (unlinked_state(reader, object)?, true),
            LoadedChain::Above => return None,
        };
        let item = body(source, state)?;
        Some((item.center, item.bound_squared.sqrt(), exact))
    }

    /// How the saved-world load leaves an object's slot chain.
    #[derive(Clone, Copy, Debug, PartialEq)]
    enum LoadedChain {
        /// Every link holds, including an object without a parent.
        Linked,
        /// The object's own link is skipped: it stands at its local pose.
        Unlinked,
        /// A link above the object is skipped.
        Above,
    }

    /// Managers load one after another, each restoring its slot links after
    /// creating its objects. The parent is looked up among every object
    /// created so far, so a link holds when the parent's saved group is the
    /// child's or loads earlier; saved placements keep that load order. A
    /// later change of the child's group keeps the link.
    ///
    /// A link the object no longer holds as saved was made by a slot
    /// attachment after the load. The attachment re-inserts the child's
    /// record at its composed pose, and later Transform updates of the parent
    /// move it along, whatever the groups of the two objects. Two cases stay
    /// unknown. A saved link the load skipped leaves the child a root in the
    /// original; when its pose changes while OpenHood still keeps that
    /// parent, OpenHood cannot tell a setter from a new attachment. A slot
    /// that follows an animated joint is attached through the slot's static
    /// frame: the body stands at the parent's Transform times that frame
    /// times the local pose, and animation alone never moves it. The parent's
    /// Transform is composed the same way, so the rule holds at any depth. A
    /// link made directly to a bone stays unknown across groups, also above
    /// the object; [`unshaped_reach`] bounds it. The original
    /// skips the attachment's Transform event in an internal Transform state
    /// that is not analysed; OpenHood assumes it is not set.
    fn loaded_chain(reader: &Reader, guid: u64) -> Result<LoadedChain, ChainGap> {
        let world = &reader.world;
        let find = |guid| {
            world
                .handle_for_guid(guid)
                .and_then(|handle| world.get(handle))
                .ok_or(ChainGap::Missing(guid))
        };
        let mut child = find(guid)?;
        for depth in 0..world.len() {
            let Some(parent) = child.transform.and_then(|t| t.parent) else {
                return Ok(LoadedChain::Linked);
            };
            let holder = find(parent.guid)?;
            match world.loaded_link(child.guid) {
                Some(_) if skipped_at_load(reader, child.guid, holder.guid)? => {
                    return Ok(if depth == 0 {
                        LoadedChain::Unlinked
                    } else {
                        LoadedChain::Above
                    });
                }
                Some(_) => {}
                None if world
                    .saved_transform(child.guid)
                    .and_then(|saved| saved.parent)
                    .is_some_and(|saved| saved.guid == parent.guid)
                    && skipped_at_load(reader, child.guid, holder.guid)? =>
                {
                    return Err(ChainGap::Skipped {
                        child: child.guid,
                        parent: parent.guid,
                    });
                }
                None if holder.group == child.group => {}
                None if !static_link(reader, child.guid, parent) => {
                    return Err(ChainGap::Joint {
                        child: child.guid,
                        parent: parent.guid,
                        group: child.group,
                        holder_group: holder.group,
                    });
                }
                None => {}
            }
            child = holder;
        }
        Err(ChainGap::Cycle)
    }

    /// Whether the saved-world load skips the saved link from `child` to
    /// `holder`: the holder's saved group differs and loads later.
    fn skipped_at_load(reader: &Reader, child: u64, holder: u64) -> Result<bool, ChainGap> {
        let world = &reader.world;
        let order = |guid| world.saved_order(guid).ok_or(ChainGap::Unsaved(guid));
        let group = |guid| world.saved_group(guid).ok_or(ChainGap::Unsaved(guid));
        Ok(group(holder)? != group(child)? && order(holder)? > order(child)?)
    }

    /// The step of a slot chain whose record pose OpenHood cannot tell.
    #[derive(Clone, Copy, Debug, PartialEq)]
    pub(crate) enum ChainGap {
        /// An object of the chain is unknown.
        Missing(u64),
        /// A saved link names an object without saved placement data.
        Unsaved(u64),
        /// The chain does not end at a root.
        Cycle,
        /// A child whose saved link the load skipped changed its pose while
        /// OpenHood keeps the parent.
        Skipped { child: u64, parent: u64 },
        /// A runtime link across groups to a bone, or to an animated joint
        /// without its static frame, at the object or above it.
        Joint {
            child: u64,
            parent: u64,
            group: u64,
            holder_group: u64,
        },
    }

    impl std::fmt::Display for ChainGap {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            match *self {
                Self::Missing(guid) => write!(f, "missing:{guid:016X}"),
                Self::Unsaved(guid) => write!(f, "unsaved:{guid:016X}"),
                Self::Cycle => f.write_str("cycle"),
                Self::Skipped { child, parent } => write!(f, "skipped:{child:016X}->{parent:016X}"),
                Self::Joint {
                    child,
                    parent,
                    group,
                    holder_group,
                } => write!(
                    f,
                    "joint:{child:016X}@{group:016X}->{parent:016X}@{holder_group:016X}"
                ),
            }
        }
    }

    /// Why the slot chain of `guid` leaves its record pose unknown, for the
    /// query trace; `None` when the chain is known.
    pub(crate) fn chain_gap(reader: &Reader, guid: u64) -> Option<ChainGap> {
        loaded_chain(reader, guid).err()
    }

    /// The body state of an object whose saved slot link the load skipped:
    /// its saved local pose stands as the world pose of a root.
    fn unlinked_state(reader: &Reader, object: &NativeObjectState) -> Option<BodyState> {
        let transform = reader.world.loaded_link(object.guid)?.detached?;
        Some(BodyState {
            position: transform.position,
            rotation: transform.rotation,
            shown: object.spatial.query_visible,
            visible_for_los: reader.world.visible_for_los(object.guid),
        })
    }

    /// The answer of one sight query, or why it was refused and the object
    /// or lot the refusal concerns.
    fn answer(
        reader: &mut Reader,
        eye: [f32; 3],
        target: u64,
        pass_through: bool,
    ) -> Result<bool, Option<(&'static str, u64)>> {
        if !eye.into_iter().all(f32::is_finite) {
            return Err(Some(("non-finite eye", 0)));
        }
        with_query_cache(reader, |cache| {
            let scene = cache.sight_scene(reader, false);
            scene
                .sees(reader, eye, target, pass_through)
                .map_err(|_| scene.refusal())
        })
    }

    /// [`can_see_object`] without recording a refusal: the answer or the
    /// refusal itself.
    #[cfg(test)]
    pub(crate) fn sight_answer(
        eye: [f32; 3],
        target: u64,
        pass_through: bool,
    ) -> Result<bool, Option<(&'static str, u64)>> {
        let mut readers = READERS.lock().map_err(|_| None)?;
        let reader = readers.active.as_mut().ok_or(None)?;
        answer(reader, eye, target, pass_through)
    }

    /// `World_CanSeeObjectImpl` tests visibility from `eye` to the target
    /// object. `pass_through` lets windows pass the line.
    pub(crate) fn can_see_object(eye: [f32; 3], target: u64, pass_through: bool) -> i8 {
        let Ok(mut readers) = READERS.lock() else {
            return 0;
        };
        let Some(reader) = readers.active.as_mut() else {
            return 0;
        };
        match answer(reader, eye, target, pass_through) {
            Ok(seen) => i8::from(seen),
            Err(refusal) => {
                refused_sight(
                    ENTRY,
                    refusal,
                    format_args!("eye={eye:?} target={target:016X} pass_through={pass_through}"),
                );
                record_unimplemented_in(reader, ENTRY);
                0
            }
        }
    }
}

#[cfg(native_stubs)]
pub(crate) use bridge::{
    can_see_object, chain_gap, model_box_record, sim_record, sim_stand, tree_record,
    unshaped_in_range, unshaped_reach, SimStand,
};
#[cfg(all(native_stubs, test))]
pub(crate) use bridge::{seed_bone_reach, sight_answer};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_bone_reach_sums_its_chain_scaled_by_the_bones_above() {
        let bone = |parent, hash, translation: [f32; 3], scale| oh_formats::rig::Bone {
            name: "".into(),
            parent,
            opposite: None,
            flags: 0,
            hash,
            translation,
            rotation: [0., 0., 0., 1.],
            scale,
            scale_shear: None,
            inverse_bind: None,
        };
        let bones = [
            bone(None, 1, [0., 1., 0.], [2., 1., 1.]),
            bone(Some(0), 2, [0., 0., 2.], [3., 3., 3.]),
            bone(Some(1), 3, [0., 0., 0.], [1., 1., 1.]),
        ];
        assert_eq!(chain_reach(&bones, 1), Some(1.));
        // The root's stretch of two doubles the child's two metres.
        assert_eq!(chain_reach(&bones, 2), Some(5.));
        assert_eq!(chain_reach(&bones, 3), Some(5.));
        assert_eq!(chain_reach(&bones, 4), None);
        let looped = [bone(Some(0), 1, [1., 0., 0.], [1., 1., 1.])];
        assert_eq!(chain_reach(&looped, 1), None);
    }

    /// Entries are (key, payload); reading returns the payload or fails.
    fn resolve(
        exact: Option<(u32, Option<&'static [u8]>)>,
        matches: &[(u32, Option<&'static [u8]>)],
    ) -> Result<[[f32; 3]; 2], BoundsFailure> {
        resolve_bounds(exact, matches, |e| e.0, |e| e.1.ok_or(()))
    }

    #[test]
    fn bounds_failures_name_the_lookup_step_that_failed() {
        const JUNK: &[u8] = b"junk";
        assert_eq!(resolve(None, &[]), Err(BoundsFailure::Missing));
        assert_eq!(
            resolve(None, &[(1, Some(JUNK)), (2, Some(JUNK))]),
            Err(BoundsFailure::Ambiguous)
        );
        assert_eq!(
            resolve(None, &[(1, None), (1, None)]),
            Err(BoundsFailure::Read)
        );
        assert_eq!(resolve(None, &[(1, Some(JUNK))]), Err(BoundsFailure::Parse));
        // The exact key wins even when the instance's copies disagree.
        assert_eq!(
            resolve(Some((3, None)), &[(1, Some(JUNK)), (2, Some(JUNK))]),
            Err(BoundsFailure::Read)
        );
    }

    #[test]
    fn only_mount_and_read_failures_are_retried() {
        let retried: Vec<_> = [
            BoundsFailure::Vfs,
            BoundsFailure::Missing,
            BoundsFailure::Ambiguous,
            BoundsFailure::Read,
            BoundsFailure::Parse,
        ]
        .into_iter()
        .filter(|failure| failure.transient())
        .collect();
        assert_eq!(retried, [BoundsFailure::Vfs, BoundsFailure::Read]);
    }

    #[test]
    fn only_a_point_past_the_radius_and_margin_clears_a_range() {
        let query = [10.0, 0.0, 10.0];
        assert!(clears_range([14.0, 0.0, 10.0], query, 3.0, 0.0));
        assert!(!clears_range([13.0, 0.0, 10.0], query, 3.0, 0.0));
        // The edge stays open to float rounding.
        assert!(!clears_range([13.0005, 0.0, 10.0], query, 3.0, 0.0));
        assert!(!clears_range([60.0, 0.0, 10.0], query, 3.0, UNSHAPED_REACH));
        assert!(clears_range([64.0, 0.0, 10.0], query, 3.0, UNSHAPED_REACH));
    }

    #[test]
    fn segments_measure_their_nearest_point() {
        let segment = [[0.0, 0.0, 0.0], [4.0, 0.0, 0.0]];
        assert_eq!(segment_distance_squared(segment, [2.0, 3.0, 0.0]), 9.0);
        assert_eq!(segment_distance_squared(segment, [6.0, 0.0, 0.0]), 4.0);
        assert_eq!(segment_distance_squared(segment, [-1.0, 0.0, 1.0]), 2.0);
    }

    #[test]
    fn lots_reach_past_their_padded_bounds() {
        let bounds = [-0.5, -0.5, 40.5, 40.5];
        let outside = [[22.5, 12.67, -1.55], [22.5, 11.88, -1.55]];
        assert!(!near_lot(outside, bounds, LOT_BUILD_REACH));
        assert!(near_lot(outside, bounds, ROOF_REACH));
        let crossing = [[-20.0, 1.0, 10.0], [60.0, 1.0, 10.0]];
        assert!(near_lot(crossing, bounds, 0.0));
    }
}

/// Mounted worlds for sight tests, shared with the route scene tests.
#[cfg(all(test, native_stubs))]
pub(in crate::saved_native_reader) mod bridge_tests {
    use super::super::{
        routes::direct_test::flat_ground, SavedNativeReader, SavedSpatialShape, READERS, TEST_WORLD,
    };
    use oh_formats::species_definitions::SpeciesBox;
    use oh_world::native_objects::{
        NativeLocation, NativeObjectState, NativeObjects, NativeSpatialComponents, NativeTransform,
    };

    const GLOBAL: u64 = 99;
    const SOURCE: u64 = 17;
    const TARGET: u64 = 18;
    const OTHER: u64 = 19;
    /// The managed Sim casts from its glasses slot, about this far above
    /// its feet.
    const EYE: [f32; 3] = [30., 2.69, 30.];

    pub(in crate::saved_native_reader) fn object(
        guid: u64,
        position: [f32; 3],
        sim: bool,
    ) -> NativeObjectState {
        NativeObjectState {
            guid,
            group: GLOBAL,
            group_origin: [0.; 3],
            group_heading: 0.,
            destination_frame: Some(Default::default()),
            spatial: NativeSpatialComponents {
                physics_visible_for_los: Some(true),
                sim,
                model: !sim,
                query_visible: true,
                ..Default::default()
            },
            lighting_dimmer: None,
            sacs: false,
            audio: false,
            catalog: None,
            preset: None,
            visual: None,
            slot_resource: None,
            managed_record: Some(guid as u32),
            transform: Some(NativeTransform {
                position,
                rotation: [0., 0., 0., 1.],
                parent: None,
            }),
            location: Some(NativeLocation {
                flags: 0,
                x: 1.,
                z: 1.,
                level: i32::MAX,
            }),
        }
    }

    /// Mounts a flat world with the objects and the Sim shapes by guid, and
    /// runs `f` while it stays mounted.
    pub(in crate::saved_native_reader) fn mounted<R>(
        objects: Vec<NativeObjectState>,
        shapes: &[(u64, SavedSpatialShape)],
        f: impl FnOnce(&SavedNativeReader) -> R,
    ) -> R {
        let _exclusive = TEST_WORLD
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let (_, map) = flat_ground();
        let mut routing = crate::saved_world_routing::routing_fixture(0, false);
        routing.heightmap = map;
        let mounted = SavedNativeReader::mount(
            NativeObjects::from_saved(objects).unwrap(),
            [],
            vec![],
            GLOBAL,
            vec![],
            Default::default(),
            Some(routing),
        )
        .unwrap();
        {
            let mut readers = READERS.lock().unwrap();
            let reader = readers.active.as_mut().unwrap();
            for &(guid, shape) in shapes {
                reader.spatial_shapes.insert(guid, shape);
            }
        }
        f(&mounted)
    }

    /// Asks whether the source Sim's eyes see `target`. Returns the answer
    /// and the number of calls recorded as unsupported.
    fn answer(
        objects: Vec<NativeObjectState>,
        shapes: &[(u64, SavedSpatialShape)],
        target: u64,
        pass_through: bool,
    ) -> (i8, usize) {
        mounted(objects, shapes, |mounted| {
            let seen = super::can_see_object(EYE, target, pass_through);
            let unsupported = mounted.unsupported_calls().unwrap().values().sum();
            (seen, unsupported)
        })
    }

    /// The source Sim looks at a second Sim 10 m away along X.
    fn see(
        extra: Vec<NativeObjectState>,
        shapes: &[(u64, SavedSpatialShape)],
        pass_through: bool,
    ) -> (i8, usize) {
        let mut objects = vec![
            object(SOURCE, [30., 1., 30.], true),
            object(TARGET, [40., 1., 30.], true),
        ];
        objects.extend(extra);
        let mut all = vec![
            (SOURCE, SavedSpatialShape::Human),
            (TARGET, SavedSpatialShape::Human),
        ];
        all.extend_from_slice(shapes);
        answer(objects, &all, TARGET, pass_through)
    }

    fn dog() -> SavedSpatialShape {
        SavedSpatialShape::Species(SpeciesBox {
            centre: [0., 0.4, 0.],
            half: [0.3, 0.4, 0.6],
        })
    }

    #[test]
    fn a_clear_line_between_two_sims_sees_the_target() {
        assert_eq!(see(vec![], &[], true), (1, 0));
    }

    #[test]
    fn a_model_box_on_the_line_blocks_it_even_when_passing_windows() {
        let mut chair = object(OTHER, [35., 1.5, 30.], false);
        // A null model key keeps the Model component's initial bounds.
        chair.visual = Some(oh_dbpf::Tgi {
            type_id: oh_formats::types::VPXY,
            group: 0,
            instance: 0,
        });
        assert_eq!(see(vec![chair], &[], true), (0, 0));
    }

    #[test]
    fn a_pet_near_the_line_does_not_stop_the_call() {
        let pet = object(OTHER, [35., 1., 34.], true);
        assert_eq!(see(vec![pet], &[(OTHER, dog())], true), (1, 0));
    }

    #[test]
    fn a_pet_target_is_cast_like_any_other_body() {
        // The species box replaces the human capsule of the target.
        assert_eq!(see(vec![], &[(TARGET, dog())], true), (1, 0));
    }

    #[test]
    fn a_target_without_a_physics_body_is_not_seen() {
        let mut shell = object(OTHER, [35., 1., 30.], false);
        shell.spatial.physics_visible_for_los = None;
        let objects = vec![object(SOURCE, [30., 1., 30.], true), shell];
        let shapes = [(SOURCE, SavedSpatialShape::Human)];
        assert_eq!(answer(objects, &shapes, OTHER, true), (0, 0));
    }
}
