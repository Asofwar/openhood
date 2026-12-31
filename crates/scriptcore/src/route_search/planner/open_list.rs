//! Bucketed open list for portal A*, portal floods and cell A*.
//!
//! Each whole cost unit has a bucket corresponding to a doubly linked list. The
//! caller owns the node arena. Buckets store handles in list order to preserve
//! native tie breaking during insertion, cost decreases and removal. Both
//! portal searches pop the head of the lowest occupied bucket.

use std::cmp::Ordering;

/// Bucket count limit: `trunc(f)` is clamped to `0..=0xC34F`.
const LAST_BUCKET: i32 = 0xC34F;

/// `cvttss2si`: truncation toward zero; NaN and values outside the `i32`
/// range give the "integer indefinite" `i32::MIN`.
pub(crate) fn cvttss2si(value: f32) -> i32 {
    if value > -2_147_483_649.0 && value < 2_147_483_648.0 {
        value as i32
    } else {
        i32::MIN
    }
}

/// Bucket of a cost: `trunc(f)`, negative to 0, at most `0xC34F`.
pub(crate) fn bucket_of(cost: f32) -> i32 {
    let index = cvttss2si(cost);
    if index < 0 {
        0
    } else if index >= 0xC350 {
        LAST_BUCKET
    } else {
        index
    }
}

/// The part of a search node the open list reads and writes
/// (`+0x08` cost, `+0x14` bucket).
pub(crate) trait OpenEntry {
    fn cost(&self) -> f32;
    fn bucket(&self) -> i32;
    fn set_bucket(&mut self, bucket: i32);
}

/// A node in its bucket, with its cost beside it for the search of a place.
#[derive(Clone, Copy, Debug)]
struct Entry {
    cost: f32,
    handle: u32,
}

impl Entry {
    fn new<N: OpenEntry>(nodes: &[N], handle: usize) -> Self {
        Self {
            cost: nodes[handle].cost(),
            handle: u32::try_from(handle).expect("a search has fewer nodes"),
        }
    }
}

/// The open list object: bucket vector `+0x04`, lowest non-empty bucket
/// `+0x14`, highest bucket `+0x18` (both `-1` when empty).
#[derive(Debug, Default)]
pub(crate) struct OpenList {
    buckets: Vec<Vec<Entry>>,
    min: i32,
    max: i32,
}

impl OpenList {
    pub(crate) fn new() -> Self {
        Self {
            buckets: Vec::new(),
            min: -1,
            max: -1,
        }
    }

    /// `+0x18 >= 0`: the loop condition of both portal searches.
    pub(crate) fn has_nodes(&self) -> bool {
        self.max >= 0
    }

    #[cfg(test)]
    pub(crate) fn bounds(&self) -> (i32, i32) {
        (self.min, self.max)
    }

    #[cfg(test)]
    pub(crate) fn bucket(&self, index: usize) -> Vec<usize> {
        let list = self.buckets[index].iter();
        list.map(|entry| entry.handle as usize).collect()
    }

    fn slot(index: i32) -> usize {
        usize::try_from(index).expect("open list bucket index is not negative here")
    }

    /// Grow through `index` and clear each bucket newly included in the range.
    fn grow(&mut self, index: i32) {
        let slot = Self::slot(index);
        if slot >= self.buckets.len() {
            self.buckets.resize_with(slot + 1, Vec::new);
        }
        while self.max < index {
            self.max += 1;
            self.buckets[Self::slot(self.max)].clear();
        }
    }

    /// Insert before the first node whose cost is greater, equal or unordered.
    fn insert_sorted<N: OpenEntry>(&mut self, nodes: &[N], bucket: i32, handle: usize) {
        let entry = Entry::new(nodes, handle);
        let list = &mut self.buckets[Self::slot(bucket)];
        // The nodes of a bucket always stand in the order of their costs.
        let position = list.partition_point(|other| {
            entry.cost.partial_cmp(&other.cost) == Some(Ordering::Greater)
        });
        list.insert(position, entry);
    }

    /// Assign a bucket and update bounds for insertion or a cost change.
    fn place<N: OpenEntry>(&mut self, nodes: &mut [N], handle: usize, index: i32) {
        nodes[handle].set_bucket(index);
        if index > self.max {
            self.grow(index);
        }
        if self.min < 0 || index < self.min {
            self.min = index;
        }
        self.insert_sorted(nodes, index, handle);
    }

    /// Insert the node in cost order.
    pub(crate) fn insert<N: OpenEntry>(&mut self, nodes: &mut [N], handle: usize) {
        let index = bucket_of(nodes[handle].cost());
        self.place(nodes, handle, index);
    }

    /// Reposition a node after a cost decrease.
    pub(crate) fn update<N: OpenEntry>(&mut self, nodes: &mut [N], handle: usize) {
        let index = bucket_of(nodes[handle].cost());
        if index == nodes[handle].bucket() {
            self.move_up(nodes, index, handle);
        } else {
            self.remove(nodes, handle);
            self.place(nodes, handle, index);
        }
    }

    /// Move behind the last preceding node with cost no greater than this one.
    /// The head stays in place.
    fn move_up<N: OpenEntry>(&mut self, nodes: &[N], bucket: i32, handle: usize) {
        let list = &mut self.buckets[Self::slot(bucket)];
        let entry = Entry::new(nodes, handle);
        let same = |other: &Entry| other.handle == entry.handle;
        let Some(position) = list.iter().position(same) else {
            return;
        };
        list[position] = entry;
        if position == 0 {
            return;
        }
        let mut stop = position;
        while stop > 0 && list[stop - 1].cost > entry.cost {
            stop -= 1;
        }
        if stop == position {
            return;
        }
        list.remove(position);
        list.insert(stop, entry);
    }

