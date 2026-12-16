//! Apply a material design to a part of a live CAS builder.
//! See docs/scriptcore/ApplyPresetToPart.md.

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, PoisonError},
};

use oh_dbpf::Tgi;
use oh_formats::{
    character_materials::{parse_comp, parse_recipe, CompNode, Recipe},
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

/// Compile the same template graph for a world object's diffuse and
/// specular destinations, without creating or mutating a CAS builder.
#[cfg(native_stubs)]
pub(crate) fn design_programs(
    xml: &[u16],
    mut allocate: impl FnMut() -> Option<Tgi>,
) -> Option<Vec<(u32, Option<Tgi>, Recipe)>> {
    let vfs = resources::player_vfs().ok()?;
    let template = Template::read(xml, &|key| {
        let bytes = vfs.read(&vfs.get(&key)?).ok()?;
        parse_comp(&bytes).ok()
    })?;
    let keys: BTreeMap<_, _> = template
        .pattern_ids()
        .map(|id| Some((id, allocate()?)))
        .collect::<Option<_>>()?;
    let mut programs = Vec::new();
    for output in template.compile(&keys)? {
        let fabric = keys.get(&output.name).copied();
        let id = if fabric.is_some() {
            output.name
        } else if output.specular {
            0xad52_8a60
        } else {
            oh_formats::rcol::DIFFUSE_MAP
        };
        programs.push((id, fabric, output.recipe));
    }
    Some(programs)
}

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

fn active_keys(builders: &BTreeMap<u32, super::Builder>) -> BTreeSet<Tgi> {
    builders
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
        .collect()
}

fn reserve(
    part: &mut super::parts::Part,
    seed: &mut u32,
    id: u32,
    type_id: u32,
    active: &mut BTreeSet<Tgi>,
    occupied: impl Fn(&Tgi) -> bool,
) -> Tgi {
    part.bindings
        .entry(id)
        .or_insert_with(|| {
            let key = allocate(seed, type_id, |key| active.contains(key) || occupied(key));
            active.insert(key);
            Material { key, recipe: None }
        })
        .key
}

/// GetPatternKey reserves a fabric key even before the design compiles.
/// The delegate argument is unused by this synchronous lookup.
pub(crate) fn pattern_key(handle: u32, key: [u8; 16], id: u32) -> [u8; 16] {
    let key = resources::managed_key(key);
    let mut builders = BUILDERS.lock().unwrap_or_else(PoisonError::into_inner);
    let Some(part) = builders
        .get(&handle)
        .and_then(|b| b.parts.iter().find(|p| p.key == key))
    else {
        return [0; 16];
    };
    if let Some(found) = part.bindings.get(&id) {
        return resources::managed_key_bytes(Some(found.key));
    }
    let mut active = active_keys(&builders);
    let builder = builders.get_mut(&handle).expect("locked builder");
    let part = builder
        .parts
        .iter_mut()
        .find(|p| p.key == key)
        .expect("locked part");
    let reserved = reserve(
        part,
        &mut builder.material_seed,
        id,
        types::TXTF,
        &mut active,
        resources::resource_exists_by_key,
    );
    resources::managed_key_bytes(Some(reserved))
}

fn resource_type(mask: u32) -> u32 {
    if mask == 0 {
        types::TXTF
    } else {
        types::TXTC
    }
}

fn install(
    part: &mut super::parts::Part,
    dirty: &mut u32,
    atlases: &mut [u32; 2],
    name: u32,
    mask: u32,
    specular: bool,
    recipe: Recipe,
) {
    let slot = usize::from(specular);
    let material = part.bindings.get_mut(&name).expect("reserved material");
    material.recipe = Some(Arc::new(recipe));
    *dirty |= 0x100 << slot;
    if mask != 0 {
        part.channels[slot][mask.trailing_zeros() as usize] = Some(material.clone());
        atlases[slot] |= mask;
    }
}

/// Script calls choose the output channel explicitly. The serialized
/// part type describes the recipe and may differ from the attachment.
pub(crate) fn set_compositor(
    handle: u32,
    key: [u8; 16],
    mask: u32,
    specular: bool,
    name: u32,
    data: &[u8],
) {
    if data.is_empty() || (mask != 0 && mask & super::ALL_ATLASES == 0) {
        return;
    }
    let Ok(recipe) = parse_recipe(data) else {
        return;
    };
    let key = resources::managed_key(key);
    let mut builders = BUILDERS.lock().unwrap_or_else(PoisonError::into_inner);
    let mut active = active_keys(&builders);
    let Some(builder) = builders.get_mut(&handle) else {
        return;
    };
    let Some(part) = builder.parts.iter_mut().find(|p| p.key == key) else {
        return;
    };
    reserve(
        part,
        &mut builder.material_seed,
        name,
        resource_type(mask),
        &mut active,
        resources::resource_exists_by_key,
    );
    install(
        part,
        &mut builder.dirty,
        &mut builder.dirty_atlases,
        name,
        mask,
        specular,
        recipe,
    );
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
    let mut active = active_keys(&builders);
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
        reserve(
            part,
            &mut builder.material_seed,
            id,
            type_id,
            &mut active,
            &occupied,
        )
    };
    let keys: BTreeMap<_, _> = template
        .pattern_ids()
        .map(|id| (id, binding(id, types::TXTF)))
        .collect();
    let Some(destinations) = template.compile(&keys) else {
        return false;
    };
    for output in &destinations {
        binding(output.name, resource_type(output.recipe.part_type));
    }

    // No channels change until every destination, including child fabrics,
    // has compiled. The separate SetPartPreset operation owns the XML.
    for output in destinations {
        install(
            part,
            &mut builder.dirty,
            &mut builder.dirty_atlases,
            output.name,
            output.recipe.part_type,
            output.specular,
            output.recipe,
        );
    }
    true
}

#[cfg(test)]
mod tests;
