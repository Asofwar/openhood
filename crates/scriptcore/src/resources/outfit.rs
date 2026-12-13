//! Read the same immutable SIMO snapshot for package, save and builder outfits.

use oh_formats::sim_presets::Appearance;

use super::{managed_key_bytes, with_sim_outfit};

fn appearance<T: Default>(handle: u32, read: impl FnOnce(&Appearance) -> Option<T>) -> T {
    with_sim_outfit(handle, |loaded| read(&loaded.data.appearance))
        .flatten()
        .unwrap_or_default()
}

pub(crate) fn curls(handle: u32) -> f32 {
    appearance(handle, |a| a.num_curls)
}

pub(crate) fn curl_radius(handle: u32) -> f32 {
    appearance(handle, |a| a.curl_pixel_radius)
}

pub(crate) fn fur_map(handle: u32) -> [u8; 16] {
    appearance(handle, |a| Some(managed_key_bytes(a.fur_map)))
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
    appearance(handle, |a| match index {
        3 => a.morph_d,
        _ => a.body_weights?.get(index).copied(),
    })
}

pub(crate) fn color(handle: u32, index: usize) -> [f32; 3] {
    appearance(handle, |a| {
        let [blue, green, red, _] = a.hair_colors?.get(index)?.to_le_bytes();
        Some([red, green, blue].map(|byte| f32::from(byte) * (1.0 / 255.0)))
    })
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
        if let Some(entry) = loaded.data.face_blends.get(index as usize) {
            bytes[..16].copy_from_slice(&managed_key_bytes(entry.key));
            bytes[16..20].copy_from_slice(&entry.weight.to_le_bytes());
        }
        bytes
    })
    .unwrap_or_default()
}
