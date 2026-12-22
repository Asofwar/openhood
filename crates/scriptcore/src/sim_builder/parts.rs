//! The native part list preserves insertion order, including duplicate keys.

use std::{
    collections::BTreeMap,
    ffi::c_void,
    sync::{Arc, OnceLock},
};

use oh_dbpf::Tgi;
use oh_formats::character_materials::Recipe;

use super::with;
use crate::resources::managed_key;

type Cleared = extern "system" fn(*mut c_void, u64) -> i32;
static CLEARED: OnceLock<Cleared> = OnceLock::new();

#[allow(unsafe_code)]
#[no_mangle]
pub extern "system" fn oh_cas_enable_clear_parts(sink: Option<Cleared>) -> i32 {
    i32::from(sink.is_some_and(|callback| CLEARED.set(callback).is_ok()))
}

#[derive(Clone)]
pub(super) struct Material {
    pub(super) key: Tgi,
    // A reserved name has no assigned recipe yet.
    pub(super) recipe: Option<Arc<Recipe>>,
}

pub(super) struct Part {
    pub(super) key: Tgi,
    pub(super) preset: Vec<u16>,
    // Primary and specular texture recipes, indexed by atlas.
    pub(super) channels: [[Option<Material>; 5]; 2],
    pub(super) bindings: BTreeMap<u32, Material>,
}

pub(crate) fn recipe(key: Tgi) -> Option<Arc<Recipe>> {
    let builders = super::BUILDERS.lock().ok()?;
    builders.values().flat_map(|b| &b.parts).find_map(|part| {
        part.channels
            .iter()
            .flatten()
            .flatten()
            .chain(part.bindings.values())
            .find(|m| m.key == key && m.recipe.is_some())
            .and_then(|m| m.recipe.clone())
    })
}

impl Part {
    pub(super) fn materials(&self) -> [[Tgi; 2]; 5] {
        const EMPTY: Tgi = Tgi {
            type_id: 0,
            group: 0,
            instance: 0,
        };
        std::array::from_fn(|atlas| {
            std::array::from_fn(|channel| {
                self.channels[channel][atlas]
                    .as_ref()
                    .map_or(EMPTY, |m| m.key)
            })
        })
    }

    pub(super) fn release_preset_refs(&mut self) -> BTreeMap<u32, Material> {
        std::mem::take(&mut self.bindings)
    }
}

pub(crate) fn add(handle: u32, bytes: [u8; 16]) -> bool {
    let key = managed_key(bytes);
    if key.type_id == 0 {
        return false;
    }
    with(handle, |b| {
        b.parts.push(Part {
            key,
            preset: Vec::new(),
            channels: Default::default(),
            bindings: BTreeMap::new(),
        });
        b.dirty |= 0xc700;
        true
    })
}

pub(crate) fn remove(handle: u32, bytes: [u8; 16]) {
    let key = managed_key(bytes);
    with(handle, |b| {
        let Some(index) = b.parts.iter().position(|part| part.key == key) else {
            return;
        };
        let part = b.parts.remove(index);
        for (channel, atlases) in part.channels.iter().enumerate() {
            for (atlas, material) in atlases.iter().enumerate() {
                if material.as_ref().is_some_and(|m| m.recipe.is_some()) {
                    b.dirty_atlases[channel] |= 1 << atlas;
                    b.dirty |= 0x100 << channel;
                }
            }
        }
        b.dirty |= 0xc400;
    });
}

pub(crate) fn set_preset(handle: u32, bytes: [u8; 16], preset: Option<Vec<u16>>) {
    let Some(preset) = preset else {
        return;
    };
    let key = managed_key(bytes);
    with(handle, |b| {
        if let Some(part) = b.parts.iter_mut().find(|part| part.key == key) {
            part.preset = preset;
        }
    });
}

fn reset(handle: u32, clear_object_id: bool) {
    with(handle, |b| {
        b.age_gender_species = 0;
        b.skin_tone = [0; 16];
        b.skin_tone_index = 0.;
        // Only the first two morph channels are cleared by this operation.
        b.morph_weights[..2].fill(0.);
        b.parts.clear();
        b.facial_blends.clear();
        b.dirty = 0x3_ffff;
        b.dirty_atlases = [super::ALL_ATLASES; 2];
        if clear_object_id {
            b.animation.detach();
            b.object_id = 0;
        }
    });
}

