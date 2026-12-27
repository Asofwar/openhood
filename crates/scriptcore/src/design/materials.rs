//! Installed presets, inline Model resources and the selected live material.

use image::{
    imageops::{self, FilterType},
    ImageBuffer, Rgba,
};
use oh_assets::compositor::Raster;
use oh_dbpf::Tgi;
use oh_formats::{objd, types};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, LazyLock, Mutex, MutexGuard, PoisonError},
};

use super::{
    fresh_key, images, native, programs::Programs, read_data, swap, world, DIFFUSE, PRESET,
    SPECULAR,
};

pub(super) struct Texture {
    pub(super) key: Tgi,
    pub(super) raster: Raster,
}

impl Texture {
    pub(super) fn png(&self, size: [u32; 2]) -> Option<Vec<u8>> {
        let [width, height] = self.raster.size;
        if self.raster.size == size {
            return images::png(&self.raster);
        }
        let src = ImageBuffer::<Rgba<u8>, _>::from_raw(width, height, self.raster.data.as_slice())?;
        let resampled = imageops::resize(&src, size[0], size[1], FilterType::Triangle);
        images::png(&Raster {
            size,
            data: resampled.into_raw(),
        })
    }
}

#[derive(Clone)]
pub(super) struct Material {
    pub(super) key: Tgi,
    pub(super) xml: Arc<[u16]>,
    pub(super) subsort: u32,
    pub(super) diffuse: Arc<Texture>,
    pub(super) programs: Programs,
}

impl Material {
    pub(super) fn paint(xml: Vec<u16>, keys: [Tgi; 2]) -> Option<Self> {
        let mut programs = if xml.is_empty() {
            Programs::default()
        } else {
            Programs::from_xml(&xml).unwrap_or_default()
        };
        for (hash, key) in [DIFFUSE, SPECULAR].into_iter().zip(keys) {
            if programs.channels.contains_key(&hash) {
                continue;
            }
            if key.type_id == types::TXTC {
                programs.channel(hash, &read_data(key)?);
            } else if matches!(key.type_id, types::DDS | types::IMAG_PNG) {
                programs.image(hash, key)?;
            }
        }
        let diffuse = if let Some(channel) = programs.channels.get(&DIFFUSE) {
            programs.render(channel)?
        } else {
            if keys[0].type_id == 0 {
                return None;
            }
            Arc::new(Texture {
                key: fresh_key(types::IMAG_PNG)?,
                raster: images::source(keys[0]).ok()?,
            })
        };
        Some(Self {
            key: fresh_key(PRESET)?,
            xml: xml.into(),
            subsort: 0,
            diffuse,
            programs,
        })
    }

    pub(super) fn new(
        xml: Vec<u16>,
        programs: &Programs,
        built: &BTreeMap<u32, Arc<Texture>>,
    ) -> Option<Self> {
        if xml.is_empty() {
            return None;
        }
        Some(Self {
            key: fresh_key(PRESET)?,
            xml: xml.into(),
            subsort: 0,
            diffuse: built.get(&DIFFUSE)?.clone(),
            programs: programs.clone(),
        })
    }
}

impl Programs {
    fn transfer(&self) -> world::Channels {
        let mut entries: BTreeMap<_, _> =
            self.entries().map(|p| (p.key, p.bytes.to_vec())).collect();
        // Locally edited fabrics are already separate Model resources.
        // Persist other dependencies supplied by the VFS as inline programs,
        // so this channel remains usable after an inventory transfer.
        for program in self.channels.values() {
            let Some(recipe) = self.resolved(program) else {
                continue;
            };
            if recipe.embedded.iter().any(|entry| {
                !entry.recipe.embedded.is_empty()
                    || entry.key.is_some_and(|key| !entries.contains_key(&key))
            }) {
                if let Ok(bytes) = oh_formats::character_materials::encode_recipe(&recipe) {
                    entries.insert(program.key, bytes);
                }
            }
        }
        let channels = [DIFFUSE, SPECULAR].map(|hash| {
            let key = self.channels.get(&hash)?.key;
            entries.contains_key(&key).then_some(key)
        });
        (channels, entries)
    }
}

