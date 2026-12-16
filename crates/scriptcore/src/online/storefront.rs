//! P/Invoke output storage belongs to the caller. Only the application service
//! can publish a balance or report a change in ownership.
use std::ffi::c_void;
use std::ptr::null_mut;

use oh_dbpf::Tgi;
use serde_json::json;

use super::{dispatch, lock, wide};
use crate::storefront::{Catalog, List, Property};

fn catalog<T>(read: impl FnOnce(&mut Catalog) -> T) -> Option<T> {
    let mut state = lock();
    Some(read(state.report.as_mut()?.storefront.as_mut()?))
}

pub(crate) fn balance() -> u32 {
    let state = lock();
    let Some(report) = &state.report else {
        return 0;
    };
    report
        .storefront
        .as_ref()
        .map_or(0, |store| store.balance(report.logged_in))
}

pub(crate) fn list(request: List) -> *mut c_void {
    let Some(ids) = catalog(|store| store.list(request)) else {
        return null_mut();
    };
    let words: Vec<_> = ids
        .into_iter()
        .flat_map(|id| [id as u32, (id >> 32) as u32])
        .collect();
    crate::slots::allocate_counted_words(&words).unwrap_or(null_mut())
}

/// The unredirected result carries UInt64 elements, not pairs of words.
/// A present catalog with no matching items still supplies an empty array.
pub(crate) fn original_list(request: List) -> *mut c_void {
    original_ids(catalog(|store| store.list(request)).as_deref())
}

fn original_ids(values: Option<&[u64]>) -> *mut c_void {
    values.map_or(null_mut(), crate::native::variant::ids)
}

pub(crate) fn should_show() -> i8 {
    i8::from(catalog(Catalog::should_show).unwrap_or(false))
}

pub(crate) fn single_first() -> i8 {
    i8::from(catalog(|store| store.single_first()).unwrap_or(false))
}

pub(crate) fn has_preset(key: Tgi) -> bool {
    catalog(|store| store.has_preset(key)).unwrap_or(false)
}

pub(crate) fn viewed(id: u64) {
    catalog(|store| store.viewed(id));
}

pub(crate) fn save_views() {
    let Some(package) = catalog(|store| store.views.package()) else {
        return;
    };
    if let Err(error) =
        package.and_then(|bytes| crate::download_content::featured::save_views(&bytes))
    {
        eprintln!("Cannot save featured view counts: {error}");
    }
}

pub(crate) enum Request {
    Purchase,
    MainMenuUpdate,
}

impl Request {
    fn message(self, store: &Catalog, id: u64) -> Option<(&'static str, serde_json::Value)> {
        let (ofb, price) = store.service_item(id)?;
        Some(match self {
            Request::Purchase => ("store_featured_purchase_request", json!([ofb, price])),
            Request::MainMenuUpdate => ("store_main_menu_update", json!([ofb])),
        })
    }
}

pub(crate) fn request(id: u64, action: Request) {
    // Copy the offer under the lock. A synchronous provider may immediately
    // reenter oh_online_snapshot_v1. Never debit points or install content here.
    if let Some((op, args)) = catalog(|store| action.message(store, id)).flatten() {
        dispatch(op, args);
    }
}

/// # Safety
/// Each non-null pointer is a writable byref to its declared scalar type.
/// The float slot is not part of any supported featured product result.
pub(crate) unsafe fn generic(
    id: u64,
    operation: u32,
    index: u32,
    outputs: [*mut c_void; 5],
) -> *mut c_void {
    let state = lock();
    let Some(property) = state
        .report
        .as_ref()
        .and_then(|r| r.storefront.as_ref())
        .and_then(|store| store.property(id, operation, index))
    else {
        return null_mut();
    };
    // SAFETY: the original managed references are forwarded without conversion.
    unsafe { write_property(property, outputs) }
}

