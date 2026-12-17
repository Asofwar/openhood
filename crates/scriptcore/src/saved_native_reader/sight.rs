//! `World_CanSeeObjectImpl` over the records OpenHood can place in the
//! TS3W spatial index.
//!
//! Sim capsules are built exactly. Every other source is only excluded:
//! the answer is given when no record of that source can lie on the sight
//! line, and the call stays unsupported otherwise. Lot floor groups and
//! the passes through doors, windows and floors are not reproduced, so a
//! line that first meets anything but a Sim is unsupported too.
#![cfg_attr(not(native_stubs), allow(dead_code))]

/// Horizontal reach of walls, fences, stairs and floors past the padded lot
/// bounds. Wall boxes extend 0.075 m on each side of a tile edge. The other
/// shapes stand on the lot's tiles.
pub(super) const LOT_BUILD_REACH: f32 = 1.0;
/// Horizontal reach of roof collision fields past the padded lot bounds.
/// The fields follow the roof mesh, including its overhang.
pub(super) const ROOF_REACH: f32 = 10.0;
/// Bounds a Model component starts with.
pub(super) const INITIAL_MODEL_BOUNDS: [[f32; 3]; 2] = [[-0.5, 0.0, -0.5], [0.5, 1.0, 0.5]];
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

/// Whether the segment stays above the terrain heightfield: its lowest point
/// is above every height sample of the one-metre cells under it. A
/// heightfield surface never rises above its highest sample. `None` when
/// a sample is missing.
pub(super) fn above_terrain(
    segment: [[f32; 3]; 2],
    height: impl Fn(u32, u32) -> Option<f32>,
) -> Option<bool> {
    let [start, end] = segment;
    let span = |axis: usize| {
        let (low, high) = (start[axis].min(end[axis]), start[axis].max(end[axis]));
        (low.floor(), high.ceil())
    };
    let ((x0, x1), (z0, z1)) = (span(0), span(2));
    if x0 < 0.0 || z0 < 0.0 {
        return None;
    }
    let lowest = start[1].min(end[1]);
    let mut highest = f32::MIN;
    for z in z0 as u32..=z1 as u32 {
        for x in x0 as u32..=x1 as u32 {
            highest = highest.max(height(x, z)?);
        }
    }
    Some(lowest > highest)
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

#[cfg(native_stubs)]
pub(super) mod bridge {
    use super::super::line_of_sight::{
        self, IndexItem, SightHit, SightWorld, Unsupported, ENABLED, LINE_OF_SIGHT_MASK,
    };
    use super::super::physics_bodies::{body, rotation_from_axes, BodySource, BodyState};
    use super::super::{Reader, SavedSpatialShape, READERS};
    use super::*;
    use oh_dbpf::Tgi;
    use oh_world::native_objects::NativeObjectState;
    use std::collections::HashMap;
    use std::sync::{Mutex, OnceLock};

    const ENTRY: &str = "World_CanSeeObjectImpl";

    struct Sims<'a> {
        target: u64,
        guids: Vec<u64>,
        /// Whether each Sim stands on a lot and so in a lot floor group.
        on_lot: Vec<bool>,
        items: &'a [IndexItem],
    }

    impl SightWorld for Sims<'_> {
        fn cast(
            &mut self,
            eye: [f32; 3],
            target: [f32; 3],
        ) -> Result<Option<SightHit>, Unsupported> {
            let mask = LINE_OF_SIGHT_MASK | ENABLED;
            let Some((index, point)) = line_of_sight::segment(eye, target, mask, self.items) else {
                return Ok(None);
            };
            let guid = self.guids[index];
            // A hidden lot level would drop the record from the cast.
            if guid != self.target && self.on_lot[index] {
                return Err(Unsupported);
            }
            Ok(Some(SightHit {
                guid,
                point,
                flags: self.items[index].flags,
                floor_shape: false,
            }))
        }

        fn through_door(
            &mut self,
            _: &SightHit,
            _: [f32; 3],
        ) -> Result<Option<[f32; 3]>, Unsupported> {
            Err(Unsupported)
        }

        fn through_window(
            &mut self,
            _: &SightHit,
            _: [f32; 3],
        ) -> Result<Option<[f32; 3]>, Unsupported> {
            Err(Unsupported)
        }

        fn open_floor(&mut self, _: [f32; 3]) -> Result<bool, Unsupported> {
            Err(Unsupported)
        }
    }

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
        if let Some(transform) = reader.world.spatial_transform(guid) {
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

    /// The index record of a Sim's body and whether its centre is exact.
    pub(crate) fn sim_record(
        reader: &Reader,
        guid: u64,
        shape: SavedSpatialShape,
    ) -> Option<(IndexItem, bool)> {
        let source = match shape {
            SavedSpatialShape::Human => BodySource::Human,
            SavedSpatialShape::Species(species) => BodySource::Species {
                centre: species.centre,
                half: species.half,
            },
        };
        let (state, exact) = query_state(reader, guid)?;
        Some((body(source, state)?, exact))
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

    /// VPXY bounds by model key; `None` when the proxy cannot be read.
    ///
    /// Saved keys name group 0 while the installed proxies sit in group 1,
    /// so a key without an exact match takes the proxy of its instance when
    /// all mounted copies share one key.
    /// A null key keeps the Model component's initial bounds. A failed mount
    /// or read is not cached, so a later query tries again.
    pub(in crate::saved_native_reader) fn model_bounds(key: Tgi) -> Option<[[f32; 3]; 2]> {
        type Bounds = Option<[[f32; 3]; 2]>;
        static CACHE: OnceLock<Mutex<HashMap<Tgi, Bounds>>> = OnceLock::new();
        if key.instance == 0 {
            return Some(INITIAL_MODEL_BOUNDS);
        }
        let cache = CACHE.get_or_init(Default::default);
        if let Some(found) = cache.lock().ok()?.get(&key) {
            return *found;
        }
        let bounds = crate::resources::player_vfs()
            .map_err(|_| BoundsFailure::Vfs)
            .and_then(|vfs| {
                resolve_bounds(
                    vfs.get(&key),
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

    pub(in crate::saved_native_reader) fn ray_state(
        reader: &Reader,
        guid: u64,
    ) -> Option<BodyState> {
        query_state(reader, guid).map(|(body, _)| body)
    }

    fn lot_has_roof(lot: u64) -> Option<bool> {
        let package = crate::save_resource_scope::active_package().ok()??;
        crate::save_handles::lot_has_roof_pieces(&package, lot).ok()
    }

    /// The answer when no record OpenHood cannot build lies on the line.
    fn decide(reader: &Reader, eye: [f32; 3], target: u64) -> Result<bool, Unsupported> {
        if !matches!(
            reader.spatial_shapes.get(&target),
            Some(SavedSpatialShape::Human)
        ) {
            return Err(Unsupported);
        }
        let Some(target_body) = state(reader, target).and_then(|s| body(BodySource::Human, s))
        else {
            return Ok(false);
        };
        let segment = [eye, target_body.center];
        let near =
            |point: [f32; 3], reach: f32| segment_distance_squared(segment, point) <= reach * reach;

        let mut guids = Vec::new();
        let mut on_lot = Vec::new();
        let mut items = Vec::new();
        for object in reader.world.iter() {
            if object.spatial.physics_visible_for_los.is_none() {
                continue;
            }
            let guid = object.guid;
            let Some(state) = state(reader, guid) else {
                continue;
            };
            match reader.spatial_shapes.get(&guid) {
                Some(SavedSpatialShape::Human) => {
                    if let Some(item) = body(BodySource::Human, state) {
                        guids.push(guid);
                        on_lot.push(object.location.is_some_and(|at| at.level != i32::MAX));
                        items.push(item);
                    }
                }
                Some(SavedSpatialShape::Species(_)) => {
                    if near(state.position, UNSHAPED_REACH) {
                        return Err(Unsupported);
                    }
                }
                None if object.spatial.sim => {
                    if near(state.position, UNSHAPED_REACH) {
                        return Err(Unsupported);
                    }
                }
                None => {
                    let bounds = reader
                        .world
                        .model_bounds_source(guid)
                        .or(object.visual)
                        .and_then(model_bounds);
                    let Some(bounds) = bounds else {
                        if near(state.position, UNSHAPED_REACH) {
                            return Err(Unsupported);
                        }
                        continue;
                    };
                    // Whatever its group, a model body on the line decides
                    // through state OpenHood does not keep.
                    let source = BodySource::Model {
                        bounds,
                        steering: true,
                    };
                    if let Some(item) = body(source, state) {
                        let mask = LINE_OF_SIGHT_MASK | ENABLED;
                        if line_of_sight::segment(eye, segment[1], mask, &[item]).is_some() {
                            return Err(Unsupported);
                        }
                    }
                }
            }
        }

        let routing = reader.routing.as_ref().ok_or(Unsupported)?;
        let heights = |x: u32, z: u32| routing.heightmap.sample_height(x as f32, z as f32);
        if above_terrain(segment, heights) != Some(true) {
            return Err(Unsupported);
        }
        for lot in &routing.lots {
            let local = segment.map(|point| lot.world_to_local(point));
            if near_lot(local, lot.local_bounds(), LOT_BUILD_REACH) {
                return Err(Unsupported);
            }
            if near_lot(local, lot.local_bounds(), ROOF_REACH)
                && lot_has_roof(lot.id()) != Some(false)
            {
                return Err(Unsupported);
            }
        }

        let mut world = Sims {
            target,
            guids,
            on_lot,
            items: &items,
        };
        line_of_sight::can_see(&mut world, eye, target, segment[1], &[], true)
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
        let state = match loaded_chain(reader, guid) {
            Some(LoadedChain::Unlinked) => unlinked_state(reader, object),
            Some(LoadedChain::Above) => return UnshapedReach::Unknown,
            _ => state(reader, guid),
        };
        let Some(state) = state else {
            return UnshapedReach::Unknown;
        };
        if sim || (!spatial.model && !spatial.effect) {
            // A Sim without a restored shape, or a plant [`tree_record`]
            // could not place.
            return UnshapedReach::Point(state.position, UNSHAPED_REACH);
        }
        let Some(bounds) = reader
            .world
            .model_bounds_source(guid)
            .or(object.visual)
            .and_then(model_bounds)
        else {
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
    /// gives `None`.
    pub(crate) fn model_box_record(reader: &Reader, guid: u64) -> Option<([f32; 3], f32, bool)> {
        let object = reader.world.get(reader.world.handle_for_guid(guid)?)?;
        if object.spatial.sim || !object.spatial.model || reader.spatial_shapes.contains_key(&guid)
        {
            return None;
        }
        let chain = loaded_chain(reader, guid)?;
        let bounds = reader
            .world
            .model_bounds_source(guid)
            .or(object.visual)
            .and_then(model_bounds)?;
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
    /// link the object no longer holds as saved is known only within one
    /// group. `None` for an unknown object, a cyclic chain, or a link across
    /// groups that is not the saved one.
    fn loaded_chain(reader: &Reader, guid: u64) -> Option<LoadedChain> {
        let world = &reader.world;
        let mut child = world.get(world.handle_for_guid(guid)?)?;
        for depth in 0..world.len() {
            let Some(parent) = child.transform.and_then(|t| t.parent) else {
                return Some(LoadedChain::Linked);
            };
            let holder = world.get(world.handle_for_guid(parent.guid)?)?;
            match world.loaded_link(child.guid) {
                Some(link) => {
                    if world.saved_group(holder.guid)? != link.group
                        && world.saved_order(holder.guid)? > world.saved_order(child.guid)?
                    {
                        return Some(if depth == 0 {
                            LoadedChain::Unlinked
                        } else {
                            LoadedChain::Above
                        });
                    }
                }
                None if holder.group == child.group => {}
                None => return None,
            }
            child = holder;
        }
        None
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

    /// `World_CanSeeObjectImpl` tests visibility from `eye` to the target object.
    pub(crate) fn can_see_object(eye: [f32; 3], target: u64, pass_through: bool) -> i8 {
        let answer = {
            let Ok(readers) = READERS.lock() else {
                return 0;
            };
            let Some(reader) = readers.active.as_ref() else {
                return 0;
            };
            if !eye.into_iter().all(f32::is_finite) {
                Err(Unsupported)
            } else {
                // Passing through needs a door, window or floor hit, which
                // already makes the call unsupported.
                let _ = pass_through;
                decide(reader, eye, target)
            }
        };
        match answer {
            Ok(seen) => i8::from(seen),
            Err(Unsupported) => {
                super::super::record_unimplemented(ENTRY);
                0
            }
        }
    }
}

#[cfg(native_stubs)]
pub(crate) use bridge::{
    can_see_object, model_box_record, sim_record, tree_record, unshaped_in_range, unshaped_reach,
};

#[cfg(test)]
mod tests {
    use super::*;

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
    fn terrain_clears_only_below_the_lowest_point() {
        let flat = |_, _| Some(16.75);
        let line = [[759.7, 18.4, 1222.4], [759.7, 17.6, 1222.4]];
        assert_eq!(above_terrain(line, flat), Some(true));
        let bump = |x, z| Some(if (x, z) == (760, 1223) { 17.7 } else { 16.75 });
        assert_eq!(above_terrain(line, bump), Some(false));
        assert_eq!(above_terrain(line, |_, _| None), None);
        assert_eq!(
            above_terrain([[-1.0, 5.0, 0.0], [1.0, 5.0, 0.0]], flat),
            None
        );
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
