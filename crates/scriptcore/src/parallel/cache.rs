//! Memoized world queries invalidated by change counters.

use std::collections::HashMap;
use std::hash::Hash;

/// Part of the world a query result depends on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Scope {
    /// Any object anywhere, for global and range queries.
    World,
    /// Objects that belong to one lot, by lot id.
    Lot(u64),
}

/// Change counters for the world and for each lot.
///
/// Every mutation that a query could observe (object added, removed, moved,
/// reparented, flags changed) must call [`Self::touch`] with the lot it
/// affects. Touching a lot also advances the world counter. A lot's stamp is
/// the world generation of its last change, so stamps never repeat.
#[derive(Debug, Clone, Default)]
pub struct WorldGenerations {
    world: u64,
    floor: u64,
    lots: HashMap<u64, u64>,
}

impl WorldGenerations {
    /// Creates counters at generation zero.
    pub fn new() -> Self {
        Self::default()
    }

    /// Records a change; `lot` is `None` for objects outside every lot.
    pub fn touch(&mut self, lot: Option<u64>) {
        self.world += 1;
        if let Some(lot) = lot {
            self.lots.insert(lot, self.world);
        }
    }

    /// Records a change that may affect every lot, such as loading a group.
    pub fn touch_all(&mut self) {
        self.world += 1;
        self.floor = self.world;
    }

    /// Returns the current generation of `scope`.
    pub fn stamp(&self, scope: Scope) -> u64 {
        match scope {
            Scope::World => self.world,
            Scope::Lot(lot) => self.lots.get(&lot).copied().unwrap_or(0).max(self.floor),
        }
    }
}

/// Lookup counters for a [`QueryCache`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CacheStats {
    /// Lookups answered from the cache.
    pub hits: u64,
    /// Lookups that ran the query.
    pub misses: u64,
    /// Verified hits whose cached value differed from a fresh query.
    pub mismatches: u64,
}

struct Entry<V> {
    scope: Scope,
    stamp: u64,
    value: V,
}

/// Cache of query results keyed by the full query arguments.
///
/// In verify mode every hit also runs the query and returns the fresh value,
/// counting mismatches; use it in differential runs to prove that the
/// invalidation rules cover every mutation.
pub struct QueryCache<K, V> {
    entries: HashMap<K, Entry<V>>,
    capacity: usize,
    verify: bool,
    stats: CacheStats,
}

impl<K: Eq + Hash, V: Clone + PartialEq> QueryCache<K, V> {
    /// Creates a cache holding at most `capacity` results.
    pub fn new(capacity: usize) -> Self {
        Self {
            entries: HashMap::new(),
            capacity: capacity.max(1),
            verify: false,
            stats: CacheStats::default(),
        }
    }

    /// Enables or disables verification of every hit.
    pub fn set_verify(&mut self, verify: bool) {
        self.verify = verify;
    }

    /// Returns the cached result for `key` or runs `query` and stores it.
    pub fn get_or_query(
        &mut self,
        generations: &WorldGenerations,
        key: K,
        scope: Scope,
        query: impl FnOnce() -> V,
    ) -> V {
        let stamp = generations.stamp(scope);
        if let Some(entry) = self.entries.get(&key) {
            if entry.scope == scope && entry.stamp == stamp {
                self.stats.hits += 1;
                if !self.verify {
                    return entry.value.clone();
                }
                let fresh = query();
                if fresh != entry.value {
                    self.stats.mismatches += 1;
                }
                return fresh;
            }
        }
        self.stats.misses += 1;
        let value = query();
        if self.entries.len() >= self.capacity && !self.entries.contains_key(&key) {
            self.entries
                .retain(|_, entry| entry.stamp == generations.stamp(entry.scope));
            if self.entries.len() >= self.capacity {
                self.entries.clear();
            }
        }
        self.entries.insert(
            key,
            Entry {
                scope,
                stamp,
                value: value.clone(),
            },
        );
        value
    }

    /// Returns the hit, miss and mismatch counters.
    pub fn stats(&self) -> CacheStats {
        self.stats
    }

    /// Returns the number of stored results.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Returns whether the cache holds no results.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::{QueryCache, Scope, WorldGenerations};

    #[test]
    fn lot_changes_invalidate_only_dependent_queries() {
        let mut world = WorldGenerations::new();
        let mut cache = QueryCache::new(16);
        let mut runs = 0;
        let mut query = |cache: &mut QueryCache<_, _>, world: &WorldGenerations, key, scope| {
            cache.get_or_query(world, key, scope, || {
                runs += 1;
                runs
            })
        };
        assert_eq!(query(&mut cache, &world, "lot 1", Scope::Lot(1)), 1);
        assert_eq!(query(&mut cache, &world, "lot 2", Scope::Lot(2)), 2);
        assert_eq!(query(&mut cache, &world, "range", Scope::World), 3);
        world.touch(Some(2));
        assert_eq!(query(&mut cache, &world, "lot 1", Scope::Lot(1)), 1);
        assert_eq!(query(&mut cache, &world, "lot 2", Scope::Lot(2)), 4);
        assert_eq!(query(&mut cache, &world, "range", Scope::World), 5);
        world.touch_all();
        assert_eq!(query(&mut cache, &world, "lot 1", Scope::Lot(1)), 6);
        assert_eq!(query(&mut cache, &world, "lot 9", Scope::Lot(9)), 7);
        assert_eq!(cache.stats().hits, 1);
        world.touch(Some(1));
        assert_eq!(query(&mut cache, &world, "lot 1", Scope::Lot(1)), 8);
    }

    #[test]
    fn verify_mode_counts_stale_hits() {
        let world = WorldGenerations::new();
        let mut cache = QueryCache::new(4);
        cache.set_verify(true);
        assert_eq!(cache.get_or_query(&world, 1, Scope::World, || 10), 10);
        // A mutation that forgot to touch the generations is detected.
        assert_eq!(cache.get_or_query(&world, 1, Scope::World, || 11), 11);
        assert_eq!(cache.stats().mismatches, 1);
    }

    #[test]
    fn capacity_is_bounded() {
        let mut world = WorldGenerations::new();
        let mut cache = QueryCache::new(3);
        for key in 0..10 {
            world.touch(None);
            cache.get_or_query(&world, key, Scope::World, || key);
            assert!(cache.len() <= 3);
        }
    }
}
