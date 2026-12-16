//! Original ScriptCore entry points use Automation arrays and variants.
//! Mono calls separate aliases with different buffer ownership.

use super::{lists, record_unimplemented, with_library, LIST};
use crate::native::{safearray, variant};
use std::{ffi::c_void, ptr};

const ORDER: &str = "UserToolUtils_SetCollectionOrderImpl";
const ITEM_ORDER: &str = "UserToolUtils_SetItemOrderInCollectionImpl";

pub(crate) fn list() -> *mut c_void {
    let Some(units) = with_library(|library| library.describe()) else {
        return ptr::null_mut();
    };
    let value = variant::wide(&units);
    if value.is_null() {
        record_unimplemented(LIST);
    }
    value
}

pub(crate) fn presets(id: u64) -> *mut c_void {
    let Some(items) = with_library(|library| {
        library
            .records
            .get(&id)
            .map(|row| row.items.clone())
            .unwrap_or_default()
    }) else {
        return ptr::null_mut();
    };
    lists::collection_for(&items, true)
}

/// # Safety
/// The pointer is null or a borrowed one-dimensional SAFEARRAY(UI8).
#[allow(unsafe_code)]
pub(crate) unsafe fn order(ids: *mut c_void) {
    // SAFETY: the COM caller owns the array for the duration of this call.
    match unsafe { safearray::read::<u64>(ids) } {
        Some(Some(values)) if !values.is_empty() => super::order(Some(values)),
        Some(_) => {}
        None => record_unimplemented(ORDER),
    }
}

/// # Safety
/// The caller lends a byte array of counted keys and a UI4 array of ids.
#[allow(unsafe_code)]
unsafe fn items(keys: *mut c_void, presets: *mut c_void) -> Option<Vec<super::Item>> {
    // SAFETY: neither borrowed input escapes the copy operation.
    let bytes = unsafe { safearray::read::<u8>(keys) }??;
    let values = unsafe { safearray::read::<u32>(presets) }??;
    super::read_keys(&bytes, values)
}

/// # Safety
/// Same two borrowed SAFEARRAYs as in `items`.
#[allow(unsafe_code)]
pub(crate) unsafe fn item_order(id: u64, keys: *mut c_void, presets: *mut c_void) {
    if keys.is_null() || presets.is_null() {
        return;
    }
    // SAFETY: forwarded from the Automation parameter declarations.
    let Some(items) = (unsafe { items(keys, presets) }) else {
        record_unimplemented(ITEM_ORDER);
        return;
    };
    super::change(ITEM_ORDER, |library| {
        library.edit(id, |row| row.reorder(items));
    });
}

#[cfg(all(test, windows))]
#[allow(unsafe_code)]
mod tests {
    use super::*;
    use crate::resources::managed_key_bytes;
    use oh_dbpf::Tgi;

    #[test]
    fn automation_item_order_borrows_both_arrays_and_checks_the_count() -> anyhow::Result<()> {
        let key = Tgi {
            type_id: 9,
            group: 2,
            instance: u64::MAX - 1,
        };
        let mut bytes = 1u32.to_le_bytes().to_vec();
        bytes.extend(managed_key_bytes(Some(key)));
        let id = 0x8000_0001u32;
        let keys = safearray::allocate(&bytes)?;
        let ids = safearray::allocate(&[id])?;
        let extra = safearray::allocate(&[id, 0])?;
        // SAFETY: the test owns the arrays, keeps them alive through both
        // reads and destroys each allocation exactly once.
        unsafe {
            assert_eq!(items(keys, ids), Some(vec![(key, id)]));
            assert_eq!(items(keys, extra), None);
            assert_eq!(safearray::read::<u32>(ids), Some(Some(vec![id])));
            safearray::destroy(extra);
            safearray::destroy(ids);
            safearray::destroy(keys);
        }
        Ok(())
    }

    #[test]
    fn empty_product_vector_still_has_an_array_variant_type() {
        let value = lists::collection_for(&[], true);
        assert!(!value.is_null());
        // SAFETY: the VARIANT owns the returned array until destruction.
        unsafe {
            let array = variant::payload(value, 0x2013);
            assert_eq!(safearray::read::<u32>(array), Some(Some(Vec::new())));
            variant::destroy(value);
        }
    }
}
