//! Saved and travelling Sim descriptions share a resource type. The low
//! group bit selects a disjoint import list. ScriptCore expects a packed
//! little-endian count followed by type, group and instance for each row.

use super::{disk, source};
use crate::{resources, save_resource_scope};
use oh_dbpf::{PackageWriter, Tgi};
use oh_formats::types::SIME;
use std::{
    collections::BTreeSet,
    ffi::{c_void, OsStr},
    sync::{Mutex, PoisonError},
};

mod custom;

/// # Safety
/// The alias lends two counted byte streams and a counted object ID array.
pub(crate) unsafe fn custom(
    keys: *const c_void,
    ids: *const c_void,
    script: *const c_void,
    name: Option<std::ffi::OsString>,
    outfit: [u8; 16],
    trait_index: i32,
    age_gender: u32,
) -> i8 {
    // SAFETY: Transfer copies all three inputs before any delegate can run.
    let Some(data) = (unsafe { Transfer::input(keys, ids, script) }) else {
        return 0;
    };
    custom_data(data, name, outfit, trait_index, age_gender)
}

pub(super) fn custom_data(
    data: Transfer,
    name: Option<std::ffi::OsString>,
    outfit: [u8; 16],
    trait_index: i32,
    age_gender: u32,
) -> i8 {
    i8::from(
        custom::submit(
            data,
            name.unwrap_or_default(),
            resources::managed_key(outfit),
            trait_index,
            age_gender,
        )
        .is_some(),
    )
}

pub(super) static EDIT: Mutex<()> = Mutex::new(());
use super::{remap, source::Reader, streams::Transfer};
use std::os::windows::ffi::OsStringExt;

/// SIME uses IGT keys and short table sizes. Earlier records included an
/// extra string before the script data. Version four carries the source bin
/// name for resolving travel dependencies.
#[derive(Debug, PartialEq, Eq)]
struct Description {
    transfer: Transfer,
    flags: u8,
    bin: Vec<u16>,
}

impl Description {
    fn read(data: &[u8]) -> Option<Self> {
        let mut reader = Reader(data);
        let version = reader.u16()?;
        if version > 4 {
            return None;
        }
        let count = usize::from(reader.u16()?);
        if count > reader.0.len() / 16 {
            return None;
        }
        let keys = (0..count).map(|_| reader.igt()).collect::<Option<_>>()?;
        let count = usize::from(reader.u16()?);
        let ids = reader.ids(count)?;
        if version < 2 {
            reader.text()?;
        }
        if u32::from_le_bytes(reader.0.get(..4)?.try_into().ok()?) > 0x0200_0000 {
            return None;
        }
        let script = reader.blob()?;
        let flags = if version >= 3 {
            reader.bytes::<1>()?[0]
        } else {
            0
        };
        let bin = if version >= 4 {
            reader.text()?
        } else {
            Vec::new()
        };
        Some(Self {
            transfer: Transfer { keys, ids, script },
            flags,
            bin,
        })
    }

    fn encode(&self) -> Option<Vec<u8>> {
        let mut out = 4u16.to_le_bytes().to_vec();
        out.extend(u16::try_from(self.transfer.keys.len()).ok()?.to_le_bytes());
        for &key in &self.transfer.keys {
            remap::put_igt(&mut out, key)
        }
        out.extend(u16::try_from(self.transfer.ids.len()).ok()?.to_le_bytes());
        for &id in &self.transfer.ids {
            out.extend(id.to_le_bytes())
        }
        out.extend(
            u32::try_from(self.transfer.script.len())
                .ok()?
                .to_le_bytes(),
        );
        out.extend(&self.transfer.script);
        out.push(self.flags);
        out.extend(u32::try_from(self.bin.len()).ok()?.to_le_bytes());
        out.extend(self.bin.iter().flat_map(|unit| unit.to_le_bytes()));
        Some(out)
    }
}

pub(super) fn export_description(transfer: Transfer) -> Option<Vec<u8>> {
    Description {
        transfer,
        flags: 0,
        bin: Vec::new(),
    }
    .encode()
}

