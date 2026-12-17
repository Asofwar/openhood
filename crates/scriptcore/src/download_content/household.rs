//! Temporary household content consists of an indexed resource table,
//! a versioned managed payload, and thumbnails sharing the household ID.
//! The input object array is marshaled but the household resource has no
//! object directory. Inventories referenced by the script own their IDs.

use super::{
    bins::{self, Bin},
    directory::Directory,
    objects, sim_storage,
    source::Reader,
    streams::Transfer,
};
use crate::save_resource_scope as scope;
use oh_dbpf::Tgi;
use std::ffi::c_void;

pub(super) const HOUSEHOLD: u32 = 0x0628_53a8;
pub(super) const INVENTORY: u32 = 0xb4dd_716b;

pub(super) fn household(instance: u64) -> Tgi {
    Tgi {
        type_id: HOUSEHOLD,
        group: 0,
        instance,
    }
}
pub(super) fn directory(instance: u64) -> Tgi {
    Tgi {
        type_id: 0x05ed_1226,
        group: 0x0028_3095,
        instance,
    }
}
pub(super) fn images(instance: u64) -> impl Iterator<Item = Tgi> {
    (0..4).flat_map(move |i| {
        let key = |type_id| Tgi {
            type_id,
            group: 0,
            instance,
        };
        [key(0xd84e_7fc4 + i), key(0x6b6d_837c + i)]
            .into_iter()
            .chain((0..8).map(move |group| Tgi {
                type_id: 0x0580_a2cc + i,
                group,
                instance,
            }))
    })
}

fn release(bin: &mut Bin, id: u64, table: &Directory) {
    for key in table
        .owned()
        .filter(|k| k.type_id != INVENTORY)
        .chain([directory(id), household(id)])
        .chain(images(id))
    {
        bin.records.remove(&key);
    }
}

pub(crate) fn delete(id: u64) -> i8 {
    let mut bin = bins::scratch();
    if let Some(table) = bin
        .records
        .get(&directory(id))
        .and_then(|d| Directory::read(d))
    {
        release(&mut bin, id, &table)
    }
    1
}

fn payload(data: &[u8]) -> Option<Vec<u8>> {
    let mut reader = Reader(data);
    (1..=2).contains(&reader.u32()?).then(|| reader.0.to_vec())
}

pub(super) fn save(id: u64, transfer: Transfer) -> Option<()> {
    let mut keys = transfer.keys;
    let mut entries = std::collections::BTreeMap::new();
    let mut local = keys
        .iter()
        .copied()
        .filter(objects::local_key)
        .collect::<Vec<_>>();
    let start = local.len();
    objects::dependencies(&mut local, &mut entries);
    keys.extend_from_slice(&local[start..]);
    let table = Directory::from_keys(keys)?;
    let mut script = 2u32.to_le_bytes().to_vec();
    script.extend(transfer.script);
    entries.insert(directory(id), table.encode()?);
    entries.insert(household(id), script);
    for key in images(id) {
        if let Some(bytes) = sim_storage::resource(&key) {
            entries.insert(key, bytes);
        }
    }
    bins::scratch().add(entries);
    Some(())
}

/// # Safety
/// The managed pinning adapters lend both byte streams and the counted ID list.
pub(crate) unsafe fn store(
    id: u64,
    keys: *const c_void,
    ids: *const c_void,
    script: *const c_void,
) -> i8 {
    // SAFETY: All three descriptors belong to this alias invocation.
    let Some(transfer) = (unsafe { Transfer::input(keys, ids, script) }) else {
        return 0;
    };
    i8::from(save(id, transfer).is_some())
}

/// # Safety
/// Each output is a distinct task-memory pointer slot supplied by the alias.
pub(crate) unsafe fn import(
    id: u64,
    keys: *mut c_void,
    ids: *mut c_void,
    script: *mut c_void,
) -> i8 {
    if keys.is_null() || ids.is_null() || script.is_null() {
        return 0;
    }
    // SAFETY: all three destinations are distinct pinned pointer slots.
    import_to(id, |data| unsafe { data.publish(keys, ids, script) })
}

pub(super) fn import_to(id: u64, publish: impl FnOnce(&Transfer) -> Option<()>) -> i8 {
    let Some(owner) = scope::active_package().ok().flatten() else {
        return 0;
    };
    let (index, body) = {
        let bin = bins::scratch();
        let Some(index) = bin.records.get(&directory(id)).cloned() else {
            return 0;
        };
        let Some(body) = bin.records.get(&household(id)).cloned() else {
            return 0;
        };
        (index, body)
    };
    let Some(table) = Directory::read(&index) else {
        return 0;
    };
    let Some(data) = payload(&body) else { return 0 };
    let local = table
        .owned()
        .filter(|k| k.type_id != INVENTORY)
        .collect::<Vec<_>>();
    if bins::acquire(&owner, &local).is_none() {
        return 0;
    }
    let transfer = Transfer {
        keys: table.keys.clone(),
        ids: Vec::new(),
        script: data,
    };
    if publish(&transfer).is_none() {
        return 0;
    }
    let mut bin = bins::scratch();
    if bin
        .records
        .get(&directory(id))
        .is_some_and(|v| std::sync::Arc::ptr_eq(v, &index))
    {
        release(&mut bin, id, &table)
    }
    1
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn household_reader_rejects_unknown_versions() {
        assert_eq!(payload(&[1, 0, 0, 0, 1, 2, 3]), Some(vec![1, 2, 3]));
        assert_eq!(payload(&[2, 0, 0, 0]), Some(vec![]));
        assert!(payload(&[3, 0, 0, 0]).is_none());
    }
    #[test]
    fn thumbnail_groups_do_not_cross_households() {
        assert_eq!(images(8).count(), 40);
        assert!(images(8).all(|k| k.instance == 8 && k.group < 8));
    }
}
