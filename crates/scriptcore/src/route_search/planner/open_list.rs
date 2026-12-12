//! Bucketed open list of the TS3W planner searches ("Routing/OpenList/mBuckets").
//!
//! The portal A* `0x63E340`, the portal flood `0x63EC40` and the cell A*
//! `0x61E500` keep their open nodes in an array of doubly linked lists, one per
//! whole cost unit. The helpers ported here are:
//!
//! * `0x62C070` insert and `0x62C0D0` update of a node;
//! * `0x624900` sorted insertion into a bucket, `0x624990` move towards the
//!   head after a cost decrease, `0x624B60` unlink;
//! * `0x626A50` removal, `0x61BAF0` advance of the lowest bucket,
//!   `0x624B20` shrink of the highest bucket, `0x62BD60` growth;
//! * the head pop that both portal searches inline.
//!
//! Nodes live in an arena owned by the caller; a bucket keeps arena handles
//! in list order, so the order of equal costs is the one the native lists
//! produce.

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

/// The open list object: bucket vector `+0x04`, lowest non-empty bucket
/// `+0x14`, highest bucket `+0x18` (both `-1` when empty).
#[derive(Debug, Default)]
pub(crate) struct OpenList {
    buckets: Vec<Vec<usize>>,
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
    pub(crate) fn bucket(&self, index: usize) -> &[usize] {
        &self.buckets[index]
    }

    fn slot(index: i32) -> usize {
        usize::try_from(index).expect("open list bucket index is not negative here")
    }

    /// `0x62BD60`: make `index` the highest bucket, emptying every bucket
    /// that becomes part of the range.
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

    /// `0x624900`: insert before the first node whose cost is not below the
    /// new one (an unordered comparison stops the scan as well).
    fn insert_sorted<N: OpenEntry>(&mut self, nodes: &[N], bucket: i32, handle: usize) {
        let cost = nodes[handle].cost();
        let list = &mut self.buckets[Self::slot(bucket)];
        let position = list
            .iter()
            .position(|&other| cost.partial_cmp(&nodes[other].cost()) != Some(Ordering::Greater))
            .unwrap_or(list.len());
        list.insert(position, handle);
    }

    /// Bucket assignment and bounds shared by `0x62C070` and `0x62C0D0`.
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

    /// `0x62C070`: insert a node by its cost.
    pub(crate) fn insert<N: OpenEntry>(&mut self, nodes: &mut [N], handle: usize) {
        let index = bucket_of(nodes[handle].cost());
        self.place(nodes, handle, index);
    }

    /// `0x62C0D0`: reposition a node after its cost decreased.
    pub(crate) fn update<N: OpenEntry>(&mut self, nodes: &mut [N], handle: usize) {
        let index = bucket_of(nodes[handle].cost());
        if index == nodes[handle].bucket() {
            self.move_up(nodes, index, handle);
        } else {
            self.remove(nodes, handle);
            self.place(nodes, handle, index);
        }
    }

    /// `0x624990`: the node moves behind the last earlier node whose cost is
    /// not above its own; the head never moves.
    fn move_up<N: OpenEntry>(&mut self, nodes: &[N], bucket: i32, handle: usize) {
        let list = &mut self.buckets[Self::slot(bucket)];
        let Some(position) = list.iter().position(|&other| other == handle) else {
            return;
        };
        if position == 0 {
            return;
        }
        let cost = nodes[handle].cost();
        let mut stop = position;
        while stop > 0 && nodes[list[stop - 1]].cost() > cost {
            stop -= 1;
        }
        if stop == position {
            return;
        }
        list.remove(position);
        list.insert(stop, handle);
    }

    /// `0x626A50`: unlink a node from its bucket (`+0x14`), then shrink the
    /// highest or advance the lowest bucket when that bucket emptied.
    fn remove<N: OpenEntry>(&mut self, nodes: &[N], handle: usize) {
        if self.max < 0 {
            return;
        }
        let index = nodes[handle].bucket();
        if index > self.max {
            return;
        }
        let list = &mut self.buckets[Self::slot(index)];
        // `0x624B60` does nothing for a node that is not linked.
        if let Some(position) = list.iter().position(|&other| other == handle) {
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

    /// `0x624B20`: lower the highest bucket past empty buckets.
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

    /// `0x61BAF0`: raise the lowest bucket past empty buckets; both bounds
    /// become `-1` when nothing is left.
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
        self.buckets[Self::slot(self.min)].first().copied()
    }

    /// The inline pop of `0x63E340`/`0x63EC40`: unlink the head of the
    /// lowest bucket and advance when it emptied. The caller marks the node
    /// closed (`+0x14 = -1`).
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
