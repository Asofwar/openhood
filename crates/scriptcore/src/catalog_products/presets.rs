//! Installed product presets precede the optional object section in the
//! user's design record. A preset id is not its current list index.
use super::{objd, record_unimplemented, resolve, Tgi};
use crate::resources::user_presets::{self, Preset};
use std::{borrow::Cow, ffi::c_void, ptr, sync::Arc};

const USER_ID: u32 = 0x0080_0000;

pub(super) struct List<'a> {
    embedded: &'a [u32],
    finish: Option<&'a objd::FinishProduct>,
    object_ids: bool,
    user: Arc<[Preset]>,
}

impl<'a> List<'a> {
    pub(super) fn new(key: Tgi, object: &'a objd::Object) -> Self {
        Self::from_ids(key, &object.preset_ids, object.finish.as_ref())
    }

    pub(super) fn from_ids(
        key: Tgi,
        embedded: &'a [u32],
        finish: Option<&'a objd::FinishProduct>,
    ) -> Self {
        Self {
            embedded,
            finish,
            user: user_presets::for_product(key),
            object_ids: key.type_id == oh_formats::types::OBJD,
        }
    }

    pub(super) fn user_xml(&self, index: usize) -> Option<Vec<u16>> {
        let row = self.user.get(index.checked_sub(self.embedded.len())?)?;
        Some(row.xml.clone())
    }

    pub(super) fn ids(&self) -> impl Iterator<Item = u32> + '_ {
        self.embedded
            .iter()
            .copied()
            .chain(self.user.iter().map(|p| p.id))
    }

    pub(super) fn index(&self, id: u32) -> Option<usize> {
        if !self.object_ids && id & USER_ID != 0 {
            return self
                .user
                .iter()
                .position(|p| p.id == id)
                .map(|i| self.embedded.len() + i);
        }
        self.embedded
            .iter()
            .position(|&value| value == id)
            .or_else(|| {
                if id & USER_ID == 0 {
                    return None;
                }
                self.user
                    .iter()
                    .position(|p| p.id == id)
                    .map(|i| self.embedded.len() + i)
            })
    }

    pub(super) fn query(&self, op: u32, input: u32) -> u32 {
        let i = input as usize;
        let user = || self.user.get(i.checked_sub(self.embedded.len())?);
        match op {
            17 => (self.embedded.len() + self.user.len()) as u32,
            18 => u32::from(!self.user.is_empty()),
            19 => self.index(input).map_or(u32::MAX, |i| i as u32),
            20 => self
                .embedded
                .get(i)
                .copied()
                .or_else(|| user().map(|p| p.id))
                .unwrap_or(if !self.object_ids { 0 } else { u32::MAX }),
            21 => user().map_or(0, |p| p.content_type),
            22 => self.finish.map_or(0, |f| {
                f.presets
                    .get(i)
                    .map(|p| p.subsort)
                    .or_else(|| user().map(|p| p.subsort))
                    .unwrap_or(0)
            }),
            _ => unreachable!(),
        }
    }
}

/// Resynchronise from the current unshifted position. Only the comparison
/// after the mismatch uses the new offset. Matching units keep that shift.
fn distance(left: &[u16], right: &[u16]) -> usize {
    let (mut a, mut b) = (0, 0);
    let mut matches = 0;
    for i in 0..left.len().min(right.len()) {
        let (Some(l), Some(r)) = (left.get(i + a), right.get(i + b)) else {
            break;
        };
        if l == r {
            matches += 1;
            continue;
        }
        (a, b) = (0, 0);
        for j in 0..64 {
            if left.get(i + j) == Some(&right[i]) {
                a = j;
                break;
            }
            if right.get(i + j) == Some(&left[i]) {
                b = j;
                break;
            }
        }
    }
    left.len() + right.len() - 2 * matches
}

fn choose<'a>(input: &[u16], nearest: bool, rows: impl Iterator<Item = (u32, &'a [u16])>) -> u32 {
    let mut best = (usize::MAX, u32::MAX);
    for (id, xml) in rows {
        if xml == input {
            return id;
        }
        if nearest {
            let score = distance(xml, input);
            if score < best.0 {
                best = (score, id);
            }
        }
    }
    best.1
}

