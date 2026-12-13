//! One handle namespace for the CAS resources registered under type 0x35.

use std::{
    collections::BTreeSet,
    sync::{LazyLock, Mutex, PoisonError},
};

use crate::random::ScriptRandom;

const PREFIX: u32 = 0x3500_0000;
const MASK: u32 = 0x00ff_ffff;

struct Pool {
    random: ScriptRandom,
    live: BTreeSet<u32>,
}

impl Pool {
    fn new(seed: u32) -> Self {
        Self {
            random: ScriptRandom::seeded(seed),
            live: BTreeSet::new(),
        }
    }

    fn allocate(&mut self) -> u32 {
        if self.live.len() > MASK as usize {
            return 0;
        }
        loop {
            let handle = PREFIX | (self.random.next_u32() & MASK);
            if self.live.insert(handle) {
                return handle;
            }
        }
    }
}

static POOL: LazyLock<Mutex<Pool>> = LazyLock::new(|| {
    #[cfg(native_stubs)]
    let seed = crate::random::clock_seed();
    #[cfg(not(native_stubs))]
    let seed = 1;
    Mutex::new(Pool::new(seed))
});

/// Allocate once per new resource, independently of the managed random stream.
pub(crate) fn allocate() -> u32 {
    POOL.lock()
        .unwrap_or_else(PoisonError::into_inner)
        .allocate()
}

/// The owner calls this only after removing the resource from its own table.
pub(crate) fn release(handle: u32) {
    POOL.lock()
        .unwrap_or_else(PoisonError::into_inner)
        .live
        .remove(&handle);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resource_stream_skips_collisions_but_accepts_released_slots() {
        let mut pool = Pool::new(1);
        let first = pool.allocate();
        let second = pool.allocate();
        assert_eq!(first, 0x35f6_b9e5);
        assert_eq!(second >> 24, 0x35);
        assert_ne!(first, second);
        pool.random = ScriptRandom::seeded(1);
        pool.live.remove(&second);
        assert_eq!(pool.allocate(), second);
        assert!(pool.live.contains(&first));
    }

    #[test]
    fn a_live_resource_cannot_collide_with_a_second_owner() {
        let first = allocate();
        let second = allocate();
        assert_ne!(first, second);
        assert_ne!(first, 0);
        assert_ne!(second, 0);
        release(first);
        release(second);
    }
}
