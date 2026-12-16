//! Placement at one supplied world pose. See docs/scriptcore/WorldPlacementPQI.md.
#![allow(unsafe_code)]

use super::{
    ground_height, map_tag,
    offscreen_road::{blocking_follower, slope},
    placement::{PlacementSubject, PlacementTest, Refusal, ROUTABLE},
    Reader, READERS,
};
use crate::{
    road_network::RoadPlace,
    route_plan::Unsupported,
    route_search::{
        radial::{normalize, signed_angle},
        world::{RouteFilter, SavedSearchWorld},
        world_candidate::WorldSources,
        SearchWorld,
    },
};
use oh_world::native_objects::{rotate_vector, NativeObjectState};
use std::ffi::c_void;

pub(crate) mod errors;

const ENTRY: &str = "World_TestObjectPlacementPQI";
const SKIP_SLOPE: u32 = 0x20_0000;
const CHECK_DEPTH: u32 = 0x40_0000;
const SURFACE_FILTER: u32 = 0x800 | 0x1000 | 0x2_0000;
const LOT_CONSTRAINTS: u32 =
    0x40 | 0x200 | 0x2000 | 0x8000 | 0x1_0000 | 0x4_0000 | 0x10_0000 | 0x200_0000 | SURFACE_FILTER;

/// The supplied quaternion turns +Z. The game levels that direction before
/// comparing it with +Z, then subtracts the lot heading from the signed turn.
fn local_angle(rotation: [f32; 4], heading: f32) -> f32 {
    let [x, _, z] = rotate_vector(rotation, [0., 0., 1.]);
    let once = |v: [f32; 4]| {
        let scale = crate::estimates::inverse_sqrt(v[2] * v[2] + v[0] * v[0], 1);
        v.map(|component| component * scale)
    };
    signed_angle(once([0., 0., 1., 0.]), once(normalize([x, 0., z, 0.]))) - heading
}

pub(super) fn place(
    reader: &Reader,
    package: &oh_dbpf::Package,
    object: &NativeObjectState,
    options: u32,
    ignored: &[u64],
    pose: RoadPlace,
) -> Result<bool, Unsupported> {
    Ok(refusal(reader, package, object, options, ignored, pose)?.is_none())
}

fn refusal(
    reader: &Reader,
    package: &oh_dbpf::Package,
    object: &NativeObjectState,
    options: u32,
    ignored: &[u64],
    pose: RoadPlace,
) -> Result<Option<Refusal>, Unsupported> {
    let [x, _, z] = pose.position;
    let ground = |x, z| ground_height(reader, package, x, z);
    let world = SavedSearchWorld::from_routing(
        reader,
        package,
        &reader.routes.cache,
        &ground,
        WorldSources::default(),
        RouteFilter::default(),
        None,
    )
    .ok_or(Unsupported)?;
    world.world_failure()?;

    let bounds = std::cell::OnceCell::new();
    let model = || {
        *bounds.get_or_init(|| {
            object
                .spatial
                .model
                .then(|| map_tag::local_bounds(reader, object))
                .transpose()
                .map_err(|_| Unsupported)
        })
    };
    if let Some(lot) = world
        .lot_containing(x, z)?
        .filter(|_| object.location.is_some())
    {
        if lot.houseboat || options & LOT_CONSTRAINTS != 0 {
            return Err(Unsupported);
        }
        let point = lot.local(pose.position);
        let level = lot.nearest_level(point, false)?;
        let (frame, _) =
            crate::save_handles::lot_frame(package, lot.id).map_err(|_| Unsupported)?;
        let query = PlacementTest {
            lot: lot.id,
            local: [point.x, point.z],
            angle: local_angle(pose.rotation, frame.heading),
            routable: options & ROUTABLE != 0,
            ignored,
        };
        if let Some(reason) =
            PlacementSubject::new(reader, object.guid, level)?.refusal(&world, query)?
        {
            return Ok(Some(reason));
        }
    } else {
        if options & SKIP_SLOPE == 0 {
            if let Some(limit) = slope::limit(reader, &world, object)? {
                if !slope::flat(pose.position, pose.rotation, model()?, limit, |xz| {
                    world.ground_sample(xz, 0, true, false, false)
                })? {
                    return Ok(Some(Refusal::Slope));
                }
            }
        }
        if options & CHECK_DEPTH != 0 {
            return Err(Unsupported);
        }
    }
    if let Some(id) = blocking_follower(reader, object.guid, ignored, pose, model()?)? {
        return Ok(Some(Refusal::Follower(id)));
    }
    if options & SURFACE_FILTER != 0 {
        return Err(Unsupported);
    }
    Ok(None)
}

