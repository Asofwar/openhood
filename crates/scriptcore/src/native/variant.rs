//! Original Automation results. The consumer calls GetObjectForNativeVariant,
//! VariantClear, then FreeHGlobal. Mono aliases keep their own buffer ABI.

use core::{ffi::c_void, mem::size_of, ptr};

use super::safearray;

const VT_BSTR: u16 = 8;
const VT_ARRAY: u16 = 0x2000;

// The VARIANT data union must also fit BRECORD (two pointers). All results
// here use the first pointer. The reserved words and second pointer are zero.
#[repr(C)]
struct Variant {
    kind: u16,
    reserved: [u16; 3],
    value: *mut c_void,
    record_info: *mut c_void,
}

#[link(name = "kernel32")]
extern "system" {
    fn LocalAlloc(flags: u32, bytes: usize) -> *mut c_void;
    #[cfg(test)]
    fn LocalFree(memory: *mut c_void) -> *mut c_void;
}

#[link(name = "ole32")]
extern "system" {
    fn CoTaskMemFree(memory: *mut c_void);
}

#[link(name = "oleaut32")]
extern "system" {
    fn SysAllocString(source: *const u16) -> *mut u16;
    fn SysAllocStringLen(source: *const u16, length: u32) -> *mut u16;
    fn VariantClear(value: *mut Variant) -> i32;
}

/// # Safety
/// A non-null value is a newly allocated, owned BSTR or unlocked SAFEARRAY.
/// Its element type matches the supplied Automation tag exactly.
unsafe fn transfer(kind: u16, value: *mut c_void) -> *mut c_void {
    if value.is_null() {
        eprintln!("Cannot allocate Automation payload of type {kind:#x}");
        return ptr::null_mut();
    }
    let mut variant = Variant {
        kind,
        reserved: [0; 3],
        value,
        record_info: ptr::null_mut(),
    };
    // FreeHGlobal on Windows releases a fixed local allocation via LocalFree.
    let block = unsafe { LocalAlloc(0, size_of::<Variant>()) };
    if block.is_null() {
        // SAFETY: ownership is local until the outer block has been written.
        let clear = unsafe { VariantClear(&mut variant) };
        eprintln!("Cannot allocate Automation result (cleanup HRESULT {clear:#x})");
        return ptr::null_mut();
    }
    // SAFETY: LocalAlloc returned aligned space for a complete native VARIANT.
    unsafe { block.cast::<Variant>().write(variant) };
    block
}

/// Preserve the specified length, including embedded NULs and unpaired units.
pub(crate) fn wide(units: &[u16]) -> *mut c_void {
    // The BSTR byte count and the additional terminator must both fit.
    if units.len() > (u32::MAX as usize / size_of::<u16>()) - 1 {
        eprintln!("Automation string exceeds the BSTR size limit");
        return ptr::null_mut();
    }
    let source = if units.is_empty() {
        ptr::null()
    } else {
        units.as_ptr()
    };
    // SAFETY: the slice remains valid until the allocation has copied it.
    unsafe {
        let value = SysAllocStringLen(source, units.len() as u32);
        transfer(VT_BSTR, value.cast())
    }
}

/// Consume a result prepared for the LPWStr alias. Null means no value,
/// while an allocated empty string becomes an allocated zero-length BSTR.
///
/// # Safety
/// The pointer must be null or solely owned, CoTaskMem-allocated and readable
/// as UTF-16 through its first NUL. Never pass a borrowed argument or a BSTR.
pub(crate) unsafe fn take_wide(pointer: *mut c_void) -> *mut c_void {
    if pointer.is_null() {
        return ptr::null_mut();
    }
    // SAFETY: SysAllocString copies through the terminator. Release the input
    // even when allocation fails, before handing ownership to the consumer.
    unsafe {
        let value = SysAllocString(pointer.cast());
        CoTaskMemFree(pointer);
        transfer(VT_BSTR, value.cast())
    }
}

fn array<T: safearray::Element>(values: &[T]) -> *mut c_void {
    match safearray::allocate_allow_empty(values) {
        // SAFETY: the sealed element trait determines both the SAFEARRAY
        // allocator's type and the enclosing variant tag.
        Ok(value) => unsafe { transfer(VT_ARRAY | T::KIND, value) },
        Err(error) => {
            eprintln!("Cannot allocate an Automation array result: {error}");
            ptr::null_mut()
        }
    }
}

pub(crate) fn words(values: &[u32]) -> *mut c_void {
    array(values)
}

pub(crate) fn ids(values: &[u64]) -> *mut c_void {
    array(values)
}

/// # Safety
/// The pointer is a live result from this module. The payload is borrowed
/// and becomes invalid when the enclosing variant is destroyed.
#[cfg(test)]
pub(crate) unsafe fn payload(pointer: *mut c_void, expected: u16) -> *mut c_void {
    assert!(!pointer.is_null());
    let value = unsafe { &*pointer.cast::<Variant>() };
    assert_eq!(value.kind, expected);
    assert_eq!(value.reserved, [0; 3]);
    assert!(value.record_info.is_null());
    assert!(!value.value.is_null());
    value.value
}

/// # Safety
/// This test owns the result and has released all array data locks.
#[cfg(test)]
pub(crate) unsafe fn destroy(pointer: *mut c_void) {
    if !pointer.is_null() {
        assert_eq!(unsafe { VariantClear(pointer.cast()) }, 0);
        assert!(unsafe { LocalFree(pointer) }.is_null());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    unsafe fn expect_text(result: *mut c_void, expected: &[u16]) {
        let value = unsafe { payload(result, VT_BSTR) }.cast::<u16>();
        let count = unsafe { super::super::SysStringLen(value) } as usize;
        assert_eq!(
            unsafe { core::slice::from_raw_parts(value, count) },
            expected
        );
        unsafe { destroy(result) };
    }

    #[test]
    fn strings_follow_the_consumers_two_stage_cleanup() {
        assert_eq!(size_of::<Variant>(), 8 + 2 * size_of::<usize>());
        let units = [0x0416, 0, 0xd800];
        let alias = crate::resources::task_string(&units, 0).unwrap();
        let empty = crate::resources::task_string::<u16>(&[], 0).unwrap();
        unsafe {
            assert!(take_wide(ptr::null_mut()).is_null());
            expect_text(wide(&units), &units);
            expect_text(wide(&[]), &[]);
            expect_text(take_wide(alias.cast()), &units[..1]);
            expect_text(take_wide(empty.cast()), &[]);
        }
    }

    #[test]
    fn arrays_keep_unsigned_element_width_and_empty_descriptors() {
        let keys = [0_u64, 0x8000_0000_ffff_ffff, u64::MAX];
        let columns = [u32::MAX, 0, 12];
        unsafe {
            let full = ids(&keys);
            let data = payload(full, 0x2015);
            assert_eq!(safearray::read::<u64>(data), Some(Some(keys.to_vec())));
            destroy(full);
            let full = words(&columns);
            let data = payload(full, 0x2013);
            assert_eq!(safearray::read::<u32>(data), Some(Some(columns.to_vec())));
            destroy(full);
            let empty = ids(&[]);
            let data = payload(empty, 0x2015);
            assert_eq!(safearray::read::<u64>(data), Some(Some(Vec::new())));
            destroy(empty);
        }
    }
}
