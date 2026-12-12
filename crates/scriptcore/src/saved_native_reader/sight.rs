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
/// bounds. Wall boxes are 0.075 m thick on each side of a tile edge
/// (`0xFF2ABC` in `0xB51290`); the others stand on the lot's tiles.
pub(super) const LOT_BUILD_REACH: f32 = 1.0;
/// Horizontal reach of roof collision fields past the padded lot bounds
/// (`0xB98430` sizes them from the roof mesh, overhang included).
pub(super) const ROOF_REACH: f32 = 10.0;
/// Bounds a Model component starts with (`0x94AA60`).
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

#[cfg(native_stubs)]
mod bridge {
    use super::super::line_of_sight::{
        self, IndexItem, SightHit, SightWorld, Unsupported, ENABLED, LINE_OF_SIGHT_MASK,
    };
    use super::super::physics_bodies::{body, rotation_from_axes, BodySource, BodyState};
    use super::super::{Reader, SavedSpatialShape, READERS};
    use super::*;
    use oh_dbpf::Tgi;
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

    /// The body state a query record is built from, and whether it is the
    /// game's own: a root object's saved world transform is, while a slot
    /// child's pose is composed through its parents and may round
    /// differently.
    fn query_state(reader: &Reader, guid: u64) -> Option<(BodyState, bool)> {
        let object = reader.world.get(reader.world.handle_for_guid(guid)?)?;
        let root = object
            .transform
            .is_some_and(|transform| transform.parent.is_none());
        if root {
            if let Some(transform) = object.world_transform() {
                let state = BodyState {
                    position: transform.position,
                    rotation: transform.rotation,
                    shown: object.spatial.query_visible,
                    visible_for_los: reader.world.visible_for_los(guid),
                };
                return Some((state, true));
            }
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
    /// A null key keeps the Model component's initial bounds (`0x94AA60`).
    fn model_bounds(key: Tgi) -> Option<[[f32; 3]; 2]> {
        type Bounds = Option<[[f32; 3]; 2]>;
        static CACHE: OnceLock<Mutex<HashMap<Tgi, Bounds>>> = OnceLock::new();
        if key.instance == 0 {
            return Some(INITIAL_MODEL_BOUNDS);
        }
        let cache = CACHE.get_or_init(Default::default);
        if let Some(found) = cache.lock().ok()?.get(&key) {
            return *found;
        }
        let bounds = crate::resources::player_vfs().ok().and_then(|vfs| {
            let entry = vfs.get(&key).or_else(|| {
                let matches = vfs.instance_matches(key.type_id, key.instance);
                let first = *matches.first()?;
                matches
                    .iter()
                    .all(|other| other.tgi() == first.tgi())
                    .then_some(first)
            })?;
            oh_formats::objd::parse_vpxy_bounds(&vfs.read(&entry).ok()?).ok()
        });
        cache.lock().ok()?.insert(key, bounds);
        bounds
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
    /// (`0x681B40`, bound flag off) measures from the record's centre and
    /// from the centre moved down by the shape's offset; a model box has no
    /// offset (`0x67DEE0`). `Some(false)` when the body is out of range or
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
        let Some(state) = state(reader, guid) else {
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
    /// The loader restores slot attachments within a manager before any
    /// object joins it, so a child's record stands at the parent's world
    /// pose times the slot's static frame times the child's local pose,
    /// which `world_pose` composes. An attachment to a parent in another
    /// group may be skipped on load, so such a child gives `None`.
    pub(crate) fn model_box_record(reader: &Reader, guid: u64) -> Option<([f32; 3], f32, bool)> {
        let object = reader.world.get(reader.world.handle_for_guid(guid)?)?;
        if object.spatial.sim
            || !object.spatial.model
            || reader.spatial_shapes.contains_key(&guid)
            || !attached_within_group(reader, guid)?
        {
            return None;
        }
        let bounds = reader
            .world
            .model_bounds_source(guid)
            .or(object.visual)
            .and_then(model_bounds)?;
        let source = BodySource::Model {
            bounds,
            steering: object.spatial.steering,
        };
        let (state, exact) = query_state(reader, guid)?;
        let item = body(source, state)?;
        Some((item.center, item.bound_squared.sqrt(), exact))
    }

    /// Whether every ancestor of a saved object lies in the object's own
    /// group; `None` for an unknown object or a chain longer than the world.
    fn attached_within_group(reader: &Reader, guid: u64) -> Option<bool> {
        let object = reader.world.get(reader.world.handle_for_guid(guid)?)?;
        let group = object.group;
        let mut parent = object.transform?.parent.map(|parent| parent.guid);
        for _ in 0..reader.world.len() {
            let Some(current) = parent else {
                return Some(true);
            };
            let ancestor = reader.world.get(reader.world.handle_for_guid(current)?)?;
            if ancestor.group != group {
                return Some(false);
            }
            parent = ancestor.transform.and_then(|t| t.parent).map(|p| p.guid);
        }
        None
    }

    /// `World_CanSeeObjectImpl` (`0x78F090`).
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
