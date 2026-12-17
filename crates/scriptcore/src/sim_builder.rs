//! In-game CAS builder state. See docs/scriptcore/SimBuilder.md.

use std::{
    collections::{BTreeMap, VecDeque},
    sync::{Mutex, PoisonError},
};

use crate::resource_handle;

pub(crate) mod animation;
pub(crate) mod apply_preset;
pub(crate) mod blends;
pub(crate) mod bones;
pub(crate) mod cache;
mod hair;
pub(crate) mod model;
pub(crate) mod part_cache;
pub(crate) mod parts;
pub(crate) mod picking;
pub(crate) mod user_outfits;

pub(crate) use hair::legacy_outfit_colors;

const ALL_ATLASES: u32 = 0x1f;
const TEXTURE_SETTINGS: u32 = 0x4f00;
const FACE: u32 = 0x5000;
const FUR: u32 = 0x2_0000;

#[derive(Default)]
struct Builder {
    age_gender_species: u32,
    skin_tone: [u8; 16],
    skin_tone_index: f32,
    secondary_normal_map_weights: [f32; 2],
    hair_colors: [Option<u32>; 3],
    texture_size: u32,
    use_compression: bool,
    cache_atlases: bool,
    wait_for_textures: bool,
    morph_weights: [f32; 4],
    num_curls: f32,
    curl_pixel_radius: f32,
    fur_map: [u8; 16],
    facial_blends: VecDeque<blends::Weight>,
    parts: Vec<parts::Part>,
    part_cache: Option<part_cache::Cache>,
    model: model::Pipeline,
    picking: picking::State,
    material_seed: u32,
    object_id: u64,
    dirty: u32,
    dirty_atlases: [u32; 2],
    animation: animation::Phase,
}

impl Builder {
    fn new() -> Self {
        Self {
            material_seed: crate::random::clock_seed(),
            texture_size: 512,
            ..Self::default()
        }
    }

    fn invalidate_atlases(&mut self, changes: u32) {
        self.dirty_atlases = [ALL_ATLASES; 2];
        self.dirty |= changes;
    }

    fn set_age_gender_species(&mut self, flags: u32) {
        // Implicit human and explicit human are equivalent only for comparison.
        let identity = |flags: u32| {
            let species = match flags & 0xcf00 {
                0 => 0x100,
                other => other,
            };
            (flags & 0x307f) | species
        };
        if identity(self.age_gender_species) != identity(flags) {
            self.dirty |= 0x2000;
        }
        self.age_gender_species = flags;
        self.invalidate_atlases(0x4700);
    }
}

static BUILDERS: Mutex<BTreeMap<u32, Builder>> = Mutex::new(BTreeMap::new());

/// CAS names and texture keys use bits 16..48 of the full LCG product.
pub(super) fn next_random(state: &mut u32) -> u32 {
    let product = u64::from(*state) * 0x41c6_4e6d + 0x3039;
    *state = product as u32;
    (product >> 16) as u32
}

pub(crate) fn create() -> u32 {
    let handle = resource_handle::allocate();
    if handle != 0 {
        BUILDERS
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(handle, Builder::new());
    }
    handle
}

pub(crate) fn free(handle: u32) {
    let removed = BUILDERS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .remove(&handle);
    if removed.is_some() {
        resource_handle::release(handle);
    }
}

fn with<R: Default>(handle: u32, apply: impl FnOnce(&mut Builder) -> R) -> R {
    BUILDERS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .get_mut(&handle)
        .map(apply)
        .unwrap_or_default()
}

pub(crate) fn is_live(handle: u32) -> bool {
    with(handle, |_| true)
}

pub(crate) fn set_age_gender_species(handle: u32, flags: u32) {
    with(handle, |b| b.set_age_gender_species(flags));
}

pub(crate) fn set_skin_tone(handle: u32, key: [u8; 16]) {
    with(handle, |b| {
        b.skin_tone = key;
        b.dirty_atlases[0] |= ALL_ATLASES;
        b.dirty |= 0x101;
    });
}

pub(crate) fn skin_ramp(handle: u32) -> [u8; 16] {
    let key = with(handle, |builder| builder.skin_tone);
    crate::resources::skin::ramp(key)
}

