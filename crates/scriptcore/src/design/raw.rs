//! The public Win64 exports borrow one-dimensional SAFEARRAY(VT_UI1).
//! Neither a Mono byte buffer nor an object from the legacy embedded VM is a
//! SAFEARRAY. The managed redirects keep using their own buffer marshaler.

use crate::native::safearray;
use core::ffi::c_void;
use oh_formats::character_materials::Recipe;

type Array = *mut c_void;

/// # Safety
/// The caller must own a live, stable descriptor for each non-null argument.
pub(crate) unsafe fn program(handle: Option<u32>, id: u32, array: Array, fabric: bool) -> bool {
    let Some(Some(bytes)) = (unsafe { safearray::read::<u8>(array) }) else {
        return false;
    };
    if bytes.is_empty() {
        return false;
    }
    if let Some(handle) = handle {
        super::swap::set_program(handle, id, &bytes, fabric)
    } else {
        super::set_program(id, &bytes, fabric)
    }
}

/// A null input requests a cached image or clears a compositor. Invalid array
/// metadata and unreadable programs must leave the existing cache untouched.
///
/// # Safety
/// A non-null argument must be a live, stable SAFEARRAY for this call.
pub(crate) unsafe fn recipe(array: Array) -> Option<Option<Recipe>> {
    match unsafe { safearray::read::<u8>(array) }? {
        None => Some(None),
        Some(data) => decode(&data),
    }
}

fn decode(data: &[u8]) -> Option<Option<Recipe>> {
    if data.is_empty() {
        Some(None)
    } else {
        super::recipe(data).map(Some)
    }
}

/// # Safety
/// A non-null argument is a borrowed StreamBufferMarshaler descriptor.
/// The pin stays live for the duration of this call only.
pub(crate) unsafe fn managed_recipe(array: *const c_void) -> Option<Option<Recipe>> {
    if array.is_null() {
        return Some(None);
    }
    // SAFETY: the managed alias borrows a pinned byte array.
    unsafe { crate::save_stream_bridge::buffers::with_bytes(array, decode) }
}

/// # Safety
/// Each non-null pointer must satisfy the contract of `managed_recipe`.
pub(crate) unsafe fn managed_thumbnails(id: u64, small: *const c_void, large: *const c_void) {
    // SAFETY: neither pointer escapes the managed import.
    if let Some((small, large)) = unsafe { managed_recipe(small).zip(managed_recipe(large)) } {
        super::set_thumbnail(id, small, large);
    }
}

/// # Safety
/// Both pointers must satisfy the contract of `recipe`. The caller may pass
/// the same array twice. Its two read locks never overlap.
pub(crate) unsafe fn thumbnails(id: u64, small: Array, large: Array) {
    let Some(pair) = (unsafe { recipe(small).zip(recipe(large)) }) else {
        return;
    };
    super::set_thumbnail(id, pair.0, pair.1);
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::ptr;

    #[test]
    fn managed_buffers_distinguish_missing_and_damaged_programs() {
        // SAFETY: null explicitly requests a cache lookup or reset.
        assert!(matches!(unsafe { managed_recipe(ptr::null()) }, Some(None)));
        assert!(matches!(decode(&[]), Some(None)));
        assert!(decode(&[1, 2]).is_none());
        let bytes: Vec<_> = [1u32, 1, 0]
            .into_iter()
            .flat_map(u32::to_le_bytes)
            .collect();
        assert!(matches!(decode(&bytes), Some(Some(_))));
    }

    #[test]
    fn nullable_and_invalid_arrays_are_distinct_and_remain_caller_owned() {
        let empty = safearray::allocate_allow_empty::<u8>(&[]).unwrap();
        let wrong_kind = safearray::allocate(&[1i8, 2]).unwrap();
        let truncated = safearray::allocate(&[0u8, 1]).unwrap();
        // SAFETY: all descriptors are owned by this test until destruction.
        unsafe {
            assert!(matches!(recipe(ptr::null_mut()), Some(None)));
            assert!(matches!(recipe(empty), Some(None)));
            assert!(recipe(wrong_kind).is_none());
            assert!(recipe(truncated).is_none());
            assert!(!program(Some(0), 0, empty, true));
            assert!(!program(None, 0, wrong_kind, false));
            thumbnails(1, truncated, wrong_kind);
            assert_eq!(safearray::read::<u8>(truncated), Some(Some(vec![0, 1])));
            safearray::destroy(empty);
            safearray::destroy(wrong_kind);
            safearray::destroy(truncated);
        }
    }
}
