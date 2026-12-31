//! Sims whose current position lies within a named object footprint.

use std::{borrow::Cow, ffi::c_void, ptr};

use oh_world::native_objects::{rotate_vector, NativeTransform};

use super::{extents::with_geometry, FootprintState, Lookup, PlantFrame};
use crate::{
    estimates::reciprocal,
    route_search::world_candidate::contours,
    saved_native_reader::{
        index_node, line_of_sight::IndexItem, sight, sim_shape, IndexNode, QueryCandidates,
        RangeMatch, Reader, INDEX_SIZE, QUERY_LOOKUP,
    },
};

pub(super) const ENTRY: &str = "Query_GetSimsOverlappingFootprint";

pub(crate) fn overlapping_sims(
    type_token: *mut c_void,
    owner: u64,
    name: u32,
    expansion: f32,
) -> *mut c_void {
    if type_token.is_null() {
        return ptr::null_mut();
    }
    let Lookup::Known(hits) = candidates(owner, name, expansion) else {
        return ptr::null_mut();
    };
    // Resolving script proxies can re-enter the world. Release the reader first.
    hits.result(
        type_token,
        ENTRY,
        QUERY_LOOKUP.get().copied(),
        ptr::null_mut(),
    )
}

pub(super) fn candidates(owner: u64, name: u32, expansion: f32) -> Lookup<QueryCandidates> {
    with_geometry(owner, ENTRY, |reader, state, pose, base, frames| {
        let mut hits = QueryCandidates::default();
        if let Some(area) = Area::new(state, name, pose, base, frames) {
            hits.add_range_matches(
                reader
                    .spatial_guids
                    .iter()
                    .filter_map(|&guid| area.body(reader, guid)),
            );
            // Reject by replacing the current item with the last one. Even
            // an unpublished or wrong-level body can change the final order.
            let mut i = 0;
            while i < hits.confirmed.len() {
                if area.includes(reader, hits.confirmed[i], expansion)? {
                    i += 1;
                } else {
                    hits.confirmed.swap_remove(i);
                }
            }
            // An unresolved body might reorder multiple survivors even if
            // that body itself fails the point test.
            if hits.confirmed.len() > 1 && !hits.uncertain.is_empty() {
                return None;
            }
            hits.uncertain
                .retain(|&guid| area.includes(reader, guid, expansion) != Some(false));
            hits.retain_queryable(reader);
        }
        Some(hits)
    })
}

fn level(value: i32) -> i32 {
    if value == i32::MAX {
        0
    } else {
        value
    }
}

/// Whether range queries look for this object's Sim body.
fn queried(reader: &Reader, guid: u64) -> Option<bool> {
    let object = reader.world.get(reader.world.handle_for_guid(guid)?)?;
    Some(
        object.spatial.query_visible
            && (object.spatial.sim || reader.spatial_shapes.contains_key(&guid)),
    )
}

/// The body of a Sim with a known shape, independent of the query.
pub(super) struct SimBody {
    guid: u64,
    item: IndexItem,
    exact: bool,
}

impl SimBody {
    fn of(reader: &Reader, guid: u64) -> Option<Self> {
        let shape = sim_shape(reader, guid)?;
        let (item, exact) = sight::sim_record(reader, guid, shape)?;
        Some(Self { guid, item, exact })
    }

    /// The bodies with their levels, in the order of the spatial list. A Sim
    /// without a known shape is left out: it is never a confirmed match.
    pub(super) fn all(reader: &Reader) -> Vec<(i32, Self)> {
        let body = |&guid: &u64| {
            if !queried(reader, guid)? {
                return None;
            }
            let object = reader.world.get(reader.world.handle_for_guid(guid)?)?;
            let floor = reader.location_fields(object, object.location?)?.level;
            Some((level(floor), Self::of(reader, guid)?))
        };
        reader.spatial_guids.iter().filter_map(body).collect()
    }

    pub(super) fn at(&self, center: [f32; 3], radius: f32) -> Option<RangeMatch> {
        let near = self.item.touches_range(self.exact, center, radius);
        if near == Some(false) {
            return None;
        }
        let node = index_node(self.item.center, self.item.bound_squared.sqrt())?;
        visits(&node, center, radius).then_some((self.guid, near, true, Some(node)))
    }
}

pub(super) struct Area<'a> {
    polygons: Vec<Cow<'a, [[f32; 2]]>>,
    level: i32,
    center: [f32; 3],
    radius: f32,
    inverse: [f32; 4],
    origin: [f32; 3],
}

