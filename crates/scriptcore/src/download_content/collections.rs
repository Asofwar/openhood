//! Build/buy collections from the mounted catalog and writable content layer.
//! See docs/scriptcore/UserToolCollections.md.

pub(crate) mod raw;

use super::{
    disk,
    source::{overlay, Reader},
};
use crate::{catalog_products::lists, resources, saved_native_reader::record_unimplemented};
use oh_dbpf::{Package, PackageWriter, Tgi};
use std::{
    collections::{BTreeMap, BTreeSet},
    ffi::{c_void, OsStr},
    ptr,
    sync::{
        atomic::{AtomicBool, Ordering},
        Mutex,
    },
};

pub(super) const COLLECTION: u32 = 0x0c07_456d;
const ORDER: Tgi = Tgi {
    type_id: 0x0c07_469f,
    group: 0,
    instance: 0x00c0_11ec,
};
const FOLDER: &str = "Collections/User";
const ORDER_FILE: &str = "collectionOrder.package";
const USER: u32 = 1;
const LIST: &str = "UserToolUtils_GetCollectionListImpl";
type Item = (Tgi, u32);

#[derive(Debug, PartialEq, Eq)]
struct Collection {
    name: Vec<u16>,
    flags: u32,
    icon: Tgi,
    items: Vec<Item>,
}

fn count(input: &mut Reader<'_>, size: usize) -> Option<usize> {
    let n = input.u32()? as usize;
    (input.0.len() == n.checked_mul(size)?).then_some(n)
}

fn read_keys(bytes: &[u8], presets: Vec<u32>) -> Option<Vec<Item>> {
    let mut input = Reader(bytes);
    if count(&mut input, 16)? != presets.len() {
        return None;
    }
    presets
        .into_iter()
        .map(|id| Some((input.key()?, id)))
        .collect()
}

fn read_order(bytes: &[u8]) -> Option<Vec<u64>> {
    let mut input = Reader(bytes);
    if input.u32()? != 1 {
        return None;
    }
    (0..count(&mut input, 8)?).map(|_| input.u64()).collect()
}

fn length(n: usize) -> std::io::Result<[u8; 4]> {
    Ok(u32::try_from(n)
        .map_err(|_| std::io::ErrorKind::InvalidData)?
        .to_le_bytes())
}

fn package(key: Tgi, body: &[u8]) -> anyhow::Result<Vec<u8>> {
    let mut writer = PackageWriter::new();
    writer.add(key, body, true)?;
    Ok(writer.finish()?)
}

fn file_name(id: u64) -> String {
    format!("coll_0x{id:016x}.package")
}

impl Collection {
    fn decode(bytes: &[u8]) -> Option<Self> {
        let mut input = Reader(bytes);
        if input.u32()? != 1 {
            return None;
        }
        let name = input.text()?;
        let flags = input.u32()?;
        let icon = input.key()?;
        let items = (0..count(&mut input, 20)?)
            .map(|_| Some((input.key()?, input.u32()?)))
            .collect::<Option<_>>()?;
        Some(Self {
            name,
            flags,
            icon,
            items,
        })
    }

    fn encode(&self) -> anyhow::Result<Vec<u8>> {
        let mut bytes = 1u32.to_le_bytes().to_vec();
        bytes.extend(length(self.name.len())?);
        bytes.extend(self.name.iter().flat_map(|unit| unit.to_le_bytes()));
        bytes.extend(self.flags.to_le_bytes());
        bytes.extend(resources::managed_key_bytes(Some(self.icon)));
        bytes.extend(length(self.items.len())?);
        for &(key, preset) in &self.items {
            bytes.extend(resources::managed_key_bytes(Some(key)));
            bytes.extend(preset.to_le_bytes());
        }
        Ok(bytes)
    }

    fn append(&self, id: u64, out: &mut Vec<u16>) {
        // Keep UTF-16 intact, including unmatched code units in user names.
        out.extend(format!("0x{id:016x}\u{1d}").encode_utf16());
        out.extend_from_slice(&self.name);
        out.extend(
            format!(
                "\u{1d}0x{:X}\u{1d}0x{:016x}\u{1d}0x{:X}\u{1d}{}\u{1d}",
                self.icon.type_id, self.icon.instance, self.icon.group, self.flags
            )
            .encode_utf16(),
        );
        // Version one has no separate description or room filter.
        out.extend_from_slice(&self.name);
        out.extend("\u{1d}0\u{1d}\u{19}".encode_utf16());
    }

    fn update(&mut self, add: bool, item: Item) {
        match (add, self.items.iter().position(|&row| row == item)) {
            (true, None) => self.items.push(item),
            (false, Some(index)) => {
                self.items.remove(index);
            }
            _ => {}
        }
    }

    fn reorder(&mut self, requested: Vec<Item>) {
        if self.items.len() == requested.len() {
            self.items = requested;
            return;
        }
        // A collection may include products absent from this installation.
        // Their positions must survive a reorder of only the visible subset.
        let selected: BTreeSet<_> = requested.iter().copied().collect();
        for (slot, item) in self
            .items
            .iter_mut()
            .filter(|old| selected.contains(&**old))
            .zip(requested)
        {
            *slot = item;
        }
    }
}

