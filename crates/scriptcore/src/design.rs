//! Runtime material service for the managed design tool.
//! See docs/scriptcore/DesignMode.md.

use std::{
    borrow::Cow,
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, LazyLock, Mutex, MutexGuard, PoisonError},
};

use oh_dbpf::Tgi;
use oh_formats::{
    catalog_foundation, catalog_wall,
    character_materials::{parse_recipe, Recipe},
    objd, types,
};

use crate::{
    resources::{self, managed_key, managed_key_bytes},
    saved_native_reader::{self as native, designer as world},
};

mod export;
mod images;
pub(crate) use export::export_images;
mod materials;
mod programs;
#[allow(unsafe_code)]
pub(crate) mod raw;
mod save;
pub(crate) use save::save_resources;
pub(crate) mod swap;

pub(crate) use crate::windows::retain_image;
pub(crate) use images::{preview, update_preview};
use images::{Image, Swatches};
pub(crate) use materials::{
    build_buy_preset, forget, image_bytes, inline_design, material_subsort, material_xml,
    object_preset, object_textures, reset_object_texture, reset_object_texture_once,
    set_material_subsort, set_object_preset, Drawn,
};
use programs::Programs;

#[cfg(test)]
pub(crate) use materials::preset_picture;

const EMPTY: Tgi = Tgi {
    type_id: 0,
    group: 0,
    instance: 0,
};
const PRESET: u32 = 0x044a_e110;
const DIFFUSE: u32 = oh_formats::rcol::DIFFUSE_MAP;
const SPECULAR: u32 = 0xad52_8a60;

fn read_data(key: Tgi) -> Option<Cow<'static, [u8]>> {
    if let Some(data) = crate::save_resource_scope::with_resource(&key, |data| Ok(data.to_owned()))
        .ok()
        .flatten()
    {
        return Some(Cow::Owned(data));
    }
    if let Ok(Some(data)) = resources::find_installed_resource(key) {
        return Some(data);
    }
    if let Some(saved) = crate::download_content::source::saved_resource(key) {
        return Some(Cow::Owned(saved));
    }
    let vfs = resources::player_vfs().ok()?;
    vfs.read(&vfs.get(&key)?).ok()
}

/// A full-period sequence keeps temporary keys unique across handles and
/// frames. These keys never replace a resource already mounted by the game.
fn fresh_key(type_id: u32) -> Option<Tgi> {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: LazyLock<AtomicU64> = LazyLock::new(|| {
        let seed = crate::random::configured_seed().unwrap_or_else(crate::random::clock_seed);
        let mut rng = crate::random::ScriptRandom::seeded(seed);
        AtomicU64::new((u64::from(rng.next_u32()) << 32) | u64::from(rng.next_u32()))
    });
    (0..1000).find_map(|_| {
        let instance = NEXT.fetch_add(0x9e37_79b9_7f4a_7c15, Ordering::Relaxed);
        let key = Tgi {
            type_id,
            group: 0,
            instance,
        };
        (instance != 0 && !resources::resource_exists_by_key(&key)).then_some(key)
    })
}

pub(crate) fn object_key(guid: u64) -> Option<Tgi> {
    let key = managed_key(native::object_resource_key(guid));
    match key.type_id {
        types::OBJK => crate::catalog_products::design_product(key),
        0 => None,
        _ => Some(key),
    }
}

#[derive(Clone, Copy)]
struct Selection {
    key: Tgi,
    preset: Tgi,
    kind: i32,
    preview: Option<native::StagedObject>,
}

#[derive(Default)]
struct Editor {
    original: u64,
    selection: Option<Selection>,
    programs: Programs,
    dirty: BTreeSet<u32>,
    built: BTreeMap<u32, Arc<materials::Texture>>,
    preview: Option<Image>,
    export: bool,
    exporting: Option<Tgi>,
    exports: Vec<(u32, Vec<u8>)>,
    end: Option<(bool, Vec<u16>)>,
    processing: bool,
    swatches: Swatches,
}

static EDITOR: LazyLock<Mutex<Editor>> = LazyLock::new(Default::default);

