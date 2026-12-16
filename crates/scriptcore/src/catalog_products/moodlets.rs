//! Installed product effects are independent of the featured store catalog.

use std::{borrow::Cow, ffi::c_void, ptr};

use oh_dbpf::Tgi;
use oh_formats::{objd, types};

use super::{find_product, resolve, resources};

fn bytes(key: Tgi) -> Option<Cow<'static, [u8]>> {
    match key.type_id {
        types::OBJD => find_product(key, resources::find_installed_resource),
        types::OBJK => resolve(key).and_then(|product| match product {
            Some(product) => resources::find_installed_resource(product.key),
            None => Ok(None),
        }),
        _ => return None,
    }
    .ok()
    .flatten()
}

/// The caller passes two writable UInt32 references. Never update only one.
pub(crate) unsafe fn icon(
    type_id: u32,
    instance: u64,
    group: u32,
    icon: *mut c_void,
    degree: *mut c_void,
) -> i8 {
    if icon.is_null() || degree.is_null() {
        return 0;
    }
    let Some(data) = bytes(Tgi {
        type_id,
        instance,
        group,
    }) else {
        return 0;
    };
    let Ok(effect) = objd::moodlets(&data) else {
        return 0;
    };
    // SAFETY: the two non-null byrefs stay pinned for the duration of the call.
    unsafe {
        icon.cast::<u32>().write_unaligned(effect.icon);
        degree.cast::<u32>().write_unaligned(effect.degree);
    }
    1
}

/// Each managed array is a column of the same terminated sequence.
pub(crate) fn text(type_id: u32, instance: u64, group: u32, values: bool) -> *mut c_void {
    let Some(data) = bytes(Tgi {
        type_id,
        instance,
        group,
    }) else {
        return ptr::null_mut();
    };
    let Ok(effect) = objd::moodlets(&data) else {
        return ptr::null_mut();
    };
    let words: Vec<_> = effect
        .effects()
        .map(|pair| pair[usize::from(values)])
        .collect();
    crate::slots::allocate_words(&words).unwrap_or(ptr::null_mut())
}
