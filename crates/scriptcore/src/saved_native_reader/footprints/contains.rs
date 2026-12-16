//! Named footprint queries. A single point is tested in world XZ, while
//! a list of object IDs is tested in the owner's local frame.

use super::{
    extents::with_geometry, with_component, FootprintState, Lookup, ObjectFootprint, PlantFrame,
};
use crate::{
    route_search::{planner::world_grid::point_inside, world_lot::LotView},
    saved_native_reader::{manager_for_position, record_unimplemented, Reader},
};
use oh_world::native_objects::{rotate_vector, NativeTransform};
use std::{borrow::Cow, collections::HashMap, ffi::c_void, ptr};

const POINT: &str = "World_ObjectFootprintContainsPoint";
const POINTS: &str = "World_ObjectFootprintContainsPoints";
const NAMES: &str = "World_ObjectGetFootprintNameHashes";

pub(crate) fn names(guid: u64) -> *mut c_void {
    names_to(guid, crate::slots::allocate_counted_words)
}

/// Preserve the difference between a missing footprint and an empty one.
pub(crate) fn names_array(guid: u64) -> *mut c_void {
    names_to(guid, crate::native::safearray::allocate_allow_empty)
}

fn names_to(guid: u64, allocate: fn(&[u32]) -> anyhow::Result<*mut c_void>) -> *mut c_void {
    let result = with_component(
        guid,
        NAMES,
        |_| true,
        |reader, outlines| {
            let state = match reader.footprints.get(&guid)? {
                ObjectFootprint::Loaded(state) => state,
                _ => outlines?,
            };
            match state.primary_names() {
                None => Some(ptr::null_mut()),
                Some(words) => allocate(&words).ok(),
            }
        },
    );
    match result {
        Lookup::Known(p) => p,
        _ => ptr::null_mut(),
    }
}

type Polygon<'a> = Cow<'a, [[f32; 2]]>;
struct Outlines<'a> {
    level: i8,
    shapes: Vec<Polygon<'a>>,
}

impl<'a> Outlines<'a> {
    fn new(state: &'a FootprintState, name: u32, level: i32, frames: &[PlantFrame]) -> Self {
        let mut offset = i8::MIN;
        let mut shapes = Vec::new();
        for area in state.named_areas(name) {
            offset = area.level;
            if area.points.is_empty() {
                continue;
            }
            if frames.is_empty() {
                shapes.push(Cow::Borrowed(area.points.as_slice()));
            } else {
                for frame in frames {
                    let points = area
                        .points
                        .iter()
                        .map(|&point| frame.project(point))
                        .collect::<Vec<_>>();
                    shapes.push(Cow::Owned(points));
                }
            }
        }
        let base = if level == i32::MAX { 0 } else { level as i8 };
        Self {
            level: base.wrapping_add(offset),
            shapes,
        }
    }

    fn world_contains(&self, pose: NativeTransform, [x, _, z]: [f32; 3]) -> bool {
        self.shapes.iter().any(|polygon| {
            // Only the scalar entry works through a 16-vertex scratch area.
            let mut vertices = [[0.; 2]; 16];
            let count = polygon.len().min(vertices.len());
            for (output, &[px, pz]) in vertices.iter_mut().zip(polygon.iter()) {
                let [dx, _, dz] = rotate_vector(pose.rotation, [px, 0., pz]);
                *output = [dx + pose.position[0], dz + pose.position[2]];
            }
            point_inside(&vertices[..count], [x, z])
        })
    }

    fn hits<Index: TryFrom<usize>>(
        &self,
        pose: NativeTransform,
        ids: &[u64],
        reader: &Reader,
    ) -> Option<Vec<Index>> {
        let mut indices = Vec::new();
        if self.shapes.is_empty() {
            return Some(indices);
        }
        let [x, y, z, w] = pose.rotation;
        let scale = crate::estimates::reciprocal(((w * w + y * y) + z * z) + x * x);
        if !scale.is_finite() {
            return None;
        }
        let inverse = [-x * scale, -y * scale, -z * scale, w * scale];
        let origin = rotate_vector(inverse, pose.position);
        let mut lots = HashMap::new();
        for (i, &guid) in ids.iter().enumerate() {
            let world = &reader.world;
            if world
                .handle_for_guid(guid)
                .and_then(|h| world.get(h)?.transform)
                .is_none()
            {
                continue;
            }
            let position = reader.world.current_rigid_transform(guid)?.position;
            if !on_level(reader, &mut lots, position, self.level)? {
                continue;
            }
            let [x, _, z] = rotate_vector(inverse, position);
            let point = [x - origin[0], z - origin[2]];
            for polygon in &self.shapes {
                if point_inside(polygon, point) {
                    indices.push(Index::try_from(i).ok()?);
                }
            }
        }
        Some(indices)
    }
}

