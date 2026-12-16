//! One shared compositor, with two optional material programs per swatch.
//! The list owns each image separately from references returned to scripts.
use crate::{design, object_factory, windows};
use oh_dbpf::Tgi;
use oh_formats::{
    character_materials::{parse_recipe, EmbeddedRecipe, PropertyReference, Recipe},
    types,
};
use std::{
    collections::BTreeMap,
    sync::{Arc, LazyLock, Mutex, PoisonError},
};

const DRAW_FABRIC: u32 = 0x0342_10a5;
const FABRIC: u32 = 0xdcff_6d7b;
const TEXTURE_SIDE: u32 = 32;

#[derive(Default)]
struct Slot {
    materials: [Option<Recipe>; 2],
    handle: u32,
}

impl Drop for Slot {
    fn drop(&mut self) {
        if self.handle != 0 {
            windows::destroy_image(self.handle);
        }
    }
}

#[derive(Default)]
struct Swatches {
    shared: Option<Recipe>,
    slots: BTreeMap<u32, Arc<Mutex<Slot>>>,
}

static SWATCHES: LazyLock<Mutex<Swatches>> = LazyLock::new(Default::default);

pub(crate) fn set_compositor(recipe: Option<Recipe>) {
    SWATCHES
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .shared = recipe;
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
    drop(slots);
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

fn load_default(key: Tgi) -> Option<Recipe> {
    if key.type_id != types::TXTF {
        return None;
    }
    let data = object_factory::saved_or_catalog(key).ok()??;
    parse_recipe(&data).ok()
}

fn compose(mut shared: Recipe, materials: &[Option<Recipe>; 2]) -> Recipe {
    let mut inputs = materials.iter().enumerate();
    shared.steps.retain_mut(|step| {
        if step.id != Some(DRAW_FABRIC) {
            return true;
        }
        let Some((i, material)) = inputs.next() else {
            return true;
        };
        let Some(material) = material else {
            // No override for this channel. Preserve an authored source and
            // skip an unbound draw, without copying the other channel over it.
            let Some(key) = step
                .references
                .iter()
                .find(|r| r.property == FABRIC)
                .and_then(|r| r.key)
            else {
                return false;
            };
            if !shared.embedded.iter().any(|r| r.key == Some(key)) {
                let Some(recipe) = load_default(key) else {
                    return false;
                };
                shared.embedded.push(EmbeddedRecipe {
                    key: Some(key),
                    recipe,
                });
            }
            return true;
        };
        // These keys are local to one recipe. The shared template can use
        // the same default fabric key for independently editable slots.
        let mut key = Tgi {
            type_id: types::TXTF,
            group: 0,
            instance: i as u64 + 1,
        };
        while shared.embedded.iter().any(|r| r.key == Some(key)) {
            key.instance += 1;
        }
        step.references.retain(|r| r.property != FABRIC);
        step.references.push(PropertyReference {
            property: FABRIC,
            key: Some(key),
        });
        shared.embedded.push(EmbeddedRecipe {
            key: Some(key),
            recipe: material.clone(),
        });
        true
    });
    shared
}

pub(crate) fn create_thumbnail(index: u32, channels: [Channel; 2]) {
    if index > super::count() {
        return;
    }
    // Rendering holds only this slot. A concurrent reset can drop the old list
    // without publishing an in-flight result under another product's index.
    let (shared, slot) = {
        let mut cache = SWATCHES.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(shared) = cache.shared.clone() else {
            return;
        };
        (shared, Arc::clone(cache.slots.entry(index).or_default()))
    };
    let mut slot = slot.lock().unwrap_or_else(PoisonError::into_inner);
    for (channel, value) in slot.materials.iter_mut().zip(channels) {
        if let Channel::Replace(update) = value {
            *channel = update;
        }
    }
    let program = compose(shared, &slot.materials);
    if slot.handle == 0 {
        slot.handle = design::preview(&program, TEXTURE_SIDE);
    } else {
        design::update_preview(slot.handle, &program, TEXTURE_SIDE);
    }
}

pub(crate) fn thumbnail(index: u32) -> u32 {
    let slot = SWATCHES
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .slots
        .get(&index)
        .cloned();
    let Some(slot) = slot else { return 0 };
    let handle = slot.lock().unwrap_or_else(PoisonError::into_inner).handle;
    if handle == 0 {
        0
    } else {
        design::retain_image(handle)
    }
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
    fn fabric_overrides_are_independent_and_keep_the_authored_default() {
        let mut shared = recipe(0);
        let key = Some(Tgi {
            type_id: types::TXTF,
            group: 0,
            instance: 1,
        });
        shared.steps = vec![
            Step {
                id: Some(DRAW_FABRIC),
                references: vec![PropertyReference {
                    property: FABRIC,
                    key
                }],
                parameters: Vec::new(),
            };
            2
        ];
        shared.embedded.push(EmbeddedRecipe {
            key,
            recipe: recipe(36),
        });
        for (right, expected) in [(None, 36), (Some(recipe(91)), 91)] {
            let output = compose(shared.clone(), &[Some(recipe(52)), right]);
            let sizes: Vec<_> = output
                .steps
                .iter()
                .map(|step| {
                    output
                        .embedded
                        .iter()
                        .find(|r| r.key == step.references[0].key)
                        .unwrap()
                        .recipe
                        .pattern_size
                })
                .collect();
            assert_eq!(sizes, [52, expected]);
        }
        assert_eq!(shared.embedded.len(), 1);
    }
}
