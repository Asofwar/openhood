//! Household thumbnail invalidation. See docs/scriptcore/ThumbnailManager.md.

use std::collections::{BTreeMap, BTreeSet, HashSet};

use oh_dbpf::Tgi;

pub(crate) const FIRST_IMAGE: u32 = 0x6b6d_837c;
pub(crate) const LARGE_LOT_IMAGE: u32 = 0xd84e_7fc6;
pub(crate) const VALIDATION: Tgi = Tgi {
    type_id: 0x32c8_3095,
    group: 0,
    instance: 1,
};

/// An edit of a lot drops its small, medium and large pictures: the outside
/// and every floor, but not the extra large ones.
fn follows_lot(key: &Tgi) -> bool {
    (LARGE_LOT_IMAGE - 2..=LARGE_LOT_IMAGE).contains(&key.type_id)
}

pub(crate) fn is_image(key: Tgi) -> bool {
    matches!(
        key.type_id & !3,
        FIRST_IMAGE
            | 0x0580_a2cc
            | 0xd84e_7fc4
            | 0x4638_d6d0
            | 0x56fe_4680
            | 0x85aa_4520
            | 0x0e99_21f0
            | 0x7aed_2fc0
            | 0x7461_adb0
    )
}

/// The description uses household_id. Each target already has an explicit
/// image key, so the description never supplies the instance for this call.
fn targets(active: bool, _household_id: u64, cache_id: u64, mask: u32) -> Vec<Tgi> {
    (0..4)
        .filter(|size| active && mask & (1 << size) != 0)
        .map(|size| Tgi {
            type_id: FIRST_IMAGE + size,
            group: 0,
            instance: cache_id,
        })
        .collect()
}

pub(crate) fn invalidate(household_id: u64, cache_id: u64, size_mask: u32) {
    let keys = targets(
        crate::thumbnail_manager::is_active(),
        household_id,
        cache_id,
        size_mask,
    );
    if !keys.is_empty() {
        crate::windows::invalidate_household_images(keys);
    }
}

pub(crate) fn reset() {
    crate::windows::cancel_household_invalidations();
}

/// The mounted world selects the original package for validated images.
/// Other keys refer to images generated in the world itself.
#[derive(Clone, Default)]
pub(crate) struct Index {
    valid: HashSet<Tgi>,
    evicted: HashSet<Tgi>,
    revisions: std::collections::HashMap<Tgi, u64>,
    /// How often each lot was edited in this session.
    edited_lots: BTreeMap<u64, u64>,
    /// Pictures of edited lots drawn since the last edit.
    redrawn: HashSet<Tgi>,
    /// Lots whose picture could not be drawn since the last edit.
    undrawable: BTreeSet<u64>,
    asked: u64,
    /// The last picture asked for that was published, and the revision it made.
    latest: std::collections::HashMap<Tgi, (Asked, u64)>,
}

/// What a picture that is to be painted was asked for with. The editor writes
/// one look after another under the same key.
#[derive(Clone, Copy)]
pub(crate) struct Asked {
    revision: u64,
    turn: u64,
}

impl Index {
    /// Entries not owned by the household thumbnail service, and any
    /// trailing data, remain byte-for-byte identical to the saved index.
    pub(crate) fn updated_validation(&self, data: &[u8]) -> Option<Vec<u8>> {
        if (self.revisions.is_empty() && self.edited_lots.is_empty())
            || data.get(..4)? != 0x100u32.to_le_bytes()
        {
            return None;
        }
        let count = u32::from_le_bytes(data.get(4..8)?.try_into().ok()?) as usize;
        let records = data[8..].get(..count.checked_mul(16)?)?;
        let mut out = data[..8].to_vec();
        for record in records.chunks_exact(16) {
            let key = Tgi {
                type_id: u32::from_le_bytes(record[..4].try_into().ok()?),
                group: u32::from_le_bytes(record[4..8].try_into().ok()?),
                instance: u64::from_le_bytes(record[8..].try_into().ok()?),
            };
            if !is_image(key) || (self.valid.contains(&key) && !self.is_stale(&key)) {
                out.extend(record);
            }
        }
        let kept = u32::try_from((out.len() - 8) / 16).ok()?;
        if kept as usize == count {
            return None;
        }
        out[4..8].copy_from_slice(&kept.to_le_bytes());
        out.extend(&data[8 + records.len()..]);
        Some(out)
    }

    /// The index of a new game: all pictures of its installed world hold.
    pub(crate) fn of_world(pictures: impl IntoIterator<Item = Tgi>) -> Self {
        Self {
            valid: pictures.into_iter().collect(),
            ..Self::default()
        }
    }

