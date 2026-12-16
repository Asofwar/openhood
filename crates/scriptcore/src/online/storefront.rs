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

pub(crate) fn should_show() -> i8 {
    i8::from(catalog(Catalog::should_show).unwrap_or(false))
}

pub(crate) fn single_first() -> i8 {
    i8::from(catalog(|store| store.single_first()).unwrap_or(false))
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

pub(crate) fn request(id: u64, action: Request) {
    // Copy the offer under the lock. A synchronous provider may immediately
    // reenter oh_online_snapshot_v1. Never debit points or install content here.
    let Some(args) = catalog(|store| {
        let (ofb, price) = store.service_item(id)?;
        Some(match action {
            Request::Purchase => ("store_featured_purchase_request", json!([ofb, price])),
            Request::MainMenuUpdate => ("store_main_menu_update", json!([ofb])),
        })
    })
    .flatten() else {
        return;
    };
    dispatch(args.0, args.1);
}

/// # Safety
/// Each non-null pointer is a writable byref to its declared scalar type.
/// The float slot is not part of any supported featured product result.
pub(crate) unsafe fn generic(
    id: u64,
    operation: u32,
    index: u32,
    [word, instance, group, type_id, member]: [*mut c_void; 5],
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
