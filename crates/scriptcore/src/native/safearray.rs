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

/// VT_UINT has the same Windows width as VT_UI4 but a different VARTYPE.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(transparent)]
pub(crate) struct UInt(pub u32);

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
    u8 => 17, u16 => 18, u32 => 19, i64 => 20, u64 => 21, UInt => 23,
}

struct Access {
    array: Array,
    data: *mut c_void,
}

impl Access {
    /// Only nonempty arrays need a data lock. A null data pointer is invalid
    /// but a successful lock must be released even on this error path.
    unsafe fn lock(array: Array) -> Option<Self> {
        let mut data = ptr::null_mut();
        if unsafe { SafeArrayAccessData(array, &mut data) } < 0 {
            return None;
        }
        let lock = Self { array, data };
        (!data.is_null()).then_some(lock)
    }

    fn finish(self) -> bool {
        let array = self.array;
        mem::forget(self);
        // SAFETY: the access token owns one successful lock.
        unsafe { SafeArrayUnaccessData(array) >= 0 }
    }
}

impl Drop for Access {
    fn drop(&mut self) {
        // SAFETY: balance the lock on early return or unwind from a visitor.
        unsafe { SafeArrayUnaccessData(self.array) };
    }
}

/// The caller owns a non-null result, including an allocated empty vector.
pub(crate) fn allocate_allow_empty<T: Element>(values: &[T]) -> Result<Array> {
    let count = u32::try_from(values.len())?;
    let bytes = mem::size_of_val(values);
    ensure!(bytes <= u32::MAX as usize, "Automation array is too large");
    // SAFETY: the sealed trait maps each numeric type to its own VARTYPE.
    let array = unsafe { SafeArrayCreateVector(T::KIND, 0, count) };
    ensure!(!array.is_null(), "cannot allocate Automation array");
    if bytes != 0 {
        // SAFETY: the fresh array and the slice have the same type and length.
        let copied = unsafe { Access::lock(array) }.is_some_and(|access| {
            unsafe {
                ptr::copy_nonoverlapping(values.as_ptr().cast::<u8>(), access.data.cast(), bytes)
            };
            access.finish()
        });
        if !copied {
            // SAFETY: ownership has not been handed to the caller.
            unsafe { release(array) }?;
            anyhow::bail!("cannot fill Automation array");
        }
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

/// Low then high word per unsigned 64-bit value. Empty query results are null.
pub(crate) fn allocate_pairs(words: &[u32]) -> Result<Array> {
    ensure!(words.len() % 2 == 0, "incomplete pair of array words");
    let pairs: Vec<_> = words
        .chunks_exact(2)
        .map(|pair| u64::from(pair[0]) | (u64::from(pair[1]) << 32))
        .collect();
    allocate(&pairs)
}

unsafe fn length<T: Element>(array: Array) -> Option<usize> {
    if array.is_null() {
        return None;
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
    let bytes = count.checked_mul(mem::size_of::<T>())?;
    (bytes <= u32::MAX as usize && bytes <= isize::MAX as usize).then_some(count)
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
    let count = unsafe { length::<T>(array) }?;
    let mut values = Vec::<T>::new();
    if count != 0 {
        values.try_reserve_exact(count).ok()?;
        let access = unsafe { Access::lock(array) }?;
        // SAFETY: the validated array and the reserved vector span count
        // numeric elements. Every bit pattern of the sealed types is valid.
        unsafe {
            ptr::copy_nonoverlapping(
                access.data.cast::<u8>(),
                values.as_mut_ptr().cast(),
                count * mem::size_of::<T>(),
            );
            values.set_len(count);
        }
        if !access.finish() {
            return None;
        }
    }
    Some(Some(values))
}

/// Mutate the original array without resizing or transferring its ownership.
///
/// # Safety
/// The caller lends a live, exclusively accessible array. The visitor must
/// not release or replace it while the slice is borrowed.
pub(crate) unsafe fn with_mut<T: Element, R>(
    array: Array,
    use_values: impl FnOnce(&mut [T]) -> R,
) -> Option<R> {
    let count = unsafe { length::<T>(array) }?;
    if count == 0 {
        return Some(use_values(&mut []));
    }
    let access = unsafe { Access::lock(array) }?;
    let data = access.data.cast::<T>();
    if !data.is_aligned() {
        return None;
    }
    // SAFETY: lock and type checks guarantee an initialized, aligned span.
    let result = use_values(unsafe { core::slice::from_raw_parts_mut(data, count) });
    access.finish().then_some(result)
}

/// # Safety
/// The caller owns the descriptor or passes null. A failed destruction
/// leaves the ownership with the caller.
pub(crate) unsafe fn release(array: Array) -> Result<()> {
    if !array.is_null() {
        let status = unsafe { SafeArrayDestroy(array) };
        ensure!(status >= 0, "cannot release Automation array ({status:#x})");
    }
    Ok(())
}

/// Replace an in/out variable. Consume the new descriptor on both paths.
///
/// # Safety
/// The slot is a separate initialized SAFEARRAY** containing a null pointer
/// or an owned array. The replacement must be null or newly allocated and
/// unlocked. Do not call this function on an uninitialized out variable.
pub(crate) unsafe fn adopt(slot: *mut c_void, array: Array) -> Result<()> {
    if slot.is_null() {
        unsafe { release(array) }?;
        anyhow::bail!("missing Automation array slot");
    }
    let slot = slot.cast::<Array>();
    let previous = unsafe { slot.read_unaligned() };
    if previous != array {
        if let Err(error) = unsafe { release(previous) } {
            unsafe { release(array) }?;
            return Err(error);
        }
        unsafe { slot.write_unaligned(array) };
    }
    Ok(())
}

/// # Safety
/// The slot must satisfy the in/out contract of [adopt].
pub(crate) unsafe fn replace<T: Element>(slot: *mut c_void, values: &[T]) -> Result<()> {
    unsafe { adopt(slot, allocate(values)?) }
}

/// # Safety
/// Like [replace], but an empty slice still produces a descriptor.
pub(crate) unsafe fn replace_allow_empty<T: Element>(
    slot: *mut c_void,
    values: &[T],
) -> Result<()> {
    unsafe { adopt(slot, allocate_allow_empty(values)?) }
}

/// # Safety
/// The caller owns this descriptor and has released all data locks.
#[cfg(test)]
pub(crate) unsafe fn destroy(array: Array) {
    unsafe { release(array) }.unwrap();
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
        let uint = allocate(&[UInt(7)]).unwrap();
        assert_eq!(unsafe { read::<u32>(uint) }, None);
        assert_eq!(unsafe { read::<UInt>(uint) }, Some(Some(vec![UInt(7)])));
        unsafe { destroy(uint) };
    }

    #[test]
    fn borrowed_writes_preserve_the_array_and_replacement_obeys_ownership() {
        let mut array = allocate(&[1_u16, 2]).unwrap();
        let slot = ptr::addr_of_mut!(array).cast();
        unsafe {
            assert_eq!(with_mut::<i16, _>(array, |_| unreachable!()), None::<()>);
            assert_eq!(with_mut::<u16, _>(array, |words| words[1] = 9), Some(()));
            assert_eq!(read::<u16>(array), Some(Some(vec![1, 9])));
            let old = array;
            let lock = Access::lock(old).unwrap();
            assert!(replace(slot, &[6_u16]).is_err());
            assert_eq!(array, old);
            assert!(lock.finish());
            replace_allow_empty::<u16>(slot, &[]).unwrap();
            assert_eq!(with_mut::<u16, _>(array, |words| words.len()), Some(0));
            replace::<u16>(slot, &[]).unwrap();
            assert!(array.is_null());
        }
    }
}
