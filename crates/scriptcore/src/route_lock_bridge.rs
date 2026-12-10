//! Counted input for the two managed UInt64 array setters.

use crate::{record_native_call, saved_native_reader};

/// The caller keeps the one-dimensional UInt64 array readable for this call.
unsafe fn with_keys(pointer: *const u64, count: i32, apply: impl FnOnce(&[u64])) -> bool {
    if count == 0 {
        apply(&[]);
        return true;
    }
    if count < 0 || pointer.is_null() || !pointer.is_aligned() {
        return false;
    }
    // The managed array length fits i32 and the native bridge targets Windows x64.
    let keys = unsafe { std::slice::from_raw_parts(pointer, count as usize) };
    apply(keys);
    true
}

/// # Safety
/// Nonempty keys must point to the live input array of exactly `count` elements.
#[no_mangle]
pub unsafe extern "system" fn oh_route_set_lock_keys(handle: u32, pointer: *const u64, count: i32) {
    const NAME: &str = "Route_SetLockKeys";
    record_native_call("ScriptCore.Route", NAME, || {
        vec![handle.into(), count.into()]
    });
    if !unsafe {
        with_keys(pointer, count, |keys| {
            saved_native_reader::set_route_lock_keys(handle, keys)
        })
    } {
        saved_native_reader::record_unimplemented(NAME);
    }
}

/// # Safety
/// Nonempty keys must point to the live input array of exactly `count` elements.
#[no_mangle]
pub unsafe extern "system" fn oh_footprint_set_lock_keys(
    owner: u64,
    selector: u32,
    pointer: *const u64,
    count: i32,
) {
    const NAME: &str = "RouteManager_FootprintSetLockKeys";
    record_native_call("ScriptCore.RouteManager", NAME, || {
        vec![owner.into(), selector.into(), count.into()]
    });
    if !unsafe {
        with_keys(pointer, count, |keys| {
            saved_native_reader::set_footprint_lock_keys(owner, selector, keys)
        })
    } {
        saved_native_reader::record_unimplemented(NAME);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ptr;

    #[test]
    fn forwards_exact_keys_and_clears_for_both_empty_representations() {
        let values = [u64::MAX, 0, 1u64 << 62, u64::MAX];
        unsafe {
            assert!(with_keys(values.as_ptr(), 4, |keys| assert_eq!(
                keys,
                values
            )));
            for pointer in [ptr::null(), values.as_ptr()] {
                assert!(with_keys(pointer, 0, |keys| assert!(keys.is_empty())));
            }
            assert!(!with_keys(ptr::null(), 1, |_| panic!("missing buffer")));
            assert!(!with_keys(values.as_ptr(), -1, |_| panic!("invalid count")));
        }
    }
}