    /// The record for a world without one.
    pub(crate) fn new_validation(&self) -> Vec<u8> {
        let keys: BTreeSet<_> = self
            .valid
            .iter()
            .filter(|key| !self.is_stale(key))
            .collect();
        let mut out = 0x100_u32.to_le_bytes().to_vec();
        out.extend((keys.len() as u32).to_le_bytes());
        for key in keys {
            out.extend(key.type_id.to_le_bytes());
            out.extend(key.group.to_le_bytes());
            out.extend(key.instance.to_le_bytes());
        }
        out
    }

    pub(crate) fn parse(bytes: &[u8]) -> Option<Self> {
        let [version, count] = [
            u32::from_le_bytes(bytes.get(..4)?.try_into().ok()?),
            u32::from_le_bytes(bytes.get(4..8)?.try_into().ok()?),
        ];
        if version != 0x100 {
            return None;
        }
        let records = bytes[8..].get(..(count as usize).checked_mul(16)?)?;
        let mut index = Self::default();
        for record in records.chunks_exact(16) {
            let key = Tgi {
                type_id: u32::from_le_bytes(record[..4].try_into().ok()?),
                group: u32::from_le_bytes(record[4..8].try_into().ok()?),
                instance: u64::from_le_bytes(record[8..].try_into().ok()?),
            };
            if is_image(key) {
                index.valid.insert(key);
            }
        }
        Some(index)
    }

    /// A validated copy loses its validation first. Only a key that was
    /// already unvalidated selects the writable world database for deletion.
    pub(crate) fn invalidate(&mut self, key: Tgi) -> bool {
        self.expire(key);
        !self.valid.remove(&key)
    }

    pub(crate) fn is_valid(&self, key: &Tgi) -> bool {
        self.valid.contains(key)
    }

    /// The pictures of this lot no longer show it. One that is being drawn
    /// can show the lot before the edit and is not accepted either.
    pub(crate) fn mark_lot(&mut self, lot: u64) {
        let edits = self.edited_lots.entry(lot).or_default();
        *edits = edits.wrapping_add(1);
        self.redrawn.retain(|key| key.instance != lot);
        self.undrawable.remove(&lot);
    }

    /// A picture was not drawn. An edit since `revision` may have helped.
    pub(crate) fn failed(&mut self, key: Tgi, revision: u64) {
        if (key.type_id, key.group) == (LARGE_LOT_IMAGE, 0) && self.revision(key) == revision {
            self.undrawable.insert(key.instance);
        }
    }

    /// Lots that are not tried again before they are edited.
    pub(crate) fn undrawable(&self) -> &BTreeSet<u64> {
        &self.undrawable
    }

    /// Whether a picture is older than the last edit of its lot. Such a
    /// picture is shown until a new one is drawn, but never written.
    pub(crate) fn is_stale(&self, key: &Tgi) -> bool {
        follows_lot(key)
            && self.edited_lots.contains_key(&key.instance)
            && !self.redrawn.contains(key)
    }

    /// Lots whose picture in the lists of the game is stale.
    pub(crate) fn lots_to_redraw(&self) -> BTreeSet<u64> {
        let large = |instance| Tgi {
            type_id: LARGE_LOT_IMAGE,
            group: 0,
            instance,
        };
        let lots = self.edited_lots.keys().copied();
        lots.filter(|&lot| self.is_stale(&large(lot))).collect()
    }

    pub(crate) fn revision(&self, key: Tgi) -> u64 {
        let edits = self
            .edited_lots
            .get(&key.instance)
            .filter(|_| follows_lot(&key));
        self.revisions
            .get(&key)
            .copied()
            .unwrap_or_default()
            .wrapping_add(edits.copied().unwrap_or_default())
    }

    fn advance(&mut self, key: Tgi) {
        let revision = self.revisions.entry(key).or_default();
        *revision = revision.wrapping_add(1);
    }

    pub(crate) fn publish(&mut self, key: Tgi, revision: u64) -> bool {
        if self.revision(key) != revision {
            return false;
        }
        self.advance(key);
        self.valid.remove(&key);
        self.evicted.remove(&key);
        if self.is_stale(&key) {
            self.redrawn.insert(key);
        }
        true
    }

    /// After an earlier picture of the key it counts from the same revision as
    /// that one, so others of its time can still come in between.
    pub(crate) fn ask(&mut self, key: Tgi) -> Asked {
        self.asked += 1;
        let revision = self.revision(key);
        let latest = self.latest.get(&key).filter(|(_, made)| *made == revision);
        Asked {
            revision: latest.map_or(revision, |(last, _)| last.revision),
            turn: self.asked,
        }
    }

