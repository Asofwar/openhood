//! Scoped native state for managed save diagnostics.

use std::{
    collections::BTreeMap,
    sync::{Mutex, PoisonError},
};
#[cfg(native_stubs)]
use std::{ffi::c_void, sync::OnceLock};

use anyhow::{anyhow, ensure, Context, Result};
use oh_world::native_objects::{NativeObjectState, NativeObjects, INVALID_NATIVE_OBJECT};

use crate::{saved_lot_groups::SavedLotBinding, saved_world_objects::SavedScriptBinding};

const READER_TAG: u32 = 0x4100_0000;
const READER_SLOT_MASK: u32 = 0x00ff_ffff;

static READERS: Mutex<Readers> = Mutex::new(Readers {
    last_slot: 0,
    active: None,
});

#[cfg(native_stubs)]
pub(super) type ProxyLookup = extern "system" fn(u64, i32) -> *mut c_void;
#[cfg(native_stubs)]
static PROXY_LOOKUP: OnceLock<ProxyLookup> = OnceLock::new();

#[cfg(native_stubs)]
pub(super) fn register_proxy_lookup(callback: Option<ProxyLookup>) -> i32 {
    i32::from(callback.is_some_and(|callback| PROXY_LOOKUP.set(callback).is_ok()))
}

pub(super) fn can_post_load(handle: u32) -> bool {
    READERS.lock().is_ok_and(|readers| {
        readers
            .active
            .as_ref()
            .is_some_and(|reader| reader.handle == handle && reader.unresolved.is_empty())
    })
}

struct Readers {
    last_slot: u32,
    active: Option<Reader>,
}

struct Reader {
    handle: u32,
    world: NativeObjects,
    global_object_group: u64,
    payload_types: Vec<Option<u32>>,
    unresolved: UnresolvedPayloads,
}

/// Counts unsuccessful managed requests, retaining the type for indexed payloads.
#[derive(Clone, Default)]
pub(crate) struct UnresolvedPayloads {
    pub(crate) missing: usize,
    pub(crate) unrestored: BTreeMap<u32, usize>,
}

impl UnresolvedPayloads {
    pub(crate) fn is_empty(&self) -> bool {
        self.missing == 0 && self.unrestored.is_empty()
    }
}

/// Owns one staged world and its reader handle until the load attempt ends.
pub(crate) struct SavedNativeReader {
    handle: u32,
    bindings: Vec<SavedScriptBinding>,
    lots: Vec<SavedLotBinding>,
    object_count: usize,
}

impl SavedNativeReader {
    pub(crate) fn mount(
        world: NativeObjects,
        scripts: impl IntoIterator<Item = SavedScriptBinding>,
        payload_types: Vec<Option<u32>>,
        global_object_group: u64,
        lots: Vec<SavedLotBinding>,
    ) -> Result<Self> {
        let mut bindings = Vec::new();
        for binding in scripts {
            let handle = world
                .handle_for_guid(binding.guid)
                .context("script object was not materialized")?;
            let index = world
                .get(handle)
                .and_then(|object| object.managed_record)
                .context("script object lacks its managed record")?;
            ensure!(
                index == binding.managed_record,
                "staged script object has a mismatched managed record"
            );
            bindings.push(binding);
        }

        let mut readers = READERS
            .lock()
            .map_err(|_| anyhow!("native reader lock was poisoned"))?;
        ensure!(
            readers.active.is_none(),
            "saved native reader already mounted"
        );
        let slot = readers
            .last_slot
            .checked_add(1)
            .filter(|slot| *slot <= READER_SLOT_MASK)
            .context("saved native reader handles exhausted")?;
        readers.last_slot = slot;
        let handle = READER_TAG | slot;
        let object_count = world.len();
        readers.active = Some(Reader {
            handle,
            world,
            global_object_group,
            payload_types,
            unresolved: UnresolvedPayloads::default(),
        });
        Ok(Self {
            handle,
            bindings,
            lots,
            object_count,
        })
    }

    pub(crate) fn handle(&self) -> u32 {
        self.handle
    }

    pub(crate) fn bindings(&self) -> &[SavedScriptBinding] {
        &self.bindings
    }

    pub(crate) fn lots(&self) -> &[SavedLotBinding] {
        &self.lots
    }

    pub(crate) fn object_count(&self) -> usize {
        self.object_count
    }

    pub(crate) fn unresolved(&self) -> Result<UnresolvedPayloads> {
        READERS
            .lock()
            .map_err(|_| anyhow!("native reader lock was poisoned"))?
            .active
            .as_ref()
            .filter(|reader| reader.handle == self.handle)
            .map(|reader| reader.unresolved.clone())
            .context("saved native reader was unmounted")
    }
}

impl Drop for SavedNativeReader {
    fn drop(&mut self) {
        let mut readers = READERS.lock().unwrap_or_else(PoisonError::into_inner);
        if readers
            .active
            .as_ref()
            .is_some_and(|reader| reader.handle == self.handle)
        {
            readers.active = None;
        }
    }
}

pub(crate) fn global_object_manager_id() -> u64 {
    READERS
        .lock()
        .ok()
        .and_then(|readers| {
            readers
                .active
                .as_ref()
                .map(|reader| reader.global_object_group)
        })
        .unwrap_or(0)
}

