//! The key the original's resource manager opens for a requested key.
//!
//! Every lookup of the manager, a load as well as a plain existence check,
//! first asks whether any mounted package has the exact key. Only when none
//! has it, and the group has no top nibble, it tries one paired key. See
//! `docs/formats/resource-lookup.md`.

use oh_dbpf::Tgi;

pub(crate) use oh_vfs::paired_key;

/// The keys tried for `key`, in order: the key itself, then its pair.
pub(crate) fn candidates(key: Tgi) -> impl Iterator<Item = Tgi> {
    std::iter::once(key).chain(paired_key(key))
}

/// Whether a lookup of `key` finds a resource, given an exact-key test.
pub(crate) fn present(key: Tgi, mut exact: impl FnMut(&Tgi) -> bool) -> bool {
    candidates(key).any(|candidate| exact(&candidate))
}

#[cfg(test)]
mod tests {
    use super::*;
    use oh_formats::types;

    const PAIR_BIT: u32 = 0x0800_0000;
    const PAIRED_INSTANCE_TYPES: [u32; 5] = [
        types::VPXY,
        types::MODL,
        types::MLOD,
        0x94c5_d14a,
        0x00ae_6c67,
    ];

    fn key(type_id: u32, group: u32, instance: u64) -> Tgi {
        Tgi {
            type_id,
            group,
            instance,
        }
    }

    #[test]
    fn a_group_pairs_across_bit_27_in_both_directions() {
        assert_eq!(
            paired_key(key(types::CLIP, 0, 7)),
            Some(key(types::CLIP, PAIR_BIT, 7))
        );
        assert_eq!(
            paired_key(key(types::CLIP, 0x0900_0000, 7)),
            Some(key(types::CLIP, 0x0100_0000, 7))
        );
    }

    #[test]
    fn a_group_with_a_top_nibble_has_no_pair() {
        assert_eq!(paired_key(key(types::CLIP, 0x4800_0000, 7)), None);
        assert_eq!(paired_key(key(types::CLIP, 0x1000_0000, 7)), None);
    }

    #[test]
    fn model_types_pair_a_small_instance_together_with_the_group() {
        for type_id in PAIRED_INSTANCE_TYPES {
            assert_eq!(
                paired_key(key(type_id, 0, 0x12)),
                Some(key(type_id, PAIR_BIT, 0x0800_0012))
            );
            // An instance at or above the bit stays as it is.
            assert_eq!(
                paired_key(key(type_id, 0, 0x0800_0012)),
                Some(key(type_id, PAIR_BIT, 0x0800_0012))
            );
            assert_eq!(
                paired_key(key(type_id, PAIR_BIT, 0x1_0000_0012)),
                Some(key(type_id, 0, 0x1_0000_0012))
            );
        }
    }

    #[test]
    fn other_types_keep_the_instance() {
        for type_id in [types::CLIP, types::OBJK, types::OBJD] {
            assert_eq!(
                paired_key(key(type_id, 0, 0x12)),
                Some(key(type_id, PAIR_BIT, 0x12))
            );
        }
    }

    #[test]
    fn the_exact_key_is_tried_before_its_pair() {
        let asked = key(types::CLIP, 0, 7);
        let pair = key(types::CLIP, PAIR_BIT, 7);
        assert_eq!(candidates(asked).collect::<Vec<_>>(), [asked, pair]);
        assert!(present(asked, |candidate| *candidate == pair));
    }

    #[test]
    fn no_other_group_stands_in() {
        let asked = key(types::CLIP, 0, 7);
        let other = key(types::CLIP, 0x0200_0000, 7);
        assert!(!present(asked, |candidate| *candidate == other));
    }
}
