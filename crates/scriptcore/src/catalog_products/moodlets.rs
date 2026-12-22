//! Installed product effects are independent of the featured store catalog.

use std::{borrow::Cow, ffi::c_void, ptr};

use oh_dbpf::Tgi;
use oh_formats::{objd, types};

use super::{find_product, resolve, resources};

pub(super) fn bytes(key: Tgi) -> Option<Cow<'static, [u8]>> {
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

/// Both return conventions use one column of the same terminated sequence.
fn column(type_id: u32, instance: u64, group: u32, values: bool) -> Option<Vec<u32>> {
    let data = bytes(Tgi {
        type_id,
        instance,
        group,
    })?;
    let effect = objd::moodlets(&data).ok()?;
    let words: Vec<_> = effect
        .effects()
        .map(|pair| pair[usize::from(values)])
        .collect();
    (!words.is_empty()).then_some(words)
}

pub(crate) fn text(type_id: u32, instance: u64, group: u32, values: bool) -> *mut c_void {
    column(type_id, instance, group, values)
        .and_then(|words| crate::slots::allocate_words(&words).ok())
        .unwrap_or(ptr::null_mut())
}

pub(crate) fn original_text(type_id: u32, instance: u64, group: u32, values: bool) -> *mut c_void {
    column(type_id, instance, group, values).map_or(ptr::null_mut(), |words| {
        crate::native::variant::words(&words)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unrelated_resource_has_no_effect_columns_under_either_contract() {
        for values in [false, true] {
            assert!(text(0, 1, 2, values).is_null());
            assert!(original_text(0, 1, 2, values).is_null());
        }
    }
}