fn source_key(value: &[u16]) -> Option<Tgi> {
    if value.is_empty() || value[0] == u16::from(b'<') {
        return None;
    }
    let text = String::from_utf16(value).ok()?;
    if text.split(':').count() != 3 {
        return None;
    }
    objd::material_key(&text).filter(|tgi| tgi.type_id == 0x044a_e110)
}

fn match_xml(product: &super::Product, input: &[u16], nearest: bool) -> anyhow::Result<u32> {
    let units = if let Some(key) = source_key(input) {
        let Some(data) = crate::resources::find_installed_resource(key)? else {
            return Ok(u32::MAX);
        };
        objd::design_xml(&data)?
    } else {
        let data: Vec<_> = input.iter().flat_map(|u| u.to_le_bytes()).collect();
        let Ok(xml) = objd::design_xml(&data) else {
            return Ok(u32::MAX);
        };
        xml
    };
    let list = List::new(product.key, &product.object);
    let embedded = if list.embedded.is_empty() {
        Vec::new()
    } else {
        let stored = crate::resources::read_installed_resource(product.key);
        if product.object.finish.is_some() {
            objd::finish_presets_xml(&stored?)?
        } else if product.object.build.is_some() {
            objd::build::presets_xml(product.key.type_id, &stored?)?
        } else {
            // The package of a live product may be out of reach by now.
            stored
                .and_then(|data| Ok(objd::object_presets_xml(&data)?))
                .unwrap_or_else(|error| {
                    log_design(product.key, &error);
                    Vec::new()
                })
        }
    };
    let installed = embedded
        .iter()
        .filter_map(|(id, xml)| Some((*id, xml.as_deref()?)));
    let user = list.user.iter().map(|p| (p.id, p.xml.as_slice()));
    Ok(choose(&units, nearest, installed.chain(user)))
}

pub(crate) fn find(handle: u32, input: Option<Vec<u16>>, nearest: bool) -> u32 {
    let Some(input) = input else {
        return u32::MAX;
    };
    let Some(product) = super::PRODUCTS
        .lock()
        .ok()
        .and_then(|p| p.live.get(&handle).cloned())
    else {
        return u32::MAX;
    };
    match_xml(&product, &input, nearest).unwrap_or_else(|_| {
        record_unimplemented("UserToolUtils_GetPresetIdFromProductAndStringImpl");
        u32::MAX
    })
}

fn select_index(list: &List<'_>, packed: u32) -> Option<usize> {
    match packed & 0x00ff_ffff {
        0 | 0x00ff_ffff => (!list.embedded.is_empty()).then_some(0),
        id => list.index(id),
    }
}

fn xml(type_id: u32, instance: u64, packed: u32) -> anyhow::Result<Option<Vec<u16>>> {
    let Some(product) = resolve(Tgi {
        type_id,
        instance,
        group: packed & 0xff00_0000,
    })?
    else {
        return Ok(None);
    };
    let list = List::new(product.key, &product.object);
    let Some(index) = select_index(&list, packed) else {
        return Ok(None);
    };
    if let Some(i) = index.checked_sub(list.embedded.len()) {
        return Ok(list.user.get(i).map(|p| p.xml.clone()));
    }
    let stored = crate::resources::read_installed_resource(product.key);
    Ok(embedded_xml(product.key, stored, index))
}

/// A record that is whole may hold a damaged design, and the package of a
/// record may be out of reach by now: the design is then empty.
pub(super) fn embedded_xml(
    key: Tgi,
    stored: anyhow::Result<Cow<'_, [u8]>>,
    index: usize,
) -> Option<Vec<u16>> {
    stored
        .and_then(|bytes| Ok(objd::object_preset_xml(&bytes, index)?))
        .unwrap_or_else(|error| {
            log_design(key, &error);
            None
        })
}

