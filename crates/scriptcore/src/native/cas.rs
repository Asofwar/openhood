//! Original CAS exports use Automation descriptors. Mono's counted buffers
//! are only valid on the separate managed aliases.

use std::ffi::c_void;
use std::ptr::null_mut;

use oh_formats::objd::TattooPreset;

use super::{safearray, variant};

fn array<T: safearray::Element>(values: &[T]) -> *mut c_void {
    safearray::allocate(values).unwrap_or_else(|error| {
        eprintln!("Cannot allocate CAS array result: {error}");
        null_mut()
    })
}

pub(crate) fn layers(input: Option<Vec<u16>>) -> *mut c_void {
    input.map_or(null_mut(), |units| {
        array(&TattooPreset::read(units).enabled_layers())
    })
}

pub(crate) fn colors(input: Option<Vec<u16>>, layer: u32) -> *mut c_void {
    input.map_or(null_mut(), |units| {
        array(&TattooPreset::read(units).colors(layer))
    })
}

pub(crate) fn dimensions(input: Option<Vec<u16>>, primary: bool) -> *mut c_void {
    input.map_or(null_mut(), |units| {
        array(&TattooPreset::read(units).dimensions(primary))
    })
}

pub(crate) fn eyebrow(input: Option<Vec<u16>>) -> *mut c_void {
    input.map_or(null_mut(), |units| {
        array(&[crate::hair_color::brow(&units)])
    })
}

/// # Safety
/// A non-null pointer must reference a live SAFEARRAY for this call.
/// No reference to its elements may outlive the visitor.
unsafe fn borrow<T: safearray::Element, R>(
    input: *mut c_void,
    use_values: impl FnOnce(&[T]) -> R,
) -> Option<R> {
    if input.is_null() {
        return None;
    }
    let result = unsafe { safearray::with_ref(input, use_values) };
    if result.is_none() {
        eprintln!("Invalid CAS array, expected Automation type {}", T::KIND);
    }
    result
}

/// # Safety
/// If supplied, the array is borrowed for this call and may not be modified.
pub(crate) unsafe fn inject_colors(
    preset: Option<Vec<u16>>,
    input: *mut c_void,
    layer: u32,
) -> *mut c_void {
    let colors = unsafe {
        borrow::<u32, _>(input, |values| {
            (1..=4).contains(&values.len()).then(|| values.to_vec())
        })
    }
    .flatten();
    // SAFETY: the preset writer returns an owned task string or null.
    unsafe { variant::take_wide(crate::tattoo::set_colors(preset, colors, layer)) }
}

/// # Safety
/// If supplied, the array is borrowed for this call and may not be modified.
pub(crate) unsafe fn inject_dimensions(
    preset: Option<Vec<u16>>,
    input: *mut c_void,
) -> *mut c_void {
    let Some(values) = (unsafe { safearray::read::<f32>(input) }) else {
        eprintln!("Cannot read CAS tattoo coordinates as VT_R4");
        return null_mut();
    };
    // SAFETY: the preset writer returns an owned task string or null.
    unsafe { variant::take_wide(crate::tattoo::set_dimensions(preset, values)) }
}

/// # Safety
/// The caller lends a live SAFEARRAY or null. Copy only the four named
/// channels so the descriptor is unlocked before any builder work begins.
unsafe fn hair_words(input: *mut c_void) -> Option<[u32; 4]> {
    unsafe { borrow::<u32, _>(input, |values| values.first_chunk::<4>().copied()) }.flatten()
}

/// # Safety
/// If supplied, the array is borrowed for this call and may not be modified.
pub(crate) unsafe fn inject_hair(
    handle: u32,
    part: [u8; 72],
    preset: Option<Vec<u16>>,
    input: *mut c_void,
) -> *mut c_void {
    let colors = unsafe { hair_words(input) };
    let result = crate::hair_color::inject(handle, part, preset, colors);
    // SAFETY: the builder returns a newly allocated task string or null.
    unsafe { variant::take_wide(result) }
}

/// # Safety
/// If supplied, the array is borrowed for this call and may not be modified.
pub(crate) unsafe fn replace_hair(preset: Option<Vec<u16>>, input: *mut c_void) -> *mut c_void {
    let colors = unsafe { hair_words(input) };
    // SAFETY: the preset writer returns an owned task string or null.
    unsafe { variant::take_wide(crate::hair_color::replace(preset, colors)) }
}

/// # Safety
/// The byte array must remain live and immutable during the call. The
/// original entry does not use its final Interface argument.
pub(crate) unsafe fn set_compositor(
    handle: u32,
    key: [u8; 16],
    mask: u32,
    specular: bool,
    name: u32,
    input: *mut c_void,
) {
    let _ = unsafe {
        borrow::<u8, _>(input, |data| {
            crate::sim_builder::apply_preset::set_compositor(
                handle, key, mask, specular, name, data,
            );
        })
    };
}

/// # Safety
/// Non-null outputs are writable for a Vector3, quaternion and Vector3
/// respectively. Only the name's return representation differs from Mono.
pub(crate) unsafe fn bone_delta(
    handle: u32,
    index: u32,
    position: *mut c_void,
    orientation: *mut c_void,
    scale: *mut c_void,
) -> *mut c_void {
    let name =
        unsafe { crate::sim_builder::bones::query(handle, index, position, orientation, scale) };
    // SAFETY: query transfers ownership of the allocated name.
    unsafe { variant::take_wide(name) }
}

#[cfg(test)]
mod tests;