#[derive(Default)]
struct Store {
    textures: BTreeMap<u64, Arc<Texture>>,
    overrides: BTreeMap<Tgi, u32>,
}

static STORE: LazyLock<Mutex<Store>> = LazyLock::new(Default::default);

fn store() -> MutexGuard<'static, Store> {
    lock(&STORE)
}

fn lock<T>(value: &Mutex<T>) -> MutexGuard<'_, T> {
    value.lock().unwrap_or_else(PoisonError::into_inner)
}

pub(super) fn reset() {
    *store() = Store::default();
}

pub(crate) fn forget(guid: u64) {
    store().textures.remove(&guid);
}

pub(super) fn show(guid: u64, texture: Arc<Texture>) {
    store().textures.insert(guid, texture);
}

pub(super) fn apply_object(guid: u64, material: Material) -> bool {
    let Ok(data) = objd::encode_design_resource(&material.xml, material.subsort) else {
        return false;
    };
    if !world::install(
        guid,
        Some(material.key),
        Some(data),
        Some(material.programs.transfer()),
    ) {
        return false;
    }
    show(guid, material.diffuse);
    true
}

pub(crate) fn object_preset(guid: u64) -> Option<Vec<u16>> {
    let key = world::preset_key(guid)?;
    if let Some(data) = world::inline(guid, key) {
        return preset_xml(&data);
    }
    material_xml(key)
}

fn preset_xml(data: &[u8]) -> Option<Vec<u16>> {
    embedded(data).or_else(|| objd::design_xml(data).ok())
}

/// A Model inline preset uses external keys instead of a private key table.
/// The inventory snapshot stores the resolved TGI triplets after the node data.
fn embedded(bytes: &[u8]) -> Option<Vec<u16>> {
    let (body, keys) = embedded_parts(bytes)?;
    objd::inline_design_xml(&body[12..], &keys).ok()
}

fn embedded_parts(bytes: &[u8]) -> Option<(&[u8], Vec<Tgi>)> {
    let length = u32::from_le_bytes(bytes.get(8..12)?.try_into().ok()?) as usize;
    let end = 12usize.checked_add(length)?;
    let body = bytes.get(..end)?;
    if body == [2, 0, 0, 0, 2, 0, 0, 0, 0, 0, 0, 0] && end == bytes.len() {
        return Some((body, Vec::new()));
    }
    let (&count, data) = bytes.get(end..)?.split_first()?;
    if data.len() != usize::from(count) * 16 {
        return None;
    }
    let mut keys = Vec::with_capacity(usize::from(count));
    for chunk in data.chunks_exact(16) {
        keys.push(Tgi {
            instance: u64::from_le_bytes(chunk[..8].try_into().ok()?),
            group: u32::from_le_bytes(chunk[8..12].try_into().ok()?),
            type_id: u32::from_le_bytes(chunk[12..].try_into().ok()?),
        });
    }
    Some((body, keys))
}

/// Return the Model envelope and a separate list of TGI references. Retain
/// opaque legacy versions byte-for-byte when moving an existing object.
pub(crate) fn inline_design(bytes: &[u8]) -> anyhow::Result<(Vec<u8>, Vec<Tgi>)> {
    if let Some((body, keys)) = embedded_parts(bytes) {
        return Ok((body.to_vec(), keys));
    }
    let (xml, flags) = objd::design_resource(bytes)?;
    inline_xml(&xml, flags)
}

pub(super) fn inline_xml(xml: &[u16], flags: u32) -> anyhow::Result<(Vec<u8>, Vec<Tgi>)> {
    let (tree, keys) = objd::encode_inline_design(xml)?;
    let mut body = Vec::with_capacity(tree.len() + 12);
    body.extend(2u32.to_le_bytes());
    body.extend(flags.to_le_bytes());
    body.extend(u32::try_from(tree.len())?.to_le_bytes());
    body.extend(tree);
    Ok((body, keys))
}

