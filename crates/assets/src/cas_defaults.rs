//! The game's lookup tables of preferred CAS parts, in the enumeration order
//! of its lookup service.

use std::collections::BTreeMap;

use oh_dbpf::Tgi;
use oh_vfs::Vfs;

use crate::object_table::ObjectTable;

const TABLE_TYPE: u32 = 0x0c37_a5b5;
const AGE_GENDER: u32 = 0x307f;

/// The kind of a table, which has its own list in the lookup service.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// What a Sim wears in place of a part that is not installed.
    Parts = 0,
    /// What a thumbnail shows, and what non-random requests prefer.
    Thumbnails = 1,
}

/// One list of preferred parts.
#[derive(Debug, Default)]
pub struct Defaults(Vec<(u32, Tgi)>);

impl Defaults {
    /// Read the winning lookup resources in mounted package order. Each
    /// table has its own key space, even when two tables share a pattern.
    pub fn read(vfs: &Vfs, kind: Kind) -> Self {
        let mut entries = Vec::new();
        for resource in vfs.type_by_precedence(TABLE_TYPE) {
            if let Some(table) = vfs
                .read(&resource)
                .ok()
                .and_then(|bytes| decode(&bytes, kind))
            {
                entries.extend(table);
            }
        }
        Self(entries)
    }

    /// Look up the original key. Only a compatibility probe masks the group.
    /// A direct match can name a missing part, which the caller then handles
    /// by continuing with the ordinary catalog search.
    pub fn preferred(
        &self,
        ags: u32,
        category: u32,
        body_type: u32,
        lookup: impl Fn(Tgi) -> Option<(u32, u32)>,
    ) -> Option<Tgi> {
        let requested = ags & AGE_GENDER;
        [category, 2, 0]
            .into_iter()
            .find_map(|category| self.thumbnail(requested, category, body_type, &lookup))
    }

    /// One lookup with the caller's full flags, preserving the original
    /// group on success even when a catalog probe masks its low bytes.
    pub fn thumbnail(
        &self,
        ags: u32,
        category: u32,
        body_type: u32,
        lookup: impl Fn(Tgi) -> Option<(u32, u32)>,
    ) -> Option<Tgi> {
        let pattern = (((ags << 8) | category) << 8) | body_type;
        let upper = pattern >> 16;
        if let Some(&(_, key)) = self.0.iter().find(|&&(stored, _)| {
            pattern == u32::MAX
                || (stored >> 16) & upper == upper && (stored as u16) == (pattern as u16)
        }) {
            return Some(key);
        }
        self.0.iter().find_map(|&(_, key)| {
            let (flags, slot) = lookup(Tgi {
                group: key.group & 0xff00_0000,
                ..key
            })?;
            (ags & AGE_GENDER & !flags == 0 && species(flags) == species(ags) && slot == body_type)
                .then_some(key)
        })
    }
}

fn species(ages: u32) -> u32 {
    match ages & 0xcf00 {
        0 => 0x100,
        other => other,
    }
}

