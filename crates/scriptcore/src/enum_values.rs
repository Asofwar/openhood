//! System.Type stays in Mono. The alias supplies a short-lived opaque
//! handle for the type, valid only during this lookup.

use std::{ffi::c_void, ptr::null, sync::OnceLock};
type Query = extern "system" fn(*mut c_void, u64, *mut u8, i32) -> i32;
static QUERY: OnceLock<Query> = OnceLock::new();

#[no_mangle]
pub extern "system" fn oh_enum_set_query(query: Option<Query>) -> i32 {
    match query {
        Some(query) if QUERY.set(query).is_ok() => 1,
        _ => -1,
    }
}

fn resolve(token: *mut c_void, value: u64, entry: &'static str) -> Option<Vec<u8>> {
    if !token.is_null() {
        let Some(query) = QUERY.get() else {
            crate::saved_native_reader::record_unimplemented(entry);
            return None;
        };
        let mut bytes = vec![0u8; 128];
        let mut count = query(token, value, bytes.as_mut_ptr(), 128);
        if count > 128 {
            bytes.resize(count as usize, 0);
            count = query(token, value, bytes.as_mut_ptr(), count);
        }
        if count < 0 || count as usize > bytes.len() {
            crate::saved_native_reader::record_unimplemented(entry);
            return None;
        }
        if count > 0 {
            bytes.truncate(count as usize);
            return Some(bytes);
        }
    }
    Some(format!("{value:x}").into_bytes())
}

pub(crate) fn name(token: *mut c_void, value: u64) -> *const u8 {
    resolve(token, value, "MonoScriptHost_GetEnumSimpleName")
        .and_then(|bytes| crate::resources::task_string(&bytes, 0).ok())
        .map_or(null(), |p| p.cast_const())
}

fn fold(bytes: &[u8]) -> u32 {
    bytes.iter().fold(0x811c9dc5u32, |h, b| {
        h.wrapping_mul(0x01000193) ^ (b.to_ascii_lowercase() as i8 as u32)
    })
}

pub(crate) fn hash(token: *mut c_void, value: u64) -> u32 {
    resolve(token, value, "MonoScriptHost_GetEnumSimpleHash").map_or(0, |bytes| fold(&bytes))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn numeric_fallback_keeps_all_bits_and_utf8_bytes_extend_with_sign() {
        assert_eq!(
            resolve(std::ptr::null_mut(), u64::MAX, "enum").unwrap(),
            b"ffffffffffffffff"
        );
        assert_eq!(fold(b"Up"), fold(b"up"));
        assert_eq!(
            fold(&[0x80]),
            0x811c9dc5u32.wrapping_mul(0x01000193) ^ 0xffff_ff80
        );
    }
}