pub(crate) fn set_object_preset(guid: u64, xml: Option<Vec<u16>>) {
    if native::object_is_valid(guid) == 0 {
        return;
    }
    let Some(xml) = xml.filter(|text| !text.is_empty()) else {
        world::install(guid, None, None, None);
        return;
    };
    let Some(key) = fresh_key(PRESET) else {
        return;
    };
    let Ok(data) = objd::encode_design_resource(&xml, 0) else {
        return;
    };
    world::install(guid, Some(key), Some(data), None);
}

/// The pictures of the designs that several objects of one lot share.
#[derive(Default)]
pub(crate) struct Drawn(BTreeMap<Vec<u16>, Option<Arc<Texture>>>);

impl Drawn {
    /// Draws every design of `presets` once, on all processors. One picture
    /// takes a tenth of a second and a lot can have a hundred of them.
    pub(crate) fn ahead(presets: impl IntoIterator<Item = Vec<u8>>) -> Self {
        let designs: BTreeSet<_> = presets.into_iter().filter_map(|p| preset_xml(&p)).collect();
        let threads = std::thread::available_parallelism().map_or(1, usize::from);
        let threads = threads.min(designs.len());
        let (waiting, drawn) = (Mutex::new(designs.into_iter()), Mutex::new(BTreeMap::new()));
        let next = || lock(&waiting).next();
        let work = || {
            while let Some(xml) = next() {
                let picture = Programs::from_xml(&xml).and_then(|programs| {
                    let program = programs.channels.get(&DIFFUSE)?;
                    programs.render(program)
                });
                lock(&drawn).insert(xml, picture);
            }
        };
        std::thread::scope(|scope| {
            for _ in 1..threads {
                scope.spawn(work);
            }
            // The caller works too: its own time shows that the task is not stuck.
            work();
        });
        Self(drawn.into_inner().unwrap_or_else(PoisonError::into_inner))
    }

    fn picture(
        &mut self,
        xml: Vec<u16>,
        draw: impl FnOnce() -> Option<Arc<Texture>>,
    ) -> Option<Arc<Texture>> {
        self.0.entry(xml).or_insert_with(draw).clone()
    }
}

/// The size and the pixels of the picture for the preset `data`.
#[cfg(test)]
pub(crate) fn preset_picture(data: &[u8], drawn: &mut Drawn) -> Option<([u32; 2], Vec<u8>)> {
    let xml = preset_xml(data)?;
    let programs = Programs::from_xml(&xml)?;
    let picture = drawn.picture(xml, || programs.render(programs.channels.get(&DIFFUSE)?))?;
    Some((picture.raster.size, picture.raster.data.clone()))
}

pub(crate) fn reset_object_texture(guid: u64) -> bool {
    reset_object_texture_once(guid, &mut Drawn::default())
}

/// Like [`reset_object_texture`], but a design in `drawn` is not drawn again.
pub(crate) fn reset_object_texture_once(guid: u64, drawn: &mut Drawn) -> bool {
    if !world::has_model(guid) {
        return false;
    }
    forget(guid);
    let Some(preset) = world::preset_key(guid) else {
        return true;
    };
    let Some(xml) = object_preset(guid).filter(|text| !text.is_empty()) else {
        return true;
    };
    let Some(programs) = Programs::from_xml(&xml) else {
        return false;
    };
    let Some(image) = drawn.picture(xml, || {
        let program = programs.channels.get(&DIFFUSE)?;
        programs.render(program)
    }) else {
        return false;
    };
    if !world::replace_channels(guid, preset, programs.transfer()) {
        return false;
    }
    show(guid, image);
    true
}

pub(crate) fn material_xml(key: Tgi) -> Option<Vec<u16>> {
    if key.type_id == 0 {
        return None;
    }
    if let Some(design) = swap::applied(key) {
        return Some(design.xml.to_vec());
    }
    let data = read_data(key)?;
    if key.type_id == types::XML {
        let source = crate::resources::decode_xml_text(&data).ok()?;
        return Some(source.encode_utf16().collect());
    }
    embedded(&data).or_else(|| objd::design_xml(&data).ok())
}

