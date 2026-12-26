//! The designer, CAS and Build/Buy address the same ordered list by
//! different handles. Only the embedded portion can be cached between edits.
use super::{presets::List, resources, Tgi};
use crate::{design, object_factory, resources::user_presets};
use oh_assets::cas_catalog;
use oh_formats::{casp, catalog_wall::FINISH_TYPE, objd, types};
use std::{
    borrow::Cow,
    ffi::c_void,
    ptr::null_mut,
    sync::{Arc, Mutex, OnceLock},
};

pub(crate) mod arrays;
mod thumbnails;
pub(crate) use thumbnails::{
    channel, create_thumbnail, reset_thumbnails, set_compositor, shared_compositor_valid, thumbnail,
};

const CURRENT: u32 = u32::MAX;
const ORIGINAL: u32 = u32::MAX - 1;

struct Catalog {
    key: Tgi,
    ids: Vec<u32>,
    finish: Option<objd::FinishProduct>,
    data: Cow<'static, [u8]>,
    xml: OnceLock<Vec<objd::PresetXml>>,
}

impl Catalog {
    fn read(key: Tgi, data: Cow<'static, [u8]>) -> Option<Self> {
        let (ids, finish) = if key.type_id == types::CASP {
            let part = cas_catalog::load(resources::player_vfs().ok()?, key, &data).ok()?;
            (part.presets.iter().map(|p| p.marker).collect(), None)
        } else {
            let object = match key.type_id {
                types::OBJD => objd::catalog_entry(&data),
                FINISH_TYPE => objd::finish_product(&data),
                kind => objd::build::product(kind, &data),
            }
            .ok()?;
            (object.preset_ids, object.finish)
        };
        Some(Self {
            key,
            ids,
            finish,
            data,
            xml: OnceLock::new(),
        })
    }

    fn rows(&self) -> List<'_> {
        List::from_ids(self.key, &self.ids, self.finish.as_ref())
    }

    fn embedded(&self) -> Option<Vec<objd::PresetXml>> {
        Some(match self.key.type_id {
            types::CASP => casp::parse(&self.data)
                .ok()?
                .presets
                .into_iter()
                .map(|p| (p.marker, Some(objd::material_xml(p.xml_utf16le))))
                .collect(),
            types::OBJD => objd::object_presets_xml(&self.data).ok()?,
            FINISH_TYPE => objd::finish_presets_xml(&self.data).ok()?,
            kind => objd::build::presets_xml(kind, &self.data).ok()?,
        })
    }

    fn xml(&self, index: usize) -> Option<Vec<u16>> {
        if index >= self.ids.len() {
            return self.rows().user_xml(index);
        }
        let rows = self.xml.get_or_init(|| self.embedded().unwrap_or_default());
        rows.get(index)?.1.clone()
    }

    fn is_user(&self, index: u32) -> bool {
        index as usize >= self.ids.len()
            && (self.key.type_id != types::CASP || index < self.rows().query(17, 0))
    }
}

fn catalog(key: Tgi) -> Option<Arc<Catalog>> {
    // Only the most recent product stays resident. Visiting catalogs by key
    // must not retain every XML document opened in a long session.
    static LAST: Mutex<Option<Arc<Catalog>>> = Mutex::new(None);
    if key.type_id != types::CASP && objd::build::preset_section(key.type_id).is_none() {
        return None;
    }
    if let Some(hit) = LAST.lock().ok()?.as_ref().filter(|c| c.key == key) {
        return Some(Arc::clone(hit));
    }
    let read = |k| {
        if let Some(data) = object_factory::catalog_resource(k)? {
            Ok(Some(data))
        } else {
            resources::find_installed_resource(k)
        }
    };
    let result = if key.type_id == types::OBJD {
        super::find_product(key, |k| Ok(read(k)?.map(|data| (k, data)))).ok()??
    } else {
        (key, read(key).ok()??)
    };
    let entry = Arc::new(Catalog::read(result.0, result.1)?);
    *LAST.lock().ok()? = Some(Arc::clone(&entry));
    Some(entry)
}

fn selected() -> Option<Arc<Catalog>> {
    catalog(design::preset_target()?.0)
}

pub(crate) fn count() -> u32 {
    selected().map_or(0, |c| c.rows().query(17, 0))
}

pub(crate) fn default_id() -> u32 {
    selected()
        .and_then(|c| c.ids.first().copied())
        .unwrap_or(u32::MAX)
}

pub(crate) fn id(index: u32) -> u32 {
    selected().map_or(u32::MAX, |c| c.rows().query(20, index))
}

pub(crate) fn index(id: u32) -> u32 {
    selected().map_or(u32::MAX, |c| c.rows().query(19, id))
}

pub(crate) fn index_for(key: Tgi, id: u32) -> u32 {
    catalog(key).map_or(u32::MAX, |c| c.rows().query(19, id))
}

