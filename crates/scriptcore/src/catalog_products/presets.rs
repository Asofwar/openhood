//! Installed product presets precede the optional object section in the
//! user's design record. A preset id is not its current list index.
use super::{objd, record_unimplemented, resolve, Tgi};
use crate::resources::user_presets::{self, Preset};
use std::{ffi::c_void, ptr};

const USER_ID: u32 = 0x0080_0000;

pub(super) struct List<'a> {
    embedded: &'a [u32],
    user: &'a [Preset],
}

impl<'a> List<'a> {
    pub(super) fn new(key: Tgi, object: &'a objd::Object) -> Self {
        Self {
            embedded: &object.preset_ids,
            user: user_presets::for_object(key),
        }
    }

    fn ids(&self) -> impl Iterator<Item = u32> + '_ {
        self.embedded
            .iter()
            .copied()
            .chain(self.user.iter().map(|p| p.id))
    }

    fn index(&self, id: u32) -> Option<usize> {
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
                .unwrap_or(u32::MAX),
            21 => user().map_or(0, |p| p.content_type),
            _ => unreachable!(),
        }
    }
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
    let bytes = crate::resources::read_installed_resource(product.key)?;
    Ok(objd::object_preset_xml(&bytes, index)?)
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
        crate::slots::allocate_words(&rows.ids().collect::<Vec<_>>())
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
    fn order_preserves_duplicates_and_lookup_requires_a_user_id_bit() {
        let item = |id| Preset {
            id,
            xml: Vec::new(),
            content_type: 7,
        };
        let user = [item(1), item(USER_ID | 3), item(USER_ID | 4)];
        let rows = List {
            embedded: &[12, USER_ID | 3],
            user: &user,
        };
        assert_eq!(
            rows.ids().collect::<Vec<_>>(),
            [12, USER_ID | 3, 1, USER_ID | 3, USER_ID | 4]
        );
        assert_eq!(select_index(&rows, 0x0900_0000), Some(0));
        assert_eq!(select_index(&rows, 0x09ff_ffff), Some(0));
        assert_eq!(select_index(&rows, 0x0980_0004), Some(4));
        let no_default = List {
            embedded: &[],
            user: &user,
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
