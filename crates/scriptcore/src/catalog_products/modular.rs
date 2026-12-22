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

fn words(handle: u32) -> Option<Vec<u32>> {
    OBJECTS.lock().ok()?.table(handle)
}

/// The original import receives a ref byte array containing serialized
/// little-endian words, starting with the number of keys.
///
/// # Safety
/// A non-null output is a live, writable SAFEARRAY pointer slot.
pub(crate) unsafe fn array(handle: u32, output: *mut c_void) -> i8 {
    if output.is_null() {
        return 0;
    }
    let Some(words) = words(handle) else {
        return 0;
    };
    let bytes: Vec<_> = words.into_iter().flat_map(u32::to_le_bytes).collect();
    // SAFETY: the array slot belongs to the original ref parameter.
    match unsafe { crate::native::safearray::replace(output, &bytes) } {
        Ok(()) => 1,
        Err(_) => {
            record_unimplemented(RESOURCE_KEYS);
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
    let Some(words) = words(handle) else {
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
    fn raw_key_table_is_a_byte_array_with_one_serialized_count() {
        use crate::native::safearray;
        let key = Tgi {
            type_id: 0x0403_0201,
            group: 0x0807_0605,
            instance: 0x100f_0e0d_0c0b_0a09,
        };
        let handle = OBJECTS
            .lock()
            .unwrap()
            .insert(objd::ModularObject {
                kind: 1,
                keys: vec![key],
            })
            .unwrap();
        let mut descriptor = safearray::allocate(&[91u8]).unwrap();
        let slot = (&mut descriptor as *mut *mut c_void).cast::<c_void>();
        // SAFETY: the test owns the initialized ref slot and the returned array.
        unsafe {
            assert_eq!(array(handle, slot), 1);
            free(handle);
            let expected: Vec<u8> = [1, 0, 0, 0].into_iter().chain(1..=16).collect();
            assert_eq!(safearray::read::<u8>(descriptor), Some(Some(expected)));
            assert_eq!(safearray::read::<u32>(descriptor), None);
            let previous = descriptor;
            assert_eq!(array(handle, slot), 0);
            assert_eq!(descriptor, previous);
            safearray::destroy(descriptor);
        }
    }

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

    /// The registry of modular buy mode objects reads every such resource at
    /// startup, so each installed one must load and give up its key table.
    #[test]
    #[ignore = "requires OPENHOOD_GAME_DIR and OPENHOOD_BOOT_SCRATCH"]
    fn every_installed_modular_object_has_a_readable_key_table() -> anyhow::Result<()> {
        let vfs = resources::player_vfs()?;
        let [mut objects, mut keys] = [0; 2];
        for resource in vfs.iter_type(objd::MODULAR_OBJECT) {
            let key = resource.tgi();
            let object = objd::modular_object(&vfs.read(&resource)?)
                .unwrap_or_else(|error| panic!("{key:?}: {error}"));
            assert!(!object.keys.is_empty(), "{key:?}");
            keys += object.keys.len();
            objects += 1;
        }
        eprintln!("{objects} modular objects, {keys} keys");
        assert!(objects > 0);
        Ok(())
    }
}
