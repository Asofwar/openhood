//! Route lock keys and the managed portal permission event.

use std::sync::OnceLock;

use crate::{
    record_native_call, route_plan::Unsupported, route_search::world_callbacks::PortalQuery,
    saved_native_reader,
};

type PortalLocked = extern "system" fn(u64, u64, u64, u16, u16, u8, *mut u32) -> i32;
static PORTAL_LOCKED: OnceLock<PortalLocked> = OnceLock::new();

/// Registers the managed world's portal lock event thunk for the host lifetime.
#[no_mangle]
pub extern "system" fn oh_save_enable_portal_locked(callback: Option<PortalLocked>) -> i32 {
    i32::from(callback.is_some_and(|callback| PORTAL_LOCKED.set(callback).is_ok()))
}

pub(super) fn portal_locked(query: PortalQuery) -> Result<u32, Unsupported> {
    call_lock_event(query, PORTAL_LOCKED.get().copied())
}

fn call_lock_event(query: PortalQuery, callback: Option<PortalLocked>) -> Result<u32, Unsupported> {
    let mut answer = 0;
    let status = callback.ok_or(Unsupported)?(
        query.lot,
        query.router,
        query.owner,
        query.from,
        query.to,
        u8::from(query.initially_locked),
        &mut answer,
    );
    match status {
        1 => Ok(answer),
        // The script handler failed. Like any answer outside the portal
        // states, zero disables further calls for the lot.
        2 => {
            if std::env::var_os("OPENHOOD_ROUTE_TRACE").is_some() {
                eprintln!(
                    "ROUTE_NOTE stage=lock-callback lock_callback_failed={:016X} router={:016X} owner={:016X}",
                    query.lot, query.router, query.owner
                );
            }
            Ok(0)
        }
        _ => Err(Unsupported),
    }
}

/// A null SAFEARRAY and an empty one both clear the selected list.
/// An invalid marshaled length leaves the previous filter intact.
pub(crate) fn set_keys(
    keys: Option<Option<Vec<u64>>>,
    name: &'static str,
    apply: impl FnOnce(&[u64]),
) {
    match keys {
        Some(keys) => apply(keys.as_deref().unwrap_or_default()),
        None => saved_native_reader::record_unimplemented(name),
    }
}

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
    fn direct_keys_clear_and_retain_order_duplicates_and_full_width() {
        let mut received = vec![3];
        set_keys(Some(None), "Route_SetLockKeys", |keys| {
            received = keys.to_vec()
        });
        assert!(received.is_empty());
        let expected = vec![u64::MAX, 0, 42, 42, 1 << 44];
        set_keys(
            Some(Some(expected.clone())),
            "RouteManager_FootprintSetLockKeys",
            |keys| received = keys.to_vec(),
        );
        assert_eq!(received, expected);
    }

    #[test]
    fn portal_event_separates_a_zero_answer_from_a_missing_callback() {
        extern "system" fn handler(
            lot: u64,
            router: u64,
            owner: u64,
            from: u16,
            to: u16,
            initial: u8,
            out: *mut u32,
        ) -> i32 {
            if (lot, router, owner, from, initial) != (7, 9, 11, u16::MAX, 1) || to > 3 {
                return 0;
            }
            // SAFETY: call_lock_event passes a non-null pointer to a local u32.
            unsafe { *out = u32::from(to) };
            1
        }
        let query = PortalQuery {
            lot: 7,
            router: 9,
            owner: 11,
            from: u16::MAX,
            to: 0,
            initially_locked: true,
        };
        assert_eq!(call_lock_event(query, None), Err(Unsupported));
        assert_eq!(call_lock_event(query, Some(handler)), Ok(0));
        assert_eq!(
            call_lock_event(PortalQuery { to: 2, ..query }, Some(handler)),
            Ok(2)
        );
        assert_eq!(
            call_lock_event(PortalQuery { to: 4, ..query }, Some(handler)),
            Err(Unsupported)
        );
    }

    #[test]
    fn a_failed_script_handler_is_an_answer_outside_the_states() {
        extern "system" fn failing(
            _: u64,
            _: u64,
            _: u64,
            _: u16,
            _: u16,
            _: u8,
            _: *mut u32,
        ) -> i32 {
            2
        }
        let query = PortalQuery {
            lot: 7,
            router: 9,
            owner: 11,
            from: 1,
            to: 2,
            initially_locked: false,
        };
        assert_eq!(call_lock_event(query, Some(failing)), Ok(0));
    }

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