pub(crate) fn set_skin_tone_index(handle: u32, index: f32) {
    with(handle, |b| {
        b.skin_tone_index = index;
        b.dirty_atlases[0] |= ALL_ATLASES;
        b.dirty |= 0x102;
    });
}

pub(crate) fn set_secondary_normal_map_weight(handle: u32, index: u32, weight: f32) {
    with(handle, |b| {
        if let Some(slot) = b.secondary_normal_map_weights.get_mut(index as usize) {
            *slot = weight;
            b.dirty |= 0x1_0000;
        }
    });
}

pub(crate) fn set_hair_color(handle: u32, slot: usize, color: [f32; 3]) {
    with(handle, |b| {
        b.hair_colors[slot] = Some(hair::pack(color));
        b.dirty |= 0x104;
    });
}

pub(crate) fn set_texture_size(handle: u32, size: u32) {
    with(handle, |b| {
        b.texture_size = size;
        b.invalidate_atlases(TEXTURE_SETTINGS);
    });
}

pub(crate) fn texture_size(handle: u32) -> u32 {
    with(handle, |b| b.texture_size)
}

pub(crate) fn set_use_compression(handle: u32, value: bool) {
    with(handle, |b| {
        if value != b.use_compression {
            b.use_compression = value;
            b.invalidate_atlases(TEXTURE_SETTINGS);
        }
    });
}

pub(crate) fn use_compression(handle: u32) -> bool {
    with(handle, |b| b.use_compression)
}

pub(crate) fn set_wait_for_textures(handle: u32, value: bool) {
    with(handle, |b| b.wait_for_textures = value);
}

pub(crate) fn wait_for_textures(handle: u32) -> bool {
    with(handle, |b| b.wait_for_textures)
}

pub(crate) fn set_cache_atlases(handle: u32, value: bool) {
    with(handle, |b| b.cache_atlases = value);
}

pub(crate) fn set_morph_weight(handle: u32, slot: usize, weight: f32) {
    with(handle, |b| {
        b.morph_weights[slot] = weight;
        b.dirty |= 0x10 << slot;
    });
}

pub(crate) fn morph_weight(handle: u32, slot: usize) -> f32 {
    with(handle, |b| b.morph_weights[slot])
}

pub(crate) fn set_num_curls(handle: u32, value: f32) {
    with(handle, |b| {
        b.num_curls = value;
        b.dirty |= FUR;
    });
}

pub(crate) fn num_curls(handle: u32) -> f32 {
    with(handle, |b| b.num_curls)
}

pub(crate) fn set_curl_pixel_radius(handle: u32, value: f32) {
    with(handle, |b| {
        b.curl_pixel_radius = value;
        b.dirty |= FUR;
    });
}

pub(crate) fn curl_pixel_radius(handle: u32) -> f32 {
    with(handle, |b| b.curl_pixel_radius)
}

pub(crate) fn set_fur_map(handle: u32, key: [u8; 16]) {
    with(handle, |b| {
        b.fur_map = key;
        b.dirty |= FUR;
    });
}

pub(crate) fn fur_map(handle: u32) -> [u8; 16] {
    with(handle, |b| b.fur_map)
}

pub(crate) fn clear_facial_blends(handle: u32) {
    with(handle, |b| {
        b.facial_blends.clear();
        b.dirty |= FACE;
    });
}

pub(crate) fn is_dirty(handle: u32) -> bool {
    with(handle, |b| b.dirty != 0 || b.model.pending())
}