fn editor() -> MutexGuard<'static, Editor> {
    EDITOR.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Editor {
    fn current(&self) -> u64 {
        self.selection.and_then(|s| s.preview).map_or(0, |p| p.guid)
    }

    fn clear(&mut self) {
        if let Some(preview) = self.selection.take().and_then(|s| s.preview) {
            materials::forget(preview.guid);
            native::rollback_object(preview);
        }
        let swatches = std::mem::take(&mut self.swatches);
        *self = Self {
            swatches,
            ..Default::default()
        };
    }

    fn update(&mut self) -> Option<export::Request> {
        if !self.processing {
            return None;
        }
        let dirty = std::mem::take(&mut self.dirty);
        let all = dirty.contains(&u32::MAX);
        let finish = self.export || self.end.as_ref().is_some_and(|(save, _)| *save);
        let current = self.current();
        for (&id, program) in &self.programs.channels {
            if !(all || dirty.contains(&id) || (finish && !self.built.contains_key(&id))) {
                continue;
            }
            self.built.remove(&id);
            if let Some(output) = self.programs.render(program) {
                if current != 0 && id == DIFFUSE {
                    materials::show(current, output.clone());
                }
                self.built.insert(id, output);
            }
        }
        let mut job = None;
        if std::mem::take(&mut self.export) {
            self.exports.clear();
            if let Some(selection) = self.selection.filter(|s| s.key.type_id != types::CASP) {
                if let Some(texture) = self.built.get(&DIFFUSE) {
                    self.exporting = Some(texture.key);
                    job = Some(export::Request::new(selection.key, texture.clone()));
                }
            }
        }
        if let Some((save, xml)) = self.end.take() {
            if save && self.original != 0 && self.current() != 0 {
                if let Some(material) =
                    materials::Material::new(xml.clone(), &self.programs, &self.built)
                        .or_else(|| materials::Material::paint(xml, [EMPTY; 2]))
                {
                    materials::apply_object(self.original, material);
                }
            }
            self.clear();
            return None;
        }
        self.processing = false;
        job
    }
}

fn select(original: u64, selected: Option<Selection>) -> bool {
    let mut state = editor();
    state.clear();
    state.original = original;
    state.selection = selected;
    state.processing = state.current() != 0;
    drop(state);
    crate::design_presets::reset_thumbnails();
    selected.is_some()
}

pub(crate) fn set_object(guid: u64) -> bool {
    let selected = object_key(guid).and_then(|key| {
        let preview = world::preview(guid)?;
        Some(Selection {
            key,
            preset: world::preset_key(guid).unwrap_or(EMPTY),
            kind: 0,
            preview: Some(preview),
        })
    });
    select(guid, selected)
}

pub(crate) fn set_part(bytes: [u8; 16]) -> bool {
    let key = managed_key(bytes);
    let selected = (resources::cas_part(key) != [0; 72]).then_some(Selection {
        key,
        preset: EMPTY,
        kind: 0,
        preview: None,
    });
    select(0, selected)
}

fn product_type(mode: u32) -> Option<u32> {
    Some(match mode {
        2 | 3 | 7 | 8 => catalog_wall::FINISH_TYPE,
        4 => objd::build::FENCE,
        5 => types::STAIR_STYLE,
        6 => types::RAILING_STYLE,
        9 => catalog_foundation::TYPE,
        _ => return None,
    })
}

fn product(mode: u32, key: Tgi, preset: Tgi) -> Option<Selection> {
    let expected = product_type(mode)?;
    if key.type_id != expected {
        return None;
    }
    let data = read_data(key)?;
    let kind = if expected == catalog_wall::FINISH_TYPE {
        catalog_wall::parse_finish(&data).ok()?.kind as i32
    } else {
        objd::build::product(key.type_id, &data).ok()?;
        0
    };
    Some(Selection {
        key,
        preset,
        kind,
        preview: None,
    })
}

pub(crate) fn set_product(mode: u32, key: [u8; 16], preset: [u8; 16]) -> bool {
    if !(2..=9).contains(&mode) {
        return false;
    }
    select(0, product(mode, managed_key(key), managed_key(preset)))
}

pub(crate) fn preset_target() -> Option<(Tgi, u64, Tgi)> {
    let state = editor();
    let selected = state.selection?;
    Some((selected.key, state.original, selected.preset))
}

pub(crate) fn original() -> u64 {
    editor().original
}
pub(crate) fn current() -> u64 {
    editor().current()
}
pub(crate) fn pattern() -> [u8; 16] {
    managed_key_bytes(
        editor()
            .selection
            .filter(|s| s.key.type_id == catalog_wall::FINISH_TYPE)
            .map(|s| s.key),
    )
}
pub(crate) fn pattern_type() -> i32 {
    editor().selection.map_or(0, |s| s.kind)
}
pub(crate) fn pattern_key(id: u32) -> [u8; 16] {
    managed_key_bytes(editor().programs.reserve(id))
}

