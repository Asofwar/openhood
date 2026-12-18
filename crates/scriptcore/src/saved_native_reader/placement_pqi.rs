//! Placement at one supplied world pose. See docs/scriptcore/WorldPlacementPQI.md.
#![allow(unsafe_code)]

use super::{
    ground_height, map_tag,
    offscreen_road::{blocking_follower, slope, unbounded_follower},
    placement::{
        allowance, refuse, trace, PlacementSubject, PlacementTest, Refusal, ALLOW_OFF_LOT, ROUTABLE,
    },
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
/// TemporaryPlacement: other objects are tested with their routing areas.
const TEMPORARY: u32 = 0x40;
/// Bound on repeated runs when managed code keeps changing the questions.
const ASK_ROUNDS: usize = 4;
const SKIP_SLOPE: u32 = 0x20_0000;
const CHECK_POND: u32 = 0x40_0000;
const LOT_CONSTRAINTS: u32 = 0x200 | 0x2000 | 0x8000 | 0x1_0000 | 0x10_0000 | 0x200_0000;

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

/// First identify the pond under the origin. A bridge removes a point
/// from the pond even when the water surface is higher than the ground.
fn in_one_pond(
    pose: RoadPlace,
    bounds: Option<slope::Bounds>,
    mut at: impl FnMut([f32; 2]) -> Option<usize>,
) -> bool {
    let [x, _, z] = pose.position;
    let Some(pond) = at([x, z]) else { return false };
    slope::corners([x, z], bounds, pose.rotation).all(|point| at(point) == Some(pond))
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
        if options & LOT_CONSTRAINTS != 0 {
            return refuse("pqi_lot_options", || {
                format!(
                    "object={:016X} lot={:016X} flags={options:#x}",
                    object.guid, lot.id
                )
            });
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
            off_lot: options & ALLOW_OFF_LOT != 0,
            temporary: options & TEMPORARY != 0,
            height: pose.position[1] - lot.floor_at(point, level, false)?,
            ignored,
        };
        let subject = PlacementSubject::new(reader, object.guid, level)?;
        // The bit skips only the bounds test. The remaining checks of an
        // outline that crosses the lot edge are not established.
        if options & ALLOW_OFF_LOT != 0 && subject.leaves_lot(&world, query)? {
            return refuse("pqi_off_lot", || {
                format!(
                    "object={:016X} lot={:016X} flags={options:#x} local={:?}",
                    object.guid, lot.id, query.local
                )
            });
        }
        if let Some(reason) = subject.refusal(&world, query)? {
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
        if options & CHECK_POND != 0 {
            let water = super::ponds::SavedWater::new(
                reader,
                reader.routing.as_ref().ok_or(Unsupported)?,
                Some(package),
            );
            if !in_one_pond(pose, model()?, |point| {
                crate::pond_water::pond_at(&water, point, true)
            }) {
                return Ok(Some(Refusal::Pond));
            }
        }
    }
    if let Some(id) = blocking_follower(reader, object.guid, ignored, pose, model()?)? {
        return Ok(Some(Refusal::Follower(id)));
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
    unsafe {
        evaluate(
            entry,
            guid,
            options,
            Arrays::Counted(ids),
            position,
            rotation,
            outputs,
        )
    }
}

/// The original exports borrow a UI8 vector and update two SAFEARRAY** refs.
///
/// # Safety
/// Non-null arguments must follow the installed Automation signature.
pub(crate) unsafe fn diagnose_automation(
    entry: &'static str,
    guid: u64,
    options: u32,
    ids: *mut c_void,
    position: *const c_void,
    rotation: *const c_void,
    outputs: Option<errors::Outputs>,
) -> i8 {
    unsafe {
        evaluate(
            entry,
            guid,
            options,
            Arrays::Automation(ids),
            position,
            rotation,
            outputs,
        )
    }
}

#[derive(Clone, Copy)]
enum Arrays {
    Counted(*const c_void),
    Automation(*mut c_void),
}

/// Whether a half extent of the model box is positive infinity. Such an
/// axis can pass the bounding test of a moving body for a centre off the
/// number line, and the shape test behind it is not established.
fn open_box([low, high]: slope::Bounds) -> bool {
    (0..3).any(|i| (high[i] - low[i]) * 0.5 == f32::INFINITY)
}

/// A pose whose X or Z is not a finite number. No lot holds such a point
/// and every ground sample there reads the off-world height, so the slope
/// test passes for any outline. The bounding test of a moving body then
/// rejects the box before its shape is asked.
///
/// The box is the subject's model box. A half extent of positive infinity
/// can leave an axis the bounding test does not reject.
fn off_plane(
    reader: &Reader,
    object: &NativeObjectState,
    options: u32,
    ignored: &[u64],
    pose: RoadPlace,
) -> Result<Option<Refusal>, Unsupported> {
    let subject = object.guid;
    let [x, _, z] = pose.position;
    let detail = |what: &str| format!("object={subject:016X} flags={options:#x} {what}");
    if (x.is_finite() && z.is_finite()) || !pose.rotation.iter().all(|n| n.is_finite()) {
        return refuse("pqi_nonfinite", || detail("height or rotation"));
    }
    let surface = super::rooms::terrain_surface::Filter::from_options(options).is_some();
    if options & CHECK_POND != 0 || surface {
        return refuse("pqi_nonfinite", || detail("pond or surface test"));
    }
    if object.spatial.model {
        let Ok([low, high]) = map_tag::local_bounds(reader, object) else {
            return refuse("pqi_nonfinite", || detail("subject bounds unread"));
        };
        if open_box([low, high]) {
            return refuse("pqi_nonfinite", || detail("subject bounds"));
        }
    }
    if let Some(id) = unbounded_follower(reader, subject, ignored) {
        return refuse("pqi_nonfinite", || detail(&format!("follower={id:016X}")));
    }
    Ok(None)
}

unsafe fn evaluate(
    entry: &'static str,
    guid: u64,
    options: u32,
    arrays: Arrays,
    position: *const c_void,
    rotation: *const c_void,
    outputs: Option<errors::Outputs>,
) -> i8 {
    let mut pose = None;
    let mut run = || {
        let mut readers = READERS.lock().map_err(|_| Unsupported)?;
        let Some(reader) = readers.active.as_mut() else {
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
        let ignored = match arrays {
            Arrays::Counted(ids) => unsafe { crate::native::object_ids(ids) },
            Arrays::Automation(ids) => unsafe { crate::native::safearray::read::<u64>(ids) },
        }
        .ok_or(Unsupported)?;
        let rotation = unsafe { vector::<4>(rotation) }
            .or_else(|| {
                reader
                    .world
                    .current_rigid_transform(guid)
                    .map(|transform| transform.rotation)
            })
            .ok_or(Unsupported)?;
        pose = Some((position, rotation));
        if !position.iter().chain(&rotation).all(|n| n.is_finite()) {
            return off_plane(
                reader,
                object,
                options,
                ignored.as_deref().unwrap_or_default(),
                RoadPlace { position, rotation },
            );
        }
        let package = crate::save_resource_scope::active_package()
            .map_err(|_| Unsupported)?
            .ok_or(Unsupported)?;
        let polygon = object.location.is_some() && object.spatial.sim;
        let result = refusal(
            reader,
            &package,
            object,
            options,
            ignored.as_deref().unwrap_or_default(),
            RoadPlace { position, rotation },
        )?;
        let Some(filter) = super::rooms::terrain_surface::Filter::from_options(options) else {
            return Ok(result);
        };
        // The area test follows floor support and precedes object overlap.
        // A world check occurs only after all geometry and follower tests pass.
        if polygon
            && matches!(
                result,
                None | Some(Refusal::Overlap(_) | Refusal::NoRoute | Refusal::Follower(_))
            )
            && !filter
                .allows(reader, &package, position, true)
                .map_err(|_| Unsupported)?
        {
            return Ok(Some(Refusal::Material));
        }
        if result.is_none()
            && !filter
                .allows(reader, &package, position, false)
                .map_err(|_| Unsupported)?
        {
            return Ok(Some(Refusal::Material));
        }
        Ok(result)
    };
    // Managed overlap exceptions are asked between runs, without the lock.
    let result = allowance::scope(|| {
        let mut result = run();
        for _ in 0..ASK_ROUNDS {
            if !allowance::ask() {
                break;
            }
            result = run();
        }
        result
    });
    match result {
        Ok(None) => 1,
        Ok(Some(reason)) => {
            if let Some(outputs) = outputs {
                // SAFETY: the caller lends the output buffers for this call.
                let written = match arrays {
                    Arrays::Counted(_) => unsafe { outputs.write(reason) },
                    Arrays::Automation(_) => unsafe { outputs.write_automation(reason) },
                };
                if written.is_err() {
                    super::record_unimplemented(entry)
                }
            }
            0
        }
        Err(Unsupported) => {
            trace("pqi", || {
                format!("entry={entry} object={guid:016X} flags={options:#x} pose={pose:?}")
            });
            super::record_unimplemented(entry);
            0
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_box_wider_than_the_float_range_has_an_open_half() {
        assert!(open_box([[-f32::MAX; 3], [f32::MAX; 3]]));
        assert!(open_box([[0., -f32::MAX, 0.], [1., f32::MAX, 1.]]));
        // An empty box has negative infinite halves, which the test rejects.
        assert!(!open_box([[f32::MAX; 3], [-f32::MAX; 3]]));
        assert!(!open_box([[f32::NAN; 3], [1.; 3]]));
        assert!(!open_box([[-0.5, 0., -0.5], [0.5, 1., 0.5]]));
    }
    use std::f32::consts::{FRAC_1_SQRT_2, FRAC_PI_2};

    #[test]
    fn pond_requires_the_center_and_all_corners_in_one_body() {
        let pose = RoadPlace {
            position: [8., 6., 12.],
            rotation: [0., 1., 0., 0.],
        };
        assert!(!in_one_pond(pose, None, |_| None));
        assert!(!in_one_pond(pose, None, |[x, z]| (x != 8. || z != 12.).then_some(0)));
        assert!(!in_one_pond(pose, None, |[x, z]| Some(usize::from(
            x > 8. && z < 12.
        ))));
        let mut points = Vec::new();
        assert!(in_one_pond(
            pose,
            Some([[1., -3., 2.], [3., 6., 4.]]),
            |point| {
                points.push(point);
                Some(4)
            }
        ));
        assert_eq!(
            points,
            [[8., 12.], [7., 10.], [7., 8.], [5., 10.], [5., 8.]]
        );
    }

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
