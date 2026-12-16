//! Outfit queries and live body weights for package, save and builder SIMOs.

use std::{ffi::c_void, ptr::null_mut, sync::Arc};

use oh_dbpf::Tgi;
use oh_formats::objd::material_xml;
use oh_formats::sim_presets::Appearance;

use super::{managed_key, managed_key_bytes, task_string, with_sim_outfit};
use crate::compound_blend::EXCLUDED_INSTANCE;

fn visit_materials(handle: u32, mut visit: impl FnMut(usize, usize, usize, Tgi)) {
    let Some(outfit) = with_sim_outfit(handle, |loaded| loaded.data.clone()) else {
        return;
    };
    for (slot, part) in outfit.parts.iter().enumerate() {
        for (atlas, pair) in part.material_pairs.iter().take(5).enumerate() {
            for (channel, key) in pair.iter().enumerate() {
                if let Some(key) = key.filter(|k| k.type_id != 0) {
                    visit(slot, atlas, channel, key);
                }
            }
        }
    }
}

/// The retail dump visits both compositors without writing an outfit or
/// mutating its materials. Include diagnostics only for traced calls.
pub(crate) fn dump(handle: u32) {
    let trace = crate::native::tracing("ScriptCore.CASUtils", "CASUtils_SimOutfitDumpImpl");
    visit_materials(handle, |slot, atlas, channel, key| {
        let recipe = crate::sim_builder::parts::recipe(key).or_else(|| {
            let bytes = crate::download_content::sim_storage::resource(&key)?;
            oh_formats::character_materials::parse_recipe(&bytes)
                .ok()
                .map(Arc::new)
        });
        let Some(recipe) = recipe else {
            return;
        };
        for step in &recipe.steps {
            if trace {
                eprintln!(
                    "SIMO {handle:08x} part {slot} atlas {atlas} channel {channel} {key} step {:?} ({} values, {} links)",
                    step.id, step.parameters.len(), step.references.len()
                );
            }
        }
    });
}

/// A matching CASP can occur more than once. Only the first exact key is queried.
pub(crate) fn preset_units(handle: u32, key: Tgi) -> Option<Vec<u16>> {
    // Preserve the snapshot across concurrent Free without holding the table
    // lock during material decoding, XML generation or allocation.
    let (data, index, override_text) = with_sim_outfit(handle, |loaded| {
        let index = loaded
            .data
            .parts
            .iter()
            .position(|part| part.key == Some(key))?;
        Some((
            Arc::clone(&loaded.data),
            index,
            loaded.edits.presets.get(&index).cloned(),
        ))
    })??;
    let text = if let Some(units) = override_text {
        material_xml(
            &units
                .iter()
                .flat_map(|u| u.to_le_bytes())
                .collect::<Vec<_>>(),
        )
    } else if let Some(xml) = data.xml_preset(index) {
        material_xml(&xml.xml_utf16le)
    } else {
        data.compiled_preset_xml(index).ok()??
    };
    (!text.is_empty()).then_some(text)
}

pub(crate) fn set_preset(handle: u32, key: [u8; 16], text: Option<Vec<u16>>) {
    let Some(text) = text else { return };
    let key = managed_key(key);
    // The decoder reserves the low byte 'B' for a binary record. A
    // truncated binary prefix cannot be read back as literal text.
    let units: Arc<[u16]> = if text.first().is_some_and(|unit| *unit as u8 == b'B') {
        Arc::from([])
    } else {
        text.into()
    };
    edit(handle, |loaded| {
        if let Some(index) = loaded
            .data
            .parts
            .iter()
            .position(|part| part.key == Some(key))
        {
            loaded.edits.presets.insert(index, units);
        }
    });
}

pub(crate) fn part_preset(handle: u32, key: [u8; 16]) -> *mut c_void {
    preset_units(handle, managed_key(key))
        .and_then(|text| task_string(&text, 0u16).ok())
        .map_or(null_mut(), |p| p.cast())
}

fn appearance<T: Default>(handle: u32, read: impl FnOnce(&Appearance) -> Option<T>) -> T {
    with_sim_outfit(handle, |loaded| read(&loaded.data.appearance))
        .flatten()
        .unwrap_or_default()
}

fn edit(handle: u32, apply: impl FnOnce(&mut super::LoadedOutfit)) {
    let Ok(mut outfits) = super::SIM_OUTFITS.lock() else {
        return;
    };
    if let Some(loaded) = outfits
        .iter_mut()
        .find(|entry| entry.handles.contains(&handle))
    {
        apply(loaded);
    }
}