impl<'a> Area<'a> {
    fn new(
        state: &'a FootprintState,
        name: u32,
        pose: NativeTransform,
        base: i32,
        frames: &[PlantFrame],
    ) -> Option<Self> {
        let mut polygons = Vec::new();
        let mut offset = None;
        let mut min = [f32::MAX; 2];
        // The spatial query seeds the maxima with the smallest positive
        // normal float, even for an outline wholly on the negative side.
        let mut max = [f32::MIN_POSITIVE; 2];
        let mut include = |[x, z, u, v]: [f32; 4]| {
            min = [min[0].min(x), min[1].min(z)];
            max = [max[0].max(u), max[1].max(v)];
        };
        for shape in state.named_areas(name) {
            offset = Some(shape.level);
            if shape.points.is_empty() {
                continue;
            }
            if frames.is_empty() {
                include(shape.bounds);
                polygons.push(Cow::Borrowed(shape.points.as_slice()));
            } else {
                for frame in frames {
                    let points: Vec<_> = shape
                        .points
                        .iter()
                        .map(|&point| frame.project(point))
                        .collect();
                    for &[x, z] in &points {
                        include([x, z, x, z]);
                    }
                    polygons.push(Cow::Owned(points));
                }
            }
        }
        if polygons.is_empty() {
            return None;
        }
        let mid = |i: usize| (max[i] + min[i]) * 0.5;
        let half = |i: usize| (max[i] - min[i]) * 0.5;
        let rotated = rotate_vector(pose.rotation, [mid(0), 0., mid(1)]);
        let [x, y, z, w] = pose.rotation;
        let scale = reciprocal((z * z + x * x) + (w * w + y * y));
        let inverse = [-x, -y, -z, w].map(|q| q * scale);
        Some(Self {
            polygons,
            level: level(base).wrapping_add(i32::from(offset?)),
            center: std::array::from_fn(|i| rotated[i] + pose.position[i]),
            radius: (half(1) * half(1) + half(0) * half(0)).sqrt(),
            inverse,
            origin: rotate_vector(inverse, pose.position),
        })
    }

    fn body(&self, reader: &Reader, guid: u64) -> Option<RangeMatch> {
        if !queried(reader, guid)? {
            return None;
        }
        let Some(body) = SimBody::of(reader, guid) else {
            return Some((
                guid,
                sight::unshaped_in_range(reader, guid, self.center, self.radius),
                true,
                None,
            ));
        };
        body.at(self.center, self.radius)
    }

    #[cfg(test)]
    fn touches(&self, body: &IndexItem, exact: bool) -> Option<bool> {
        body.touches_range(exact, self.center, self.radius)
    }

    fn includes(&self, reader: &Reader, guid: u64, expansion: f32) -> Option<bool> {
        let object = reader.world.get(reader.world.handle_for_guid(guid)?)?;
        let (Some(location), Some(_)) = (object.location, object.transform) else {
            return Some(false);
        };
        if level(reader.location_fields(object, location)?.level) != self.level {
            return Some(false);
        }
        let pose = reader.world.current_rigid_transform(guid)?;
        Some(self.contains(pose.position, expansion))
    }

    fn contains(&self, position: [f32; 3], expansion: f32) -> bool {
        // Rotate both world positions before subtracting. Rounding the
        // world-space difference first moves points across polygon edges.
        let [x, _, z] = rotate_vector(self.inverse, position);
        let point = [x - self.origin[0], z - self.origin[2]];
        self.polygons.iter().any(|polygon| {
            if expansion > 0. {
                contours::covers(polygon, point, expansion)
            } else {
                contours::inside(polygon, point)
            }
        })
    }
}

/// The loose quadtree visits a child for an interior centre or a strict
/// intersection with its square. A mere external tangency is pruned.
pub(super) fn visits(node: &IndexNode, [x, _, z]: [f32; 3], radius: f32) -> bool {
    let mut span = INDEX_SIZE;
    let (mut cx, mut cz) = (span * 0.5, span * 0.5);
    for &child in &node.0 {
        span *= 0.5;
        cx += if child & 1 == 0 { -0.5 } else { 0.5 } * span;
        cz += if child & 2 == 0 { -0.5 } else { 0.5 } * span;
        let gap = |c: f32, p: f32| (c - span * 0.75 - p).max(p - (c + span * 0.75));
        let (dx, dz) = (gap(cx, x), gap(cz, z));
        if dx > 0. && dz > 0. {
            if dx * dx + dz * dz >= radius * radius {
                return false;
            }
        } else if dx.max(dz) > 0. && dx.max(dz) >= radius {
            return false;
        }
    }
    true
}

#[cfg(test)]
mod tests;
