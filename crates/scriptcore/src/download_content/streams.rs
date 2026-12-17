//! Managed payloads keep resource keys, object identifiers and script bytes
//! separate. Table positions are observable, including zero and duplicate keys.

use super::source::Reader;
use crate::{native, resources, save_stream_bridge::buffers, slots};
use oh_dbpf::Tgi;
use std::ffi::c_void;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Transfer {
    pub(super) keys: Vec<Tgi>,
    pub(super) ids: Vec<u64>,
    pub(super) script: Vec<u8>,
}

impl Reader<'_> {
    pub(super) fn table(&mut self) -> Option<Vec<Tgi>> {
        let count = self.u32()? as usize;
        if count > self.0.len() / 16 {
            return None;
        }
        (0..count).map(|_| self.key()).collect()
    }
    pub(super) fn ids(&mut self, n: usize) -> Option<Vec<u64>> {
        if n > self.0.len() / 8 {
            return None;
        }
        (0..n).map(|_| self.u64()).collect()
    }
    pub(super) fn blob(&mut self) -> Option<Vec<u8>> {
        let n = self.u32()? as usize;
        let bytes = self.0.get(..n)?.to_vec();
        self.0 = &self.0[n..];
        Some(bytes)
    }
    pub(super) fn igt(&mut self) -> Option<Tgi> {
        Some(Tgi {
            instance: self.u64()?,
            group: self.u32()?,
            type_id: self.u32()?,
        })
    }
}

#[link(name = "ole32")]
extern "system" {
    fn CoTaskMemFree(ptr: *mut c_void);
}

struct Block(*mut c_void);
impl Drop for Block {
    fn drop(&mut self) {
        // SAFETY: the native allocators above return task memory. Ownership
        // leaves the block only once all three allocations have succeeded.
        unsafe { CoTaskMemFree(self.0) }
    }
}
impl Block {
    fn transfer(self) -> *mut c_void {
        let ptr = self.0;
        std::mem::forget(self);
        ptr
    }
}

/// # Safety
/// A non-null buffer must be a pinned descriptor from StreamBufferMarshaler.
pub(super) unsafe fn copy_bytes(raw: *const c_void) -> Option<Vec<u8>> {
    if raw.is_null() {
        return Some(Vec::new());
    }
    // SAFETY: the pin remains live through this copy.
    unsafe { buffers::with_bytes(raw, |bytes| Some(bytes.to_vec())) }
}

impl Transfer {
    /// # Safety
    /// Key and script arguments are pinned descriptors. The id argument is a
    /// counted array held by SlotNamesMarshaler for the duration of this call.
    pub(super) unsafe fn input(
        keys: *const c_void,
        ids: *const c_void,
        script: *const c_void,
    ) -> Option<Self> {
        // SAFETY: only aliases with the three content parameter adapters call this.
        let (keys, ids, script) = unsafe {
            (
                copy_bytes(keys)?,
                native::object_ids(ids)?.unwrap_or_default(),
                copy_bytes(script)?,
            )
        };
        Self::decode(&keys, ids, script)
    }

    pub(super) fn decode(keys: &[u8], ids: Vec<u64>, script: Vec<u8>) -> Option<Self> {
        let keys = if keys.is_empty() {
            Vec::new()
        } else {
            Reader(keys).table()?
        };
        Some(Self { keys, ids, script })
    }

    /// # Safety
    /// Every output points at a distinct slot supplied by AdjustContentOutputs.
    pub(super) unsafe fn publish(
        &self,
        keys: *mut c_void,
        ids: *mut c_void,
        script: *mut c_void,
    ) -> Option<()> {
        if keys.is_null() || ids.is_null() || script.is_null() {
            return None;
        }
        let table = super::sim_storage::key_table(&self.keys)?;
        let words = self
            .ids
            .iter()
            .flat_map(|v| [*v as u32, (*v >> 32) as u32])
            .collect::<Vec<_>>();
        let table = Block(resources::counted_bytes(&table).ok()?);
        let names = Block(slots::allocate_counted_words(&words).ok()?);
        let bytes = Block(resources::counted_bytes(&self.script).ok()?);
        // SAFETY: each target is the address of a managed IntPtr local. The
        // corresponding conversion routine adopts and releases it on return.
        unsafe {
            keys.cast::<*mut c_void>().write_unaligned(table.transfer());
            ids.cast::<*mut c_void>().write_unaligned(names.transfer());
            script
                .cast::<*mut c_void>()
                .write_unaligned(bytes.transfer());
        }
        Some(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn table_indices_survive_the_managed_boundary() {
        let key = Tgi {
            type_id: 0x101,
            group: 0x202,
            instance: 0x3030_3030_0404_0404,
        };
        let keys = [key, resources::managed_key([0; 16]), key];
        let bytes = super::super::sim_storage::key_table(&keys).unwrap();
        assert_eq!(Reader(&bytes).table().unwrap(), keys);
        assert!(Reader(&bytes[0..bytes.len() - 1]).table().is_none());
        assert!(Reader(&u32::MAX.to_le_bytes()).table().is_none());
    }
}
