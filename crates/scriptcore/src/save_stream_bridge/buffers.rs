//! Array and numeric adapters for the memory stream imports.
//! The managed array stays pinned until the import returns.

pub(crate) mod original;

use super::{
    save_stream::{self, memory},
    write_value, NULL_REFERENCE, OUT_OF_RANGE,
};
use std::{ffi::c_void, mem::size_of, ptr, slice};

#[repr(C)]
#[derive(Clone, Copy)]
struct Buffer {
    address: *mut c_void,
    length: usize,
    pin: usize,
}

impl Buffer {
    unsafe fn borrow(raw: *const c_void) -> Result<Self, i32> {
        if raw.is_null() {
            return Err(NULL_REFERENCE);
        }
        // SAFETY: the caller supplies a StreamBufferMarshaler descriptor.
        let buffer = unsafe { raw.cast::<Self>().read_unaligned() };
        if buffer.length > i32::MAX as usize {
            return Err(OUT_OF_RANGE);
        }
        if buffer.length != 0 && buffer.address.is_null() {
            return Err(NULL_REFERENCE);
        }
        Ok(buffer)
    }

    fn region(&self, offset: i32, length: i32) -> Result<std::ops::Range<usize>, i32> {
        let offset = usize::try_from(offset).map_err(|_| OUT_OF_RANGE)?;
        let length = usize::try_from(length).map_err(|_| OUT_OF_RANGE)?;
        let end = offset
            .checked_add(length)
            .filter(|&n| n <= self.length)
            .ok_or(OUT_OF_RANGE)?;
        Ok(offset..end)
    }
}

pub(crate) unsafe fn create(raw: *const c_void) -> u32 {
    // SAFETY: the import supplies a pinned byte array.
    unsafe { with_bytes(raw, |bytes| memory::create(Some(bytes))) }
}

/// Borrow a pinned byte array until the alias returns. No data can
/// escape the closure without being copied into owned storage.
pub(crate) unsafe fn with_bytes<R: Default>(
    raw: *const c_void,
    apply: impl FnOnce(&[u8]) -> R,
) -> R {
    // SAFETY: only the alias with the pinned byte array can enter this function.
    let Ok(buffer) = (unsafe { Buffer::borrow(raw) }) else {
        return R::default();
    };
    let bytes = if buffer.length == 0 {
        &[]
    } else {
        // SAFETY: only borrowed for the duration of this call.
        unsafe { slice::from_raw_parts(buffer.address.cast::<u8>(), buffer.length) }
    };
    apply(bytes)
}

/// Borrow the UTF-16 elements pinned by the chars alias, without relying
/// on an implicit terminator after the last element.
pub(crate) unsafe fn with_chars<R: Default>(
    raw: *const c_void,
    apply: impl FnOnce(&[u16]) -> R,
) -> R {
    let Ok(buffer) = (unsafe { Buffer::borrow(raw) }) else {
        return R::default();
    };
    if buffer.length == 0 {
        return apply(&[]);
    }
    if buffer.length > isize::MAX as usize / 2 || !buffer.address.cast::<u16>().is_aligned() {
        return R::default();
    }
    // SAFETY: only a pinned System.Char[] may be sent through the alias.
    apply(unsafe { slice::from_raw_parts(buffer.address.cast::<u16>(), buffer.length) })
}

pub(crate) unsafe fn read_bytes(id: u32, raw: *const c_void, offset: i32, count: i32) -> i32 {
    let read = || {
        save_stream::size(id)?;
        // SAFETY: the alias pins a byte array.
        let buffer = unsafe { Buffer::borrow(raw) }?;
        let range = buffer.region(offset, count)?;
        if range.is_empty() {
            return Ok(0);
        }
        // SAFETY: the range was checked against the pinned array length.
        let target = unsafe {
            slice::from_raw_parts_mut(buffer.address.cast::<u8>().add(range.start), range.len())
        };
        memory::read(id, target).map(|n| n as i32)
    };
    read().unwrap_or_else(std::convert::identity)
}

pub(crate) unsafe fn write_bytes(id: u32, raw: *const c_void, offset: i32, length: i32) -> i32 {
    if raw.is_null() {
        return NULL_REFERENCE;
    }
    if offset < 0 || length < 1 {
        return OUT_OF_RANGE;
    }
    let write = || {
        save_stream::size(id)?;
        // SAFETY: the alias uses a pinned byte array.
        let buffer = unsafe { Buffer::borrow(raw) }?;
        let range = buffer.region(offset, length)?;
        // SAFETY: the nonempty range is within the array.
        let bytes = unsafe {
            slice::from_raw_parts(buffer.address.cast::<u8>().add(range.start), range.len())
        };
        Ok(memory::write(id, bytes))
    };
    write().unwrap_or_else(std::convert::identity)
}

/// Both character-array entries validate offset and length. Unlike the byte
/// entries, their converters receive the unadjusted base of the array.
pub(crate) unsafe fn read_chars(id: u32, raw: *const c_void, offset: i32, count: i32) -> i32 {
    let read = || {
        save_stream::size(id)?;
        // SAFETY: this alias pins a managed char array.
        let buffer = unsafe { Buffer::borrow(raw) }?;
        let range = buffer.region(offset, count)?;
        if range.is_empty() {
            return Ok(0);
        }
        // SAFETY: the element count is within the pinned UTF-16 storage.
        let target =
            unsafe { slice::from_raw_parts_mut(buffer.address.cast::<u16>(), range.len()) };
        save_stream::utf8::read_chars(id, target).map(|n| n as i32)
    };
    read().unwrap_or_else(std::convert::identity)
}

pub(crate) unsafe fn write_chars(id: u32, raw: *const c_void, offset: i32, length: i32) -> i32 {
    if raw.is_null() {
        return NULL_REFERENCE;
    }
    if offset < 0 || length < 1 {
        return OUT_OF_RANGE;
    }
    let write = || {
        save_stream::size(id)?;
        // SAFETY: this alias pins a managed char array.
        let buffer = unsafe { Buffer::borrow(raw) }?;
        let range = buffer.region(offset, length)?;
        // SAFETY: the range is nonempty and bounded by the actual array.
        let units = unsafe { slice::from_raw_parts(buffer.address.cast::<u16>(), range.len()) };
        Ok(save_stream::utf8::write_text(id, units, false))
    };
    write().unwrap_or_else(std::convert::identity)
}

pub(crate) fn to_array(id: u32) -> *mut c_void {
    let Ok(bytes) = memory::to_array(id) else {
        return ptr::null_mut();
    };
    byte_block(&bytes)
}

pub(crate) fn byte_block(bytes: &[u8]) -> *mut c_void {
    if bytes.len() > i32::MAX as usize - size_of::<i32>() {
        return ptr::null_mut();
    }
    let block = unsafe { CoTaskMemAlloc(size_of::<i32>() + bytes.len()) };
    if block.is_null() {
        return block;
    }
    // SAFETY: the managed result marshaler copies this counted buffer and
    // releases it once. Zero bytes is an allocated empty result.
    unsafe {
        block.cast::<i32>().write(bytes.len() as i32);
        ptr::copy_nonoverlapping(
            bytes.as_ptr(),
            block.cast::<u8>().add(size_of::<i32>()),
            bytes.len(),
        );
    }
    block
}

#[link(name = "ole32")]
extern "system" {
    fn CoTaskMemAlloc(size: usize) -> *mut c_void;
}

pub(crate) fn read_decimal(id: u32, out: *mut c_void) -> i32 {
    write_value(out, || memory::read_decimal(id))
}
