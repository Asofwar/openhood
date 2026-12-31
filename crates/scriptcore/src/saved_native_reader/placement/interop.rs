//! Mono owns the callback descriptor and output storage for this call only.

use super::{mounted, Step, Unsupported};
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
            object,
            start,
            direction,
            initial,
            facings,
            flags,
            room,
            platform,
            check,
            ignored,
            PlacementCall::Standard,
            point,
            angle,
            world_only,
            scale,
            radius,
        )
    }
}

/// The line of a search that ends before its first candidate.
fn unstarted(step: Step, about: &str) -> String {
    format!(
        "PLACEMENT_SEARCH {about} result=refused refusal={}",
        step.name()
    )
}

/// The export name selects the representation before any pointer is read.
pub(crate) enum PlacementCall {
    /// The redirected Mono import: a counted exclusion array.
    Standard,
    /// The unmodified Windows import: a SAFEARRAY(VT_UI8) and an interface.
    StandardAutomation,
    Mono([f32; 2]),
    Automation([f32; 2]),
}

/// # Safety
/// Outputs and validator follow the same contract as the standard search.
/// A non-null exclusions buffer must match the selected calling convention.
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
    call: PlacementCall,
    point: *mut c_void,
    angle: *mut c_void,
    world_only: bool,
    scale: i32,
    radius: f32,
) -> i8 {
    const STANDARD: &str = "World_FindGoodLocation";
    const CUSTOM: &str = "World_FindGoodLocationAtCustomDepth";
    let from_interface = matches!(
        &call,
        PlacementCall::Automation(_) | PlacementCall::StandardAutomation
    ) && !check.is_null();
    let (entry, depth, ids) = match call {
        // SAFETY: the redirected import receives a count followed by packed u64s.
        PlacementCall::Standard => (STANDARD, None, unsafe {
            crate::native::object_ids(ignored)
        }),
        // SAFETY: the unmodified Windows import borrows a SAFEARRAY(VT_UI8).
        PlacementCall::StandardAutomation => (STANDARD, None, unsafe {
            crate::native::safearray::read::<u64>(ignored)
        }),
        // SAFETY: the Mono alias receives a count followed by packed u64s.
        PlacementCall::Mono(range) => (CUSTOM, Some(range), unsafe {
            crate::native::object_ids(ignored)
        }),
        // SAFETY: the unmodified Windows import borrows a SAFEARRAY(VT_UI8).
        PlacementCall::Automation(range) => (CUSTOM, Some(range), unsafe {
            crate::native::safearray::read::<u64>(ignored)
        }),
    };
    let about = || {
        format!(
            "entry={entry} object={object:016X} flags={flags:#x} start={start:?} lot=none level=none candidates=0"
        )
    };
    let Some(ids) = ids else {
        Step::IgnoredArray.report(about);
        super::no_place(object, flags, || unstarted(Step::IgnoredArray, &about()));
        super::super::record_unimplemented(entry);
        return 0;
    };
    // The original import lends an interface, never an executable address.
    // Keep its managed callback rooted until the entire synchronous search ends.
    let adapted = if from_interface {
        let Some(lease) = (unsafe { crate::native::delegate::Placement::borrow(check) }) else {
            Step::ValidatorLease.report(about);
            super::no_place(object, flags, || unstarted(Step::ValidatorLease, &about()));
            super::super::record_unimplemented(entry);
            return 0;
        };
        Some(lease)
    } else {
        None
    };
    let check = adapted.as_ref().map_or(check, |lease| lease.get());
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
            ignored: ids.unwrap_or_default(),
            depth: depth.unwrap_or_default(),
            scale,
        },
    };
    let package = crate::save_resource_scope::active_package().ok().flatten();
    let threw = std::cell::Cell::new(false);
    let result = mounted::find(request, package.as_deref(), |[x, y, z], facing| {
        let Some(callback) = (unsafe { validator(check) })? else {
            return Ok(true);
        };
        match unsafe { callback(x, y, z, facing) } {
            0 => Ok(false),
            1 => Ok(true),
            status => {
                threw.set(status == crate::callback::SCRIPT_FAULT);
                Err(Unsupported)
            }
        }
    });
    match result {
        Ok(place) => unsafe { publish(place, point, angle) },
        // The script's own check failed and is counted. No place was found.
        Err(Unsupported) if threw.get() => 0,
        Err(Unsupported) => {
            super::trace("search", || {
                format!(
                    "entry={entry} object={object:016X} start={start:?} direction={direction} initial={initial} facings={facings:#x} flags={flags:#x} world_only={world_only}"
                )
            });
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
    fn custom_search_borrows_the_selected_array_and_calls_the_validator_unlocked() {
        use crate::{
            native::safearray,
            save_resource_scope::mount_saved_world,
            saved_native_reader::{routes::direct_test::flat_ground, READERS},
        };
        #[repr(C)]
        struct Check {
            version: usize,
            callback: Option<Validator>,
        }
        unsafe extern "system" fn accept(x: f32, y: f32, z: f32, _: f32) -> i32 {
            i32::from([x, y, z] == [5., 2., 5.] && READERS.try_lock().is_ok())
        }
        super::super::tests::with_rider(true, |_| {
            let _scope = mount_saved_world(flat_ground().0.into(), None, None).unwrap();
            READERS
                .lock()
                .unwrap()
                .active
                .as_mut()
                .unwrap()
                .routing
                .as_mut()
                .unwrap()
                .sea_level = Some(2.);
            unsafe extern "system" fn throw(_: f32, _: f32, _: f32, _: f32) -> i32 {
                crate::callback::SCRIPT_FAULT
            }
            let check: std::cell::Cell<Validator> = std::cell::Cell::new(accept);
            let search = |call, ignored| {
                let mut check = Check {
                    version: 1,
                    callback: Some(check.get()),
                };
                let descriptor = if matches!(&call, PlacementCall::Mono(_)) {
                    std::ptr::addr_of_mut!(check).cast()
                } else {
                    null_mut()
                };
                let mut result = [-1_f32; 3];
                // SAFETY: both buffers live through the synchronous call.
                let found = unsafe {
                    find_at_depth(
                        7,
                        [5.; 3],
                        -1,
                        -1,
                        255,
                        super::super::depth::CUSTOM,
                        -1,
                        -1,
                        descriptor,
                        ignored,
                        call,
                        std::ptr::addr_of_mut!(result).cast(),
                        null_mut(),
                        true,
                        1,
                        0.,
                    )
                };
                (found, result)
            };
            let range = [1., 1.25];
            let mut packed = [2_u32, 8, 0, 9, 0];
            let array = safearray::allocate(&[8_u64, 9]).unwrap();
            let raw = search(PlacementCall::Automation(range), array);
            unsafe { safearray::destroy(array) };
            assert_eq!(raw, (1, [5., 2., 5.]));
            assert_eq!(
                search(PlacementCall::Mono(range), packed.as_mut_ptr().cast()),
                raw
            );
            assert_eq!(
                search(PlacementCall::Automation(range), null_mut()),
                (0, [-1.; 3])
            );
            // A check that threw finds no place. Its error is counted by the
            // bridge and is no unsupported call.
            let calls = || {
                READERS
                    .lock()
                    .unwrap()
                    .active
                    .as_ref()
                    .unwrap()
                    .unimplemented
                    .clone()
            };
            let before = calls();
            check.set(throw);
            let found = search(PlacementCall::Mono(range), packed.as_mut_ptr().cast());
            assert_eq!(found, (0, [-1.; 3]));
            assert_eq!(calls(), before);
        });
    }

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