#[derive(Default)]
struct Library {
    records: BTreeMap<u64, Collection>,
    order: Vec<u64>,
    dirty: BTreeSet<u64>,
    order_dirty: bool,
}

impl Library {
    fn mount() -> Option<Self> {
        let vfs = resources::player_vfs().ok()?;
        let mut library = Self::default();
        for entry in vfs.iter_type(COLLECTION) {
            let id = entry.tgi().instance;
            if id == 0 || disk::removed(FOLDER, OsStr::new(&file_name(id))) {
                continue;
            }
            if let Some(record) = vfs.read(&entry).ok().and_then(|b| Collection::decode(&b)) {
                library.records.insert(id, record);
            }
        }
        // Installed collections can arrive after the read-only VFS mount.
        // Copy the keys before resolving any package through the registry.
        let installed = super::packages::REGISTRY
            .read()
            .ok()?
            .overlay
            .keys()
            .filter(|key| key.type_id == COLLECTION && key.instance != 0)
            .copied()
            .collect::<Vec<_>>();
        for key in installed {
            if disk::removed(FOLDER, OsStr::new(&file_name(key.instance))) {
                continue;
            }
            if let Some(record) = super::install::resource(key).and_then(|b| Collection::decode(&b))
            {
                library.records.insert(key.instance, record);
            }
        }
        if let Some(entries) = overlay().and_then(|root| std::fs::read_dir(root.join(FOLDER)).ok())
        {
            for entry in entries.flatten() {
                let name = entry.file_name();
                if !entry.file_type().is_ok_and(|t| t.is_file()) || disk::removed(FOLDER, &name) {
                    continue;
                }
                let Ok(package) = Package::open(entry.path()) else {
                    continue;
                };
                for row in package.entries() {
                    let id = row.tgi.instance;
                    if row.tgi.type_id != COLLECTION
                        || id == 0
                        || name != OsStr::new(&file_name(id))
                    {
                        continue;
                    }
                    if let Some(record) =
                        package.read(row).ok().and_then(|b| Collection::decode(&b))
                    {
                        library.records.insert(id, record);
                    }
                }
            }
        }

        let saved = disk::file("Collections", OsStr::new(ORDER_FILE))
            .and_then(|path| Package::open(path).ok())
            .and_then(|p| {
                let row = p.entries().iter().find(|e| e.tgi == ORDER)?;
                read_order(&p.read(row).ok()?)
            })
            .or_else(|| read_order(&vfs.read(&vfs.get(&ORDER)?).ok()?));
        library.order = saved.unwrap_or_default();
        library.order.retain(|id| library.records.contains_key(id));
        let listed: BTreeSet<_> = library.order.iter().copied().collect();
        library
            .order
            .extend(library.records.iter().filter_map(|(&id, row)| {
                (row.flags & USER != 0 && !listed.contains(&id)).then_some(id)
            }));
        Some(library)
    }

    fn describe(&self) -> Vec<u16> {
        let mut out = Vec::new();
        for mask in [0x10, 0x100] {
            for (&id, row) in &self.records {
                if row.flags & mask != 0 {
                    row.append(id, &mut out);
                }
            }
        }
        for &id in &self.order {
            if let Some(row) = self.records.get(&id).filter(|row| row.flags & USER != 0) {
                row.append(id, &mut out);
            }
        }
        out
    }

    fn insert(&mut self, id: u64, name: Vec<u16>, flags: u32, icon: Tgi) {
        self.records.insert(
            id,
            Collection {
                name,
                flags,
                icon,
                items: Vec::new(),
            },
        );
        self.order.insert(0, id);
        self.order_dirty = true;
        self.dirty.insert(id);
    }

    fn edit(&mut self, id: u64, change: impl FnOnce(&mut Collection)) -> bool {
        let Some(row) = self.records.get_mut(&id) else {
            return false;
        };
        change(row);
        self.dirty.insert(id);
        true
    }

    fn remove(&mut self, id: u64) {
        if self.records.remove(&id).is_some() {
            self.order.retain(|&v| v != id);
            self.dirty.insert(id);
            self.order_dirty = true;
        }
    }

    fn set_order(&mut self, mut ids: Vec<u64>) {
        if ids.is_empty() {
            return;
        }
        ids.retain(|id| {
            self.records
                .get(id)
                .is_some_and(|row| row.flags & USER != 0)
        });
        self.order = ids;
        self.order_dirty = true;
    }

    fn persist(&mut self) -> anyhow::Result<()> {
        // Write the order last. On an I/O failure keep the dirty IDs and retry
        // on the next edit instead of publishing an order with missing files.
        while let Some(&id) = self.dirty.first() {
            let filename = file_name(id);
            let file = OsStr::new(&filename);
            if let Some(record) = self.records.get(&id) {
                let key = Tgi {
                    type_id: COLLECTION,
                    group: 0,
                    instance: id,
                };
                disk::write(FOLDER, file, &package(key, &record.encode()?)?)?;
            } else {
                disk::hide(FOLDER, file)?;
            }
            self.dirty.remove(&id);
        }
        if self.order_dirty {
            let mut bytes = 1u32.to_le_bytes().to_vec();
            bytes.extend(length(self.order.len())?);
            bytes.extend(self.order.iter().flat_map(|id| id.to_le_bytes()));
            disk::write(
                "Collections",
                OsStr::new(ORDER_FILE),
                &package(ORDER, &bytes)?,
            )?;
            self.order_dirty = false;
        }
        Ok(())
    }
}

