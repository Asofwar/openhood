//! Pure computations started before the synchronous call that needs them.

use std::collections::{HashMap, VecDeque};
use std::hash::Hash;
use std::sync::Arc;

use super::pool::{JobHandle, JobPanic, WorkerPool};

/// Counters that show whether speculation pays off.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SpeculationStats {
    /// Calls served from a speculative job with matching inputs.
    pub hits: u64,
    /// Calls computed inline because no matching job existed.
    pub misses: u64,
    /// Speculative jobs dropped without being used.
    pub discarded: u64,
}

/// Keyed jobs whose result is used only when a later call has the same key.
///
/// The key must capture every input of the computation (for a route: its
/// destinations, filter, follower position and the world generation). A call
/// with a different key ignores the speculative result and computes inline, so
/// the returned value is the same as in a sequential run by construction.
pub struct Speculation<K, V> {
    pool: Arc<WorkerPool>,
    capacity: usize,
    order: VecDeque<K>,
    jobs: HashMap<K, JobHandle<V>>,
    stats: SpeculationStats,
}

impl<K, V> Speculation<K, V>
where
    K: Eq + Hash + Clone,
    V: Send + 'static,
{
    /// Creates a set that keeps at most `capacity` jobs in flight.
    pub fn new(pool: Arc<WorkerPool>, capacity: usize) -> Self {
        Self {
            pool,
            capacity: capacity.max(1),
            order: VecDeque::new(),
            jobs: HashMap::new(),
            stats: SpeculationStats::default(),
        }
    }

    /// Starts `work` for `key` unless a job for the same key already exists.
    ///
    /// In sequential mode nothing runs until a matching [`Self::take`].
    pub fn start<F>(&mut self, key: K, work: F)
    where
        F: FnOnce() -> V + Send + 'static,
    {
        if self.jobs.contains_key(&key) {
            return;
        }
        while self.jobs.len() >= self.capacity {
            let Some(oldest) = self.order.pop_front() else {
                break;
            };
            if self.jobs.remove(&oldest).is_some() {
                self.stats.discarded += 1;
            }
        }
        self.order.push_back(key.clone());
        self.jobs.insert(key, self.pool.submit(work));
    }

    /// Returns whether a job for `key` is in flight.
    pub fn contains(&self, key: &K) -> bool {
        self.jobs.contains_key(key)
    }

    /// Returns the result for `key`, computing it inline with `work` on a miss.
    pub fn take<F>(&mut self, key: &K, work: F) -> Result<V, JobPanic>
    where
        F: FnOnce() -> V,
    {
        match self.jobs.remove(key) {
            Some(handle) => {
                self.order.retain(|queued| queued != key);
                self.stats.hits += 1;
                handle.join()
            }
            None => {
                self.stats.misses += 1;
                Ok(work())
            }
        }
    }

    /// Drops every job whose key fails `keep`, for example after its route was destroyed.
    pub fn retain(&mut self, mut keep: impl FnMut(&K) -> bool) {
        let before = self.jobs.len();
        self.jobs.retain(|key, _| keep(key));
        self.order.retain(|key| keep(key));
        self.stats.discarded += (before - self.jobs.len()) as u64;
    }

    /// Returns the hit, miss and discard counters.
    pub fn stats(&self) -> SpeculationStats {
        self.stats
    }
}

#[cfg(test)]
mod tests {
    use super::Speculation;
    use crate::parallel::WorkerPool;
    use std::sync::Arc;

    #[test]
    fn matching_key_uses_the_speculative_result() {
        for workers in [0, 2] {
            let mut routes = Speculation::new(Arc::new(WorkerPool::new(workers)), 8);
            routes.start((1u32, 7u64), || 70);
            assert!(routes.contains(&(1, 7)));
            assert_eq!(routes.take(&(1, 7), || unreachable!()), Ok(70));
            // Inputs changed after speculation started: compute inline.
            routes.start((1, 7), || 70);
            assert_eq!(routes.take(&(1, 8), || 80), Ok(80));
            routes.retain(|key| key.0 != 1);
            let stats = routes.stats();
            assert_eq!((stats.hits, stats.misses, stats.discarded), (1, 1, 1));
        }
    }

    #[test]
    fn capacity_discards_the_oldest_job() {
        let mut prefetch = Speculation::new(Arc::new(WorkerPool::new(0)), 2);
        for key in 0..4u32 {
            prefetch.start(key, move || key);
        }
        assert!(!prefetch.contains(&0) && !prefetch.contains(&1));
        assert_eq!(prefetch.take(&3, || 0), Ok(3));
        assert_eq!(prefetch.stats().discarded, 2);
    }
}