fn append_materials(
    key: Tgi,
    keys: &mut Vec<Tgi>,
    entries: &mut std::collections::BTreeMap<Tgi, Vec<u8>>,
) {
    use oh_formats::types::{TXTC, TXTF};
    let mut stack = vec![key];
    while let Some(key) = stack.pop() {
        if !matches!(key.type_id, TXTC | TXTF) {
            continue;
        }
        if entries.contains_key(&key) {
            keys.push(key);
            continue;
        }
        let Some(data) = resource(&key) else { continue };
        keys.push(key);
        if key.type_id == TXTC {
            if let Ok(recipe) = oh_formats::character_materials::parse_recipe(&data) {
                for step in recipe
                    .steps
                    .iter()
                    .rev()
                    .filter(|s| s.id == Some(0x0342_10a5))
                {
                    stack.extend(
                        step.references
                            .iter()
                            .rev()
                            .filter(|r| r.property == 0xdcff_6d7b)
                            .filter_map(|r| r.key),
                    );
                }
            }
        }
        entries.insert(key, data);
    }
}

pub(super) fn collect_resources(
    keys: &mut Vec<Tgi>,
    outfit: Tgi,
) -> std::collections::BTreeMap<Tgi, Vec<u8>> {
    let mut entries = std::collections::BTreeMap::new();
    let selected = keys
        .iter()
        .any(|k| k.type_id == oh_formats::types::SIMO && k.instance == outfit.instance);
    for index in 0..keys.len() {
        let key = keys[index];
        if entries.contains_key(&key) {
            continue;
        }
        if key.type_id == oh_formats::types::SIMO {
            if selected && key.instance != outfit.instance {
                continue;
            }
        } else if source::source(resources::managed_key_bytes(Some(key))) != 0
            && !matches!(
                key.type_id,
                oh_formats::types::TXTC | oh_formats::types::TXTF
            )
        {
            continue;
        }
        if let Some(bytes) = resource(&key) {
            if key.type_id == oh_formats::types::SIMO {
                if let Ok(simo) = oh_formats::sim_presets::parse_simo(&bytes) {
                    for part in simo.parts {
                        for pair in part.material_pairs {
                            for material in pair.into_iter().flatten() {
                                append_materials(material, keys, &mut entries)
                            }
                        }
                    }
                }
            }
            entries.insert(key, bytes);
        }
    }
    entries
}

pub(crate) fn resource(key: &Tgi) -> Option<Vec<u8>> {
    if crate::sim_builder::user_outfits::is_outfit(key.type_id) {
        return resources::with_outfit(*key, |bytes| Ok(bytes.to_vec())).ok();
    }
    if let Some(data) = source::saved_resource(*key) {
        return Some(data);
    }
    if let Some(value) = save_resource_scope::with_resource(key, |data| Ok(data.to_vec())).ok()? {
        return Some(value);
    }
    if resources::user_presets::removed_color(*key) {
        return None;
    }
    let vfs = resources::player_vfs().ok()?;
    Some(vfs.read(&vfs.get(key)?).ok()?.into_owned())
}

fn save_trip(mut transfer: Transfer, outfit: Tgi, mut key: Tgi) -> Option<Tgi> {
    use super::travel::{active, TRAVEL};
    use std::os::windows::ffi::OsStrExt;
    let data = active()?;
    let files = data.read().unwrap_or_else(PoisonError::into_inner);
    let name = files.export.clone();
    if name.is_empty() {
        return None;
    }
    if key.instance == 0 {
        key = remap::fresh(
            Tgi {
                type_id: SIME,
                group: 1,
                instance: 0,
            },
            |candidate| {
                files
                    .get(OsStr::new(TRAVEL))
                    .is_some_and(|f| f.contains(candidate))
            },
        )?;
    }
    drop(files);
    let resources = collect_resources(&mut transfer.keys, outfit);
    let bin = name.encode_wide().collect();
    let description = Description {
        transfer,
        flags: 0,
        bin,
    }
    .encode()?;
    let mut files = data.write().unwrap_or_else(PoisonError::into_inner);
    if !std::sync::Arc::ptr_eq(&data, &active()?) {
        return None;
    }
    let export = files.update(&name);
    for (k, bytes) in resources {
        export.put(k, bytes)
    }
    files.update(OsStr::new(TRAVEL)).put(key, description);
    Some(key)
}

/// Reports a stored Sim to the rooted SimSavedCallback, whose managed
/// signature is `void(u64 instance, u32 type, u32 group)`.
fn saved(key: Tgi) {
    let callback = super::SIM_SAVED_CALLBACK.load(std::sync::atomic::Ordering::Acquire);
    if !callback.is_null() {
        // SAFETY: the slot holds the delegate's native entry point, never the
        // lent COM interface, and that entry has this exact ABI. Do not hold
        // the package registry or a writer lock across managed reentry.
        let notify: unsafe extern "system" fn(u64, u32, u32) =
            unsafe { std::mem::transmute(callback) };
        unsafe { notify(key.instance, key.type_id, key.group) };
    }
}

