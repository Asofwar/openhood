//! A collection that knows when it was last changed.

#[cfg(native_stubs)]
use std::collections::{HashMap, HashSet};

/// A set with the revision of its last mutable access. Revisions come
/// from one process-wide counter, so a set with an unchanged revision is
/// unchanged, whichever routing it belongs to.
pub(crate) struct Tracked<T> {
    value: T,
    revision: u64,
}

fn next_revision() -> u64 {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

impl<T: Default> Default for Tracked<T> {
    fn default() -> Self {
        Self {
            value: T::default(),
            revision: next_revision(),
        }
    }
}

// A no-op edit keeps the revision, so searches keep sharing their tables.
#[cfg(native_stubs)]
impl<T: Eq + std::hash::Hash> Tracked<HashSet<T>> {
    pub(crate) fn insert(&mut self, value: T) -> bool {
        !self.value.contains(&value) && std::ops::DerefMut::deref_mut(self).insert(value)
    }

    pub(crate) fn remove(&mut self, value: &T) -> bool {
        self.value.contains(value) && std::ops::DerefMut::deref_mut(self).remove(value)
    }
}

#[cfg(native_stubs)]
impl<K: Eq + std::hash::Hash, V> Tracked<HashMap<K, V>> {
    pub(crate) fn take(&mut self, key: &K) -> Option<V> {
        self.value.contains_key(key).then_some(())?;
        std::ops::DerefMut::deref_mut(self).remove(key)
    }

    // The predicate only reads values, so a pass that removes nothing
    // cannot change the map without a new revision.
    pub(crate) fn retain(&mut self, mut keep: impl FnMut(&K, &V) -> bool) {
        if self.value.iter().any(|(key, value)| !keep(key, value)) {
            std::ops::DerefMut::deref_mut(self).retain(|key, value| keep(key, value));
        }
    }
}

#[cfg(native_stubs)]
impl<T> Tracked<T> {
    pub(crate) fn revision(&self) -> u64 {
        self.revision
    }

    pub(crate) fn touch(&mut self) {
        self.revision = next_revision();
    }
}

impl<T> std::ops::Deref for Tracked<T> {
    type Target = T;

    fn deref(&self) -> &T {
        &self.value
    }
}

impl<T> std::ops::DerefMut for Tracked<T> {
    fn deref_mut(&mut self) -> &mut T {
        self.revision = next_revision();
        &mut self.value
    }
}

#[cfg(all(native_stubs, test))]
mod tests {
    #[test]
    fn only_a_change_moves_a_tracked_revision() {
        let mut set = super::Tracked::<std::collections::HashSet<u64>>::default();
        let other = super::Tracked::<std::collections::HashSet<u64>>::default();
        assert_ne!(set.revision, other.revision);
        let created = set.revision;
        assert!(!set.contains(&1));
        assert_eq!(set.revision, created);
        assert!(!set.remove(&1));
        assert_eq!(set.revision, created);
        set.insert(1);
        let inserted = set.revision;
        assert!(inserted > created);
        assert!(!set.insert(1));
        assert_eq!(set.revision, inserted);
        let mut map = super::Tracked::<std::collections::HashMap<u64, u8>>::default();
        map.insert(1, 2);
        let filled = map.revision;
        map.retain(|_, _| true);
        assert_eq!(map.revision, filled);
        map.retain(|&key, _| key != 1);
        assert!(map.revision > filled && map.is_empty());
    }
}