fn log_design(key: Tgi, error: &anyhow::Error) {
    oh_vfs::log_once(format!(
        "CATALOG_DESIGN_UNREADABLE key={key} error={error:#}"
    ));
}

pub(crate) fn get_string(type_id: u32, instance: u64, packed: u32) -> *mut c_void {
    let units = xml(type_id, instance, packed)
        .unwrap_or_else(|_| {
            record_unimplemented("UserToolUtils_GetPresetStringImpl");
            None
        })
        .unwrap_or_default();
    crate::resources::task_string(&units, 0u16).map_or(ptr::null_mut(), |v| v.cast())
}

pub(crate) fn ids(type_id: u32, instance: u64, group: u32) -> *mut c_void {
    ids_to(type_id, instance, group, super::lists::Output::Mono)
}

pub(crate) fn ids_to(
    type_id: u32,
    instance: u64,
    group: u32,
    encoding: super::lists::Output,
) -> *mut c_void {
    let product = resolve(Tgi {
        type_id,
        instance,
        group,
    });
    let output = product.and_then(|product| {
        let Some(product) = product else {
            return Ok(ptr::null_mut());
        };
        let rows = List::new(product.key, &product.object);
        let ids: Vec<_> = rows.ids().collect();
        if ids.is_empty() {
            return Ok(ptr::null_mut());
        }
        encoding.encode(&ids)
    });
    output.unwrap_or_else(|_| {
        record_unimplemented("UserToolUtils_GetObjectProductPresetIdListImpl");
        ptr::null_mut()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_precedes_nearest_and_nearest_keeps_the_first_minimum() {
        let data: [(u32, &[u16]); 3] = [(33, &[1u16, 3][..]), (2, &[1, 4]), (97, &[1, 4])];
        assert_eq!(choose(&[1, 4], true, data.into_iter()), 2);
        assert_eq!(choose(&[1, 5], false, data.into_iter()), u32::MAX);
        assert_eq!(choose(&[1, 5], true, data.into_iter()), 33);
        assert_eq!(distance(&[8, 1, 2, 3], &[1, 2, 3]), 3);
        assert_eq!(distance(&[1, 2, 3], &[]), 3);
        let key = |text: &str| source_key(&text.encode_utf16().collect::<Vec<_>>());
        assert_eq!(key("044AE110:1:B").unwrap().instance, 11);
        assert_eq!(key("key:044AE110:1:B"), None);
        assert_eq!(key("319E4F1D:1:B"), None);
    }

    #[test]
    fn order_preserves_duplicates_and_lookup_requires_a_user_id_bit() {
        let item = |id| Preset {
            id,
            xml: Vec::new(),
            content_type: 7,
            subsort: 0,
        };
        let user = [item(1), item(USER_ID | 3), item(USER_ID | 4)];
        let rows = List {
            object_ids: true,
            finish: None,
            embedded: &[12, USER_ID | 3],
            user: Arc::from(user),
        };
        assert_eq!(
            rows.ids().collect::<Vec<_>>(),
            [12, USER_ID | 3, 1, USER_ID | 3, USER_ID | 4]
        );
        assert_eq!(select_index(&rows, 0x0900_0000), Some(0));
        assert_eq!(select_index(&rows, 0x09ff_ffff), Some(0));
        assert_eq!(select_index(&rows, 0x0980_0004), Some(4));
        let no_default = List {
            object_ids: true,
            finish: None,
            embedded: &[],
            user: rows.user.clone(),
        };
        assert_eq!(select_index(&no_default, 0), None);
        assert_eq!(rows.query(17, 0), 5);
        assert_eq!(rows.query(18, 0), 1);
        assert_eq!(rows.query(19, 1), u32::MAX);
        assert_eq!(rows.query(19, USER_ID | 3), 1);
        assert_eq!(rows.query(19, USER_ID | 4), 4);
        assert_eq!(rows.query(20, 2), 1);
        assert_eq!(rows.query(20, 5), u32::MAX);
        assert_eq!(rows.query(21, 1), 0);
        assert_eq!(rows.query(21, 2), 7);
        assert_eq!(rows.query(21, u32::MAX), 0);
    }
}