/// # Safety
/// The first three parameters follow Transfer::input. The final parameter
/// points at a managed ResourceKey, which may already identify a stored Sim.
pub(crate) unsafe fn travel(
    keys: *const c_void,
    ids: *const c_void,
    script: *const c_void,
    outfit: [u8; 16],
    output: *mut c_void,
) -> i8 {
    if output.is_null() {
        return 0;
    }
    // SAFETY: the alias pins both byte arrays and supplies a counted id list.
    let Some(data) = (unsafe { Transfer::input(keys, ids, script) }) else {
        return 0;
    };
    // SAFETY: the caller owns a writable, initialized ResourceKey.
    unsafe { travel_data(data, outfit, output) }
}

/// # Safety
/// Output is an initialized, writable ResourceKey, held across the callback.
pub(super) unsafe fn travel_data(data: Transfer, outfit: [u8; 16], output: *mut c_void) -> i8 {
    if output.is_null() {
        return 0;
    }
    let current = unsafe { output.cast::<[u8; 16]>().read_unaligned() };
    let guard = EDIT.lock().unwrap_or_else(PoisonError::into_inner);
    let Some(key) = save_trip(
        data,
        resources::managed_key(outfit),
        resources::managed_key(current),
    ) else {
        return 0;
    };
    drop(guard);
    saved(key);
    // SAFETY: the caller owns the in/out ResourceKey.
    unsafe {
        output
            .cast::<[u8; 16]>()
            .write_unaligned(resources::managed_key_bytes(Some(key)))
    };
    1
}
fn lookup(key: Tgi) -> Option<Description> {
    if key.type_id != SIME {
        return None;
    }
    if key.group & 1 != 0 {
        if let Some(data) = super::travel::read_sim(&key) {
            return Description::read(&data);
        }
    }
    if let Ok(Some(value)) =
        save_resource_scope::with_resource(&key, |bytes| Ok(Description::read(bytes)))
    {
        return value;
    }
    if let Some(path) = source::saved_sims().get(&key) {
        return super::packages::from_package(path, key, Description::read);
    }
    let vfs = resources::player_vfs().ok()?;
    let row = vfs.get(&key)?;
    Description::read(&vfs.read(&row).ok()?)
}

/// # Safety
/// Each output must accept a pointer to a newly allocated result array.
pub(crate) unsafe fn description(
    raw: [u8; 16],
    keys: *mut c_void,
    ids: *mut c_void,
    script: *mut c_void,
) -> i8 {
    // SAFETY: all three outputs are pointer slots supplied by the alias.
    description_to(raw, |data| unsafe { data.publish(keys, ids, script) })
}

pub(super) fn description_to(raw: [u8; 16], publish: impl FnOnce(&Transfer) -> Option<()>) -> i8 {
    let key = resources::managed_key(raw);
    let Some(mut item) = lookup(key) else {
        return 0;
    };
    if item.transfer.script.is_empty() {
        return 0;
    }
    if key.group & 1 != 0 && !item.bin.is_empty() {
        let name = std::ffi::OsString::from_wide(&item.bin);
        if let Some(files) = super::travel::active() {
            let files = files.read().unwrap_or_else(PoisonError::into_inner);
            if let Some(layer) = files.get(&name) {
                let _ = remap::sim(&mut item.transfer.keys, layer);
            }
        }
    }
    i8::from(publish(&item.transfer).is_some())
}

pub(super) fn key_table(keys: &[Tgi]) -> Option<Vec<u8>> {
    let mut data = Vec::with_capacity(keys.len().checked_mul(16)?.checked_add(4)?);
    data.extend(u32::try_from(keys.len()).ok()?.to_le_bytes());
    for &key in keys {
        data.extend(resources::managed_key_bytes(Some(key)))
    }
    Some(data)
}

fn select(keys: impl IntoIterator<Item = Tgi>, travel: bool) -> Vec<Tgi> {
    keys.into_iter()
        .filter(|k| k.type_id == SIME && (k.group & 1 != 0) == travel)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect()
}

