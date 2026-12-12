//! Maps catalog names to object instances using mounted NGMP resources.

use std::collections::{HashMap, HashSet};
use std::io::{self, Write};

#[derive(Default)]
pub(super) struct NameGuidLookup(HashMap<u64, (i32, Option<u64>)>);

impl NameGuidLookup {
    pub(super) fn read(vfs: &oh_vfs::Vfs) -> anyhow::Result<Self> {
        use oh_formats::name_guid_map::{parse, TYPE_ID};

        let mut lookup = Self::default();
        vfs.visit_physical_type(TYPE_ID, |priority, key, bytes| {
            let result = bytes.and_then(|bytes| {
                lookup.extend(priority, parse(&bytes)?);
                Ok(())
            });
            if let Err(error) = result {
                let _ = writeln!(
                    io::stderr().lock(),
                    "Skipped catalog name map {key}: {error:#}"
                );
            }
        })?;
        Ok(lookup)
    }

    fn extend(&mut self, priority: i32, rows: impl IntoIterator<Item = (u64, u64)>) {
        let mut seen = HashSet::new();
        for (hash, guid) in rows.into_iter().filter(|(hash, _)| seen.insert(*hash)) {
            let guid = (guid != 0).then_some(guid);
            self.0
                .entry(hash)
                .and_modify(|(old_priority, previous)| {
                    if priority > *old_priority {
                        *old_priority = priority;
                        *previous = guid;
                    } else if priority == *old_priority && *previous != guid {
                        *previous = None;
                    }
                })
                .or_insert((priority, guid));
        }
    }

    pub(super) fn by_hash(&self, hash: u64) -> u64 {
        self.0.get(&hash).and_then(|(_, guid)| *guid).unwrap_or(0)
    }

    pub(super) fn by_name(&self, name: Option<&str>) -> u64 {
        let Some(name) = name.filter(|name| name.is_ascii()) else {
            return 0;
        };
        let hash = name.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| {
            hash.wrapping_mul(0x0000_0100_0000_01b3) ^ u64::from(byte.to_ascii_lowercase())
        });
        self.by_hash(hash)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_the_same_case_insensitive_name_and_hash() {
        // Calculated independently using the FNV-1 offset basis and prime.
        let hash = 0xaf63_bd4c_8601_b7be;
        let mut lookup = NameGuidLookup::default();
        lookup.extend(0, [(hash, 17), (hash, 17)]);
        assert_eq!(lookup.by_name(Some("A")), 17);
        assert_eq!(lookup.by_name(Some("a")), 17);
        assert_eq!(lookup.by_hash(hash), 17);
        lookup.extend(0, [(0xcbf2_9ce4_8422_2325, 19)]);
        assert_eq!(lookup.by_name(Some("")), 19);
        assert_eq!(lookup.by_name(Some("missing")), 0);
        assert_eq!(lookup.by_name(None), 0);

        lookup.extend(0, [(hash, 31), (hash, 17)]);
        assert_eq!(lookup.by_hash(hash), 0);
    }

    #[test]
    fn merges_physical_tables_by_priority_and_skips_a_bad_table() -> anyhow::Result<()> {
        use oh_dbpf::{PackageWriter, Tgi};
        use oh_formats::name_guid_map::TYPE_ID;
        use oh_vfs::{Source, Vfs};

        let temporary = tempfile::tempdir()?;
        let package =
            |name, priority, group, version: u32, rows: &[(u64, u64)]| -> anyhow::Result<Source> {
                let mut table = version.to_le_bytes().to_vec();
                table.extend(u32::try_from(rows.len())?.to_le_bytes());
                for (hash, guid) in rows {
                    table.extend(hash.to_le_bytes());
                    table.extend(guid.to_le_bytes());
                }
                let mut writer = PackageWriter::new();
                writer.add(
                    Tgi {
                        type_id: TYPE_ID,
                        group,
                        instance: 0,
                    },
                    &table,
                    false,
                )?;
                let path = temporary.path().join(name);
                std::fs::write(&path, writer.finish()?)?;
                Ok(Source::new(path, priority))
            };
        let vfs = Vfs::with_cache(
            vec![
                package("base.package", -10, 0, 1, &[(1, 70), (4, 80)])?,
                package("update.package", -5, 0, 1, &[(1, 90), (2, 30)])?,
                package("bad.package", -5, 70, 9, &[(1, 222)])?,
                package("pack.package", -5, 80, 1, &[(2, 31), (3, 60), (3, 61)])?,
            ],
            &temporary.path().join("index"),
        )?;
        let lookup = NameGuidLookup::read(&vfs)?;
        assert_eq!(lookup.by_hash(1), 90);
        assert_eq!(lookup.by_hash(2), 0);
        assert_eq!(lookup.by_hash(3), 60);
        assert_eq!(lookup.by_hash(4), 80);
        Ok(())
    }
}
