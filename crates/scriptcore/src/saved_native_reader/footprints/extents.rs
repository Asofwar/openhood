//! Named FTPT bounds in the owner's current world frame.

use oh_formats::lot::PlantGroup;
use oh_world::native_objects::{rotate_vector, NativeTransform};

use super::{with_component, FootprintState, Lookup, ObjectFootprint};

const ENTRY: &str = "World_ObjectGetFootprintExtents";

/// A missing name still supplies all three outputs. Missing components do not.
#[derive(Debug, PartialEq)]
pub(crate) struct Extents {
    pub(crate) found: bool,
    pub(crate) min: [f32; 2],
    pub(crate) max: [f32; 2],
    pub(crate) level: i8,
}

/// Relative XZ frame applied to a grouped plant's local FTPT vertices
/// before the owner's world rotation. A lone plant uses the unscaled FTPT.
#[derive(Clone, Debug, PartialEq)]
pub(in crate::saved_native_reader) struct PlantFrame {
    axis: [f32; 2],
    pub(in crate::saved_native_reader) origin: [f32; 2],
}

impl PlantFrame {
    pub(in crate::saved_native_reader) fn group(group: &PlantGroup) -> Option<Box<[Self]>> {
        if group.instances.len() < 2 {
            return Some(Box::default());
        }
        // Only the first horizontal axis and translation survive the
        // component load. Invert the first frame without normalizing it.
        let root = &group.instances[0].columns;
        let [a, _, b, _] = root[0];
        let [x, _, z, _] = root[3];
        let det = a * a + b * b;
        if det == 0. || !det.is_finite() {
            return None;
        }
        let tx = -(a * x + b * z) / det;
        let tz = (b * x - a * z) / det;
        let (u, v) = (a / det, b / det);
        group
            .instances
            .iter()
            .map(|instance| {
                let [c, _, s, _] = instance.columns[0];
                let [x, _, z, _] = instance.columns[3];
                let axis = [u * c + v * s, u * s - v * c].map(|t| t * instance.instance_factor);
                let origin = [(u * x + v * z) + tx, (u * z - v * x) + tz];
                axis.iter()
                    .chain(&origin)
                    .all(|v| v.is_finite())
                    .then_some(Self { axis, origin })
            })
            .collect()
    }

    /// How far the plant gets from the owner when its own areas get so far.
    pub(super) fn reach(&self, own: f32) -> f32 {
        let [[c, s], [x, z]] = [self.axis, self.origin];
        c.hypot(s) * own + x.hypot(z)
    }

    pub(super) fn project(&self, [x, z]: [f32; 2]) -> [f32; 2] {
        let [c, s] = self.axis;
        [
            (c * x + self.origin[0]) - s * z,
            (s * x + self.origin[1]) + c * z,
        ]
    }
}

/// Resolve the world frame, slot-inherited level and both contour lists
/// from a single reader snapshot for either named query.
pub(super) fn with_geometry<R>(
    guid: u64,
    entry: &'static str,
    apply: impl FnOnce(
        &super::super::Reader,
        &FootprintState,
        NativeTransform,
        i32,
        &[PlantFrame],
    ) -> Option<R>,
) -> Lookup<R> {
    with_component(
        guid,
        entry,
        |object| object.transform.is_some() && object.location.is_some(),
        |reader, outlines| {
            let state = match reader.footprints.get(&guid)? {
                ObjectFootprint::Loaded(state) => state,
                _ => outlines?,
            };
            let object = reader.world.get(reader.world.handle_for_guid(guid)?)?;
            let transform = reader.world.current_rigid_transform(guid)?;
            let level = reader.location_fields(object, object.location?)?.level;
            let frames = if object.spatial.tree {
                reader
                    .components
                    .get(&guid)?
                    .tree
                    .as_ref()?
                    .footprint
                    .as_deref()?
            } else {
                &[]
            };
            apply(reader, state, transform, level, frames)
        },
    )
}

pub(crate) fn query(guid: u64, name: u32) -> Option<Extents> {
    let result = with_geometry(guid, ENTRY, |_, state, transform, level, frames| {
        Some(bounds(state, name, transform, level, frames))
    });
    match result {
        Lookup::Known(extents) => Some(extents),
        Lookup::Absent | Lookup::Unknown => None,
    }
}

fn bounds(
    state: &FootprintState,
    name: u32,
    transform: NativeTransform,
    level: i32,
    frames: &[PlantFrame],
) -> Extents {
    let base = if level == i32::MAX { 0 } else { level as i8 };
    let mut offset = None;
    let mut min = [f32::MAX; 2];
    let mut max = [f32::MIN; 2];
    let [tx, _, tz] = transform.position;
    let mut include = |[x, z]: [f32; 2]| {
        let [x, _, z] = rotate_vector(transform.rotation, [x, 0., z]);
        for (axis, value) in [x + tx, z + tz].into_iter().enumerate() {
            if value <= min[axis] {
                min[axis] = value;
            }
            if value >= max[axis] {
                max[axis] = value;
            }
        }
    };
    for shape in state.named_areas(name) {
        offset = Some(shape.level);
        let points = &shape.points;
        if frames.is_empty() {
            points.iter().copied().for_each(&mut include);
        } else {
            for frame in frames {
                for &point in points {
                    include(frame.project(point));
                }
            }
        }
    }
    Extents {
        found: offset.is_some(),
        min,
        max,
        level: base.wrapping_add(offset.unwrap_or(i8::MIN)),
    }
}

#[cfg(test)]
#[allow(unsafe_code)]
pub(super) mod tests;
