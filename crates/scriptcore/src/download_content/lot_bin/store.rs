//! Construct a transferable snapshot from the mounted package and live
//! component state. Script indices are fixed before native decorations
//! are appended, in manager order.

use super::{
    bins, fit, header, key, objects, relocate, Block, Directory, HEADER, KEYS, OBJECTS, SCRIPT,
};
use crate::{
    download_content::streams::Transfer,
    save_resource_scope as scope,
    saved_native_reader::{inventory::lists_without_owners, lot_state, rug_order},
};
use oh_dbpf::Tgi;
use oh_formats::lot::managers::{library_chimneys, library_rugs, CHIMNEYS_TYPE, RUGS_TYPE};
use std::{
    collections::{BTreeMap, HashSet},
    ffi::c_void,
    sync::Arc,
};

pub(super) const IDS: u32 = 0x0611_b0e7;

/// Per-lot construction resources. Never transfer OBJN or the save's
/// managed object indices into a portable property stream. The owners of
/// platforms and pools stay behind too: see [`lists_without_owners`].
pub(crate) fn layer(k: Tgi) -> bool {
    match k.type_id {
        KEYS => k.group == 0,
        0x06dc_847e => k.group != 0x00c2_67b3,
        0x048a_166d | 0x04a0_9283 | 0x04ee_6abb | CHIMNEYS_TYPE | 0x0551_2255 | 0x0553_ead4
        | 0x0563_919e | 0x05e4_faf7 | 0x05ff_3549 | 0x05ff_6ba4 | 0x060e_1826 | RUGS_TYPE
        | 0x0891_32e8 | 0x092e_36ea | 0x0a0c_e7a9 | 0x0a38_8c4f | 0x0f56_f7e8 | 0x11e3_2896
        | 0x312e_7545 | 0x9133_81f2 | 0xb125_533a | 0xb142_2971 | 0xf12e_5e12 => true,
        _ => false,
    }
}

fn identifiers(ids: &[u64]) -> Option<Vec<u8>> {
    let mut body = u32::try_from(ids.len()).ok()?.to_le_bytes().to_vec();
    body.extend(ids.iter().flat_map(|v| v.to_le_bytes()));
    Some(body)
}

pub(in crate::download_content) fn save(lot: u64, mut script: Transfer, date: i64) -> Option<u64> {
    let owner = scope::active_package().ok()??;
    let id = relocate::fresh_id()?;
    let mut entries = BTreeMap::new();
    for record in owner
        .entries()
        .iter()
        .filter(|r| r.tgi.instance == lot && r.has_stream())
    {
        let original = record.tgi;
        let target = Tgi {
            instance: id,
            ..original
        };
        match original.type_id {
            HEADER => {
                entries.insert(
                    target,
                    header::export(&owner.read(record).ok()?, lot, date)?,
                );
            }
            0xd84e_7fc4..=0xd84e_7fc7 => {
                if let Some(data) =
                    scope::with_resource(&original, |bytes| Ok(bytes.to_vec())).ok()?
                {
                    entries.insert(target, data);
                }
            }
            _ if layer(original) => {
                entries.insert(target, owner.read(record).ok()?.into_owned());
            }
            _ => {}
        }
    }
    if !entries.contains_key(&key(HEADER, id)) {
        return None;
    }
    entries.extend(lists_without_owners(id));
    let table = Directory::read(entries.get(&key(KEYS, id))?)?;
    let mut local = table.owned().collect();
    objects::dependencies(&mut local, &mut entries);

    let mut known = script.ids.iter().copied().collect::<HashSet<_>>();
    script.ids.extend(
        lot_state::native_members(lot)?
            .into_iter()
            .filter(|guid| known.insert(*guid)),
    );
    let mut native = Transfer {
        ids: script.ids,
        ..Default::default()
    };
    let (bytes, mut local, inline) = {
        let header = entries.get(&key(HEADER, id))?;
        let place = oh_formats::lot::parse_description(header).ok()?;
        objects::capture_at(&mut native, |item| fit::to_lot(&place, item))?
    };
    entries.extend(inline);
    objects::dependencies(&mut local, &mut entries);
    let objects = Block {
        bytes: &bytes,
        global: native.keys,
        local,
    };
    entries.insert(key(OBJECTS, id), objects.encode(true)?);
    entries.insert(key(IDS, id), identifiers(&native.ids)?);
    if let Some(chimneys) = entries.get_mut(&key(CHIMNEYS_TYPE, id)) {
        match library_chimneys(chimneys, &native.ids) {
            Ok(list) => *chimneys = list,
            Err(error) => eprintln!("LOT_FAIL check=chimneys saved lot={lot:016X}: {error}"),
        }
    }

    let rugs = library_rugs(&rug_order::of_lot(lot), &native.ids);
    entries.insert(key(RUGS_TYPE, id), rugs);

    let mut refs = script
        .keys
        .iter()
        .copied()
        .filter(objects::local_key)
        .collect::<Vec<_>>();
    let before = refs.len();
    objects::dependencies(&mut refs, &mut entries);
    script.keys.extend_from_slice(&refs[before..]);
    let managed = Block {
        bytes: &script.script,
        global: script.keys,
        local: Vec::new(),
    };
    entries.insert(key(SCRIPT, id), managed.encode(false)?);
    if !Arc::ptr_eq(&owner, &scope::active_package().ok()??) {
        return None;
    }
    let mut bin = bins::scratch();
    if bin.records.contains_key(&key(HEADER, id)) {
        return None;
    }
    bin.add(entries);
    Some(id)
}

/// # Safety
/// The pinning adapters lend the two byte streams and object ID array.
pub(crate) unsafe fn store(
    id: u64,
    keys: *const c_void,
    ids: *const c_void,
    script: *const c_void,
    date: i64,
) -> u64 {
    // SAFETY: These are the three descriptors supplied by the content alias.
    let Some(transfer) = (unsafe { Transfer::input(keys, ids, script) }) else {
        return 0;
    };
    save(id, transfer, date).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn saved_managed_references_are_not_construction_layers() {
        assert!(!layer(key(oh_formats::types::LOT_OBJECTS, 12)));
        assert!(!layer(Tgi {
            group: 0x00f0_b54d,
            ..key(KEYS, 12)
        }));
        assert!(layer(key(KEYS, 12)));
        for (list, _) in lists_without_owners(12) {
            assert!(!layer(list));
        }
        assert!(layer(key(oh_formats::types::LOT_GRID, 12)));
    }
    #[test]
    fn id_table_preserves_empty_and_duplicate_entries() {
        let values = [0, 7, 7, u64::MAX];
        let bytes = identifiers(&values).unwrap();
        let mut input = crate::download_content::source::Reader(&bytes);
        let n = input.u32().unwrap() as usize;
        assert_eq!(input.ids(n).unwrap(), values);
    }
}