static LIBRARY: Mutex<Option<Library>> = Mutex::new(None);
static CHANGED: AtomicBool = AtomicBool::new(false);

pub(super) fn packages_changed() {
    CHANGED.store(true, Ordering::Release);
}

/// Reload only at a script pass boundary. Managed edits supply their own
/// CollectionChanged event and must not cause a duplicate grid refresh.
pub(crate) fn refresh() -> bool {
    if !CHANGED.swap(false, Ordering::AcqRel) {
        return false;
    }
    let mut guard = LIBRARY.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(current) = guard.as_mut() {
        let Some(mut next) = Library::mount() else {
            CHANGED.store(true, Ordering::Release);
            return false;
        };
        // A previous failed disk write still belongs to the user's live edit.
        for &id in &current.dirty {
            match current.records.remove(&id) {
                Some(record) => {
                    next.records.insert(id, record);
                }
                None => {
                    next.records.remove(&id);
                }
            }
        }
        next.dirty = std::mem::take(&mut current.dirty);
        if current.order_dirty {
            let mut order = std::mem::take(&mut current.order);
            order.retain(|id| next.records.contains_key(id));
            let retained = order.iter().copied().collect::<BTreeSet<_>>();
            order.extend(
                next.order
                    .iter()
                    .copied()
                    .filter(|id| !retained.contains(id) && next.records.contains_key(id)),
            );
            next.order = order;
            next.order_dirty = true;
        }
        *current = next;
    }
    true
}

fn with_library<T>(f: impl FnOnce(&mut Library) -> T) -> Option<T> {
    let mut guard = LIBRARY.lock().unwrap_or_else(|e| e.into_inner());
    if guard.is_none() {
        *guard = Library::mount();
    }
    Some(f(guard.as_mut()?))
}

fn change<T: Default>(entry: &'static str, f: impl FnOnce(&mut Library) -> T) -> T {
    let Some((value, result)) = with_library(|library| {
        let value = f(library);
        (value, library.persist())
    }) else {
        return T::default();
    };
    if let Err(error) = result {
        record_unimplemented(entry);
        eprintln!("Cannot save collection changes: {error:#}");
    }
    value
}

pub(crate) fn list() -> *mut c_void {
    let Some(units) = with_library(|library| library.describe()) else {
        return ptr::null_mut();
    };
    resources::task_string(&units, 0u16)
        .map(|s| s.cast())
        .unwrap_or_else(|_| {
            record_unimplemented(LIST);
            ptr::null_mut()
        })
}

pub(crate) fn presets(id: u64) -> *mut c_void {
    let items = with_library(|library| library.records.get(&id).map(|row| row.items.clone()));
    items
        .flatten()
        .map_or(ptr::null_mut(), |items| lists::collection(&items))
}

pub(crate) fn create(name: Option<Vec<u16>>, flags: u32, icon: Tgi) -> u64 {
    let Some(name) = name else {
        return 0;
    };
    change("UserToolUtils_CreateNewCollectionImpl", |library| {
        for _ in 0..100 {
            let id = super::generate_guid();
            if id == 0 {
                break;
            }
            if !library.records.contains_key(&id) {
                library.insert(id, name, flags, icon);
                return id;
            }
        }
        0
    })
}

pub(crate) fn modify(id: u64, name: Option<Vec<u16>>, flags: u32, icon: Tgi) -> bool {
    let Some(name) = name else {
        return false;
    };
    change("UserToolUtils_ModifyCollectionInfoImpl", |library| {
        library.edit(id, |row| {
            row.name = name;
            row.flags = flags;
            row.icon = icon;
        })
    })
}

pub(crate) fn delete(id: u64) {
    change("UserToolUtils_DeleteCollectionImpl", |library| {
        library.remove(id)
    })
}

pub(crate) fn update(add: bool, id: u64, key: Tgi, preset: u32) {
    let key = if add { lists::collection_key(key) } else { key };
    change("UserToolUtils_UpdateItemInCollectionImpl", |library| {
        library.edit(id, |row| row.update(add, (key, preset)));
    })
}

pub(crate) fn order(ids: Option<Vec<u64>>) {
    if let Some(ids) = ids {
        change("UserToolUtils_SetCollectionOrderImpl", |library| {
            library.set_order(ids)
        });
    }
}

pub(crate) fn item_order(id: u64, keys: &[u8], presets: Option<Vec<u32>>) {
    let Some(items) = presets.and_then(|values| read_keys(keys, values)) else {
        return;
    };
    change("UserToolUtils_SetItemOrderInCollectionImpl", |library| {
        library.edit(id, |row| row.reorder(items));
    });
}

#[cfg(test)]
mod tests;
