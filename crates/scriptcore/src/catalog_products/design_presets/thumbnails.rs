//! One shared compositor, with two optional material programs per swatch.
//! The list owns each image separately from references returned to scripts.
use crate::{design, windows};
use oh_dbpf::Tgi;
use oh_formats::{
    character_materials::{parse_recipe, EmbeddedRecipe, PropertyReference, Recipe},
    types,
};
use std::{
    collections::BTreeMap,
    sync::{LazyLock, Mutex, PoisonError},
};

const DRAW_FABRIC: u32 = 0x0342_10a5;
const FABRIC: u32 = 0xdcff_6d7b;

#[derive(Default)]
struct Slot {
    materials: [Option<Recipe>; 2],
    handle: u32,
    revision: u64,
}

#[derive(Default)]
struct Swatches {
    shared: Option<Recipe>,
    slots: BTreeMap<u32, Slot>,
    revision: u64,
}

static SWATCHES: LazyLock<Mutex<Swatches>> = LazyLock::new(Default::default);

pub(crate) fn set_compositor(recipe: Option<Recipe>) {
    let mut cache = SWATCHES.lock().unwrap_or_else(PoisonError::into_inner);
    cache.shared = recipe;
}

pub(crate) fn shared_compositor_valid() -> bool {
    SWATCHES
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .shared
        .is_some()
}

pub(crate) fn reset_thumbnails() {
    let slots = {
        let mut cache = SWATCHES.lock().unwrap_or_else(PoisonError::into_inner);
        std::mem::take(&mut cache.slots)
    };
    for slot in slots.into_values() {
        if slot.handle != 0 {
            windows::destroy_image(slot.handle);
        }
    }
}

/// Absent inputs leave their channel untouched. A supplied invalid program
/// releases it so a stale swatch cannot be mistaken for the new result.
#[derive(Default)]
pub(crate) enum Channel {
    #[default]
    Keep,
    Replace(Option<Recipe>),
}

pub(crate) fn channel(data: &[u8]) -> Channel {
    if data.is_empty() {
        Channel::Keep
    } else {
        Channel::Replace(parse_recipe(data).ok())
    }
}

fn compose(mut shared: Recipe, materials: &[Option<Recipe>; 2]) -> Option<Recipe> {
    let mut fabrics = shared
        .steps
        .iter_mut()
        .filter(|step| step.id == Some(DRAW_FABRIC));
    for (i, material) in materials.iter().enumerate() {
        let Some(step) = fabrics.next() else { break };
        // A single-pattern design paints both halves of the shared mask.
        let material = material.as_ref().or(materials[0].as_ref())?;
        // These keys are scoped to this one recipe. The source template can
        // use the same default fabric key for both independently editable slots.
        let mut key = Tgi {
            type_id: types::TXTF,
            group: 0,
            instance: i as u64 + 1,
        };
        while shared.embedded.iter().any(|r| r.key == Some(key)) {
            key.instance = key.instance.checked_add(1)?;
        }
        if let Some(input) = step.references.iter_mut().find(|r| r.property == FABRIC) {
            input.key = Some(key);
        } else {
            step.references.push(PropertyReference {
                property: FABRIC,
                key: Some(key),
            });
        }
        shared.embedded.push(EmbeddedRecipe {
            key: Some(key),
            recipe: material.clone(),
        });
    }
    Some(shared)
}

pub(crate) fn create_thumbnail(index: u32, channels: [Channel; 2]) {
    if index > super::count() {
        return;
    }
    let (revision, program) = {
        let mut cache = SWATCHES.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(shared) = cache.shared.clone() else {
            return;
        };
        cache.revision = cache.revision.wrapping_add(1);
        let revision = cache.revision;
        let slot = cache.slots.entry(index).or_default();
        slot.revision = revision;
        for (channel, value) in slot.materials.iter_mut().zip(channels) {
            if let Channel::Replace(update) = value {
                *channel = update;
            }
        }
        (revision, compose(shared, &slot.materials))
    };
    // Never hold the swatch lock while obtaining textures or rendering.
    let image = program
        .as_ref()
        .map_or(0, |recipe| design::preview(recipe, 64));
    let old = {
        let mut cache = SWATCHES.lock().unwrap_or_else(PoisonError::into_inner);
        match cache.slots.get_mut(&index) {
            Some(slot) if slot.revision == revision => std::mem::replace(&mut slot.handle, image),
            _ => image,
        }
    };
    if old != 0 {
        windows::destroy_image(old);
    }
}

pub(crate) fn thumbnail(index: u32) -> u32 {
    let cache = SWATCHES.lock().unwrap_or_else(PoisonError::into_inner);
    cache
        .slots
        .get(&index)
        .filter(|slot| slot.handle != 0)
        .map_or(0, |slot| design::retain_image(slot.handle))
}

#[cfg(test)]
mod tests {
    use super::*;
    use oh_formats::character_materials::Step;

    fn recipe(size: u32) -> Recipe {
        Recipe {
            version: 8,
            pattern_size: size,
            part_type: 4,
            steps: Vec::new(),
            embedded: Vec::new(),
        }
    }

    #[test]
    fn missing_bytes_are_different_from_malformed_programs() {
        assert!(matches!(channel(&[]), Channel::Keep));
        assert!(matches!(channel(&[0]), Channel::Replace(None)));
    }

    #[test]
    fn fabric_slots_bind_independent_programs_and_keep_a_single_pattern_continuous() {
        let mut shared = recipe(0);
        shared.steps = vec![
            Step {
                id: Some(DRAW_FABRIC),
                references: vec![PropertyReference {
                    property: FABRIC,
                    key: None
                }],
                parameters: Vec::new(),
            };
            2
        ];
        for (right, expected) in [(None, 52), (Some(recipe(91)), 91)] {
            let output = compose(shared.clone(), &[Some(recipe(52)), right]).unwrap();
            assert_eq!(output.embedded[0].recipe.pattern_size, 52);
            assert_eq!(output.embedded[1].recipe.pattern_size, expected);
            assert_ne!(output.embedded[0].key, output.embedded[1].key);
            for (step, material) in output.steps.iter().zip(output.embedded) {
                assert_eq!(step.references[0].key, material.key);
            }
        }
        assert!(shared.embedded.is_empty());
    }
}