pub(crate) fn curls(handle: u32) -> f32 {
    with_sim_outfit(handle, |loaded| {
        loaded.edits.num_curls.or(loaded.data.appearance.num_curls)
    })
    .flatten()
    .unwrap_or_default()
}

pub(crate) fn set_curls(handle: u32, value: f32) {
    edit(handle, |loaded| loaded.edits.num_curls = Some(value));
}

pub(crate) fn curl_radius(handle: u32) -> f32 {
    with_sim_outfit(handle, |loaded| {
        loaded
            .edits
            .curl_pixel_radius
            .or(loaded.data.appearance.curl_pixel_radius)
    })
    .flatten()
    .unwrap_or_default()
}

pub(crate) fn set_curl_radius(handle: u32, value: f32) {
    edit(handle, |loaded| {
        loaded.edits.curl_pixel_radius = Some(value)
    });
}

pub(crate) fn fur_map(handle: u32) -> [u8; 16] {
    managed_key_bytes(
        with_sim_outfit(handle, |loaded| {
            loaded.edits.fur_map.or(loaded.data.appearance.fur_map)
        })
        .flatten(),
    )
}

pub(crate) fn set_fur_map(handle: u32, value: [u8; 16]) {
    edit(handle, |loaded| {
        loaded.edits.fur_map = Some(managed_key(value))
    });
}

pub(crate) fn skin_tone(handle: u32) -> [u8; 16] {
    appearance(handle, |a| Some(managed_key_bytes(a.skin_tone)))
}

pub(crate) fn skin_tone_index(handle: u32) -> f32 {
    appearance(handle, |a| a.skin_tone_position)
}

pub(crate) fn normal(handle: u32, index: u32) -> f32 {
    appearance(handle, |a| match index {
        0 => a.muscle,
        1 => a.breast,
        _ => None,
    })
}

pub(crate) fn morph(handle: u32, index: usize) -> f32 {
    with_sim_outfit(handle, |loaded| loaded.morphs().get(index).copied())
        .flatten()
        .unwrap_or_default()
}

/// One raw scalar write to the live resource. The SimBuilder and source
/// stream have separate lifetimes and are not mutated through this handle.
pub(crate) fn set_morph(handle: u32, index: usize, value: f32) {
    edit(handle, |loaded| {
        let mut weights = loaded.morphs();
        if let Some(channel) = weights.get_mut(index) {
            *channel = value;
            loaded.edits.weights = Some(weights);
        }
    });
}

pub(crate) fn color(handle: u32, index: usize) -> [f32; 3] {
    const GETTERS: [&str; 3] = [
        "CASUtils_SimOutfitGetHairBaseColorImpl",
        "CASUtils_SimOutfitGetHairHaloLowColorImpl",
        "CASUtils_SimOutfitGetHairHaloHighColorImpl",
    ];
    let Some(&getter) = GETTERS.get(index) else {
        return [0.; 3];
    };
    let Some(stored) = with_sim_outfit(handle, |loaded| loaded.data.appearance.hair_colors) else {
        return [0.; 3];
    };
    let colors = match stored.map_or_else(crate::sim_builder::legacy_outfit_colors, Ok) {
        Ok(colors) => colors,
        Err(error) => {
            eprintln!("Cannot load legacy SIMO hair colors: {error:#}");
            crate::saved_native_reader::record_unimplemented(getter);
            return [0.; 3];
        }
    };
    let [blue, green, red, _] = colors[index].to_le_bytes();
    [red, green, blue].map(|byte| f32::from(byte) * (1.0 / 255.0))
}

pub(crate) fn uniform(handle: u32) -> u64 {
    with_sim_outfit(handle, |loaded| loaded.data.uniform_components).unwrap_or(u64::MAX)
}

pub(crate) fn blend_count(handle: u32) -> u32 {
    with_sim_outfit(handle, |loaded| loaded.data.face_blends.len() as u32).unwrap_or(0)
}

pub(crate) fn blend(handle: u32, index: u32) -> [u8; 24] {
    with_sim_outfit(handle, |loaded| {
        let mut bytes = [0; 24];
        if let Some(entry) = loaded.data.face_blends.get(index as usize).filter(|entry| {
            entry
                .key
                .is_some_and(|key| key.type_id != 0 && key.instance != EXCLUDED_INSTANCE)
        }) {
            bytes[..16].copy_from_slice(&managed_key_bytes(entry.key));
            bytes[16..20].copy_from_slice(&entry.weight.to_le_bytes());
        }
        bytes
    })
    .unwrap_or_default()
}

#[cfg(test)]
mod tests;