/// Version 1 stores a byte index beside each pattern. The offset into the
/// instance/group/type list is relative to the end of the offset field.
fn decode(bytes: &[u8], kind: Kind) -> Option<Vec<(u32, Tgi)>> {
    let word = |offset| {
        Some(u32::from_le_bytes(
            bytes.get(offset..offset + 4)?.try_into().ok()?,
        ))
    };
    if word(0)? != 1 || word(8)? != kind as u32 {
        return None;
    }
    let offset = 8usize.checked_add(word(4)? as usize)?;
    let size = (word(12)? as usize).checked_mul(5)?;
    let rows = bytes.get(16..offset)?.get(..size)?;
    let (&count, keys) = bytes.get(offset..)?.split_first()?;
    let keys = keys.get(..usize::from(count) * 16)?;

    // The lookup table uses the same growth policy and low-word hash
    // as the simulator. A second insertion keeps the original mapping.
    let mut order = ObjectTable::default();
    let mut indices = BTreeMap::new();
    for row in rows.chunks_exact(5) {
        let pattern = u64::from(u32::from_le_bytes(row[..4].try_into().ok()?));
        if row[4] >= count {
            return None;
        }
        if order.insert(pattern)? {
            indices.insert(pattern, row[4]);
        }
    }
    order
        .iter()
        .map(|pattern| {
            let start = usize::from(*indices.get(&pattern)?) * 16;
            let key = keys.get(start..start + 16)?;
            Some((
                pattern as u32,
                Tgi {
                    instance: u64::from_le_bytes(key[..8].try_into().ok()?),
                    group: u32::from_le_bytes(key[8..12].try_into().ok()?),
                    type_id: u32::from_le_bytes(key[12..].try_into().ok()?),
                },
            ))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use oh_dbpf::PackageWriter;
    use oh_formats::types;
    use oh_vfs::Source;

    fn part(instance: u64) -> Tgi {
        Tgi {
            type_id: types::CASP,
            group: 0x48ab_cdef,
            instance,
        }
    }

    fn table(kind: u32, rows: &[(u32, u8)], parts: &[Tgi]) -> Vec<u8> {
        let mut data = 1_u32.to_le_bytes().to_vec();
        // Include a gap to check that the key list is found by relative offset.
        data.extend((8 + 5 * rows.len() as u32 + 3).to_le_bytes());
        data.extend(kind.to_le_bytes());
        data.extend((rows.len() as u32).to_le_bytes());
        for &(pattern, index) in rows {
            data.extend(pattern.to_le_bytes());
            data.push(index);
        }
        data.extend([0; 3]);
        data.push(parts.len() as u8);
        for key in parts {
            data.extend(key.instance.to_le_bytes());
            data.extend(key.group.to_le_bytes());
            data.extend(key.type_id.to_le_bytes());
        }
        data
    }

    #[test]
    fn reads_thumbnail_tables_in_mount_order_with_first_duplicate_winning() {
        let dir = tempfile::tempdir().unwrap();
        let mount = |priority, instance, bytes: Vec<u8>| {
            let path = dir.path().join(format!("{priority}.package"));
            let mut package = PackageWriter::new();
            package
                .add(
                    Tgi {
                        type_id: TABLE_TYPE,
                        group: 0,
                        instance,
                    },
                    &bytes,
                    false,
                )
                .unwrap();
            std::fs::write(&path, package.finish().unwrap()).unwrap();
            Source::new(path, priority)
        };
        let parts = [part(0xf123_4567_89ab_cdef), part(27), part(98), part(15)];
        let sources = vec![
            mount(1, 4, table(1, &[(10, 1)], &parts)),
            mount(2, 3, table(1, &[(99, 2)], &parts)),
            mount(3, 4, table(1, &[(2, 0), (7, 1), (12, 2), (2, 3)], &parts)),
            mount(4, 5, table(0, &[(20, 3)], &parts)),
        ];
        let vfs = Vfs::with_cache(sources, &dir.path().join("index")).unwrap();
        let defaults = Defaults::read(&vfs, Kind::Thumbnails);
        // Three distinct keys trigger a resize from two to five buckets.
        assert_eq!(
            defaults.0,
            [(12, parts[2]), (7, parts[1]), (2, parts[0]), (99, parts[2])]
        );
    }

    #[test]
    fn malformed_tables_never_leave_a_partial_list() {
        let bytes = table(1, &[(2, 1), (4, 0)], &[part(14), part(15)]);
        for n in 0..bytes.len() {
            assert!(decode(&bytes[..n], Kind::Thumbnails).is_none());
        }
        assert!(decode(&table(1, &[(2, 0), (7, 1)], &[part(1)]), Kind::Thumbnails).is_none());
        for (at, value) in [(0, 2u32), (4, u32::MAX), (8, 0), (12, u32::MAX)] {
            let mut invalid = bytes.clone();
            invalid[at..at + 4].copy_from_slice(&value.to_le_bytes());
            assert!(decode(&invalid, Kind::Thumbnails).is_none());
        }
    }

    #[test]
    fn packed_keys_match_all_requested_age_and_gender_bits_before_catalog_fallback() {
        let defaults = Defaults(vec![
            (0x1020_0407, part(1)),
            (0x1030_0407, part(2)),
            (0x1030_0207, part(3)),
            (0x1030_0007, part(4)),
        ]);
        assert_eq!(
            defaults.preferred(0x8030_9430, 4, 7, |_| panic!()),
            Some(part(2))
        );
        assert_eq!(defaults.preferred(0x1030, 8, 7, |_| None), Some(part(3)));
        assert_eq!(
            Defaults(vec![(0x1030_0007, part(4))]).preferred(0x1030, 8, 7, |_| None),
            Some(part(4))
        );
        assert_eq!(defaults.preferred(0x3030, 4, 7, |_| None), None);
        // High category bits overlap the upper word when the packed key is built.
        assert_eq!(
            defaults.preferred(0x1020, 0x1004, 7, |_| panic!()),
            Some(part(2))
        );
    }

    #[test]
    fn direct_thumbnail_keeps_species_and_never_retries_everyday() {
        let defaults = Defaults(vec![(0x1008_0205, part(1)), (0x1408_0605, part(2))]);
        assert_eq!(
            defaults.thumbnail(0x1408, 6, 5, |_| panic!()),
            Some(part(2))
        );
        assert_eq!(defaults.thumbnail(0x1008, 4, 5, |_| None), None);
        let key = defaults.thumbnail(0x1408, 2, 5, |key| {
            assert_eq!(key.group, 0x4800_0000);
            Some((if key.instance == 1 { 0x1008 } else { 0x1408 }, 5))
        });
        assert_eq!(key, Some(part(2)));
        assert_eq!(
            defaults.thumbnail(u32::MAX, u32::MAX, u32::MAX, |_| panic!()),
            Some(part(1))
        );
    }

    #[test]
    fn compatible_catalog_entries_precede_a_retry_with_another_category() {
        let defaults = Defaults(vec![
            (0x1008_0205, part(1)),
            (0x1008_0605, part(2)),
            (0x1008_0607, part(3)),
            (0x1008_0902, part(4)),
        ]);
        let matched = defaults.preferred(0x1408, 3, 5, |key| {
            assert_eq!(key.group, 0x4800_0000);
            match key.instance {
                1 => Some((0x1004, 5)),
                2 => Some((0x1408, 5)),
                3 => Some((0x1108, 7)),
                4 => Some((0x1018, 5)),
                _ => unreachable!(),
            }
        });
        assert_eq!(matched, Some(part(4)));
        assert_eq!(Defaults::default().preferred(0, 0, 0, |_| panic!()), None);
    }
}
