//! A transfer inventory has its own DBPF entry. Only local table members
//! belong to it. Global catalog references survive deletion unchanged.

use super::{bins, source::Reader};
use crate::save_resource_scope as scope;
use oh_dbpf::Tgi;

const INVENTORY: u32 = 0xb4dd_716b;

pub(super) fn key(instance: u64) -> Tgi {
    Tgi {
        type_id: INVENTORY,
        group: 0,
        instance,
    }
}

/// Only the second offset is needed to release a stored inventory. A
/// broken dependency list must not prevent deletion of the envelope.
pub(super) fn dependencies(data: &[u8]) -> Option<Vec<Tgi>> {
    let mut header = Reader(data);
    let _keys = header.u32()?;
    let start = header.u32()? as usize;
    if start < 16 {
        return None;
    }
    Reader(data.get(start..)?).table()
}

/// Patch only the two counted resource directories. The managed payload
/// includes its own stream and must retain its byte positions exactly.
pub(super) fn rekey(data: &mut [u8], map: &std::collections::BTreeMap<Tgi, Tgi>) -> Option<()> {
    let mut header = Reader(data);
    let offsets = [
        header.u32()? as usize,
        header.u32()? as usize,
        header.u32()? as usize,
    ];
    if offsets[0] < 16
        || offsets[0] > offsets[1]
        || offsets[1] > offsets[2]
        || offsets[2] > data.len()
    {
        return None;
    }
    for pair in offsets.windows(2) {
        let range = data.get_mut(pair[0]..pair[1])?;
        let (count, body) = range.split_first_chunk_mut::<4>()?;
        if (u32::from_le_bytes(*count) as usize).checked_mul(16)? != body.len() {
            return None;
        }
        for row in body.chunks_exact_mut(16) {
            let key = crate::resources::managed_key(row[..].try_into().ok()?);
            if let Some(&next) = map.get(&key) {
                row.copy_from_slice(&crate::resources::managed_key_bytes(Some(next)));
            }
        }
    }
    Some(())
}

pub(crate) fn delete(instance: u64) -> i8 {
    let resource = key(instance);
    let mut bin = bins::scratch();
    let Some(data) = bin.records.remove(&resource) else {
        return 0;
    };
    for key in dependencies(&data).unwrap_or_default() {
        bin.records.remove(&key);
    }
    1
}

use super::{objects, sim_storage, streams::Transfer};
use std::{ffi::c_void, sync::PoisonError};

/// Four absolute offsets point to the full resource table, the local
/// table, the object identifiers, and the start of the managed stream.
/// The native property tree immediately follows this header.
pub(super) fn encode(transfer: &Transfer, objects: &[u8], local: &[Tgi]) -> Option<Vec<u8>> {
    let mut data = vec![0; 16];
    data.extend(objects);
    let script = data.len();
    data.extend(&transfer.script);
    let keys = data.len();
    data.extend(sim_storage::key_table(&transfer.keys)?);
    let owned = data.len();
    data.extend(sim_storage::key_table(local)?);
    let ids = data.len();
    data.extend(u32::try_from(transfer.ids.len()).ok()?.to_le_bytes());
    data.extend(transfer.ids.iter().flat_map(|id| id.to_le_bytes()));
    for (word, value) in data[..16]
        .chunks_exact_mut(4)
        .zip([keys, owned, ids, script])
    {
        word.copy_from_slice(&u32::try_from(value).ok()?.to_le_bytes())
    }
    Some(data)
}

struct Envelope<'a> {
    objects: &'a [u8],
    local: Vec<Tgi>,
    transfer: Transfer,
}

fn decode(data: &[u8]) -> Option<Envelope<'_>> {
    let mut header = Reader(data);
    let keys = header.u32()? as usize;
    let owned = header.u32()? as usize;
    let ids = header.u32()? as usize;
    let script = header.u32()? as usize;
    if !(16..=keys).contains(&script) {
        return None;
    }
    let objects = data.get(16..script)?;
    let keys = Reader(data.get(keys..owned)?).table()?;
    let local = Reader(data.get(owned..ids)?).table()?;
    let mut identifiers = Reader(data.get(ids..)?);
    let count = identifiers.u32()? as usize;
    let ids = identifiers.ids(count)?;
    // Import copies to EOF, including the three directories after the
    // managed payload. The managed reader has its own length and directory.
    let script = data.get(script..)?.to_vec();
    Some(Envelope {
        objects,
        local,
        transfer: Transfer { keys, ids, script },
    })
}

/// # Safety
/// The input parameters are borrowed for the call as described by Transfer::input.
pub(crate) unsafe fn store(keys: *const c_void, ids: *const c_void, script: *const c_void) -> u64 {
    // SAFETY: The managed alias pins the two byte arrays and passes a counted ID list.
    let Some(transfer) = (unsafe { Transfer::input(keys, ids, script) }) else {
        return 0;
    };
    store_data(transfer)
}

pub(super) fn store_data(mut transfer: Transfer) -> u64 {
    let Some((tree, mut local, mut dependencies)) = objects::capture(&mut transfer) else {
        return 0;
    };
    objects::dependencies(&mut local, &mut dependencies);
    let Some(bytes) = encode(&transfer, &tree, &local) else {
        return 0;
    };
    let _guard = sim_storage::EDIT
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let mut bin = bins::scratch();
    let Some(key) = bin.inventory_key(INVENTORY, |k| dependencies.contains_key(k)) else {
        return 0;
    };
    bin.add(dependencies);
    bin.records.insert(key, bytes.into());
    key.instance
}

/// # Safety
/// All three outputs are distinct IntPtr slots provided by the content alias.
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
    let Some(data) = bins::scratch().records.get(&key(id)).cloned() else {
        return 0;
    };
    let Some(mut record) = decode(&data) else {
        return 0;
    };
    if bins::acquire(&owner, &record.local).is_none() {
        return 0;
    }
    let Some(created) =
        objects::restore(&owner, record.objects, &mut record.transfer, &record.local)
    else {
        return 0;
    };
    if created.is_empty() {
        return 0;
    }
    if publish(&record.transfer).is_none() {
        objects::cancel(created);
        return 0;
    }
    1
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn sections_keep_local_dependencies_separate_from_the_script_tail() {
        let item = Transfer {
            keys: vec![key(23), key(23)],
            ids: vec![u64::MAX, 3],
            script: vec![4, 5],
        };
        let bytes = encode(&item, &[1, 2, 3], &[key(15)]).unwrap();
        let parsed = decode(&bytes).unwrap();
        assert_eq!(parsed.local, [key(15)]);
        assert_eq!(parsed.objects, [1, 2, 3]);
        assert_eq!(parsed.transfer.keys, item.keys);
        assert_eq!(parsed.transfer.ids, item.ids);
        assert_eq!(parsed.transfer.script, bytes[19..]);
        for i in 0..bytes.len() {
            assert!(decode(&bytes[..i]).is_none())
        }
    }

    #[test]
    fn deletion_reads_the_local_directory_even_if_other_sections_are_unavailable() {
        let local = key(0x1234_0000_5678_0000);
        let mut data = vec![0; 16];
        data[4..8].copy_from_slice(&16u32.to_le_bytes());
        data.extend(super::super::sim_storage::key_table(&[local]).unwrap());
        assert_eq!(dependencies(&data), Some(vec![local]));
        for i in 0..data.len() {
            assert!(dependencies(&data[..i]).is_none())
        }
        data[4..8].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(dependencies(&data).is_none());
    }
}
