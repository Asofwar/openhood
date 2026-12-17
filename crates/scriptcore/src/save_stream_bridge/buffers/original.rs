//! Windows stream imports borrow Automation arrays. The stream code uses
//! the same bounded view as the pinned aliases for the duration of the lock.

use super::{memory, Buffer, OUT_OF_RANGE};
use crate::native::safearray;
use std::{ffi::c_void, ptr};

/// Copy a caller-owned Automation byte array into a fixed stream.
pub(crate) unsafe fn create(array: *mut c_void) -> u32 {
    // SAFETY: the owner lends a byte array. The stream copies its contents.
    unsafe { safearray::with_ref::<u8, _>(array, |bytes| memory::create(Some(bytes))) }.unwrap_or(0)
}

/// Return an independent byte array owned by the caller.
pub(crate) fn to_array(id: u32) -> *mut c_void {
    let Ok(bytes) = memory::to_array(id) else {
        return ptr::null_mut();
    };
    safearray::allocate_allow_empty(&bytes).unwrap_or_else(|error| {
        eprintln!("Cannot return the StreamHost byte array: {error:#}");
        ptr::null_mut()
    })
}

/// Select a stream operation and its corresponding typed array borrow.
pub(crate) enum Transfer {
    ReadBytes,
    WriteBytes,
    ReadChars,
    WriteChars,
}

impl Transfer {
    /// A non-null descriptor is borrowed for this call. Read operations
    /// require exclusive access to the destination. No lock or view escapes.
    pub(crate) unsafe fn apply(self, id: u32, array: *mut c_void, offset: i32, count: i32) -> i32 {
        let transfer = match self {
            Self::ReadBytes => super::read_bytes,
            Self::WriteBytes => super::write_bytes,
            Self::ReadChars => super::read_chars,
            Self::WriteChars => super::write_chars,
        };
        if array.is_null() {
            // Preserve the handle / null / range error precedence of each import.
            return unsafe { transfer(id, ptr::null(), offset, count) };
        }
        let apply = |address, length| {
            let view = Buffer {
                address,
                length,
                pin: 0,
            };
            // SAFETY: the matching typed borrow below keeps this storage
            // live. Only the read operations write through the address.
            unsafe { transfer(id, ptr::from_ref(&view).cast(), offset, count) }
        };
        // SAFETY: all four functions are synchronous and keep ownership with
        // the caller. Write operations borrow only a shared slice.
        unsafe {
            match self {
                Self::ReadBytes => {
                    safearray::with_mut::<u8, _>(array, |v| apply(v.as_mut_ptr().cast(), v.len()))
                }
                Self::WriteBytes => safearray::with_ref::<u8, _>(array, |v| {
                    apply(v.as_ptr().cast_mut().cast(), v.len())
                }),
                Self::ReadChars => {
                    safearray::with_mut::<u16, _>(array, |v| apply(v.as_mut_ptr().cast(), v.len()))
                }
                Self::WriteChars => safearray::with_ref::<u16, _>(array, |v| {
                    apply(v.as_ptr().cast_mut().cast(), v.len())
                }),
            }
        }
        .unwrap_or(OUT_OF_RANGE)
    }
}

#[cfg(test)]
mod tests {
    use super::{Transfer::*, *};
    use crate::save_stream;

    #[test]
    fn bytes_use_offsets_and_snapshots_do_not_alias_the_stream() {
        let source = safearray::allocate(&[1u8, 2, 3, 4]).unwrap();
        let dest = safearray::allocate(&[9u8; 4]).unwrap();
        unsafe {
            let id = create(source);
            safearray::release(source).unwrap();
            assert_ne!(id, 0);
            assert_eq!(ReadBytes.apply(id, dest, 1, 2), 2);
            assert_eq!(safearray::read::<u8>(dest), Some(Some(vec![9, 1, 2, 9])));
            assert_eq!(WriteBytes.apply(id, dest, 1, 2), 0);
            assert_eq!(save_stream::seek(id, 1, 0), Ok(1));
            let snapshot = to_array(id);
            assert_eq!(save_stream::position(id), Ok(4));
            save_stream::close(id);
            assert_eq!(
                safearray::read::<u8>(snapshot),
                Some(Some(vec![1, 2, 1, 2]))
            );
            assert_eq!(
                ReadBytes.apply(id, ptr::null_mut(), 0, 1),
                save_stream::CLOSED
            );
            assert_eq!(
                WriteBytes.apply(id, ptr::null_mut(), 0, 1),
                super::super::NULL_REFERENCE
            );
            assert!(to_array(id).is_null());
            safearray::release(snapshot).unwrap();
            safearray::release(dest).unwrap();
        }
    }

    #[test]
    fn chars_validate_offset_but_convert_the_prefix() {
        let id = memory::create(None);
        let source = safearray::allocate(&[0x3bbu16, 65, 66]).unwrap();
        let dest = safearray::allocate(&[9u16; 3]).unwrap();
        unsafe {
            assert_eq!(create(source), 0);
            assert_eq!(WriteBytes.apply(id, source, 0, 2), OUT_OF_RANGE);
            assert_eq!(WriteChars.apply(id, source, 2, 2), OUT_OF_RANGE);
            assert_eq!(WriteChars.apply(id, source, 1, 2), 0);
            assert_eq!(memory::to_array(id).unwrap(), "λA".as_bytes());
            assert_eq!(save_stream::seek(id, 0, 0), Ok(0));
            assert_eq!(ReadChars.apply(id, dest, 1, 2), 2);
            assert_eq!(safearray::read::<u16>(dest), Some(Some(vec![0x3bb, 65, 9])));
            save_stream::close(id);
            safearray::release(source).unwrap();
            safearray::release(dest).unwrap();
        }
    }

    #[test]
    fn allocated_empty_stream_is_distinct_from_null() {
        let array = safearray::allocate_allow_empty::<u8>(&[]).unwrap();
        unsafe {
            assert_eq!(create(ptr::null_mut()), 0);
            let id = create(array);
            assert_ne!(id, 0);
            assert_eq!(ReadBytes.apply(id, array, 0, 0), 0);
            assert_eq!(WriteBytes.apply(id, array, 0, 0), OUT_OF_RANGE);
            let snapshot = to_array(id);
            assert_eq!(safearray::read::<u8>(snapshot), Some(Some(vec![])));
            save_stream::close(id);
            safearray::release(array).unwrap();
            safearray::release(snapshot).unwrap();
        }
    }
}
