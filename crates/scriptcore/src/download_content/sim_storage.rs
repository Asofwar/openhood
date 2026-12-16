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

pub(super) static EDIT: Mutex<()> = Mutex::new(());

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
    let mut keys = save_resource_scope::keys_of_type(SIME);
    if let Ok(vfs) = resources::player_vfs() {
        keys.extend(vfs.iter_type(SIME).map(|r| r.tgi()));
    }
    keys.extend(source::saved_sims().into_keys());
    let keys = select(keys, travel as u8 != 0);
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
        .is_some_and(|name| disk::remove("SavedSims", name));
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