pub(crate) fn set_program(id: u32, data: &[u8], fabric: bool) -> bool {
    if data.is_empty() {
        return false;
    }
    let mut state = editor();
    if fabric {
        if state.programs.reserve(id).is_none() {
            return false;
        }
        if !state.programs.pattern(id, data) {
            return false;
        }
        // A pattern may be a dependency of several channels. Retain the
        // visible preview until the new frame is complete, but never attach
        // an older frame to an export or a newly committed recipe.
        state.built.clear();
    } else {
        state.built.remove(&id);
        if !state.programs.channel(id, data) {
            state.exports.clear();
            state.exporting = None;
            return false;
        }
    }
    state.exports.clear();
    state.exporting = None;
    state.processing = true;
    true
}

pub(crate) fn update_texture(id: u32) {
    let mut state = editor();
    if matches!(id, DIFFUSE | u32::MAX) {
        state.exports.clear();
        state.exporting = None;
    }
    state.dirty.insert(id);
    state.processing = true;
}

pub(crate) fn compositor_preview(id: u32) -> u32 {
    let mut state = editor();
    state.preview = None;
    let Some(texture) = state.built.get(&id) else {
        return 0;
    };
    let Some(image) = texture.png([1024; 2]).and_then(Image::new) else {
        return 0;
    };
    let handle = image.handle();
    state.preview = Some(image);
    handle
}

pub(crate) fn build_exports() {
    let mut state = editor();
    state.export = true;
    state.processing = true;
}

pub(crate) fn color_thumbnail(key: Tgi, bytes: &[u8]) -> Option<(Tgi, Arc<[u8]>)> {
    editor().swatches.export(key, bytes)
}

pub(crate) fn end(save: bool, xml: Option<Vec<u16>>) {
    let mut state = editor();
    state.end = Some((save, xml.unwrap_or_default()));
    state.processing = true;
}

pub(crate) fn processing() -> bool {
    let state = editor();
    state.processing || state.exporting.is_some() || state.swatches.pending()
}

pub(crate) fn recipe(bytes: &[u8]) -> Option<Recipe> {
    parse_recipe(bytes).ok()
}

/// Build/Buy thumbnails use the same channel bindings and child fabrics as
/// the live designer. The caller may request an explicit preview resolution.
pub(crate) fn preset_raster(
    xml: &[u16],
    extent: Option<[u32; 2]>,
) -> Option<oh_assets::compositor::Raster> {
    let programs = Programs::from_xml(xml)?;
    let recipe = programs.resolved(programs.channels.get(&DIFFUSE)?)?;
    let text = String::from_utf16(xml).ok()?;
    let size = [["MaskWidth", "MaskHeight"], ["Width", "Height"]]
        .into_iter()
        .find_map(|fields| {
            let [w, h] = objd::material_value_words(&text, fields);
            let values = [f32::from_bits(w?), f32::from_bits(h?)];
            values
                .into_iter()
                .all(|v| (1.0..=2048.0).contains(&v) && v.fract() == 0.)
                .then(|| values.map(|v| v as u32))
        });
    oh_assets::compositor::compose_with_dimensions(&recipe, extent, size, 2048, images::source).ok()
}

pub(crate) fn set_thumbnail(id: u64, small: Option<Recipe>, large: Option<Recipe>) {
    editor().swatches.set(id, small, large);
}

pub(crate) fn set_hair(recipe: Option<Recipe>) {
    editor().swatches.hair = recipe;
}
pub(crate) fn hair_valid() -> bool {
    editor().swatches.hair.is_some()
}
pub(crate) fn clear_large() {
    editor().swatches.clear_zoom();
}
pub(crate) fn large(id: u64, name: u64, recipe: Option<Recipe>) {
    editor().swatches.zoom(id, name, recipe);
}
pub(crate) fn thumbnail(id: u64, name: u64, recipe: Option<Recipe>) -> u32 {
    editor().swatches.pattern(id, name, recipe)
}
pub(crate) fn hair(name: u64, colors: [u32; 4]) -> u32 {
    editor().swatches.hair(name, colors)
}

pub(crate) fn advance() {
    let mut state = editor();
    let done = state.end.is_some();
    let export = state.update();
    state.swatches.process();
    drop(state);
    // The portrait producer can wait for the scene thread, which may in
    // turn read the active object's materials. Never retain EDITOR here.
    if let Some(request) = export {
        request.draw();
    }
    if done {
        crate::design_presets::reset_thumbnails();
    }
    swap::advance();
}

pub(crate) fn reset() {
    *editor() = Editor::default();
    crate::design_presets::reset_thumbnails();
    swap::reset();
    materials::reset();
}