/// Resolve an unpacked ID for a collection item without changing the editor.
pub(crate) fn xml_for(key: Tgi, id: u32) -> Option<Vec<u16>> {
    let product = catalog(key)?;
    product.xml(product.rows().index(id)?)
}

pub(crate) fn category(index: u32) -> u32 {
    selected().map_or(0, |c| c.rows().query(21, index))
}

pub(crate) fn category_for(key: Tgi, index: u32) -> u32 {
    let missing = if key.type_id == types::CASP {
        u32::MAX
    } else {
        0
    };
    catalog(key).map_or(missing, |c| c.rows().query(21, index))
}

pub(crate) fn subsort(index: u32) -> u32 {
    let Some((key, _, material)) = design::preset_target() else {
        return 0;
    };
    if key.type_id != FINISH_TYPE {
        return 0;
    }
    if index == CURRENT {
        return design::material_subsort(material).unwrap_or_default();
    }
    catalog(key).map_or(0, |c| c.rows().query(22, index))
}

pub(crate) fn is_user(index: u32) -> bool {
    selected().is_some_and(|c| c.is_user(index))
}

fn object_xml(guid: u64, original: bool) -> Option<Vec<u16>> {
    let key = design::object_key(guid)?;
    if !original {
        if let Some(current) = design::object_preset(guid).filter(|s| !s.is_empty()) {
            return Some(current);
        }
    }
    let source = Tgi {
        type_id: types::XML,
        ..key
    };
    let bytes = object_factory::saved_or_catalog(source).ok()??;
    let text = resources::decode_xml_text(&bytes).ok()?;
    let text = text.split('\0').next()?.trim_start_matches('\u{feff}');
    if text.is_empty() {
        return None;
    }
    let xml: Vec<_> = text.encode_utf16().flat_map(u16::to_le_bytes).collect();
    let xml = objd::material_xml(&xml);
    if !original {
        design::set_object_preset(guid, Some(xml.clone()));
    }
    Some(xml)
}

fn selected_xml(index: u32) -> Option<Vec<u16>> {
    let (key, guid, material) = design::preset_target()?;
    if matches!(index, CURRENT | ORIGINAL) {
        let special = if matches!(key.type_id, FINISH_TYPE | objd::build::FENCE) {
            design::material_xml(material)
        } else if guid != 0 {
            object_xml(guid, index == ORIGINAL)
        } else {
            return None;
        };
        return special.or_else(|| catalog(key)?.xml(0));
    }
    catalog(key)?.xml(index as usize)
}

fn string(units: Option<Vec<u16>>) -> *mut c_void {
    units
        .and_then(|s| resources::task_string(&s, 0u16).ok())
        .map_or(null_mut(), |p| p.cast())
}

pub(crate) fn preset(index: u32) -> *mut c_void {
    string(selected_xml(index))
}

pub(crate) fn object_preset(guid: u64) -> *mut c_void {
    string(object_xml(guid, false))
}

pub(crate) fn build_buy_preset(kind: u32, point: [u8; 12]) -> *mut c_void {
    string(design::build_buy_preset(kind, point).filter(|s| !s.is_empty()))
}

pub(crate) fn add(xml: Option<Vec<u16>>, subsort: u32) -> u32 {
    let Some((key, _, material)) = design::preset_target() else {
        return u32::MAX;
    };
    let (Some(catalog), Some(xml)) = (catalog(key), xml) else {
        return u32::MAX;
    };
    let Some((_, slot)) = user_presets::append(catalog.key, xml, 4, subsort) else {
        return u32::MAX;
    };
    reset_thumbnails();
    if key.type_id == FINISH_TYPE
        && material.type_id != 0
        && design::set_material_subsort(material, subsort)
    {
        return 0;
    }
    (catalog.ids.len() as u32).saturating_add(slot)
}

pub(crate) fn remove(id: u32) -> bool {
    if !selected().is_some_and(|c| user_presets::remove(c.key, id)) {
        return false;
    }
    reset_thumbnails();
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn null_and_missing_selections_have_distinct_return_types() {
        assert!(string(None).is_null());
        let key = resources::managed_key([0; 16]);
        assert_eq!(category_for(key, 0), 0);
        assert_eq!(index_for(key, 0), u32::MAX);
    }

    #[test]
    fn catalog_presets_start_the_user_range_after_the_last_embedded_id() {
        let catalog = Catalog {
            key: Tgi {
                type_id: types::OBJD,
                group: 0,
                instance: 4,
            },
            ids: vec![30, 0x800003, 16],
            finish: None,
            data: Cow::Borrowed(&[]),
            xml: OnceLock::new(),
        };
        assert!(!catalog.is_user(2));
        assert!(catalog.is_user(3));
        assert!(catalog.is_user(u32::MAX));
        assert!(catalog.xml(1).is_none());
    }
}
