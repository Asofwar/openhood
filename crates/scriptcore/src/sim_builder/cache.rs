//! Select the requested outfit components and publish a detached SIMO.
use anyhow::Result;
use oh_dbpf::Tgi;
use oh_formats::types;

use super::{hair, with};
use crate::{
    game_locale::string_key,
    outfit_cache::{self, Outfit, Part},
    resources::{self, managed_key, managed_key_bytes},
};

const FACE_COMPONENT: u64 = 1 << 60;

fn include_blend(mask: u64, key: Tgi) -> bool {
    mask & FACE_COMPONENT != 0 || key.instance == crate::clip_ids::name_hash(b"bodyTeen")
}

pub(crate) fn save(
    handle: u32,
    name: Option<Vec<u16>>,
    components: u64,
    sim_save: bool,
) -> [u8; 16] {
    let Some(name) = name else { return [0; 16] };
    match publish(handle, name, components, sim_save, catalog_category) {
        Ok(key) => managed_key_bytes(key),
        Err(error) => {
            eprintln!("Cannot cache SimBuilder outfit: {error:#}");
            crate::saved_native_reader::record_unimplemented("CASUtils_SimBuilderCacheOutfitImpl");
            [0; 16]
        }
    }
}

pub(super) fn catalog_category(key: Tgi) -> Option<u32> {
    let part = resources::cas_part(key);
    (part[..4] != [0; 4]).then(|| u32::from_le_bytes(part[20..24].try_into().expect("body type")))
}

pub(super) struct Snapshot {
    surface: Outfit<'static>,
    pub(super) parts: Vec<Part>,
    face_blends: Vec<(Tgi, f32)>,
}

impl Snapshot {
    pub(super) fn capture(b: &super::Builder, uniform_components: u64) -> Result<Self> {
        let surface = hair::resolve(b.hair_colors).map(|hair_colors| Outfit {
            uniform_components,
            age_gender_species: b.age_gender_species & 0xff7f,
            skin_tone: managed_key(b.skin_tone),
            skin_tone_index: b.skin_tone_index,
            morph_weights: b.morph_weights,
            secondary_normal_map_weights: b.secondary_normal_map_weights,
            hair_colors,
            num_curls: b.num_curls,
            curl_pixel_radius: b.curl_pixel_radius,
            fur_map: managed_key(b.fur_map),
            parts: &[],
            face_blends: &[],
        });
        let parts = b
            .parts
            .iter()
            .map(|part| Part {
                key: part.key,
                category: 0,
                preset: part.preset.clone(),
                materials: part.materials(),
            })
            .collect::<Vec<_>>();
        let blends = b
            .facial_blends
            .iter()
            .filter(|w| w.amount != 0. && include_blend(uniform_components, w.key))
            .map(|w| (w.key, w.amount))
            .collect::<Vec<_>>();
        Ok(Self {
            surface: surface?,
            parts,
            face_blends: blends,
        })
    }

    pub(super) fn select_parts(&mut self, category: impl Fn(Tgi) -> Option<u32>) {
        let mask = self.surface.uniform_components;
        self.parts.retain_mut(|part| {
            let Some(index) = category(part.key) else {
                return false;
            };
            part.category = index;
            (mask.checked_shr(index).unwrap_or(0) & 1) != 0
        });
    }

    pub(super) fn outfit(&self) -> Outfit<'_> {
        Outfit {
            parts: &self.parts,
            face_blends: &self.face_blends,
            ..self.surface
        }
    }

    /// Narrow an already resolved full portrait to its exported subset.
    pub(super) fn restrict(&mut self, mask: u64) {
        self.surface.uniform_components &= mask;
        self.parts
            .retain(|p| mask.checked_shr(p.category).unwrap_or(0) & 1 != 0);
        self.face_blends
            .retain(|(key, _)| include_blend(mask, *key));
    }
}

fn publish(
    handle: u32,
    name: Vec<u16>,
    uniform_components: u64,
    sim_save: bool,
    category: impl Fn(Tgi) -> Option<u32>,
) -> Result<Option<Tgi>> {
    // Keep resource lookups and registration outside the builder lock.
    let Some((snapshot, _preset_refs)) = with(handle, |b| {
        let snapshot = Snapshot::capture(b, uniform_components);
        // Transfer all temporary references, even those of excluded parts.
        // Drop them after storing this snapshot, never those of a later edit.
        let preset_refs = b
            .parts
            .iter_mut()
            .map(|p| p.release_preset_refs())
            .collect::<Vec<_>>();
        Some((snapshot, preset_refs))
    }) else {
        return Ok(None);
    };
    let mut snapshot = snapshot?;
    snapshot.select_parts(category);
    let Some(key) = choose_key(
        name,
        sim_save,
        crate::random::clock_seed(),
        resources::resource_exists_by_key,
    ) else {
        return Ok(None);
    };
    outfit_cache::store(key, snapshot.outfit())?;
    Ok(Some(key))
}

fn choose_key(
    mut name: Vec<u16>,
    sim_save: bool,
    mut state: u32,
    mut occupied: impl FnMut(&Tgi) -> bool,
) -> Option<Tgi> {
    let original = name.len();
    for _ in 0..1000 {
        let key = Tgi {
            type_id: types::SIMO,
            group: u32::from(sim_save),
            instance: string_key(&name),
        };
        if !occupied(&key) {
            return Some(key);
        }
        let suffix = super::next_random(&mut state);
        name.truncate(original);
        name.extend(format!("_{suffix}").encode_utf16());
    }
    None
}

#[cfg(test)]
mod tests;
