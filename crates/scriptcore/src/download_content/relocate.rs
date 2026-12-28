//! Copy a closed set of local resources into a content bin. Allocate all
//! replacement keys first so forward references, duplicate dependencies
//! and cycles through inventories resolve to the same destination.

use super::{
    bins::{self, Entries},
    directory::Directory,
    export_bin, household, inventory, remap,
};
use oh_dbpf::{IndexEntry, Package, Tgi};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    ffi::OsString,
    sync::{Arc, Mutex, PoisonError},
};

pub(super) static TRAVEL: Mutex<Entries> = Mutex::new(BTreeMap::new());

pub(super) enum Source<'a> {
    Library(&'a Package, HashMap<Tgi, &'a IndexEntry>),
    Memory(&'a Entries),
}

impl<'a> Source<'a> {
    /// Notes where each key of `package` lies. An import asks for almost all
    /// of its many thousand resources one by one.
    pub(super) fn library(package: &'a Package) -> Self {
        let mut streams = HashMap::with_capacity(package.entries().len());
        for entry in package.entries().iter().filter(|e| e.has_stream()) {
            // Of two streams under one key the first counts.
            streams.entry(entry.tgi).or_insert(entry);
        }
        Self::Library(package, streams)
    }

    pub(super) fn get(&self, key: Tgi) -> Option<Arc<[u8]>> {
        match self {
            Self::Library(package, streams) => {
                let bytes = package.read(streams.get(&key)?).ok()?;
                Some(Arc::from(bytes))
            }
            Self::Memory(items) => items.get(&key).cloned(),
        }
    }
    pub(super) fn keys(&self) -> Vec<Tgi> {
        match self {
            Self::Library(package, _) => package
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
    let mut installed = None;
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
            let installed = installed.get_or_insert_with(remap::installed_keys);
            remap::fresh_beside(old, installed, |key| reserved.contains(key))?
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
        .and_then(|package| import(Source::library(&package)))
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

    /// An edited package keeps a key whose stream it took away.
    #[test]
    fn a_package_answers_only_for_keys_with_a_stream() {
        let key = |instance| Tgi {
            type_id: 11,
            group: 0,
            instance,
        };
        let mut writer = oh_dbpf::PackageWriter::new();
        writer.add(key(1), b"one", false).unwrap();
        writer.add(key(2), b"two", true).unwrap();
        let package = Package::from_bytes(writer.finish().unwrap()).unwrap();
        let package = package
            .with_overlay([(key(1), None), (key(3), Some(b"three".to_vec()))])
            .unwrap();
        let source = Source::library(&package);
        assert_eq!(source.get(key(1)), None);
        assert_eq!(source.get(key(2)).as_deref(), Some(&b"two"[..]));
        assert_eq!(source.get(key(3)).as_deref(), Some(&b"three"[..]));
        assert_eq!(source.get(key(4)), None);
        assert_eq!(source.keys(), [key(2), key(3)]);
    }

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
