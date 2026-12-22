//! Household thumbnail invalidation. See docs/scriptcore/ThumbnailManager.md.

use std::collections::HashSet;

use oh_dbpf::Tgi;

pub(crate) const FIRST_IMAGE: u32 = 0x6b6d_837c;
pub(crate) const LARGE_LOT_IMAGE: u32 = 0xd84e_7fc6;
pub(crate) const VALIDATION: Tgi = Tgi {
    type_id: 0x32c8_3095,
    group: 0,
    instance: 1,
};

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
}

impl Index {
    /// Entries not owned by the household thumbnail service, and any
    /// trailing data, remain byte-for-byte identical to the saved index.
    pub(crate) fn updated_validation(&self, data: &[u8]) -> Option<Vec<u8>> {
        if self.revisions.is_empty() || data.get(..4)? != 0x100u32.to_le_bytes() {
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
            if !is_image(key) || self.valid.contains(&key) {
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

    pub(crate) fn revision(&self, key: Tgi) -> u64 {
        self.revisions.get(&key).copied().unwrap_or_default()
    }

    pub(crate) fn publish(&mut self, key: Tgi, revision: u64) -> bool {
        if self.revision(key) != revision {
            return false;
        }
        self.revisions.insert(key, revision.wrapping_add(1));
        self.valid.remove(&key);
        self.evicted.remove(&key);
        true
    }

    pub(crate) fn expire(&mut self, key: Tgi) {
        self.revisions
            .insert(key, self.revision(key).wrapping_add(1));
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