unsafe fn write_property(
    property: Property<'_>,
    [word, instance, group, type_id, member]: [*mut c_void; 5],
) -> *mut c_void {
    let write_key = |key: Tgi| {
        // SAFETY: the caller guarantees pinned scalar references.
        unsafe {
            instance.cast::<u64>().write_unaligned(key.instance);
            group.cast::<u32>().write_unaligned(key.group);
            type_id.cast::<u32>().write_unaligned(key.type_id);
        }
    };
    let has_key = !instance.is_null() && !group.is_null() && !type_id.is_null();
    // SAFETY: each branch checks every destination before writing any of them.
    unsafe {
        match property {
            Property::Text(text) => return wide(&text.encode_utf16().collect::<Vec<_>>()),
            Property::Word(value) if !word.is_null() => word.cast::<u32>().write_unaligned(value),
            Property::Pair([id, degree]) if !word.is_null() && !type_id.is_null() => {
                word.cast::<u32>().write_unaligned(id);
                type_id.cast::<u32>().write_unaligned(degree);
            }
            Property::Member(id) if !member.is_null() => member.cast::<u64>().write_unaligned(id),
            Property::Key(key) if has_key => write_key(key),
            Property::World(lots, key) if has_key && !word.is_null() => {
                word.cast::<u32>().write_unaligned(lots);
                write_key(key);
            }
            _ => {}
        }
    }
    null_mut()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn original_results_preserve_missing_catalog_empty_catalog_and_full_ids() {
        use crate::native::{safearray, variant};
        assert!(original_ids(None).is_null());
        for items in [&[][..], &[0x8000_0000_ffff_ffff_u64, u64::MAX]] {
            let result = original_ids(Some(items));
            // SAFETY: the result is exclusively owned and read before cleanup.
            unsafe {
                let array = variant::payload(result, 0x2015);
                assert_eq!(safearray::read::<u64>(array), Some(Some(items.to_vec())));
                variant::destroy(result);
            }
        }
    }

    #[test]
    fn dispatch_uses_the_offer_identifier_and_current_price_without_debiting() {
        let store: Catalog = serde_json::from_value(json!({
            "balance": 15, "views_per_cycle": 5, "cas_set_limit": 4,
            "tns_skip": 7, "tns_single_limit": 1, "tns_first": 0,
            "items": [{"id":8,"kind":5,"price":12,"score":1,"ofb_id":"offer-X"}]
        }))
        .unwrap();
        assert_eq!(
            Request::Purchase.message(&store, 8),
            Some(("store_featured_purchase_request", json!(["offer-X", 12])))
        );
        assert_eq!(
            Request::MainMenuUpdate.message(&store, 8),
            Some(("store_main_menu_update", json!(["offer-X"])))
        );
        assert!(Request::Purchase.message(&store, 9).is_none());
        assert_eq!(store.balance(true), 15);
        assert_eq!(store.list(List::MainMenu), [8]);
    }

    #[test]
    fn property_changes_only_the_documented_byrefs() {
        let mut word = 1u32;
        let mut instance = 2u64;
        let mut group = 3u32;
        let mut kind = 4u32;
        let mut member = 5u64;
        let mut outputs = [
            std::ptr::from_mut(&mut word).cast(),
            std::ptr::from_mut(&mut instance).cast(),
            std::ptr::from_mut(&mut group).cast(),
            std::ptr::from_mut(&mut kind).cast(),
            std::ptr::from_mut(&mut member).cast(),
        ];
        // SAFETY: all slots point to the local scalar of the declared type.
        unsafe { write_property(Property::Pair([7, 8]), outputs) };
        assert_eq!((word, instance, group, kind, member), (7, 2, 3, 8, 5));
        outputs[1] = null_mut();
        let key = Tgi {
            type_id: 0,
            group: 1,
            instance: 2,
        };
        // SAFETY: a null byref explicitly tests the incomplete output path.
        unsafe { write_property(Property::World(44, key), outputs) };
        assert_eq!((word, instance, group, kind, member), (7, 2, 3, 8, 5));
    }
}
