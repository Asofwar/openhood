//! Resource key searches of `Sims3.SimIFace.CAS.KeySearch`.
//!
//! `CASUtils_CreateKeySearchImpl` (`0x5A9150`) asks the resource manager for
//! every key of one type (filter `0x5949F0` compares only the type), sorts
//! the keys (`0x4AFC60`), drops repeated keys (`0x4AF840`) and registers the
//! search in the handle table under prefix `0x35`. The comparator
//! (`0x4AF530`) reads the native key `{instance, type, group}` as dwords in
//! the order instance low, instance high, group, type.

use std::collections::BTreeMap;
use std::sync::{LazyLock, Mutex, MutexGuard};

use oh_dbpf::Tgi;

const HANDLE_PREFIX: u32 = 0x3500_0000;
const HANDLE_MASK: u32 = 0x00ff_ffff;

static SEARCHES: LazyLock<Mutex<Searches>> = LazyLock::new(|| Mutex::new(Searches::default()));

struct Search {
    keys: Vec<Tgi>,
    /// `+0x14`: none before the first `MoveNext`, then the key index, which
    /// stops at the end of the keys.
    current: Option<usize>,
}

#[derive(Default)]
struct Searches {
    last: u32,
    searches: BTreeMap<u32, Search>,
}

impl Searches {
    fn create(&mut self, mut keys: Vec<Tgi>) -> u32 {
        keys.sort_unstable_by_key(|key| {
            (
                key.instance as u32,
                (key.instance >> 32) as u32,
                key.group,
                key.type_id,
            )
        });
        keys.dedup();
        let mut handle = self.last;
        loop {
            handle = HANDLE_PREFIX | (handle.wrapping_add(1) & HANDLE_MASK);
            if handle != HANDLE_PREFIX && !self.searches.contains_key(&handle) {
                break;
            }
        }
        self.last = handle;
        self.searches.insert(
            handle,
            Search {
                keys,
                current: None,
            },
        );
        handle
    }

    /// `0x5A7830`.
    fn move_next(&mut self, handle: u32) -> bool {
        let Some(search) = self.searches.get_mut(&handle) else {
            return false;
        };
        let next = match search.current {
            None if search.keys.is_empty() => return false,
            None => 0,
            Some(index) => (index + 1).min(search.keys.len()),
        };
        search.current = Some(next);
        next < search.keys.len()
    }

    /// `0x5A7C90`: the zero key before the first step, after the last key and
    /// for an unknown handle.
    fn current(&self, handle: u32) -> Option<Tgi> {
        let search = self.searches.get(&handle)?;
        search.keys.get(search.current?).copied()
    }

    /// `0x5AA820`.
    fn free(&mut self, handle: u32) {
        self.searches.remove(&handle);
    }
}

fn lock() -> MutexGuard<'static, Searches> {
    SEARCHES
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// `CASUtils_CreateKeySearchImpl`.
#[cfg(native_stubs)]
pub(crate) fn create(type_id: u32) -> u32 {
    lock().create(crate::resources::keys_of_type(type_id))
}

/// `CASUtils_KeySearchCompleteImpl` (`0x5A5120`): the search finished in its
/// constructor, so every handle answers true.
pub(crate) fn complete(_handle: u32) -> bool {
    true
}

/// `CASUtils_KeySearchMoveNextImpl`.
pub(crate) fn move_next(handle: u32) -> bool {
    lock().move_next(handle)
}

/// `CASUtils_KeySearchGetCurrentImpl` in managed `ResourceKey` order: type,
/// group, instance.
pub(crate) fn current(handle: u32) -> [u8; 16] {
    let mut bytes = [0; 16];
    if let Some(key) = lock().current(handle) {
        bytes[..4].copy_from_slice(&key.type_id.to_le_bytes());
        bytes[4..8].copy_from_slice(&key.group.to_le_bytes());
        bytes[8..].copy_from_slice(&key.instance.to_le_bytes());
    }
    bytes
}

/// `CASUtils_KeySearchFreeSearchImpl`.
pub(crate) fn free(handle: u32) {
    lock().free(handle);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(group: u32, instance: u64) -> Tgi {
        Tgi {
            type_id: 0x0604_abda,
            group,
            instance,
        }
    }

    #[test]
    fn keys_come_in_ts3w_order_without_repeats() {
        let mut searches = Searches::default();
        let handle = searches.create(vec![
            key(0, 0x0000_0001_0000_0002),
            key(1, 0x0000_0002_0000_0001),
            key(0, 0x0000_0002_0000_0001),
            key(0, 0x0000_0001_0000_0002),
        ]);
        assert_eq!(handle, 0x3500_0001);
        assert_eq!(searches.current(handle), None);
        let mut seen = Vec::new();
        while searches.move_next(handle) {
            seen.push(searches.current(handle).unwrap());
        }
        assert_eq!(
            seen,
            [
                key(0, 0x0000_0002_0000_0001),
                key(1, 0x0000_0002_0000_0001),
                key(0, 0x0000_0001_0000_0002),
            ]
        );
        assert_eq!(searches.current(handle), None);
        assert!(!searches.move_next(handle));
        searches.free(handle);
        assert!(!searches.move_next(handle));
    }

    #[test]
    fn an_empty_search_ends_at_once() {
        let mut searches = Searches::default();
        let first = searches.create(Vec::new());
        let second = searches.create(Vec::new());
        assert_eq!(second, 0x3500_0002);
        assert!(!searches.move_next(first));
        assert_eq!(searches.current(first), None);
        assert!(complete(first));
    }
}
