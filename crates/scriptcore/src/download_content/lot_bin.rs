//! Copy a lot together with all its indexed local resources. The shared
//! instance identifies the lot, optional household, layers and pictures.
//! Exporting a lot preserves the original scratch content until deletion.

mod block;
#[cfg(test)]
mod design_tests;
mod fit;
mod header;
mod layers;
mod place;
mod store;
use super::{
    bins::{self, Entries},
    directory::Directory,
    disk, export_bin, household, inventory, objects,
    relocate::{self, Source},
    sim_storage,
};
use block::{key, Block, KEYS, OBJECTS, SCRIPT};
use oh_dbpf::{PackageWriter, Tgi};
use oh_formats::types::LDES as HEADER;
pub(crate) use place::place;
pub(super) use place::restore;
use std::{
    collections::BTreeSet,
    ffi::{c_void, OsStr, OsString},
    sync::PoisonError,
};
pub(crate) use store::layer as lot_layer;
pub(super) use store::save;
pub(crate) use store::store;

fn dependent(records: &Entries, id: u64) -> BTreeSet<Tgi> {
    let mut keys = BTreeSet::new();
    for key in [key(KEYS, id), household::directory(id)] {
        if let Some(table) = records.get(&key).and_then(|data| Directory::read(data)) {
            keys.extend(table.owned())
        }
    }
    if let Some(block) = records
        .get(&key(OBJECTS, id))
        .and_then(|data| Block::read(data, true))
    {
        keys.extend(block.local);
    }
    if let Some(block) = records
        .get(&key(SCRIPT, id))
        .and_then(|data| Block::read(data, false))
    {
        keys.extend(block.global.into_iter().filter(objects::local_key));
    }
    let mut pending = keys
        .iter()
        .copied()
        .filter(|k| k.type_id == household::INVENTORY)
        .collect::<Vec<_>>();
    while let Some(key) = pending.pop() {
        if let Some(nested) = records
            .get(&key)
            .and_then(|data| inventory::dependencies(data))
        {
            for k in nested {
                if keys.insert(k) && k.type_id == household::INVENTORY {
                    pending.push(k)
                }
            }
        }
    }
    keys
}

pub(crate) fn delete(id: u64) -> i8 {
    let mut bin = bins::scratch();
    if !bin.records.contains_key(&key(HEADER, id)) {
        return 0;
    }
    let remove = dependent(&bin.records, id);
    bin.records
        .retain(|k, _| k.instance != id && !remove.contains(k));
    1
}

pub(super) fn snapshot(id: u64, new_id: u64) -> Option<Entries> {
    let (mut out, dependencies) = {
        let bin = bins::scratch();
        if !bin.records.contains_key(&key(HEADER, id))
            && !bin.records.contains_key(&household::household(id))
        {
            return None;
        }
        let mut out = Entries::new();
        for (&k, bytes) in &bin.records {
            if k.instance == id {
                out.insert(
                    Tgi {
                        instance: new_id,
                        ..k
                    },
                    bytes.clone(),
                );
            }
        }
        let keys = dependent(&bin.records, id);
        for k in &keys {
            if let Some(bytes) = bin.records.get(k) {
                out.insert(*k, bytes.clone());
            }
        }
        (out, keys)
    };
    for k in dependencies {
        if k.type_id != 0 && !out.contains_key(&k) {
            if let Some(bytes) = sim_storage::resource(&k) {
                out.insert(k, bytes.into());
            }
        }
    }
    Some(out)
}

pub(crate) fn travel(id: u64) {
    let records = snapshot(id, 0).unwrap_or_default();
    *relocate::TRAVEL
        .lock()
        .unwrap_or_else(PoisonError::into_inner) = records;
}

pub(super) fn package(records: Entries) -> Option<Vec<u8>> {
    let mut db = PackageWriter::new();
    for (k, data) in records {
        db.add(k, &data, true).ok()?;
    }
    db.finish().ok()
}

/// The number and the package name of an export. A number whose package
/// already lies in the library is passed over: with a fixed random seed the
/// numbers start again in every process.
fn unused_name(
    mut next: impl FnMut() -> Option<u64>,
    taken: impl Fn(&OsStr) -> bool,
) -> Option<(u64, String)> {
    loop {
        let id = next()?;
        let name = format!("ebf_0x{id:016x}.package");
        if !taken(OsStr::new(&name)) {
            return Some((id, name));
        }
    }
}

fn export(id: u64) -> Option<*mut c_void> {
    let (new_id, name) = unused_name(relocate::fresh_id, |name| {
        export_bin::package(name).is_some()
    })?;
    let name_os = OsStr::new(&name);
    let bytes = package(snapshot(id, new_id)?)?;
    disk::write("Library", name_os, &bytes).ok()?;
    export_bin::refresh();
    let units: Vec<_> = name.encode_utf16().collect();
    crate::resources::task_string(&units, 0u16)
        .ok()
        .map(|p| p.cast())
}

pub(crate) fn to_library(id: u64) -> *mut c_void {
    export(id).unwrap_or(std::ptr::null_mut())
}

fn import(name: OsString) -> Option<(u64, u64)> {
    let package = export_bin::package(&name)?;
    let source = Source::library(&package);
    let files = source.keys();
    let old = files.iter().find(|k| k.type_id == HEADER)?.instance;
    let id = relocate::fresh_id()?;
    let mut out = Entries::new();
    for k in files {
        if k.instance != old || matches!(k.type_id, KEYS | OBJECTS | SCRIPT) {
            continue;
        }
        out.insert(Tgi { instance: id, ..k }, source.get(k)?);
    }
    relocate::copy_directory(&source, key(KEYS, old), id, &mut out)?;
    let object = source.get(key(OBJECTS, old))?;
    let mut block = Block::read(&object, true)?;
    let remap = relocate::relocate(&source, block.local.iter().copied(), &mut out)?;
    for k in &mut block.local {
        if let Some(&value) = remap.get(k) {
            *k = value
        }
    }
    out.insert(key(OBJECTS, id), block.encode(true)?.into());
    if source.get(household::directory(old)).is_some() {
        relocate::copy_directory(&source, household::directory(old), id, &mut out)?;
    }
    if let Some(bytes) = source.get(key(SCRIPT, old)) {
        let mut script = Block::read(&bytes, false)?;
        let local = script.global.iter().copied().filter(objects::local_key);
        let remap = relocate::script_keys(&source, local, &mut out)?;
        for k in &mut script.global {
            if let Some(&value) = remap.get(k) {
                *k = value
            }
        }
        out.insert(key(SCRIPT, id), script.encode(false)?.into());
    }
    bins::scratch().records.extend(out);
    Some((id, old))
}

/// # Safety
/// The second argument is the managed out parameter for the old content ID.
pub(crate) unsafe fn from_library(name: Option<OsString>, old: *mut c_void) -> u64 {
    if old.is_null() {
        return 0;
    }
    let (new, value) = name.and_then(import).unwrap_or_default();
    // SAFETY: The managed out reference is live until this call returns.
    unsafe { old.cast::<u64>().write_unaligned(value) }
    new
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_export_passes_over_the_names_the_library_holds() {
        let mut ids = [5, 6, 7].into_iter();
        let held = [
            "ebf_0x0000000000000005.package",
            "ebf_0x0000000000000006.package",
        ];
        let taken = |name: &OsStr| held.iter().any(|held| name == *held);
        assert_eq!(
            unused_name(|| ids.next(), taken),
            Some((7, "ebf_0x0000000000000007.package".to_owned()))
        );
        assert_eq!(unused_name(|| ids.next(), taken), None);
    }
}
