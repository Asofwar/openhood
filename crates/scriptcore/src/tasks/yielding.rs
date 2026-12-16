//! Native yielding calls have separate handles and an optional NOBJ interface.
//! Only a registered provider can recognize a saved body as a yielding call.

use crate::host_handles::Table;
use std::collections::{btree_map::Entry, BTreeMap};
use std::sync::{Arc, Mutex};

/// A provider owns the decoded object. Save eligibility can change while it is alive.
pub trait YieldObject: Send + Sync {
    /// Whether this call is currently safe to serialize.
    fn can_save(&self) -> bool;

    /// Encode the native object body, or report an unavailable persistence interface.
    fn encode(&self) -> Option<Vec<u8>>;
}

/// Validate the native payload and acquire a reference to its yielding interface.
pub type YieldReader = fn(&[u8]) -> Option<Arc<dyn YieldObject>>;

static READERS: Mutex<BTreeMap<u32, YieldReader>> = Mutex::new(BTreeMap::new());
static CALLS: Mutex<Table<Call>> = Mutex::new(Table::new());

#[derive(Clone)]
enum Call {
    External,
    Object(u32, Arc<dyn YieldObject>),
}

/// Bind a native service's NOBJ type once. Ordinary persisted objects have no
/// yielding interface and must never be accepted merely because their slot exists.
pub fn register_reader(type_id: u32, reader: YieldReader) -> bool {
    let mut readers = READERS.lock().unwrap_or_else(|error| error.into_inner());
    if let Entry::Vacant(entry) = readers.entry(type_id) {
        entry.insert(reader);
        true
    } else {
        false
    }
}

fn retain(call: Call) -> u32 {
    CALLS
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .insert_tagged(0x43, call)
}

/// A snapshot of a worker in an external operation holds an independent reference.
pub(super) fn external() -> u32 {
    retain(Call::External)
}

fn decode(type_id: u32, bytes: &[u8]) -> Option<Call> {
    let read = *READERS.lock().ok()?.get(&type_id)?;
    read(bytes).map(|object| Call::Object(type_id, object))
}

pub(crate) fn load(reader: u32, index: i32) -> u32 {
    if reader >> 24 != 0x41 || index < 0 {
        return 0;
    }
    crate::native_writer::load_yield(reader, index)
        .and_then(|(type_id, bytes)| decode(type_id, &bytes))
        .map_or(0, retain)
}

fn writable(handle: u32) -> Option<(u32, Arc<dyn YieldObject>)> {
    // Keep the service and descriptor locks out of provider callbacks.
    let call = CALLS.lock().ok()?.get(&handle)?.clone();
    match call {
        Call::Object(kind, object) if object.can_save() => Some((kind, object)),
        _ => None,
    }
}

pub(crate) fn can_save(handle: u32) -> bool {
    writable(handle).is_some()
}

pub(crate) fn save(writer: u32, handle: u32) -> i32 {
    if !matches!(writer >> 24, 0x42 | 0x44) {
        return -1;
    }
    let Some((type_id, object)) = writable(handle) else {
        return -1;
    };
    let Some(bytes) = object.encode() else {
        return -1;
    };
    crate::native_writer::save_yield(writer, handle, type_id, bytes)
}

pub(crate) fn release(handle: u32) {
    let removed = CALLS
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .remove(&handle);
    drop(removed);
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Wait(u8);

    impl YieldObject for Wait {
        fn can_save(&self) -> bool {
            self.0 != 0
        }

        fn encode(&self) -> Option<Vec<u8>> {
            Some(vec![self.0])
        }
    }

    #[test]
    fn only_a_registered_interface_can_be_loaded_and_retained() {
        const KIND: u32 = 701;
        assert!(decode(KIND, &[5]).is_none());
        assert!(register_reader(KIND, |bytes| match bytes {
            [amount] => Some(Arc::new(Wait(*amount))),
            _ => None,
        }));
        assert!(!register_reader(KIND, |_| None));
        assert!(decode(KIND, &[]).is_none());
        let a = retain(decode(KIND, &[5]).unwrap());
        let b = retain(decode(KIND, &[0]).unwrap());
        let external = external();
        assert_eq!(a >> 24, 0x43);
        assert!(can_save(a));
        assert!(!can_save(b));
        assert!(!can_save(external));
        assert_eq!(writable(a).unwrap().1.encode(), Some(vec![5]));
        assert_eq!(save(0x4100_0001, a), -1);
        assert_eq!(save(0x4200_0001, b), -1);
        let writer = crate::native_writer::create();
        assert_eq!(save(writer, b), -1);
        assert_eq!(save(writer, external), -1);
        assert_eq!(save(writer, a), 0);
        assert_eq!(save(writer, a), 0);
        let other = retain(decode(KIND, &[5]).unwrap());
        assert_eq!(save(writer, other), 1);
        release(other);
        assert_eq!(save(writer, other), -1);
        crate::native_writer::destroy(writer);
        assert_eq!(save(writer, a), -1);
        release(b);
        release(external);
        assert!(can_save(a));
        release(a);
        release(a);
        assert!(!can_save(a));
    }
}