// This is the level nearest the supplied XYZ, not necessarily the level
// stored by the object whose position we are testing. Off-lot points pass.
fn on_level(
    reader: &Reader,
    lots: &mut HashMap<u64, LotView>,
    point: [f32; 3],
    level: i8,
) -> Option<bool> {
    if reader.routing.is_none() && reader.lot_ids.is_empty() {
        return Some(true);
    }
    let global = reader.global_object_group;
    let id = manager_for_position(global, &reader.lot_ids, reader.routing.as_ref(), 0, point)?;
    if id == global {
        return Some(true);
    }
    let lot = match lots.entry(id) {
        std::collections::hash_map::Entry::Occupied(entry) => entry.into_mut(),
        std::collections::hash_map::Entry::Vacant(entry) => {
            let package = crate::save_resource_scope::active_package().ok()??;
            entry.insert(LotView::read(&package, id)?)
        }
    };
    Some(lot.nearest_level(lot.local(point), false).ok()? as i8 == level)
}

pub(crate) fn point(guid: u64, name: u32, position: [f32; 3]) -> i8 {
    let result = with_geometry(guid, POINT, |reader, state, pose, level, frames| {
        let shape = Outlines::new(state, name, level, frames);
        Some(
            !shape.shapes.is_empty()
                && on_level(reader, &mut HashMap::new(), position, shape.level)?
                && shape.world_contains(pose, position),
        )
    });
    i8::from(matches!(result, Lookup::Known(true)))
}

fn hits<Index: TryFrom<usize>>(guid: u64, name: u32, ids: &[u64]) -> Option<Vec<Index>> {
    if ids.is_empty() {
        return None;
    }
    let result = with_geometry(guid, POINTS, |reader, state, pose, level, frames| {
        Outlines::new(state, name, level, frames).hits::<Index>(pose, ids, reader)
    });
    match result {
        Lookup::Known(indices) if !indices.is_empty() => Some(indices),
        _ => None,
    }
}

/// The original output contains signed array indices, not object IDs.
///
/// # Safety
/// The input is a borrowed UI8 descriptor. Output is a live ref I4 slot.
#[allow(unsafe_code)]
pub(crate) unsafe fn points_array(
    guid: u64,
    name: u32,
    input: *mut c_void,
    output: *mut c_void,
) -> i8 {
    if output.is_null() {
        return 0;
    }
    // SAFETY: the descriptor is borrowed during the copy only.
    let Some(ids) = (unsafe { crate::native::safearray::read::<u64>(input) }) else {
        record_unimplemented(POINTS);
        return 0;
    };
    let Some(indices) = ids.and_then(|ids| hits::<i32>(guid, name, &ids)) else {
        return 0;
    };
    // SAFETY: the caller owns the writable result slot of the original ABI.
    if unsafe { crate::native::safearray::replace(output, &indices) }.is_err() {
        record_unimplemented(POINTS);
        return 0;
    }
    1
}

/// The input block belongs to SlotNamesMarshaler. On success the managed
/// caller adopts a separate block of indices. On failure leave its old
/// array alone.
#[allow(unsafe_code)]
pub(crate) unsafe fn points(guid: u64, name: u32, input: *const c_void, output: *mut c_void) -> i8 {
    if output.is_null() {
        return 0;
    }
    // SAFETY: the input is packed by the object-ids marshaler.
    let Some(ids) = (unsafe { crate::native::object_ids(input) }) else {
        record_unimplemented(POINTS);
        return 0;
    };
    let Some(indices) = ids.and_then(|ids| hits::<u32>(guid, name, &ids)) else {
        return 0;
    };
    let Ok(block) = crate::slots::allocate_words(&indices) else {
        record_unimplemented(POINTS);
        return 0;
    };
    // SAFETY: the adapter passes a writable native pointer, initialized to null.
    unsafe { output.cast::<*mut c_void>().write_unaligned(block) };
    1
}
