//! Resource key and CAS part cursors. See docs/scriptcore/CASUtils.md.
//!
//! `CASUtils_CreateKeySearchImpl` filters resources by type alone, sorts the
//! matching keys and removes duplicates before registering the search with
//! handle prefix `0x35`. The native key layout is `{instance, type, group}`.
//! The sort compares the low and high 32-bit words of the instance in that
//! order, followed by the group and type.

use std::collections::BTreeMap;
use std::sync::{LazyLock, Mutex, MutexGuard};

use oh_dbpf::Tgi;

static SEARCHES: LazyLock<Mutex<Searches>> = LazyLock::new(|| Mutex::new(Searches::default()));

struct Search {
    keys: Vec<Tgi>,
    /// `+0x14`: none before the first `MoveNext`, then the key index, which
    /// stops at the end of the keys.
    current: Option<usize>,
}

#[derive(Default)]
struct Searches {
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
        let handle = crate::resource_handle::allocate();
        if handle == 0 {
            return 0;
        }
        self.searches.insert(
            handle,
            Search {
                keys,
                current: None,
            },
        );
        handle
    }

    /// Advances to the next key and reports whether the cursor points to a result.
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

    /// An unknown handle or a cursor before the first or past the last key
    /// yields `None`, which the native interface exposes as the zero key.
    fn current(&self, handle: u32) -> Option<Tgi> {
        let search = self.searches.get(&handle)?;
        search.keys.get(search.current?).copied()
    }

    /// Releases the search and its keys. Unknown handles have no effect.
    fn free(&mut self, handle: u32) {
        if self.searches.remove(&handle).is_some() {
            crate::resource_handle::release(handle);
        }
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
    let keys = crate::resources::keys_of_type(type_id);
    lock().create(keys)
}

/// `CASUtils_KeySearchCompleteImpl` returns true for every handle because
/// creation finishes the search synchronously.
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

/// Read the part for the same key without advancing the cursor. A missing
/// catalog entry leaves a zeroed part at that position in the search.
pub(crate) fn current_part(handle: u32) -> [u8; 72] {
    crate::resources::cas_part_load(current(handle))
}

/// Release either kind of search.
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
        assert_eq!(handle >> 24, 0x35);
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
    fn the_part_reader_shares_the_key_cursor_and_does_not_skip_missing_parts() {
        let wrong_type = key(2, 1);
        let next = Tgi {
            type_id: oh_formats::types::CASP,
            group: 3,
            instance: 2,
        };
        let handle = lock().create(vec![next, wrong_type, next]);
        assert!(complete(handle));
        assert_eq!(current_part(handle), [0; 72]);
        assert!(move_next(handle));
        assert_eq!(current_part(handle), [0; 72]);
        assert_eq!(crate::resources::managed_key(current(handle)), wrong_type);
        assert!(move_next(handle));
        assert_eq!(crate::resources::managed_key(current(handle)), next);
        assert!(!move_next(handle));
        assert_eq!(current_part(handle), [0; 72]);
        assert!(!move_next(handle));
        free(handle);
        free(handle);
        assert!(complete(handle));
        assert!(!move_next(handle));
        assert_eq!(current_part(handle), [0; 72]);
    }

    #[test]
    fn empty_and_nonempty_searches_have_separate_handles_and_cursors() {
        let mut searches = Searches::default();
        let first = searches.create(Vec::new());
        let second = searches.create(vec![key(0, 1)]);
        assert_eq!(second >> 24, 0x35);
        assert_ne!(first, second);
        assert!(!searches.move_next(first));
        assert_eq!(searches.current(first), None);
        assert!(complete(first));
        assert!(searches.move_next(second));
        searches.free(first);
        searches.free(first);
        assert_eq!(searches.current(second), Some(key(0, 1)));
        searches.free(second);
    }

    #[test]
    fn search_handles_share_one_namespace_across_owners() {
        let mut left = Searches::default();
        let mut right = Searches::default();
        let first = left.create(Vec::new());
        let second = right.create(Vec::new());
        assert_ne!(first, second);
        left.free(first);
        right.free(second);
    }
}