pub(crate) fn is_rig_dirty(handle: u32) -> bool {
    with(handle, |b| b.animation.dirty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn live_outfit_fields_are_owned_by_one_builder_until_free() {
        let builder = create();
        let other = create();
        assert_eq!(builder >> 24, 0x35);
        assert_ne!(other, builder);
        assert_eq!(texture_size(builder), 512);
        assert!(!is_dirty(builder));
        assert!(!is_rig_dirty(builder));
        assert!(!use_compression(builder));
        set_use_compression(builder, true);
        for flags in [0x10, 0x2010, 0x2210] {
            set_age_gender_species(builder, flags);
        }
        set_texture_size(builder, 1024);
        clear_facial_blends(builder);
        let skin = std::array::from_fn(|i| (i + 1) as u8);
        set_skin_tone(builder, skin);
        set_skin_tone_index(builder, 0.25);
        set_num_curls(builder, 1.375);
        set_curl_pixel_radius(builder, 1.25);
        set_age_gender_species(builder, 0x2210);
        assert_eq!(texture_size(builder), 1024);
        assert!(use_compression(builder));
        assert_eq!(num_curls(builder), 1.375);
        assert_eq!(curl_pixel_radius(builder), 1.25);
        assert!(is_dirty(builder));
        assert!(!is_rig_dirty(builder));
        with(builder, |b| {
            assert_eq!(b.age_gender_species, 0x2210);
            assert_eq!(b.skin_tone, skin);
            assert_eq!(b.skin_tone_index, 0.25);
            assert_eq!(b.dirty_atlases, [0x1f; 2]);
            assert_eq!(b.dirty, 0x2_7f03);
        });
        assert!(!is_dirty(other));
        assert_eq!(num_curls(other), 0.0);
        free(builder);
        free(builder);
        set_texture_size(builder, 1);
        for invalid in [0, builder, other ^ 0x0100_0000] {
            assert_eq!(texture_size(invalid), 0);
            assert!(!is_dirty(invalid));
            assert!(!use_compression(invalid));
            assert_eq!(num_curls(invalid), 0.);
            assert_eq!(fur_map(invalid), [0; 16]);
        }
        assert_eq!(texture_size(other), 512);
        free(other);
    }

    #[test]
    fn surface_properties_survive_a_part_clear_and_do_not_touch_atlas_masks() {
        let h = create();
        set_secondary_normal_map_weight(h, u32::MAX, 1.);
        assert!(!is_dirty(h));
        set_secondary_normal_map_weight(h, 0, -0.5);
        set_secondary_normal_map_weight(h, 1, 1.25);
        set_hair_color(h, 1, [1., 0., 0.5]);
        set_hair_color(h, 2, [0., 1., 0.]);
        with(h, |b| {
            assert_eq!(b.dirty_atlases, [0; 2]);
            assert_eq!(b.dirty, 0x1_0104);
        });
        parts::clear(h, true, std::ptr::null_mut());
        with(h, |b| {
            assert_eq!(b.secondary_normal_map_weights, [-0.5, 1.25]);
            assert_eq!(b.hair_colors, [None, Some(0xffff_0080), Some(0xff00_ff00)]);
        });
        free(h);
    }

    #[test]
    fn identity_comparison_treats_implicit_human_as_explicit_without_rewriting_flags() {
        let mut b = Builder::new();
        for (flags, delta) in [
            (0x100, 0x4700),
            (0x10000, 0x4700),
            (0x400, 0x6700),
            (0x401, 0x6700),
            (0x2401, 0x6700),
            (0x2401, 0x4700),
        ] {
            b.dirty = 0;
            b.set_age_gender_species(flags);
            assert_eq!(b.age_gender_species, flags);
            assert_eq!(b.dirty, delta);
        }
    }

    #[test]
    fn invalidation_distinguishes_texture_settings_from_independent_channels() {
        let h = create();
        set_use_compression(h, false);
        set_wait_for_textures(h, true);
        set_cache_atlases(h, true);
        assert!(wait_for_textures(h));
        assert!(with(h, |b| b.cache_atlases));
        assert!(!is_dirty(h));
        set_texture_size(h, 512);
        assert_eq!(with(h, |b| b.dirty), 0x4f00);
        with(h, |b| {
            b.dirty = 0;
            b.dirty_atlases = [0; 2];
        });
        for (i, weight) in [-1., 0., 0.75, 2.].into_iter().enumerate() {
            set_morph_weight(h, i, weight);
            assert_eq!(morph_weight(h, i), weight);
        }
        assert_eq!(with(h, |b| b.dirty), 0xf0);
        set_fur_map(h, [7; 16]);
        assert_eq!(fur_map(h), [7; 16]);
        assert_eq!(with(h, |b| b.dirty), 0x2_00f0);
        set_skin_tone_index(h, -1.5);
        assert_eq!(with(h, |b| b.dirty_atlases), [0x1f, 0]);
        clear_facial_blends(h);
        assert!(with(h, |b| b.facial_blends.is_empty()));
        assert_eq!(with(h, |b| b.dirty), 0x2_51f2);
        free(h);
    }
}
