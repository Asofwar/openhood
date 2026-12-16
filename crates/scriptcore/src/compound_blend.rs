//! CAS compound blend handles. The managed finalizer releases each load independently.

use std::collections::HashMap;
use std::ffi::c_void;
use std::ptr::null_mut;
use std::sync::{LazyLock, Mutex, MutexGuard, PoisonError};

use oh_dbpf::Tgi;
use oh_formats::compound_blend::{parse, CompoundBlend};
use oh_formats::types;

use crate::{resource_handle, resources, save_resource_scope};

// Compound presets omit this instance. Outfits keep its slot but clear its contents.
pub(crate) const EXCLUDED_INSTANCE: u64 = 0xb4f4_a465_070d_fd80;

type Blends = HashMap<u32, CompoundBlend>;
static BLENDS: LazyLock<Mutex<Blends>> = LazyLock::new(Mutex::default);

fn lock() -> MutexGuard<'static, Blends> {
    BLENDS.lock().unwrap_or_else(PoisonError::into_inner)
}

fn read(key: Tgi) -> Option<CompoundBlend> {
    if key.type_id != types::COMPOUND_BLEND {
        return None;
    }
    if let Some(value) = save_resource_scope::with_resource(&key, |bytes| Ok(parse(bytes)?)).ok()? {
        return Some(value);
    }
    let catalog = resources::player_vfs().ok()?;
    let resource = catalog.get(&key)?;
    parse(&catalog.read(&resource).ok()?).ok()
}

/// Publish only fully decoded presets and keep the original order of active entries.
pub(crate) fn load(key: [u8; 16]) -> u32 {
    let Some(mut blend) = read(resources::managed_key(key)) else {
        return 0;
    };
    blend
        .entries
        .retain(|entry| entry.amount != 0.0 && entry.key.instance != EXCLUDED_INSTANCE);
    let handle = resource_handle::allocate();
    if handle != 0 {
        lock().insert(handle, blend);
    }
    handle
}

pub(crate) fn free(handle: u32) {
    crate::blend_unit::free(handle);
}

pub(crate) fn remove(handle: u32) -> bool {
    lock().remove(&handle).is_some()
}

pub(crate) fn region(handle: u32) -> u32 {
    lock().get(&handle).map_or(0, |blend| blend.region)
}

pub(crate) fn age_gender(handle: u32) -> u32 {
    lock().get(&handle).map_or(0, |blend| blend.age_gender)
}

pub(crate) fn count(handle: u32) -> u32 {
    lock()
        .get(&handle)
        .map_or(0, |blend| blend.entries.len() as u32)
}

/// A nonempty name is returned as a fresh, Mono-owned wide string.
pub(crate) fn name(handle: u32) -> *mut c_void {
    lock()
        .get(&handle)
        .filter(|blend| !blend.name.is_empty())
        .and_then(|blend| resources::task_string(&blend.name, 0u16).ok())
        .map_or(null_mut(), |value| value.cast())
}

/// BlendInfo contains the managed key and weight. Its own region remains zero.
pub(crate) fn info(handle: u32, index: u32) -> [u8; 24] {
    let mut bytes = [0; 24];
    if let Some(entry) = lock()
        .get(&handle)
        .and_then(|blend| blend.entries.get(index as usize))
    {
        bytes[..16].copy_from_slice(&resources::managed_key_bytes(Some(entry.key)));
        bytes[16..20].copy_from_slice(&entry.amount.to_le_bytes());
    }
    bytes
}

#[cfg(test)]
mod tests;
