//! Copy a closed set of local resources into a content bin. Allocate all
//! replacement keys first so forward references, duplicate dependencies
//! and cycles through inventories resolve to the same destination.

use super::{
    bins::{self, Entries},
    directory::Directory,
    export_bin, household, inventory, remap,
};
use oh_dbpf::{Package, Tgi};
use std::{
    collections::{BTreeMap, BTreeSet},
    ffi::OsString,
    sync::{Arc, Mutex, PoisonError},
};

pub(super) static TRAVEL: Mutex<Entries> = Mutex::new(BTreeMap::new());

pub(super) enum Source<'a> {
    Library(&'a Package),
    Memory(&'a Entries),
}

impl Source<'_> {
    pub(super) fn get(&self, key: Tgi) -> Option<Arc<[u8]>> {
        match self {
            Self::Library(package) => {
                let entry = package
                    .entries()
                    .iter()
                    .find(|e| e.tgi == key && e.has_stream())?;
                Some(Arc::from(package.read(entry).ok()?.into_owned()))
            }
            Self::Memory(items) => items.get(&key).cloned(),
        }
    }
    pub(super) fn keys(&self) -> Vec<Tgi> {
        match self {
            Self::Library(package) => package
                .entries()
                .iter()
                .filter(|e| e.has_stream())
                .map(|e| e.tgi)
                .collect(),
            Self::Memory(items) => items.keys().copied().collect(),
        }
    }
}

pub(super) fn relocate(
    source: &Source<'_>,
    keys: impl IntoIterator<Item = Tgi>,
    out: &mut Entries,
) -> Option<BTreeMap<Tgi, Tgi>> {
    relocate_inner(source, keys, out, false)
}

pub(super) fn script_keys(
    source: &Source<'_>,
    keys: impl IntoIterator<Item = Tgi>,
    out: &mut Entries,
) -> Option<BTreeMap<Tgi, Tgi>> {
    relocate_inner(source, keys, out, true)
}

fn relocate_inner(
    source: &Source<'_>,
    keys: impl IntoIterator<Item = Tgi>,
    out: &mut Entries,
    preserve: bool,
) -> Option<BTreeMap<Tgi, Tgi>> {
    let mut reserved = bins::scratch()
        .records
        .keys()
        .copied()
        .collect::<BTreeSet<_>>();
    reserved.extend(out.keys().copied());
    let mut pending: Vec<_> = keys.into_iter().collect();
    let mut remapped = BTreeMap::new();
    let mut data = BTreeMap::new();
    while let Some(old) = pending.pop() {
        if old.type_id == 0 || remapped.contains_key(&old) {
            continue;
        }
        let key = if preserve
            && !reserved.contains(&old)
            && !crate::save_resource_scope::contains(&old)
            && !crate::resources::player_vfs().is_ok_and(|v| v.get(&old).is_some())
        {
            old
        } else {
            remap::fresh(old, |key| reserved.contains(key))?
        };
        remapped.insert(old, key);
        reserved.insert(key);
        if let Some(bytes) = source.get(old) {
            if old.type_id == household::INVENTORY {
                pending.extend(inventory::dependencies(&bytes)?)
            }
            data.insert(key, bytes.to_vec());
        }
    }
    for (key, mut bytes) in data {
        if key.type_id == household::INVENTORY {
            inventory::rekey(&mut bytes, &remapped)?;
        } else {
            remap::replace_table(key.type_id, &mut bytes, &remapped)?;
        }
        out.insert(key, bytes.into());
    }
    Some(remapped)
}

pub(super) fn copy_directory(
    source: &Source<'_>,
    key: Tgi,
    id: u64,
    out: &mut Entries,
) -> Option<()> {
    let mut table = Directory::read(&source.get(key)?)?;
    let map = relocate(source, table.owned(), out)?;
    for k in &mut table.keys {
        if let Some(&new) = map.get(k) {
            *k = new
        }
    }
    out.insert(
        Tgi {
            instance: id,
            ..key
        },
        table.encode()?.into(),
    );
    Some(())
}

pub(super) fn fresh_id() -> Option<u64> {
    let value = super::generate_guid();
    (value != 0).then_some(value)
}

pub(super) fn copy_record(
    source: &Source<'_>,
    original: u64,
    id: u64,
    out: &mut Entries,
) -> Option<()> {
    let old = household::household(original);
    let data = source.get(old)?;
    copy_directory(source, household::directory(original), id, out)?;
    out.insert(household::household(id), data);
    for key in household::images(original) {
        if let Some(bytes) = source.get(key) {
            out.insert(
                Tgi {
                    instance: id,
                    ..key
                },
                bytes,
            );
        }
    }
    Some(())
}

fn import(source: Source<'_>) -> Option<u64> {
    let key = source
        .keys()
        .into_iter()
        .find(|k| k.type_id == household::HOUSEHOLD)?;
    let id = fresh_id()?;
    let mut out = Entries::new();
    copy_record(&source, key.instance, id, &mut out)?;
    bins::scratch().records.extend(out);
    Some(id)
}
pub(crate) fn from_library(name: Option<OsString>) -> u64 {
    name.and_then(|v| export_bin::package(&v))
        .and_then(|package| import(Source::Library(&package)))
        .unwrap_or(0)
}
pub(crate) fn from_travel() -> u64 {
    let records = TRAVEL
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone();
    import(Source::Memory(&records)).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn copy_moves_only_members_of_the_selected_family() {
        let mut src = Entries::new();
        src.insert(household::household(10), Arc::from([2, 0, 0, 0, 5]));
        src.insert(household::household(16), Arc::from([1, 0, 0, 0, 8]));
        src.insert(
            household::directory(10),
            Directory::default().encode().unwrap().into(),
        );
        let mut out = Entries::new();
        copy_record(&Source::Memory(&src), 10, 54, &mut out).unwrap();
        assert_eq!(out.len(), 2);
        assert_eq!(&*out[&household::household(54)], &[2, 0, 0, 0, 5]);
        assert!(src.contains_key(&household::household(10)));
    }
}