pub(crate) fn load_object(handle: u32, ordinal: i32) -> u32 {
    let Ok(ordinal) = usize::try_from(ordinal) else {
        return INVALID_NATIVE_OBJECT;
    };
    let Ok(mut readers) = READERS.lock() else {
        return INVALID_NATIVE_OBJECT;
    };
    let Some(reader) = readers
        .active
        .as_mut()
        .filter(|reader| reader.handle == handle)
    else {
        return INVALID_NATIVE_OBJECT;
    };
    // An indexed payload still needs its native service to reconstruct a real handle.
    let count = match reader.payload_types.get(ordinal).copied().flatten() {
        Some(type_id) => reader.unresolved.unrestored.entry(type_id).or_default(),
        None => &mut reader.unresolved.missing,
    };
    *count = count.saturating_add(1);
    INVALID_NATIVE_OBJECT
}

fn with_object<R>(guid: u64, read: impl FnOnce(&NativeObjectState) -> R) -> Option<R> {
    let readers = READERS.lock().ok()?;
    let world = &readers.active.as_ref()?.world;
    world.get(world.handle_for_guid(guid)?).map(read)
}

pub(crate) fn object_is_valid(guid: u64) -> i8 {
    i8::from(with_object(guid, |_| ()).is_some())
}

pub(crate) fn object_resource_key(guid: u64) -> [u8; 16] {
    let mut bytes = [0; 16];
    if let Some(key) = with_object(guid, |object| object.catalog).flatten() {
        bytes[..4].copy_from_slice(&key.type_id.to_le_bytes());
        bytes[4..8].copy_from_slice(&key.group.to_le_bytes());
        bytes[8..].copy_from_slice(&key.instance.to_le_bytes());
    }
    bytes
}

#[cfg(native_stubs)]
pub(crate) fn get_task(guid: u64, pre_init: i32) -> *mut c_void {
    if pre_init == 0
        || with_object(guid, |object| object.managed_record)
            .flatten()
            .is_none()
    {
        return std::ptr::null_mut();
    }
    // The scoped world lock is released before entering managed code.
    PROXY_LOOKUP
        .get()
        .map_or(std::ptr::null_mut(), |lookup| lookup(guid, pre_init))
}

#[cfg(test)]
mod tests {
    use super::*;
    use oh_dbpf::Tgi;

    #[test]
    fn exposes_placed_objects_but_rejects_unrestored_native_payloads() -> Result<()> {
        let guid = 0x1234_5678_8765_4321;
        let fixture = || {
            NativeObjects::from_saved([NativeObjectState {
                guid,
                group: 99,
                group_origin: [0.; 3],
                group_heading: 0.,
                catalog: Some(Tgi {
                    type_id: 0x1122_3344,
                    group: 0x5566_7788,
                    instance: 0x0102_0304_0506_0708,
                }),
                preset: None,
                visual: None,
                managed_record: Some(11),
                transform: None,
            }])
        };
        let binding = SavedScriptBinding {
            guid,
            managed_record: 11,
            task_stack_index: 12,
        };
        let world = fixture()?;
        let reader = SavedNativeReader::mount(
            world,
            [binding],
            vec![Some(0x1122), None, Some(0x3344)],
            57,
            vec![],
        )?;
        let handle = reader.handle();
        assert!(can_post_load(handle));
        assert_eq!(global_object_manager_id(), 57);
        assert_eq!(object_is_valid(guid), 1);
        assert_eq!(
            object_resource_key(guid),
            [0x44, 0x33, 0x22, 0x11, 0x88, 0x77, 0x66, 0x55, 8, 7, 6, 5, 4, 3, 2, 1]
        );
        assert_eq!(reader.bindings(), [binding]);
        assert!(reader.lots().is_empty());
        assert_eq!(reader.object_count(), 1);
        assert_eq!(handle >> 24, 0x41);
        assert_eq!(load_object(handle, 0), INVALID_NATIVE_OBJECT);
        assert_eq!(load_object(handle, 0), INVALID_NATIVE_OBJECT);
        assert_eq!(load_object(handle, 1), INVALID_NATIVE_OBJECT);
        assert_eq!(load_object(handle, 2), INVALID_NATIVE_OBJECT);
        assert_eq!(load_object(handle, 17), INVALID_NATIVE_OBJECT);
        assert_eq!(load_object(handle, -1), INVALID_NATIVE_OBJECT);
        assert_eq!(load_object(0, 17), INVALID_NATIVE_OBJECT);
        let unresolved = reader.unresolved()?;
        assert_eq!(unresolved.missing, 2);
        assert_eq!(unresolved.unrestored, [(0x1122, 2), (0x3344, 1)].into());
        assert!(!can_post_load(handle));
        drop(reader);
        assert_eq!(global_object_manager_id(), 0);
        assert_eq!(object_is_valid(guid), 0);
        assert_eq!(object_resource_key(guid), [0; 16]);
        assert_eq!(load_object(handle, 17), INVALID_NATIVE_OBJECT);
        let replacement = SavedNativeReader::mount(fixture()?, [binding], vec![], 59, vec![])?;
        assert_ne!(replacement.handle(), handle);
        assert_eq!(load_object(handle, 17), INVALID_NATIVE_OBJECT);
        assert!(replacement.unresolved()?.is_empty());
        Ok(())
    }

    #[test]
    fn script_binding_layout_matches_managed_probe() {
        use std::mem::{offset_of, size_of};

        assert_eq!(size_of::<SavedScriptBinding>(), 16);
        assert_eq!(offset_of!(SavedScriptBinding, guid), 0);
        assert_eq!(offset_of!(SavedScriptBinding, managed_record), 8);
        assert_eq!(offset_of!(SavedScriptBinding, task_stack_index), 12);
        assert_eq!(size_of::<SavedLotBinding>(), 16);
        assert_eq!(offset_of!(SavedLotBinding, id), 0);
        assert_eq!(offset_of!(SavedLotBinding, editable), 8);
        assert_eq!(offset_of!(SavedLotBinding, reserved), 12);
    }
}
