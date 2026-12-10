//! Slot-table lookups backed by exact saved or installed resources.

use std::{ffi::c_void, mem::size_of, ptr};

use anyhow::{ensure, Context, Result};
use oh_dbpf::Tgi;
use oh_formats::lot;

use crate::{resources, save_resource_scope, saved_native_reader};

pub(super) enum SlotCategory {
    Routing,
    Containment,
}

impl SlotCategory {
    fn entry_point(&self) -> &'static str {
        match self {
            Self::Routing => "Slots_GetRoutingSlotNamesImpl",
            Self::Containment => "Slots_GetContainmentSlotNamesImpl",
        }
    }

    fn parse_names(&self, bytes: &[u8]) -> Result<Vec<u32>> {
        Ok(match self {
            Self::Routing => lot::parse_routing_slots(bytes)?
                .into_iter()
                .map(|slot| slot.name_hash)
                .collect(),
            Self::Containment => lot::parse_containment_slot_names(bytes)?,
        })
    }
}

#[link(name = "ole32")]
extern "system" {
    fn CoTaskMemAlloc(bytes: usize) -> *mut c_void;
}

pub(super) fn read_slot_resource<T>(key: Tgi, decode: impl Fn(&[u8]) -> Result<T>) -> Result<T> {
    ensure!(key.type_id == lot::RSLT_TYPE, "invalid slot key {key}");
    if let Some(table) = save_resource_scope::with_resource(&key, &decode)? {
        return Ok(table);
    }
    let vfs = resources::player_vfs()?;
    let entry = vfs
        .get(&key)
        .with_context(|| format!("missing installed slot resource {key}"))?;
    decode(&vfs.read(&entry)?)
}

/// Returns a count-prefixed uint32 array owned by the custom Mono result marshaler.
pub(super) fn slot_names(guid: u64, category: SlotCategory) -> *mut c_void {
    let Some(key) = saved_native_reader::object_slot_resource(guid) else {
        return ptr::null_mut();
    };
    let result = read_slot_resource(key, |bytes| category.parse_names(bytes))
        .and_then(|names| allocate_names(&names));
    match result {
        Ok(buffer) => buffer,
        Err(_) => {
            saved_native_reader::record_unimplemented(category.entry_point());
            ptr::null_mut()
        }
    }
}

fn allocate_names(names: &[u32]) -> Result<*mut c_void> {
    if names.is_empty() {
        return Ok(ptr::null_mut());
    }
    ensure!(
        names.len() < i32::MAX as usize / size_of::<u32>(),
        "slot names exceed Mono array size"
    );
    let bytes = (names.len() + 1) * size_of::<u32>();
    let result = unsafe { CoTaskMemAlloc(bytes) }.cast::<u32>();
    ensure!(!result.is_null(), "cannot allocate slot names");
    // The count and names remain valid until SlotNamesMarshaler copies and frees the block.
    unsafe {
        result.write(names.len() as u32);
        ptr::copy_nonoverlapping(names.as_ptr(), result.add(1), names.len());
    }
    Ok(result.cast())
}
