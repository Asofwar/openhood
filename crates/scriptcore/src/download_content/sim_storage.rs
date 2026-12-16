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
use super::{remap, source::Reader, streams::Transfer};
use oh_dbpf::Package;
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

fn lookup(key: Tgi) -> Option<Description> {
    if key.type_id != SIME {
        return None;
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
    let key = resources::managed_key(raw);
    let Some(mut item) = lookup(key) else {
        return 0;
    };
    if item.transfer.script.is_empty() {
        return 0;
    }
    if key.group & 1 != 0 && !item.bin.is_empty() {
        let name = std::ffi::OsString::from_wide(&item.bin);
        if let Some(path) = disk::file("SavedSims", &name) {
            if let Ok(pkg) = Package::open(path) {
                let _ = remap::sim(&mut item.transfer.keys, &pkg);
            }
        }
    }
    // SAFETY: all three outputs were replaced by IntPtr slots by the alias.
    i8::from(unsafe { item.transfer.publish(keys, ids, script) }.is_some())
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