    /// Unlink the node from its bucket (`+0x14`) and adjust the bounds if that
    /// bucket emptied.
    fn remove<N: OpenEntry>(&mut self, nodes: &[N], handle: usize) {
        if self.max < 0 {
            return;
        }
        let index = nodes[handle].bucket();
        if index > self.max {
            return;
        }
        let list = &mut self.buckets[Self::slot(index)];
        // An unlinked node leaves the list unchanged.
        if let Some(position) = list
            .iter()
            .position(|other| other.handle as usize == handle)
        {
            list.remove(position);
        }
        if !self.buckets[Self::slot(index)].is_empty() {
            return;
        }
        if index == self.max {
            self.shrink();
        }
        if index == self.min {
            self.advance();
        }
    }

    /// Lower the upper bound past empty buckets.
    fn shrink(&mut self) {
        if !self.buckets[Self::slot(self.max)].is_empty() {
            return;
        }
        loop {
            self.max -= 1;
            if self.max < 0 || !self.buckets[Self::slot(self.max)].is_empty() {
                break;
            }
        }
        if self.min > self.max {
            self.min = self.max;
        }
    }

    /// Skip empty buckets from the low end. Both bounds become `-1` when the
    /// list empties.
    fn advance(&mut self) {
        if self.max < 0 {
            return;
        }
        if self.min < 0 {
            self.min += 1;
        }
        while self.min <= self.max && self.buckets[Self::slot(self.min)].is_empty() {
            self.min += 1;
        }
        if self.min > self.max {
            self.min = -1;
            self.max = -1;
        }
    }

    /// Head of the lowest bucket (read before the pop in both searches).
    pub(crate) fn peek(&self) -> Option<usize> {
        if self.max < 0 || self.min < 0 {
            return None;
        }
        self.buckets[Self::slot(self.min)]
            .first()
            .map(|entry| entry.handle as usize)
    }

    /// Unlink the head of the lowest bucket and advance if empty. The caller
    /// closes the node (`+0x14 = -1`).
    pub(crate) fn pop_head(&mut self) {
        if self.min < 0 {
            return;
        }
        let list = &mut self.buckets[Self::slot(self.min)];
        if !list.is_empty() {
            list.remove(0);
        }
        if list.is_empty() {
            self.advance();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Clone, Copy)]
    struct Node {
        f: f32,
        bucket: i32,
    }

    impl OpenEntry for Node {
        fn cost(&self) -> f32 {
            self.f
        }
        fn bucket(&self) -> i32 {
            self.bucket
        }
        fn set_bucket(&mut self, bucket: i32) {
            self.bucket = bucket;
        }
    }

    fn nodes(costs: &[f32]) -> Vec<Node> {
        costs.iter().map(|&f| Node { f, bucket: -1 }).collect()
    }

    #[test]
    fn buckets_truncate_and_clamp_like_cvttss2si() {
        assert_eq!(bucket_of(2.99), 2);
        assert_eq!(bucket_of(-0.5), 0);
        assert_eq!(bucket_of(-7.0), 0);
        assert_eq!(bucket_of(60_000.0), LAST_BUCKET);
        // Out of the i32 range and NaN give the indefinite value, which is
        // negative and so lands in bucket 0, not the last one.
        assert_eq!(bucket_of(3.0e9), 0);
        assert_eq!(bucket_of(f32::NAN), 0);
    }

    #[test]
    fn equal_costs_insert_before_and_move_behind() {
        let mut arena = nodes(&[1.5, 1.5, 1.2, 1.9]);
        let mut open = OpenList::new();
        for handle in 0..4 {
            open.insert(&mut arena, handle);
        }
        // Insertion goes before the first node that is not cheaper.
        assert_eq!(open.bucket(1), &[2, 1, 0, 3]);
        assert_eq!(open.bounds(), (1, 1));
        // A decrease inside the bucket moves behind an equal cost.
        arena[3].f = 1.5;
        open.update(&mut arena, 3);
        assert_eq!(open.bucket(1), &[2, 1, 0, 3]);
        arena[3].f = 1.3;
        open.update(&mut arena, 3);
        assert_eq!(open.bucket(1), &[2, 3, 1, 0]);
    }

    #[test]
    fn moving_between_buckets_keeps_bounds() {
        let mut arena = nodes(&[5.0, 3.0, 9.0]);
        let mut open = OpenList::new();
        for handle in 0..3 {
            open.insert(&mut arena, handle);
        }
        assert_eq!(open.bounds(), (3, 9));
        // The highest bucket empties: the bound drops to the next one.
        arena[2].f = 4.0;
        open.update(&mut arena, 2);
        assert_eq!(open.bounds(), (3, 5));
        assert_eq!(open.bucket(4), &[2]);
        // Pop the lowest bucket and advance past empty ones.
        assert_eq!(open.peek(), Some(1));
        open.pop_head();
        assert_eq!(open.bounds(), (4, 5));
        open.pop_head();
        open.pop_head();
        assert_eq!(open.bounds(), (-1, -1));
        assert!(!open.has_nodes());
        assert_eq!(open.peek(), None);
    }

    #[test]
    fn the_lowest_bucket_follows_a_removal() {
        let mut arena = nodes(&[2.0, 6.0]);
        let mut open = OpenList::new();
        open.insert(&mut arena, 0);
        open.insert(&mut arena, 1);
        // Node 0 moves below its own bucket; bucket 2 empties and is skipped.
        arena[0].f = 0.5;
        open.update(&mut arena, 0);
        assert_eq!(open.bounds(), (0, 6));
        open.pop_head();
        assert_eq!(open.bounds(), (6, 6));
        assert_eq!(open.peek(), Some(1));
    }
}
