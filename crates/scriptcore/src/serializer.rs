#![cfg_attr(not(native_stubs), allow(dead_code))]
//! Primitive array and fast-field transfers on the same stream cursor as
//! ordinary persisted data. Only byte spans pinned for this call cross the ABI.

use crate::save_stream;
use std::{ffi::c_void, sync::OnceLock};

type Visit = extern "system" fn(u32, usize, usize, u32, u32) -> u32;
static VISIT: OnceLock<Visit> = OnceLock::new();

type AssemblyHash = extern "system" fn(usize) -> usize;
static ASSEMBLY_HASH: OnceLock<AssemblyHash> = OnceLock::new();

#[no_mangle]
pub extern "system" fn oh_serializer_enable_hash_v1(f: Option<AssemblyHash>) -> i32 {
    i32::from(f.is_some_and(|f| ASSEMBLY_HASH.set(f).is_ok()))
}

pub(crate) fn assembly_hash(assembly: *mut c_void) -> *mut c_void {
    ASSEMBLY_HASH.get().map_or(std::ptr::null_mut(), |f| {
        f(assembly as usize) as *mut c_void
    })
}

/// # Safety
/// The caller pins an immutable assembly image of `length` bytes throughout.
#[no_mangle]
pub unsafe extern "system" fn oh_serializer_hash_image_v1(image: *const u8, length: i32) -> u64 {
    if image.is_null() || length <= 0 {
        return 0;
    }
    // SAFETY: the managed callback holds the entire image pinned.
    crate::crc64::crc(unsafe { std::slice::from_raw_parts(image, length as usize) })
}

#[no_mangle]
pub extern "system" fn oh_serializer_enable_v1(visit: Option<Visit>) -> i32 {
    i32::from(visit.is_some_and(|f| VISIT.set(f).is_ok()))
}

/// The script uses its own type codes, including a one-byte Boolean.
/// Characters, dates, decimal numbers and reference types take the
/// managed field path and must not contribute to the packed size.
#[no_mangle]
pub extern "system" fn oh_serializer_width(code: u32) -> u32 {
    match code {
        2 | 3 | 11 => 1,
        8 | 13 => 2,
        9 | 12 | 14 => 4,
        7 | 10 | 15 => 8,
        _ => 0,
    }
}

pub(crate) fn lookup(table: *mut c_void) -> u32 {
    VISIT
        .get()
        .map_or(0, |visit| visit(0, 0, table as usize, 0, 0))
}

pub(crate) fn fields(write: bool, object: *mut c_void, table: *mut c_void, stream: u32) -> u32 {
    if save_stream::size(stream).is_err() {
        return 0;
    }
    VISIT.get().map_or(0, |visit| {
        visit(
            if write { 2 } else { 1 },
            object as usize,
            table as usize,
            stream,
            0,
        )
    })
}

pub(crate) fn array(write: bool, object: *mut c_void, stream: u32, code: u8) -> i32 {
    let width = oh_serializer_width(u32::from(code));
    if width == 0 || save_stream::size(stream).is_err() {
        return 0;
    }
    VISIT.get().map_or(0, |visit| {
        visit(if write { 4 } else { 3 }, object as usize, 0, stream, width) as i32
    })
}

/// # Safety
/// The managed caller holds an exclusive pin on a primitive array of
/// exactly `length` bytes until this returns. No references or padding.
#[no_mangle]
pub unsafe extern "system" fn oh_serializer_bytes_v1(
    stream: u32,
    data: *mut u8,
    length: i32,
    write: i32,
) -> u32 {
    let Ok(length) = usize::try_from(length) else {
        return 0;
    };
    if length == 0 {
        return u32::from(save_stream::size(stream).is_ok());
    }
    if data.is_null() {
        return 0;
    }
    // SAFETY: the span is pinned by the managed caller for this call.
    let bytes = unsafe { std::slice::from_raw_parts_mut(data, length) };
    if write != 0 {
        u32::from(save_stream::memory::write(stream, bytes) == 0)
    } else {
        u32::from(save_stream::read_into(stream, bytes).is_ok())
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn layout_and_field_fallback() {
        let widths: Vec<_> = (0..=17)
            .map(|code| super::oh_serializer_width(code))
            .collect();
        assert_eq!(
            widths,
            [0, 0, 1, 1, 0, 0, 0, 8, 2, 4, 8, 1, 4, 2, 4, 8, 0, 0]
        );
    }
}