/// Release the task permit while processing the independent builder. The
/// borrowed delegate stays valid until its originating P/Invoke returns.
pub(crate) fn clear(handle: u32, clear_object_id: bool, callback: *mut c_void) {
    let caller = crate::tasks::oh_task_current();
    if caller == 0 {
        reset(handle, clear_object_id);
        return;
    }
    if crate::tasks::external(|| reset(handle, clear_object_id)).is_none() {
        return;
    }
    if !callback.is_null()
        && !CLEARED
            .get()
            .is_some_and(|send| crate::callback::ran(send(callback, caller)))
    {
        crate::saved_native_reader::record_unimplemented("CASUtils_SimBuilderClearPartsImpl");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sim_builder::{create, free, is_dirty};

    fn recipe() -> Material {
        Material {
            key: managed_key([7; 16]),
            recipe: Some(Arc::new(Recipe {
                version: 8,
                pattern_size: 0,
                part_type: 1,
                steps: Vec::new(),
                embedded: Vec::new(),
            })),
        }
    }

    #[test]
    fn clearing_parts_preserves_the_other_morphs_and_optional_scene_owner() {
        let h = create();
        assert!(add(h, [7; 16]));
        with(h, |b| {
            b.object_id = 0x1_0000_0009;
            b.age_gender_species = 0x120;
            b.skin_tone = [5; 16];
            b.skin_tone_index = 0.5;
            b.morph_weights = [1., 2., 3., 4.];
            b.texture_size = 2048;
            b.use_compression = true;
            b.fur_map = [4; 16];
            b.num_curls = 1.5;
            b.curl_pixel_radius = 2.;
        });
        clear(h, false, std::ptr::null_mut());
        with(h, |b| {
            assert_eq!(b.object_id, 0x1_0000_0009);
            assert_eq!(b.age_gender_species, 0);
            assert_eq!(b.skin_tone, [0; 16]);
            assert_eq!(b.skin_tone_index, 0.);
            assert!(b.facial_blends.is_empty());
            assert!(b.parts.is_empty());
            assert_eq!(b.morph_weights, [0., 0., 3., 4.]);
            assert_eq!(b.texture_size, 2048);
            assert!(b.use_compression);
            assert_eq!(b.fur_map, [4; 16]);
            assert_eq!(b.num_curls, 1.5);
            assert_eq!(b.curl_pixel_radius, 2.);
            assert_eq!(b.dirty, 0x3_ffff);
            assert_eq!(b.dirty_atlases, [0x1f; 2]);
        });
        clear(h, true, std::ptr::null_mut());
        assert_eq!(with(h, |b| b.object_id), 0);
        free(h);
    }

    #[test]
    fn add_validates_type_only_and_removal_matches_the_first_full_key() {
        let h = create();
        let key = std::array::from_fn(|i| (i + 1) as u8);
        let mut other_group = key;
        other_group[7] ^= 1;
        let mut other_instance = key;
        other_instance[15] ^= 1;
        let mut zero_type = key;
        zero_type[..4].fill(0);
        assert!(!add(h, zero_type));
        assert!(!add(0, key));
        remove(h, key);
        assert!(!is_dirty(h));
        for part in [other_group, other_instance, key, key] {
            assert!(add(h, part));
        }
        let preset: Vec<u16> = "test λ".encode_utf16().collect();
        set_preset(h, key, Some(preset.clone()));
        set_preset(h, key, None);
        with(h, |b| {
            assert_eq!(b.dirty, 0xc700);
            assert_eq!(b.dirty_atlases, [0, 0]);
            assert_eq!(b.parts.len(), 4);
            assert_eq!(b.parts[2].preset, preset);
            assert!(b.parts[3].preset.is_empty());
            b.dirty = 0;
            b.parts[2].channels[0][1] = Some(recipe());
            b.parts[2].channels[1][4] = Some(recipe());
        });
        remove(h, key);
        with(h, |b| {
            assert_eq!(b.parts.len(), 3);
            assert_eq!(b.parts[0].key, managed_key(other_group));
            assert_eq!(b.parts[1].key, managed_key(other_instance));
            assert!(b.parts[2].preset.is_empty());
            assert_eq!(b.dirty, 0xc700);
            assert_eq!(b.dirty_atlases, [2, 16]);
            b.dirty = 0;
        });
        set_preset(h, key, Some(Vec::new()));
        assert!(!is_dirty(h));
        remove(h, key);
        assert_eq!(with(h, |b| b.dirty), 0xc400);
        free(h);
        assert!(!add(h, key));
    }
}
