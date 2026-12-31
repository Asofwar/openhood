//! Process-wide ownership of the game host's 24-bit handle slots.
//! CSV, world search and save descriptors use the same numeric tag.
//! Payloads stay in their owning subsystem so a wrong-kind lookup fails.
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Mutex,
};

#[cfg(test)]
const TAG: u32 = 0x4000_0000;
const MASK: u32 = 0x00ff_ffff;

struct Ids {
    last: u32,
    live: BTreeSet<u32>,
}
static IDS: Mutex<Ids> = Mutex::new(Ids {
    last: 0,
    live: BTreeSet::new(),
});

impl Ids {
    #[cfg(test)]
    fn issue(&mut self) -> Option<u32> {
        self.tagged(TAG)
    }
    fn tagged(&mut self, tag: u32) -> Option<u32> {
        if self.live.len() >= MASK as usize {
            return None;
        }
        loop {
            self.last = (self.last + 1) & MASK;
            let value = tag | self.last;
            if self.last != 0 && self.live.insert(value) {
                return Some(value);
            }
        }
    }
}

pub(crate) struct Table<T>(BTreeMap<u32, T>);

impl<T> Default for Table<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T> Table<T> {
    pub(crate) const fn new() -> Self {
        Self(BTreeMap::new())
    }
    pub(crate) fn insert(&mut self, value: T) -> u32 {
        self.insert_tagged(0x40, value)
    }
    pub(crate) fn insert_tagged(&mut self, kind: u8, value: T) -> u32 {
        let Some(id) = IDS
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .tagged(u32::from(kind) << 24)
        else {
            return 0;
        };
        self.0.insert(id, value);
        id
    }
    pub(crate) fn get(&self, id: &u32) -> Option<&T> {
        self.0.get(id)
    }
    pub(crate) fn values(&self) -> impl Iterator<Item = &T> {
        self.0.values()
    }
    pub(crate) fn get_mut(&mut self, id: &u32) -> Option<&mut T> {
        self.0.get_mut(id)
    }
    pub(crate) fn remove(&mut self, id: &u32) -> Option<T> {
        let item = self.0.remove(id)?;
        IDS.lock()
            .unwrap_or_else(|e| e.into_inner())
            .live
            .remove(id);
        Some(item)
    }
}

impl<T> Drop for Table<T> {
    fn drop(&mut self) {
        let mut pool = IDS.lock().unwrap_or_else(|e| e.into_inner());
        for id in self.0.keys() {
            pool.live.remove(id);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn wrap_skips_zero_and_still_live_descriptors() {
        let mut ids = Ids {
            last: 0,
            live: BTreeSet::new(),
        };
        assert_eq!(ids.issue(), Some(TAG | 1));
        ids.last = MASK;
        assert_eq!(ids.issue(), Some(TAG | 2));
    }
    #[test]
    fn a_handle_of_another_service_cannot_read_or_release_a_value() {
        let mut left = Table::new();
        let mut right = Table::new();
        let a = left.insert(3);
        let b = right.insert("value");
        assert_ne!(a, b);
        assert!(left.get(&b).is_none());
        assert!(right.remove(&a).is_none());
        assert_eq!(left.remove(&a), Some(3));
        assert_eq!(right.get(&b), Some(&"value"));
    }
}
