//! Apply a material design to a part of a live CAS builder.
//! See docs/scriptcore/ApplyPresetToPart.md.

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, PoisonError},
};

use oh_dbpf::Tgi;
use oh_formats::{
    character_materials::{parse_comp, CompNode},
    types,
};

#[cfg(test)]
use super::with;
use super::{next_random, parts::Material, BUILDERS};
use crate::resources;
use template::Template;

mod expression;
mod step;
mod template;

const EMPTY: Tgi = Tgi {
    type_id: 0,
    group: 0,
    instance: 0,
};

fn hash(name: &str) -> u32 {
    name.bytes().fold(0x811c_9dc5u32, |hash, byte| {
        hash.wrapping_mul(0x0100_0193) ^ (byte.to_ascii_lowercase() as i8 as u32)
    })
}

pub(crate) fn apply(handle: u32, part: [u8; 72], xml: Option<Vec<u16>>) -> bool {
    let Some(xml) = xml else {
        return false;
    };
    apply_design(handle, part, &xml)
}

pub(crate) fn apply_design(handle: u32, part: [u8; 72], xml: &[u16]) -> bool {
    let key = resources::managed_key(part[..16].try_into().expect("CASPart key"));
    apply_with(
        handle,
        key,
        xml,
        |key| {
            let vfs = resources::player_vfs().ok()?;
            let data = vfs.read(&vfs.get(&key)?).ok()?;
            parse_comp(&data).ok()
        },
        resources::resource_exists_by_key,
    )
}

fn allocate(state: &mut u32, type_id: u32, occupied: impl Fn(&Tgi) -> bool) -> Tgi {
    let mut key = Tgi { type_id, ..EMPTY };
    for _ in 0..1000 {
        let high = u64::from(next_random(state));
        key.instance = (high << 32) | u64::from(next_random(state));
        if !occupied(&key) {
            break;
        }
    }
    key
}

fn apply_with(
    handle: u32,
    key: Tgi,
    xml: &[u16],
    load: impl Fn(Tgi) -> Option<CompNode>,
    occupied: impl Fn(&Tgi) -> bool,
) -> bool {
    if !super::is_live(handle) {
        return false;
    }
    // Load all templates without holding the builder lock.
    let Some(template) = Template::read(xml, &load) else {
        return false;
    };
    let mut builders = BUILDERS.lock().unwrap_or_else(PoisonError::into_inner);
    let mut active = builders
        .values()
        .flat_map(|b| &b.parts)
        .flat_map(|part| {
            part.channels
                .iter()
                .flatten()
                .flatten()
                .chain(part.bindings.values())
        })
        .filter(|m| m.recipe.is_some())
        .map(|m| m.key)
        .collect::<BTreeSet<_>>();
    let Some(builder) = builders.get_mut(&handle) else {
        return false;
    };
    let Some(part) = builder.parts.iter_mut().find(|part| part.key == key) else {
        // Compilation can succeed even when the final assignments have no
        // matching owner. In this case named pattern lookups return null keys.
        let empty = template.pattern_ids().map(|id| (id, EMPTY)).collect();
        return template.compile(&empty).is_some();
    };

    // Pattern names reserve fabric keys before any root recipe reads them.
    // Applying another design reuses the key of an existing name.
    let mut binding = |id, type_id| {
        part.bindings
            .entry(id)
            .or_insert_with(|| {
                let key = allocate(&mut builder.material_seed, type_id, |key| {
                    active.contains(key) || occupied(key)
                });
                active.insert(key);
                Material { key, recipe: None }
            })
            .key
    };
    let keys: BTreeMap<_, _> = template
        .pattern_ids()
        .map(|id| (id, binding(id, types::TXTF)))
        .collect();
    let Some(destinations) = template.compile(&keys) else {
        return false;
    };
    for output in &destinations {
        let type_id = if output.recipe.part_type == 0 {
            types::TXTF
        } else {
            types::TXTC
        };
        binding(output.name, type_id);
    }

    // No channels change until every destination, including child fabrics,
    // has compiled. The separate SetPartPreset operation owns the XML.
    for output in destinations {
        let slot = usize::from(output.specular);
        let mask = output.recipe.part_type;
        let material = part
            .bindings
            .get_mut(&output.name)
            .expect("reserved material");
        material.recipe = Some(Arc::new(output.recipe));
        builder.dirty |= 0x100 << slot;
        if mask != 0 {
            part.channels[slot][mask.trailing_zeros() as usize] = Some(material.clone());
            builder.dirty_atlases[slot] |= mask;
        }
    }
    true
}

#[cfg(test)]
mod tests;
