//! Lifetime and key-table transfer for modular catalog resources.
use crate::{resources, saved_native_reader::record_unimplemented};
use oh_formats::objd;
use std::{collections::BTreeMap, ffi::c_void, sync::Mutex};

const TAG: u32 = 0x5400_0000;
const RESOURCE_KEYS: &str = "CTProductModularObject_GetResourceKeysImpl";

struct Registry {
    next: u32,
    live: BTreeMap<u32, objd::ModularObject>,
}
static OBJECTS: Mutex<Registry> = Mutex::new(Registry {
    next: 1,
    live: BTreeMap::new(),
});
impl Registry {
    fn insert(&mut self, value: objd::ModularObject) -> Option<u32> {
        if self.next > 0x00ff_ffff {
            return None;
        }
        let handle = TAG | self.next;
        self.next += 1;
        self.live.insert(handle, value);
        Some(handle)
    }

    fn table(&self, handle: u32) -> Option<Vec<u32>> {
        let keys = &self.live.get(&handle)?.keys;
        let mut words = Vec::with_capacity(1 + 4 * keys.len());
        words.push(keys.len() as u32);
        for k in keys {
            words.extend([
                k.type_id,
                k.group,
                k.instance as u32,
                (k.instance >> 32) as u32,
            ]);
        }
        Some(words)
    }
}

pub(crate) fn load(bytes: [u8; 16]) -> u32 {
    let key = resources::managed_key(bytes);
    if key.type_id != objd::MODULAR_OBJECT {
        return 0;
    }
    let Ok(Some(blob)) = resources::find_installed_resource(key) else {
        return 0;
    };
    let Ok(value) = objd::modular_object(&blob) else {
        return 0;
    };
    OBJECTS
        .lock()
        .ok()
        .and_then(|mut objects| objects.insert(value))
        .unwrap_or_else(|| {
            record_unimplemented("CTProductModularObject_LoadImpl");
            0
        })
}

pub(crate) fn free(handle: u32) {
    if let Ok(mut objects) = OBJECTS.lock() {
        objects.live.remove(&handle);
    }
}

pub(crate) fn kind(handle: u32) -> u16 {
    if handle & 0xff00_0000 != TAG {
        return 0;
    }
    let Ok(objects) = OBJECTS.lock() else {
        record_unimplemented("CTProductModularObject_GetModularObjectTypeImpl");
        return 0;
    };
    match objects.live.get(&handle) {
        // This entry point zeroes the low word on a successful lookup. The
        // resource's own kind remains available to consumers of the format.
        Some(_) => 0,
        None => {
            // The original missing-handle path dereferences a null object.
            record_unimplemented("CTProductModularObject_GetModularObjectTypeImpl");
            0
        }
    }
}

/// The caller provides a writable native pointer slot. The managed bridge
/// copies the complete serialized key table and frees the task allocation.
pub(crate) unsafe fn keys(handle: u32, output: *mut c_void) -> i8 {
    if output.is_null() {
        return 0;
    }
    let Some(words) = OBJECTS
        .lock()
        .ok()
        .and_then(|objects| objects.table(handle))
    else {
        return 0;
    };
    match crate::slots::allocate_counted_words(&words) {
        Ok(data) => {
            unsafe { output.cast::<*mut c_void>().write_unaligned(data) };
            1
        }
        Err(_) => {
            record_unimplemented(RESOURCE_KEYS);
            0
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use oh_dbpf::Tgi;
    #[test]
    fn duplicate_keys_and_their_order_survive_handle_release() {
        let mut store = Registry {
            next: 1,
            live: BTreeMap::new(),
        };
        let key = Tgi {
            type_id: 17,
            group: 18,
            instance: 0x0000_0014_0000_0013,
        };
        let value = || objd::ModularObject {
            kind: 5,
            keys: vec![key, key],
        };
        let first = store.insert(value()).unwrap();
        let next = store.insert(value()).unwrap();
        store.live.remove(&first);
        assert_eq!(store.table(first), None);
        assert_eq!(
            store.table(next).unwrap(),
            [2, 17, 18, 19, 20, 17, 18, 19, 20]
        );
    }
}