/// # Safety
/// The out parameter must accept a pointer to a task-allocated byte array.
pub(crate) unsafe fn imported(out: *mut c_void, travel: i32) -> i32 {
    if out.is_null() {
        return 0;
    }
    let keys = imported_keys(travel);
    let Ok(count) = i32::try_from(keys.len()) else {
        return 0;
    };
    let Some(block) = key_table(&keys).and_then(|v| resources::counted_bytes(&v).ok()) else {
        return 0;
    };
    // SAFETY: the wrapper installs a single native pointer slot, then adopts it.
    unsafe { out.cast::<*mut c_void>().write_unaligned(block) };
    count
}

pub(super) fn imported_keys(travel: i32) -> Vec<Tgi> {
    let mut keys = save_resource_scope::keys_of_type(SIME);
    if let Ok(vfs) = resources::player_vfs() {
        keys.extend(vfs.iter_type(SIME).map(|r| r.tgi()));
    }
    keys.extend(source::saved_sims().into_keys());
    if travel as u8 != 0 {
        keys.extend(super::travel::sim_keys())
    }
    select(keys, travel as u8 != 0)
}

fn encode_index(records: &[source::SimIndex]) -> Option<Vec<u8>> {
    let mut data = 4u16.to_le_bytes().to_vec();
    data.extend(u32::try_from(records.len()).ok()?.to_le_bytes());
    for r in records {
        data.extend(resources::managed_key_bytes(Some(r.local)));
        for part in r.package {
            data.extend(part.to_le_bytes())
        }
        data.extend(r.category.to_le_bytes());
        data.extend(resources::managed_key_bytes(r.original));
        data.extend(u32::try_from(r.name.len()).ok()?.to_le_bytes());
        data.extend(r.name.iter().flat_map(|v| v.to_le_bytes()));
        data.extend(r.flags.to_le_bytes());
    }
    Some(data)
}

pub(super) fn write_index(records: &[source::SimIndex]) -> Option<()> {
    let mut db = PackageWriter::new();
    db.add(source::SIM_INDEX, &encode_index(records)?, true)
        .ok()?;
    disk::write(
        "SavedSims",
        OsStr::new("downloadedsims.index"),
        &db.finish().ok()?,
    )
    .ok()
}

pub(crate) fn delete(raw: [u8; 16]) -> i8 {
    let _guard = EDIT.lock().unwrap_or_else(PoisonError::into_inner);
    let key = resources::managed_key(raw);
    let deleted = source::saved_sims()
        .get(&key)
        .and_then(|p| p.file_name())
        .is_some_and(|name| custom::remove(name, key));
    if let Some(mut rows) = source::sim_index() {
        if let Some(i) = rows.iter().position(|r| r.local == key) {
            rows.remove(i);
            if write_index(&rows).is_none() {
                eprintln!("Cannot update the downloaded Sim directory")
            }
        }
    }
    i8::from(deleted)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn description_preserves_igt_and_long_object_ids() {
        let key = Tgi {
            type_id: SIME,
            group: 1,
            instance: 0x1122_3344_aabb_ccdd,
        };
        let item = Description {
            transfer: Transfer {
                keys: vec![key, key],
                ids: vec![u64::MAX, 0],
                script: vec![4, 3, 2, 1],
            },
            flags: 1,
            bin: vec![0xd800, 60],
        };
        let bytes = item.encode().unwrap();
        assert_eq!(&bytes[4..12], &key.instance.to_le_bytes());
        assert_eq!(Description::read(&bytes), Some(item));
        for end in 0..bytes.len() {
            assert!(Description::read(&bytes[..end]).is_none());
        }
    }

    #[test]
    fn imports_separate_groups_and_preserve_complete_keys() {
        let normal = Tgi {
            type_id: SIME,
            group: 2,
            instance: 7,
        };
        let other = Tgi { group: 3, ..normal };
        let original = [
            normal,
            other,
            normal,
            Tgi {
                type_id: 0,
                ..other
            },
        ];
        assert_eq!(select(original, false), [normal]);
        assert_eq!(select(original, true), [other]);
        let data = key_table(&[other]).unwrap();
        assert_eq!(data.len(), 20);
        assert_eq!(&data[..4], &1u32.to_le_bytes());
        assert_eq!(&data[4..], &resources::managed_key_bytes(Some(other)));
        assert_eq!(key_table(&[]).unwrap(), [0; 4]);
    }
}
