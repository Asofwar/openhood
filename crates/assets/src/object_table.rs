//! The hash table of the original engine and its iteration order.
//!
//! The low 32 bits of a key modulo the bucket count select the bucket, and
//! every insertion adds a node at the front. See the simulator's tables in
//! `oh-scriptcore` for the growth policy.

/// The table starts with one static bucket and grows to two on first use.
/// After that, each growth selects the first listed prime at least twice
/// the current bucket count. This always leaves room for the next insertion.
const BUCKET_COUNTS: [usize; 27] = [
    1, 2, 5, 11, 23, 47, 97, 199, 409, 823, 1741, 3739, 7517, 15173, 30727, 62233, 126271, 256279,
    520241, 1056323, 2144977, 4355707, 8844859, 17961079, 36473443, 74066549, 150406843,
];

/// One EASTL `hash_map` keyed by GUID. Each chain is stored back to front,
/// so the front of a bucket is the last element of its vector.
#[derive(Clone, Debug)]
pub struct ObjectTable {
    buckets: Vec<Vec<u64>>,
    size: usize,
    /// The policy's `mnNextResize` (`+0x18` of the table), 0 when fresh.
    next_resize: usize,
}

impl Default for ObjectTable {
    fn default() -> Self {
        Self {
            buckets: vec![Vec::new(); BUCKET_COUNTS[0]],
            size: 0,
            next_resize: 0,
        }
    }
}

impl ObjectTable {
    /// The number of keys.
    pub fn len(&self) -> usize {
        self.size
    }

    /// Whether there are no keys.
    pub fn is_empty(&self) -> bool {
        self.size == 0
    }

    /// The number of buckets, which decides the order.
    pub fn bucket_count(&self) -> usize {
        self.buckets.len()
    }

    /// Whether the key is in the table.
    pub fn contains(&self, guid: u64) -> bool {
        self.buckets[bucket(guid, self.buckets.len())].contains(&guid)
    }

    /// Inserts a new key at the front of its bucket; an existing key keeps its
    /// node. Returns `None` when the table would outgrow the known primes.
    pub fn insert(&mut self, guid: u64) -> Option<bool> {
        if self.contains(guid) {
            return Some(false);
        }
        if let Some(count) = self.growth()? {
            let mut grown: Vec<Vec<u64>> = vec![Vec::new(); count];
            for chain in &self.buckets {
                for &moved in chain.iter().rev() {
                    grown[bucket(moved, count)].push(moved);
                }
            }
            self.buckets = grown;
        }
        let count = self.buckets.len();
        self.buckets[bucket(guid, count)].push(guid);
        self.size += 1;
        Some(true)
    }

    /// Checks whether inserting one more element requires a larger bucket array.
    fn growth(&mut self) -> Option<Option<usize>> {
        let wanted = self.size + 1;
        if wanted <= self.next_resize {
            return Some(None);
        }
        let current = match self.buckets.len() {
            1 => 0,
            count => count,
        };
        if wanted <= current {
            self.next_resize = current;
            return Some(None);
        }
        let request = wanted.max(current * 2);
        let count = *BUCKET_COUNTS[1..].iter().find(|&&count| count >= request)?;
        // Only twice a reached count can be requested, so the first listed
        // count above it is also the first prime above it.
        if request != current * 2 && current != 0 {
            return None;
        }
        self.next_resize = count;
        Some(Some(count))
    }

    /// Erases a key; the other nodes keep their order.
    pub fn erase(&mut self, guid: u64) -> bool {
        let count = self.buckets.len();
        let chain = &mut self.buckets[bucket(guid, count)];
        let Some(position) = chain.iter().position(|&key| key == guid) else {
            return false;
        };
        chain.remove(position);
        self.size -= 1;
        true
    }

    /// Erases every node, keeping the buckets and the resize threshold.
    pub fn clear(&mut self) {
        self.buckets.iter_mut().for_each(Vec::clear);
        self.size = 0;
    }

    /// Walks the buckets in ascending order, each from its front.
    pub fn iter(&self) -> impl Iterator<Item = u64> + '_ {
        self.buckets
            .iter()
            .flat_map(|chain| chain.iter().rev().copied())
    }
}

fn bucket(guid: u64, count: usize) -> usize {
    (guid as u32 as usize) % count
}
