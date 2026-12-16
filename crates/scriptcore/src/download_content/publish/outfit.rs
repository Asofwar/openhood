//! The exported subset and the full outfit for the preview have independent
//! keys. The preview is registered before asking ScriptCore to pose the model.

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

use oh_dbpf::Tgi;
use oh_formats::{
    character_materials::{encode_recipe, parse_recipe, Recipe},
    sim_presets::{parse_simo, BuilderOutfit},
    types::{TXTC, TXTF},
};

use super::{items, output, Entries, Meta};
use crate::{
    commands,
    download_content::{sim_storage, source},
    resources,
    sim_builder::user_outfits,
    thumbnail_frame::PortraitV1,
    thumbnail_manager::{portraits, preparation},
    windows,
};

const CAMERA: i32 = 2;
const SIZES: [u32; 2] = [1, 3];

pub(super) fn cover(kind: &str, ty: u32) -> bool {
    matches!(kind, "outfit" | "coatset") && ty == 0x0580_a2cd
}

pub(super) fn flags(kind: &str, records: &Entries) -> u32 {
    if !matches!(kind, "outfit" | "coatset") {
        return 0;
    }
    records
        .iter()
        .filter(|(key, _)| user_outfits::is_outfit(key.type_id))
        .find_map(|(_, bytes)| parse_simo(bytes).ok())
        .map_or(0, |o| o.appearance.age_gender_species())
}

fn referenced(recipe: &Recipe, keys: &mut Vec<Tgi>) {
    for step in &recipe.steps {
        keys.extend(step.references.iter().filter_map(|r| r.key));
    }
    for child in &recipe.embedded {
        referenced(&child.recipe, keys);
    }
}

fn local_material(key: Tgi) -> Option<Vec<u8>> {
    // Keep packaged catalog assets external, just as in the outfit itself.
    if source::source(resources::managed_key_bytes(Some(key))) != 3 {
        return None;
    }
    sim_storage::resource(&key)
}

fn records(
    key: Tgi,
    outfit: &BuilderOutfit<'_>,
    recipes: &BTreeMap<Tgi, Arc<Recipe>>,
    load: impl Fn(Tgi) -> Option<Vec<u8>>,
) -> Option<Entries> {
    let mut entries = Entries::new();
    entries.insert(key, outfit.encode().ok()?.into());
    let mut pending = outfit
        .parts
        .iter()
        .flat_map(|p| p.materials.iter().flatten().copied())
        .collect::<Vec<_>>();
    let mut seen = BTreeSet::new();
    while let Some(key) = pending.pop() {
        if !matches!(key.type_id, TXTC | TXTF) || !seen.insert(key) {
            continue;
        }
        if let Some(recipe) = recipes.get(&key) {
            referenced(recipe, &mut pending);
            entries.insert(key, encode_recipe(recipe).ok()?.into());
        } else if let Some(bytes) = load(key) {
            if let Ok(recipe) = parse_recipe(&bytes) {
                referenced(&recipe, &mut pending);
            }
            entries.insert(key, bytes.into());
        }
    }
    Some(entries)
}

fn finish(
    label: &str,
    mut entries: Entries,
    meta: Meta,
    bytes: &[u8],
    targets: Vec<(Tgi, PortraitV1)>,
    scenes: Vec<preparation::Scene>,
) -> Option<()> {
    if targets.len() != scenes.len() {
        return None;
    }
    for ((key, request), scene) in targets.into_iter().zip(scenes) {
        let png = portraits::render(request, bytes, &scene)?;
        if !png.starts_with(b"\x89PNG\r\n\x1a\n") {
            return None;
        }
        entries.insert(key, png.into());
    }
    output(label, entries, meta, label)
}

pub(crate) fn submit(
    key: Tgi,
    outfit: BuilderOutfit<'_>,
    recipes: BTreeMap<Tgi, Arc<Recipe>>,
    preview: Tgi,
    title: String,
    description: String,
) -> Option<()> {
    let label = items::kind(key.type_id)?;
    let bytes = user_outfits::data(preview)?;
    let entries = records(key, &outfit, &recipes, local_material)?;
    let meta = Meta {
        title,
        description,
        ..Default::default()
    };
    let mut targets = Vec::with_capacity(SIZES.len());
    let mut requests = Vec::with_capacity(SIZES.len());
    for size in SIZES {
        let (key, extent) = windows::portrait_target(preview, 0, size, CAMERA, 0, 0)?;
        targets.push((
            key,
            PortraitV1 {
                outfit: preview.into(),
                age_gender: outfit.age_gender_species,
                camera: CAMERA,
                extent,
                ..Default::default()
            },
        ));
        requests.push(preparation::Request::outfit(preview, 0, size));
    }
    preparation::submit(requests, move |scenes| {
        let success = finish(label, entries, meta, &bytes, targets, scenes).is_some();
        let line = format!("outfitexportdone {success}");
        commands::execute(Some(line.encode_utf16().collect()));
    });
    Some(())
}

#[cfg(test)]
mod tests;