/// A non-null pointer borrows one packed Vector3 or Quaternion for this import.
pub(crate) unsafe fn vector<const N: usize>(ptr: *const c_void) -> Option<[f32; N]> {
    (!ptr.is_null()).then(|| unsafe { ptr.cast::<[f32; N]>().read_unaligned() })
}

/// Mono passes the position and orientation by reference. The counted ignore
/// list belongs to the object-ID marshaler. No argument is written back.
pub(crate) unsafe fn test(
    guid: u64,
    options: u32,
    ids: *const c_void,
    position: *const c_void,
    rotation: *const c_void,
) -> i8 {
    // SAFETY: all borrowed buffers are passed through unchanged.
    unsafe { pose(ENTRY, guid, options, ids, position, rotation) }
}

pub(crate) unsafe fn pose(
    entry: &'static str,
    guid: u64,
    options: u32,
    ids: *const c_void,
    position: *const c_void,
    rotation: *const c_void,
) -> i8 {
    // SAFETY: overloads without error outputs borrow the same input buffers.
    unsafe { diagnose(entry, guid, options, ids, position, rotation, None) }
}

pub(crate) unsafe fn diagnose(
    entry: &'static str,
    guid: u64,
    options: u32,
    ids: *const c_void,
    position: *const c_void,
    rotation: *const c_void,
    outputs: Option<errors::Outputs>,
) -> i8 {
    let result = (|| {
        let readers = READERS.lock().map_err(|_| Unsupported)?;
        let Some(reader) = readers.active.as_ref() else {
            return Ok(Some(Refusal::InvalidInput));
        };
        let Some(object) = reader
            .world
            .handle_for_guid(guid)
            .and_then(|h| reader.world.get(h))
        else {
            return Ok(Some(Refusal::InvalidInput));
        };
        let Some(position) = (unsafe { vector::<3>(position) }) else {
            return Ok(Some(Refusal::InvalidInput));
        };
        let ignored = unsafe { crate::native::object_ids(ids) }.ok_or(Unsupported)?;
        let rotation = unsafe { vector::<4>(rotation) }
            .or_else(|| {
                reader
                    .world
                    .current_rigid_transform(guid)
                    .map(|transform| transform.rotation)
            })
            .ok_or(Unsupported)?;
        if !position.iter().chain(&rotation).all(|n| n.is_finite()) {
            return Err(Unsupported);
        }
        let package = crate::save_resource_scope::active_package()
            .map_err(|_| Unsupported)?
            .ok_or(Unsupported)?;
        refusal(
            reader,
            &package,
            object,
            options,
            ignored.as_deref().unwrap_or_default(),
            RoadPlace { position, rotation },
        )
    })();
    match result {
        Ok(None) => 1,
        Ok(Some(reason)) => {
            if let Some(outputs) = outputs {
                // SAFETY: the caller lends the output buffers for this call.
                if unsafe { outputs.write(reason) }.is_err() {
                    super::record_unimplemented(entry)
                }
            }
            0
        }
        Err(Unsupported) => {
            super::record_unimplemented(entry);
            0
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f32::consts::{FRAC_1_SQRT_2, FRAC_PI_2};

    #[test]
    fn yaw_is_measured_from_positive_z_before_subtracting_the_lot_heading() {
        for sign in [-1., 1.] {
            let rot = [0., sign * FRAC_1_SQRT_2, 0., FRAC_1_SQRT_2];
            let expected = sign * FRAC_PI_2 - 0.5;
            assert!((local_angle(rot, 0.5) - expected).abs() < 0.000_001);
            assert_eq!(local_angle(rot, 0.5), local_angle(rot.map(|v| -v), 0.5));
        }
        // A half turn about X reverses +Z, while a half turn about Z leaves it alone.
        assert!(local_angle([1., 0., 0., 0.], 0.) > 3.);
        assert!(local_angle([0., 0., 1., 0.], 0.).abs() < 0.001);
    }

    #[test]
    fn trace_and_handler_read_the_same_unaligned_floats_or_null() {
        let mut bytes = vec![0x55];
        let values = [1.25f32, -2., 4., 0.5];
        bytes.extend(values.iter().copied().flat_map(f32::to_ne_bytes));
        let pointer = bytes[1..].as_ptr().cast();
        assert_eq!(unsafe { vector::<3>(pointer) }, Some([1.25, -2., 4.]));
        assert_eq!(unsafe { vector::<4>(pointer) }, Some(values));
        assert_eq!(unsafe { vector::<4>(std::ptr::null()) }, None);
    }
}
