//! Opaque, per-manager script data. Ownership ends when an object leaves
//! that manager. Neither Mono memory nor a pointer to a native object escapes.
use super::super::{manager_of_object, Reader, READERS};
use crate::save_stream_bridge::buffers;
use std::{collections::HashMap, ffi::c_void, ptr, sync::Arc};

#[derive(Default)]
pub(in crate::saved_native_reader) struct Data(HashMap<u64, (u64, Arc<[u8]>)>);

impl Data {
    fn set(&mut self, guid: u64, manager: u64, bytes: &[u8]) {
        if guid != 0 && manager != 0 && !bytes.is_empty() {
            self.0.insert(guid, (manager, Arc::from(bytes)));
        }
    }

    fn get(&self, guid: u64, manager: u64) -> Option<Arc<[u8]>> {
        let (owner, bytes) = self.0.get(&guid)?;
        (*owner == manager).then(|| bytes.clone())
    }

    pub(in crate::saved_native_reader) fn forget(&mut self, guid: u64) {
        self.0.remove(&guid);
    }
}

fn owner(reader: &Reader, guid: u64) -> Option<u64> {
    reader.world.handle_for_guid(guid)?;
    manager_of_object(reader, guid).filter(|&id| id != 0)
}

pub(crate) fn set(guid: u64, bytes: &[u8]) {
    let Ok(mut readers) = READERS.lock() else {
        return;
    };
    let Some(reader) = readers.active.as_mut() else {
        return;
    };
    if let Some(manager) = owner(reader, guid) {
        reader.object_tuning.set(guid, manager, bytes);
    }
}

pub(crate) fn get(guid: u64) -> *mut c_void {
    let bytes = READERS.lock().ok().and_then(|readers| {
        let reader = readers.active.as_ref()?;
        reader.object_tuning.get(guid, owner(reader, guid)?)
    });
    bytes
        .as_deref()
        .map_or(ptr::null_mut(), buffers::byte_block)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_writes_do_not_clear_data_and_managers_cannot_read_each_others_values() {
        let mut data = Data::default();
        let mut source = [0, 255, 4];
        data.set(7, 2, &source);
        source[1] = 0;
        data.set(7, 2, &[]);
        assert_eq!(&*data.get(7, 2).unwrap(), &[0, 255, 4]);
        assert!(data.get(7, 3).is_none());
        let copy = data.get(7, 2).unwrap();
        data.set(7, 2, &source);
        assert_ne!(copy, data.get(7, 2).unwrap());
        data.forget(7);
        assert!(data.get(7, 2).is_none());
        data.set(7, 0, &source);
        assert!(data.get(7, 0).is_none());
    }
}