    /// An earlier picture of the same key does not keep a later one out, only
    /// an eviction does. A later one is never replaced by an earlier.
    pub(crate) fn publish_asked(&mut self, key: Tgi, asked: Asked) -> bool {
        let mut revision = asked.revision;
        if let Some(&(last, made)) = self.latest.get(&key) {
            if last.turn > asked.turn {
                return false;
            }
            if last.revision == revision {
                revision = made;
            }
        }
        if !self.publish(key, revision) {
            return false;
        }
        self.latest.insert(key, (asked, self.revision(key)));
        true
    }

    pub(crate) fn expire(&mut self, key: Tgi) {
        self.advance(key);
        self.evicted.insert(key);
    }

    pub(crate) fn evicted(&self, key: &Tgi) -> bool {
        self.evicted.contains(key)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_lot_that_was_not_drawn_waits_for_its_next_edit() {
        let mut index = Index::default();
        let key = |type_id| Tgi {
            type_id,
            group: 0,
            instance: 9,
        };
        index.mark_lot(9);
        let revision = index.revision(key(LARGE_LOT_IMAGE));
        index.failed(key(LARGE_LOT_IMAGE - 1), revision);
        assert!(index.undrawable().is_empty());
        index.failed(key(LARGE_LOT_IMAGE), revision);
        assert_eq!(index.undrawable(), &BTreeSet::from([9]));
        assert!(index.is_stale(&key(LARGE_LOT_IMAGE)), "still not written");
        index.mark_lot(9);
        assert!(index.undrawable().is_empty());
        index.failed(key(LARGE_LOT_IMAGE), revision);
        assert!(index.undrawable().is_empty(), "edited while it was drawn");
    }

    #[test]
    fn explicit_cache_id_and_only_the_four_size_bits_select_images() {
        let cache = 0xfeed_0123_4567_89ab;
        let keys = targets(true, 12, cache, 0xffff_fff5);
        assert_eq!(keys.len(), 2);
        assert_eq!(
            keys[0],
            Tgi {
                type_id: 0x6b6d_837c,
                group: 0,
                instance: cache
            }
        );
        assert_eq!(keys[1].type_id, 0x6b6d_837e);
        assert_eq!(keys[1].instance, cache);
        assert_eq!(targets(true, 0, 0, 15).len(), 4);
        assert!(targets(false, 12, cache, 15).is_empty());
        assert!(targets(true, 12, cache, !15).is_empty());
    }

    #[test]
    fn stale_render_cannot_restore_an_evicted_image() {
        let key = targets(true, 2, 3, 1)[0];
        let mut index = Index::default();
        let old = index.revision(key);
        index.expire(key);
        assert!(!index.publish(key, old));
        assert!(index.evicted(&key));
        let new = index.revision(key);
        assert!(index.publish(key, new));
        assert!(!index.evicted(&key));
        assert!(!index.publish(key, new));
    }

    #[test]
    fn the_last_look_asked_for_under_a_key_stays() {
        let key = targets(true, 2, 3, 1)[0];
        let mut index = Index::default();
        let [first, second, third] = [(); 3].map(|()| index.ask(key));
        assert!(index.publish_asked(key, first));
        // It went ahead of the second, which must not come back over it.
        assert!(index.publish_asked(key, third));
        assert!(!index.publish_asked(key, second));
        let before = index.ask(key);
        index.expire(key);
        assert!(!index.publish_asked(key, before));
        let after = index.ask(key);
        assert!(index.publish_asked(key, after));
    }

    #[test]
    fn a_look_asked_for_between_two_pictures_stays() {
        let key = targets(true, 2, 3, 1)[0];
        let mut index = Index::default();
        let [first, second] = [(); 2].map(|()| index.ask(key));
        assert!(index.publish_asked(key, first));
        let third = index.ask(key);
        assert!(index.publish_asked(key, second));
        let evicted = index.ask(key);
        assert!(index.publish_asked(key, third));
        index.expire(key);
        assert!(!index.publish_asked(key, evicted));
    }

    #[test]
    fn validation_uses_full_keys_and_rejects_partial_tables() {
        let mut data = Vec::new();
        for word in [0x100u32, 1, FIRST_IMAGE, 0, 1, 2] {
            data.extend(word.to_le_bytes());
        }
        for end in 0..data.len() {
            assert!(Index::parse(&data[..end]).is_none());
        }
        let key = targets(true, 1, 0x2_0000_0001, 1)[0];
        let mut index = Index::parse(&data).unwrap();
        assert!(index.invalidate(Tgi { instance: 1, ..key }));
        assert!(!index.evicted(&key));
        assert!(!index.invalidate(key));
        assert!(index.evicted(&key));
        assert!(index.invalidate(key));
        data[0] = 1;
        assert!(Index::parse(&data).is_none());
        data[0] = 0;
        data[4..8].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(Index::parse(&data).is_none());
    }
}
