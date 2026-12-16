//! Mono owns the callback descriptor and output storage for this call only.

use super::{mounted, Unsupported};
use std::ffi::c_void;

type Validator = unsafe extern "system" fn(f32, f32, f32, f32) -> i32;

unsafe fn validator(descriptor: *mut c_void) -> Result<Option<Validator>, Unsupported> {
    if descriptor.is_null() {
        return Ok(None);
    }
    // The original interface pointer cannot be invoked as a function pointer.
    let version = descriptor.cast::<usize>();
    if unsafe { version.read_unaligned() } != 1 {
        return Err(Unsupported);
    }
    // PlacementValidator roots the thunk for the complete native call.
    let check = unsafe { version.add(1).cast::<Option<Validator>>().read_unaligned() };
    check.map(Some).ok_or(Unsupported)
}

unsafe fn publish(result: Option<([f32; 3], f32)>, point: *mut c_void, angle: *mut c_void) -> i8 {
    let Some((position, facing)) = result else {
        return 0;
    };
    if !point.is_null() {
        unsafe { point.cast::<[f32; 3]>().write_unaligned(position) };
    }
    if !angle.is_null() {
        unsafe { angle.cast::<f32>().write_unaligned(facing) };
    }
    1
}

/// Search in world space, preserving both outputs on failure.
///
/// Mono supplies writable Vector3 and Single outputs and a borrowed
/// PlacementValidator descriptor, any of which can be null.
#[allow(clippy::too_many_arguments)]
pub(crate) unsafe fn find_good_location(
    object: u64,
    start: [f32; 3],
    direction: i32,
    initial: i32,
    facings: u32,
    flags: u32,
    room: i32,
    platform: i32,
    check: *mut c_void,
    ignored: *mut c_void,
    point: *mut c_void,
    angle: *mut c_void,
    world_only: bool,
    scale: i32,
    radius: f32,
) -> i8 {
    unsafe {
        find_at_depth(
            object, start, direction, initial, facings, flags, room, platform, check, ignored,
            None, point, angle, world_only, scale, radius,
        )
    }
}

/// The custom import additionally adapts the SAFEARRAY of ignored owners.
/// The plain import retains its original unadapted array representation.
#[allow(clippy::too_many_arguments)]
pub(crate) unsafe fn find_at_depth(
    object: u64,
    start: [f32; 3],
    direction: i32,
    initial: i32,
    facings: u32,
    flags: u32,
    room: i32,
    platform: i32,
    check: *mut c_void,
    ignored: *mut c_void,
    depth: Option<[f32; 2]>,
    point: *mut c_void,
    angle: *mut c_void,
    world_only: bool,
    scale: i32,
    radius: f32,
) -> i8 {
    let entry = if depth.is_some() {
        "World_FindGoodLocationAtCustomDepth"
    } else {
        "World_FindGoodLocation"
    };
    let ids = if depth.is_some() {
        // SAFETY: SlotNamesMarshaler provides a count and packed u64 owners.
        let Some(ids) = (unsafe { crate::native::object_ids(ignored) }) else {
            super::super::record_unimplemented(entry);
            return 0;
        };
        ids.unwrap_or_default()
    } else {
        Vec::new()
    };
    let request = mounted::Request {
        object,
        start,
        direction,
        initial,
        flags,
        world_only,
        radius,
        lot: mounted::LotOptions {
            facings,
            room,
            platform,
            has_ignored: depth.is_none() && !ignored.is_null(),
            ignored: ids,
            depth: depth.unwrap_or_default(),
            scale,
        },
    };
    let package = crate::save_resource_scope::active_package().ok().flatten();
    let result = mounted::find(request, package.as_deref(), |[x, y, z], facing| {
        let Some(callback) = (unsafe { validator(check) })? else {
            return Ok(true);
        };
        match unsafe { callback(x, y, z, facing) } {
            0 => Ok(false),
            1 => Ok(true),
            _ => Err(Unsupported),
        }
    });
    match result {
        Ok(place) => unsafe { publish(place, point, angle) },
        Err(Unsupported) => {
            super::super::record_unimplemented(entry);
            0
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ptr::null_mut;

    #[test]
    fn both_outputs_are_optional_and_failure_preserves_them() {
        let mut point = [1_f32; 3];
        let mut angle = 2_f32;
        let p = std::ptr::addr_of_mut!(point).cast();
        let a = std::ptr::addr_of_mut!(angle).cast();
        assert_eq!(unsafe { publish(None, p, a) }, 0);
        assert_eq!((point, angle), ([1.; 3], 2.));
        let place = Some(([4., 8., 12.], 0.5));
        assert_eq!(unsafe { publish(place, p, null_mut()) }, 1);
        assert_eq!((point, angle), ([4., 8., 12.], 2.));
        assert_eq!(unsafe { publish(place, null_mut(), a) }, 1);
        assert_eq!(angle, 0.5);
    }

    #[test]
    fn an_unadapted_interface_is_never_called() {
        assert!(unsafe { validator(null_mut()) }.unwrap().is_none());
        let mut wrong = 2_usize;
        assert!(unsafe { validator(std::ptr::addr_of_mut!(wrong).cast()) }.is_err());
    }
}
