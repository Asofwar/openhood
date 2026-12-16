//! Managed CAS design preset arguments and owned results.
use std::{ffi::c_void, ptr::null_mut};

use oh_formats::objd::TattooPreset;

fn text(preset: TattooPreset) -> *mut c_void {
    crate::resources::task_string(&preset.into_units(), 0u16).map_or(null_mut(), |s| s.cast())
}

fn words(values: &[u32], entry: &'static str) -> *mut c_void {
    crate::slots::allocate_words(values).unwrap_or_else(|_| {
        crate::saved_native_reader::record_unimplemented(entry);
        null_mut()
    })
}

pub(crate) fn enabled_layers(units: Option<Vec<u16>>) -> *mut c_void {
    let Some(preset) = units.map(TattooPreset::read) else {
        return null_mut();
    };
    words(
        &preset.enabled_layers(),
        "CASUtils_ExtractEnabledLayerIndices",
    )
}

pub(crate) fn colors(units: Option<Vec<u16>>, layer: u32) -> *mut c_void {
    let Some(preset) = units.map(TattooPreset::read) else {
        return null_mut();
    };
    words(&preset.colors(layer), "CASUtils_ExtractTattooColors")
}

pub(crate) fn dimensions(units: Option<Vec<u16>>, primary: bool) -> *mut c_void {
    let Some(preset) = units.map(TattooPreset::read) else {
        return null_mut();
    };
    let raw = preset
        .dimensions(primary)
        .into_iter()
        .map(f32::to_bits)
        .collect::<Vec<_>>();
    words(&raw, "CASUtils_ExtractTattooDimensions")
}

pub(crate) fn set_dimensions(units: Option<Vec<u16>>, values: Option<Vec<f32>>) -> *mut c_void {
    let (Some(units), Some(values)) = (units, values.filter(|v| v.len() >= 4)) else {
        return null_mut();
    };
    let mut preset = TattooPreset::read(units);
    preset.set_dimensions(&values);
    text(preset)
}

pub(crate) fn opacity(units: Option<Vec<u16>>) -> u32 {
    units.map_or(0, |text| TattooPreset::read(text).opacity())
}

pub(crate) fn set_opacity(units: Option<Vec<u16>>, value: u32) -> *mut c_void {
    let Some(mut preset) = units.map(TattooPreset::read) else {
        return null_mut();
    };
    preset.set_opacity(value);
    text(preset)
}

pub(crate) fn set_colors(
    units: Option<Vec<u16>>,
    colors: Option<Vec<u32>>,
    layer: u32,
) -> *mut c_void {
    let (Some(units), Some(colors)) = (units, colors) else {
        return null_mut();
    };
    let mut preset = TattooPreset::read(units);
    preset.set_colors(layer, &colors);
    text(preset)
}
