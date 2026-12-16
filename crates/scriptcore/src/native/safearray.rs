//! One-dimensional Automation arrays used by the original Windows exports.
//! Mono aliases retain their existing length-prefixed buffers.

use anyhow::{ensure, Result};
use core::{ffi::c_void, mem, ptr};

type Array = *mut c_void;

#[link(name = "oleaut32")]
extern "system" {
    fn SafeArrayCreateVector(kind: u16, lower: i32, count: u32) -> Array;
    fn SafeArrayDestroy(array: Array) -> i32;
    fn SafeArrayAccessData(array: Array, data: *mut *mut c_void) -> i32;
    fn SafeArrayUnaccessData(array: Array) -> i32;
    fn SafeArrayGetDim(array: Array) -> u32;
    fn SafeArrayGetElemsize(array: Array) -> u32;
    fn SafeArrayGetVartype(array: Array, kind: *mut u16) -> i32;
    fn SafeArrayGetLBound(array: Array, dimension: u32, value: *mut i32) -> i32;
    fn SafeArrayGetUBound(array: Array, dimension: u32, value: *mut i32) -> i32;
}

mod sealed {
    pub trait Numeric {}
}

/// Only fixed-width Automation numbers are copied. No references, VARIANTs
/// or strings are accepted, even when the widths happen to match.
pub(crate) trait Element: sealed::Numeric + Copy {
    const KIND: u16;
}

macro_rules! elements {
    ($($ty:ty => $kind:literal),+ $(,)?) => {$(
        impl sealed::Numeric for $ty {}
        impl Element for $ty {
            const KIND: u16 = $kind;
        }
    )+};
}

elements! {
    i16 => 2, i32 => 3, f32 => 4, f64 => 5, i8 => 16,
    u8 => 17, u16 => 18, u32 => 19, i64 => 20, u64 => 21,
}

/// Copy a nonempty buffer while the descriptor is locked. No application
/// callbacks or allocations take place while holding the lock.
///
/// # Safety
/// The descriptor is live, its contiguous storage spans exactly the supplied
/// number of bytes and the disjoint Rust buffer is valid for the transfer.
unsafe fn transfer(array: Array, buffer: *mut u8, bytes: usize, writing: bool) -> bool {
    let mut data = ptr::null_mut();
    if unsafe { SafeArrayAccessData(array, &mut data) } < 0 {
        return false;
    }
    if !data.is_null() {
        // SAFETY: the caller guarantees capacity and a numeric element type.
        if writing {
            unsafe { ptr::copy_nonoverlapping(buffer, data.cast(), bytes) };
        } else {
            unsafe { ptr::copy_nonoverlapping(data.cast(), buffer, bytes) };
        }
    }
    // SAFETY: every successful access above is balanced, even on null data.
    let released = unsafe { SafeArrayUnaccessData(array) };
    released >= 0 && !data.is_null()
}

/// The caller owns a non-null result, including an allocated empty vector.
pub(crate) fn allocate_allow_empty<T: Element>(values: &[T]) -> Result<Array> {
    let count = u32::try_from(values.len())?;
    let bytes = mem::size_of_val(values);
    ensure!(bytes <= u32::MAX as usize, "Automation array is too large");
    // SAFETY: the sealed trait maps each numeric type to its own VARTYPE.
    let array = unsafe { SafeArrayCreateVector(T::KIND, 0, count) };
    ensure!(!array.is_null(), "cannot allocate Automation array");
    // SAFETY: the fresh array and the slice have the same type and length.
    // The writing branch only reads from the borrowed source.
    if bytes != 0 && !unsafe { transfer(array, values.as_ptr().cast_mut().cast(), bytes, true) } {
        // SAFETY: ownership has not been handed to the caller.
        unsafe { SafeArrayDestroy(array) };
        anyhow::bail!("cannot fill Automation array");
    }
    Ok(array)
}

/// Most query exports represent an empty result by a null pointer.
pub(crate) fn allocate<T: Element>(values: &[T]) -> Result<Array> {
    if values.is_empty() {
        Ok(ptr::null_mut())
    } else {
        allocate_allow_empty(values)
    }
}

/// A malformed descriptor is distinct from both null and a zero-length array.
///
/// # Safety
/// A non-null pointer must be a live SAFEARRAY borrowed for this call.
/// The owner must not modify or destroy it during the copy.
pub(crate) unsafe fn read<T: Element>(array: Array) -> Option<Option<Vec<T>>> {
    if array.is_null() {
        return Some(None);
    }
    let (mut kind, mut lower, mut upper) = (0, 0, 0);
    // SAFETY: all getters operate on the supplied live descriptor.
    let valid = unsafe {
        SafeArrayGetDim(array) == 1
            && SafeArrayGetVartype(array, &mut kind) >= 0
            && kind == T::KIND
            && SafeArrayGetElemsize(array) as usize == mem::size_of::<T>()
            && SafeArrayGetLBound(array, 1, &mut lower) >= 0
            && SafeArrayGetUBound(array, 1, &mut upper) >= 0
    };
    if !valid {
        return None;
    }
    let count = usize::try_from(i64::from(upper) - i64::from(lower) + 1).ok()?;
    let mut values = Vec::<T>::new();
    if count != 0 {
        let bytes = count.checked_mul(mem::size_of::<T>())?;
        values.try_reserve_exact(count).ok()?;
        // SAFETY: the validated array and the reserved vector span count
        // numeric elements. Every bit pattern of the sealed types is valid.
        if !unsafe { transfer(array, values.as_mut_ptr().cast(), bytes, false) } {
            return None;
        }
        unsafe { values.set_len(count) };
    }
    Some(Some(values))
}

/// # Safety
/// The caller owns this descriptor and has released all data locks.
#[cfg(test)]
pub(crate) unsafe fn destroy(array: Array) {
    if !array.is_null() {
        assert!(unsafe { SafeArrayDestroy(array) } >= 0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn null_and_allocated_empty_are_distinct() {
        assert!(allocate::<u8>(&[]).unwrap().is_null());
        assert_eq!(unsafe { read::<u8>(ptr::null_mut()) }, Some(None));
        let array = allocate_allow_empty::<u8>(&[]).unwrap();
        assert!(!array.is_null());
        assert_eq!(unsafe { read::<u8>(array) }, Some(Some(vec![])));
        unsafe { destroy(array) };
    }

    #[test]
    fn array_type_is_checked_independently_of_element_size() {
        let ids = [0_u64, 0x0123_4567_89ab_cdef, u64::MAX];
        let array = allocate(&ids).unwrap();
        assert_eq!(unsafe { read::<i64>(array) }, None);
        assert_eq!(unsafe { read::<u32>(array) }, None);
        assert_eq!(unsafe { read::<u64>(array) }, Some(Some(ids.to_vec())));
        unsafe { destroy(array) };
    }
}
