//! The iteration order of the simulator's object hash tables.
//!
//! TS3W keeps its objects in EASTL `hash_map`s keyed by the 64-bit GUID
//! (insert `0xD72BF0`, rehash `0xD72170`). A key's bucket is its low 32 bits
//! modulo the bucket count; a new node goes to the front of its bucket. The
//! rehash policy (`0x4E09B0`, load factor 1.0, growth 2.0, primes at
//! `0xFB8558`) grows the table when an insertion would exceed the bucket
//! count, and the rehash moves each old bucket's nodes, front first, to the
//! front of their new buckets. Iteration walks the buckets in ascending order.

/// Bucket counts the policy chooses as a fresh table grows; the first is the
/// empty table's single bucket.
const BUCKET_COUNTS: [usize; 27] = [
    1, 2, 5, 11, 23, 47, 97, 199, 409, 823, 1741, 3739, 7517, 15173, 30727, 62233, 126271, 256279,
    520241, 1056323, 2144977, 4355707, 8844859, 17961079, 36473443, 74066549, 150406843,
];

/// The order a fresh table returns after inserting distinct GUIDs in order.
pub(crate) fn iteration_order(inserted: &[u64]) -> Option<Vec<u64>> {
    let mut growth = 0;
    let mut buckets: Vec<Vec<u64>> = vec![Vec::new(); BUCKET_COUNTS[0]];
    for (size, &guid) in inserted.iter().enumerate() {
        if size == buckets.len() {
            growth += 1;
            let count = *BUCKET_COUNTS.get(growth)?;
            let mut grown: Vec<Vec<u64>> = vec![Vec::new(); count];
            for chain in &buckets {
                // Each chain is stored back to front, so its front is last.
                for &moved in chain.iter().rev() {
                    grown[bucket(moved, count)].push(moved);
                }
            }
            buckets = grown;
        }
        let index = bucket(guid, buckets.len());
        buckets[index].push(guid);
    }
    Some(
        buckets
            .into_iter()
            .flat_map(|chain| chain.into_iter().rev())
            .collect(),
    )
}

fn bucket(guid: u64, count: usize) -> usize {
    (guid as u32 as usize) % count
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn buckets_ascend_and_later_keys_lead_their_bucket() {
        assert_eq!(iteration_order(&[4, 3]).unwrap(), [4, 3]);
        // The third insert grows the table to five buckets.
        assert_eq!(iteration_order(&[3, 4, 2]).unwrap(), [2, 3, 4]);
        // 1 and 3 share bucket 1 of two; the later one leads it.
        assert_eq!(iteration_order(&[1, 3]).unwrap(), [3, 1]);
    }

    #[test]
    fn a_rehash_reverses_the_nodes_that_stay_together() {
        // 0, 10 and 5 share bucket 0 of two and of five buckets. Growing to
        // five moves 10, then 0, each to the front, so 0 leads 10 until 5
        // arrives in front of both.
        assert_eq!(iteration_order(&[0, 10]).unwrap(), [10, 0]);
        assert_eq!(iteration_order(&[0, 10, 5]).unwrap(), [5, 0, 10]);
        // The upper 32 bits do not choose the bucket.
        assert_eq!(
            iteration_order(&[0x1_0000_0001, 2]).unwrap(),
            [2, 0x1_0000_0001]
        );
    }
}
