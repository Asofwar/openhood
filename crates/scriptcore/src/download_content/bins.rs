//! The temporary export database is distinct from the mounted save.
//! In particular a deletion here must never remove an installed resource,
//! a retained outfit or another package's entry under the same TGI.

use crate::save_resource_scope;
use oh_dbpf::{Package, Tgi};
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};

pub(super) type Entries = BTreeMap<Tgi, Arc<[u8]>>;

pub(super) struct Bin {
    pub records: Entries,
    next_inventory: u64,
}
static SCRATCH: Mutex<Bin> = Mutex::new(Bin {
    records: BTreeMap::new(),
    next_inventory: 1,
});

pub(super) fn scratch() -> MutexGuard<'static, Bin> {
    SCRATCH.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Bin {
    pub(super) fn inventory_key(&mut self, ty: u32, used: impl Fn(&Tgi) -> bool) -> Option<Tgi> {
        let mut key = Tgi {
            type_id: ty,
            group: 0,
            instance: self.next_inventory,
        };
        while self.records.contains_key(&key) || used(&key) {
            key.instance = key.instance.wrapping_add(1).max(1);
            if key.instance == self.next_inventory {
                return None;
            }
        }
        self.next_inventory = key.instance.wrapping_add(1).max(1);
        Some(key)
    }
    pub(super) fn add(&mut self, entries: BTreeMap<Tgi, Vec<u8>>) {
        for (key, bytes) in entries {
            self.records.insert(key, Arc::from(bytes));
        }
    }
}

/// The Sim service acquires missing local records but keeps already
/// cached material and outfit identities. Drop the export lock before
/// acquiring world or outfit locks.
pub(super) fn acquire(owner: &Arc<Package>, keys: &[Tgi]) -> Option<()> {
    let entries = {
        let bin = scratch();
        keys.iter()
            .filter_map(|key| Some((*key, bin.records.get(key)?.clone())))
            .collect::<Entries>()
    };
    let records = entries
        .into_iter()
        .filter(|(k, _)| !save_resource_scope::contains(k))
        .map(|(k, v)| (k, v.to_vec()))
        .collect();
    save_resource_scope::import_resources(owner, records).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn inventory_wrap_skips_existing_and_staged_instances() {
        let mut bin = Bin {
            records: BTreeMap::new(),
            next_inventory: u64::MAX,
        };
        let key = |instance| Tgi {
            type_id: 22,
            group: 0,
            instance,
        };
        bin.records.insert(key(u64::MAX), Arc::from([3u8]));
        assert_eq!(bin.inventory_key(22, |k| k.instance == 1), Some(key(2)));
        assert_eq!(bin.inventory_key(22, |_| false), Some(key(3)));
        assert!(bin.records.contains_key(&key(u64::MAX)));
    }
}
