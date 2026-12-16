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

fn snapshot(guid: u64) -> Option<Arc<[u8]>> {
    READERS.lock().ok().and_then(|readers| {
        let reader = readers.active.as_ref()?;
        reader.object_tuning.get(guid, owner(reader, guid)?)
    })
}

/// Mono aliases use a counted CoTaskMem block, released by the result marshaler.
pub(crate) fn get(guid: u64) -> *mut c_void {
    snapshot(guid)
        .as_deref()
        .map_or(ptr::null_mut(), buffers::byte_block)
}

/// The original return value is an Automation vector of unsigned bytes. The
/// caller owns a non-null descriptor. No entry and empty data both return null.
pub(crate) fn get_array(guid: u64) -> *mut c_void {
    let Some(bytes) = snapshot(guid) else {
        return ptr::null_mut();
    };
    crate::native::safearray::allocate(bytes.as_ref()).unwrap_or_else(|error| {
        eprintln!("World_GetGameObjTuningDataImpl failed to allocate a byte array: {error:#}");
        super::super::record_unimplemented("World_GetGameObjTuningDataImpl");
        ptr::null_mut()
    })
}

/// The FFI wrapper copies the borrowed SAFEARRAY before entering the world.
/// Null is an accepted input. A mismatched descriptor cannot be interpreted
/// as a byte buffer, even if it also has one-byte elements.
pub(crate) fn set_array(guid: u64, data: Option<Option<Vec<u8>>>) {
    match data {
        Some(Some(bytes)) if bytes.len() <= i32::MAX as usize => set(guid, &bytes),
        Some(None) => {}
        _ => {
            eprintln!("World_SetGameObjTuningDataImpl received an invalid Automation byte array");
            super::super::record_unimplemented("World_SetGameObjTuningDataImpl");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[allow(unsafe_code)]
    fn automation_input_remains_owned_by_the_caller_and_output_is_a_fresh_copy() {
        use crate::native::safearray;
        let mut data = Data::default();
        let values = [0u8, 0x80, 0xff, 0];
        let input = safearray::allocate(&values).unwrap();
        // SAFETY: this test owns both live descriptors and releases each once.
        unsafe {
            let copy = safearray::read::<u8>(input).unwrap().unwrap();
            data.set(4, 9, &copy);
            let stored = data.get(4, 9).unwrap();
            let output = safearray::allocate(stored.as_ref()).unwrap();
            assert_ne!(input, output);
            assert!(safearray::read::<i8>(input).is_none());
            safearray::destroy(input);
            data.forget(4);
            assert_eq!(safearray::read::<u8>(output), Some(Some(values.to_vec())));
            safearray::destroy(output);
        }
    }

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
