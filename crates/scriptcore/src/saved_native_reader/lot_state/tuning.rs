//! Opaque, per-manager script data. Ownership ends when an object leaves
//! that manager. Neither Mono memory nor a pointer to a native object escapes.
use super::super::{manager_of_object, Reader, READERS};
use crate::save_stream_bridge::buffers;
use oh_dbpf::Package;
use oh_formats::types::LOT_OBJECT_TUNING;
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

/// Gives `add` each object of a table that the builder of a world left for one
/// manager. `None` when the table is cut, after the entries before the cut. The
/// original takes no table of a later version.
fn read_table(mut rest: &[u8], mut add: impl FnMut(u64, &[u8])) -> Option<()> {
    fn take<const N: usize>(rest: &mut &[u8]) -> Option<[u8; N]> {
        let (head, tail) = rest.split_first_chunk()?;
        *rest = tail;
        Some(*head)
    }
    if u16::from_le_bytes(take(&mut rest)?) > 1 {
        return None;
    }
    for _ in 0..u32::from_le_bytes(take(&mut rest)?) {
        let guid = u64::from_le_bytes(take(&mut rest)?);
        let size = u32::from_le_bytes(take(&mut rest)?) as usize;
        add(guid, rest.get(..size)?);
        rest = &rest[size..];
    }
    Some(())
}

/// Reads what the builder of the world left for its objects. The original
/// looks the table of a manager up by the key alone, and a save has none, so
/// the one of the installed world `base` also serves a save.
pub(crate) fn load(handle: u32, world: &Package, base: Option<&Package>) {
    let mut data = Data::default();
    for package in base.into_iter().chain([world]) {
        for entry in package.entries() {
            let key = entry.tgi;
            if (key.type_id, key.group) != (LOT_OBJECT_TUNING, 0) || !entry.has_stream() {
                continue;
            }
            data.0.retain(|_, (manager, _)| *manager != key.instance);
            let read = package.read(entry).ok();
            let read = read.and_then(|bytes| {
                read_table(&bytes, |guid, bytes| data.set(guid, key.instance, bytes))
            });
            if read.is_none() {
                eprintln!("The object tuning of lot {:016X} is cut", key.instance);
            }
        }
    }
    let Ok(mut readers) = READERS.lock() else {
        return;
    };
    if let Some(reader) = readers.active.as_mut().filter(|r| r.handle == handle) {
        reader.object_tuning = data;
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

    fn table(version: u16, count: u32, entries: &[(u64, &[u8])]) -> Vec<u8> {
        let mut data = version.to_le_bytes().to_vec();
        data.extend(count.to_le_bytes());
        for (guid, bytes) in entries {
            data.extend(guid.to_le_bytes());
            data.extend((bytes.len() as u32).to_le_bytes());
            data.extend(*bytes);
        }
        data
    }

    #[test]
    fn a_table_of_a_lot_names_each_object_until_it_is_cut() {
        let whole = table(1, 2, &[(5, &[1, 2, 3]), (6, &[4])]);
        let read = |data: &[u8]| {
            let mut found = Vec::new();
            let read = read_table(data, |guid, bytes| found.push((guid, bytes.to_vec())));
            (found, read.is_some())
        };
        let [first, second] = [(5, vec![1, 2, 3]), (6, vec![4])];
        assert_eq!(read(&whole), (vec![first.clone(), second], true));
        assert_eq!(read(&whole[..whole.len() - 1]), (vec![first], false));
        assert_eq!(read(&table(1, 0, &[])), (vec![], true));
        assert_eq!(read(&table(1, u32::MAX, &[])), (vec![], false));
        assert_eq!(read(&table(2, 1, &[(5, &[1])])), (vec![], false));
        assert_eq!(read(&[1]), (vec![], false));
    }

    #[test]
    fn an_object_gets_what_the_builder_of_its_world_left_for_it() -> anyhow::Result<()> {
        use crate::saved_native_reader::{SavedNativeReader, TEST_WORLD};
        use oh_world::native_objects::{NativeObjectState, NativeObjects, NativeTransform};

        let _guard = TEST_WORLD
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        const GLOBAL: u64 = 1;
        let object = |guid| NativeObjectState {
            guid,
            group: GLOBAL,
            group_origin: [0.; 3],
            group_heading: 0.,
            destination_frame: Some(Default::default()),
            spatial: Default::default(),
            sacs: false,
            audio: false,
            lighting_dimmer: None,
            catalog: None,
            preset: None,
            visual: None,
            slot_resource: None,
            managed_record: None,
            location: None,
            transform: Some(NativeTransform {
                position: [0.; 3],
                rotation: [0., 0., 0., 1.],
                parent: None,
            }),
        };
        let objects = NativeObjects::from_saved([object(5), object(6)])?;
        let mounted = SavedNativeReader::mount(
            objects,
            [],
            vec![],
            GLOBAL,
            vec![],
            Default::default(),
            None,
        )?;
        let package = |tables: &[(u64, Vec<u8>)]| -> anyhow::Result<Package> {
            let mut writer = oh_dbpf::PackageWriter::new();
            for (instance, table) in tables {
                let key = oh_dbpf::Tgi {
                    type_id: LOT_OBJECT_TUNING,
                    group: 0,
                    instance: *instance,
                };
                writer.add(key, table, false)?;
            }
            Ok(Package::from_bytes(writer.finish()?)?)
        };
        let own = table(1, 1, &[(5, &[1, 2])]);
        let town = package(&[(GLOBAL, own), (9, table(1, 1, &[(6, &[3])]))])?;
        load(mounted.handle(), &town, None);
        assert_eq!(snapshot(5).as_deref(), Some(&[1, 2][..]));
        // The table of another lot is not for this object.
        assert_eq!(snapshot(6), None);

        load(mounted.handle(), &package(&[])?, Some(&town));
        assert_eq!(snapshot(5).as_deref(), Some(&[1, 2][..]));
        let edited = package(&[(GLOBAL, table(1, 1, &[(6, &[7])]))])?;
        load(mounted.handle(), &edited, Some(&town));
        assert_eq!([snapshot(5), snapshot(6)], [None, Some(Arc::from([7]))]);
        Ok(())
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