pub(crate) fn material_subsort(key: Tgi) -> Option<u32> {
    if let Some(value) = store().overrides.get(&key).copied() {
        return Some(value);
    }
    if let Some(design) = swap::applied(key) {
        return Some(design.subsort);
    }
    objd::design_resource(&read_data(key)?)
        .ok()
        .map(|(_, category)| category)
}

pub(crate) fn set_material_subsort(key: Tgi, value: u32) -> bool {
    if key.type_id != PRESET {
        return false;
    }
    store().overrides.insert(key, value);
    true
}

pub(crate) fn build_buy_preset(kind: u32, point: [u8; 12]) -> Option<Vec<u16>> {
    swap::pick(kind, crate::native::read_vector3(point))?.2
}

pub(crate) fn object_textures(owners: &[u64]) -> Vec<(u64, Tgi)> {
    let (original, preview) = {
        let editor = super::editor();
        (editor.original, editor.current())
    };
    let store = store();
    if store.textures.is_empty() {
        return Vec::new();
    }
    owners
        .iter()
        .filter_map(|guid| {
            let selected = if *guid == original && preview != 0 {
                preview
            } else {
                *guid
            };
            Some((
                *guid,
                store
                    .textures
                    .get(&selected)
                    .or_else(|| store.textures.get(guid))?
                    .key,
            ))
        })
        .collect()
}

pub(crate) fn image_bytes(key: Tgi) -> Option<Vec<u8>> {
    let texture = {
        let store = store();
        store
            .textures
            .values()
            .find(|texture| texture.key == key)
            .cloned()
    }
    .or_else(|| swap::texture(key))?;
    images::png(&texture.raster)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_design_that_objects_share_is_drawn_once() {
        let mut drawn = Drawn::default();
        let mut asked = Vec::new();
        let picture = |instance| {
            Some(Arc::new(Texture {
                key: Tgi {
                    type_id: types::IMAG_PNG,
                    group: 0,
                    instance,
                },
                raster: Raster {
                    size: [1; 2],
                    data: vec![0; 4],
                },
            }))
        };
        for (design, own) in [(5, 1), (6, 2), (5, 3), (7, 4), (7, 5)] {
            let shown = drawn.picture(vec![design], || {
                asked.push(own);
                // The third design cannot be drawn, and nobody tries again.
                picture(own).filter(|_| design != 7)
            });
            let shown = shown.map(|texture| texture.key.instance);
            assert_eq!(shown, [Some(1), Some(2), None][usize::from(design - 5)]);
        }
        assert_eq!(asked, [1, 2, 4]);
    }

    #[test]
    fn model_preserves_legacy_envelopes_and_local_reference_order() {
        let mut bytes: Vec<_> = [7u32, 0x80, 3]
            .into_iter()
            .flat_map(u32::to_le_bytes)
            .collect();
        bytes.extend([1, 2, 3]);
        let body = bytes.clone();
        bytes.push(2);
        for instance in [2u64, 1u64] {
            bytes.extend(instance.to_le_bytes());
            bytes.extend(8u32.to_le_bytes());
            bytes.extend(types::DDS.to_le_bytes());
        }
        let (encoded, keys) = inline_design(&bytes).unwrap();
        assert_eq!(encoded, body);
        assert_eq!(keys.iter().map(|k| k.instance).collect::<Vec<_>>(), [2, 1]);
        bytes.pop();
        assert!(inline_design(&bytes).is_err());
    }

    #[test]
    fn edited_model_subsort_and_complate_survive_index_remapping() {
        let xml:Vec<_> = r#"<preset><complate name="Body"><value key="Color" value="0,0,1,1"/></complate></preset>"#.encode_utf16().collect();
        let encoded = objd::encode_design_resource(&xml, 128).unwrap();
        let (body, keys) = inline_design(&encoded).unwrap();
        assert_eq!(body[4..8], 128u32.to_le_bytes());
        let decoded = objd::inline_design_xml(&body[12..], &keys).unwrap();
        assert!(objd::design_presets_equal(Some(&xml), Some(&decoded)));
    }
}
