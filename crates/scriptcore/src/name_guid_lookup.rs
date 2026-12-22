//! Maps catalog names to object instances using mounted NGMP resources.

use std::collections::HashMap;
use std::io::{self, Write};
use std::sync::{Once, OnceLock};

#[derive(Default)]
pub(super) struct NameGuidLookup(HashMap<u64, u64>);

impl NameGuidLookup {
    /// The table of the session. After an error in a package of the game there
    /// is none yet, and the next query reads again.
    #[cfg_attr(not(native_stubs), allow(dead_code))]
    pub(super) fn cached<'a>(cell: &'a OnceLock<Self>, vfs: &oh_vfs::Vfs) -> Option<&'a Self> {
        static NAMED: Once = Once::new();
        if let Some(lookup) = cell.get() {
            return Some(lookup);
        }
        match Self::read(vfs) {
            Ok(lookup) => Some(cell.get_or_init(|| lookup)),
            Err(error) => {
                NAMED.call_once(|| {
                    let _ = writeln!(
                        io::stderr().lock(),
                        "Cannot prepare catalog name lookup: {error:#}"
                    );
                });
                None
            }
        }
    }

    /// The game searches the tables package by package, from the highest
    /// priority down and among equals from the one mounted first. The first
    /// row with the name answers, also when it holds zero.
    pub(super) fn read(vfs: &oh_vfs::Vfs) -> anyhow::Result<Self> {
        use oh_formats::name_guid_map::{parse, TYPE_ID};

        let mut lookup = Self::default();
        // The visit goes from the last package to the first.
        vfs.visit_physical_type(TYPE_ID, |_, key, bytes| {
            let result = bytes.and_then(|bytes| {
                let rows: Vec<_> = parse(&bytes)?.collect();
                lookup.0.extend(rows.into_iter().rev());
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

    #[cfg(all(test, native_stubs))]
    pub(super) fn rows(&self) -> impl Iterator<Item = (u64, u64)> + '_ {
        self.0.iter().map(|(hash, guid)| (*hash, *guid))
    }

    pub(super) fn by_hash(&self, hash: u64) -> u64 {
        self.0.get(&hash).copied().unwrap_or(0)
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
        lookup.0.extend([(hash, 17), (hash, 17)]);
        assert_eq!(lookup.by_name(Some("A")), 17);
        assert_eq!(lookup.by_name(Some("a")), 17);
        assert_eq!(lookup.by_hash(hash), 17);
        lookup.0.extend([(0xcbf2_9ce4_8422_2325, 19)]);
        assert_eq!(lookup.by_name(Some("")), 19);
        assert_eq!(lookup.by_name(Some("missing")), 0);
        assert_eq!(lookup.by_name(None), 0);
    }

    #[test]
    fn searches_the_tables_from_the_highest_package_and_skips_a_bad_one() -> anyhow::Result<()> {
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
                package("mod.package", 500, 2, 1, &[(1, 5), (6, 0)])?,
                package("equal.package", 500, 1, 1, &[(1, 6), (5, 50)])?,
                package("base.package", -10, 0, 1, &[(1, 70), (4, 80), (6, 7)])?,
                package("update.package", -5, 0, 1, &[(1, 90), (2, 30)])?,
                package("bad.package", -4, 0, 9, &[(2, 222)])?,
                package("pack.package", -5, 80, 1, &[(2, 31), (3, 60), (3, 61)])?,
                package("store.package", -1200, 0, 1, &[(4, 81), (7, 70)])?,
            ],
            &temporary.path().join("index"),
        )?;
        let lookup = NameGuidLookup::read(&vfs)?;
        assert_eq!(lookup.by_hash(1), 5, "the mod mounted first");
        assert_eq!(lookup.by_hash(2), 30, "the update mounted first");
        assert_eq!(lookup.by_hash(3), 60, "the first row of a table");
        assert_eq!(lookup.by_hash(4), 80, "the game above the store");
        assert_eq!(lookup.by_hash(5), 50);
        assert_eq!(lookup.by_hash(6), 0, "a row with zero answers too");
        assert_eq!(lookup.by_hash(7), 70, "the store has names of its own");
        Ok(())
    }

    #[cfg(windows)]
    #[test]
    fn a_file_locked_after_the_mount_costs_only_its_own_names() -> anyhow::Result<()> {
        use oh_dbpf::{PackageWriter, Tgi};
        use std::os::windows::fs::OpenOptionsExt;

        let root = tempfile::tempdir()?;
        let table = |file: &str, hash: u64| -> anyhow::Result<_> {
            let mut table = [1_u32.to_le_bytes(), 1_u32.to_le_bytes()].concat();
            table.extend(hash.to_le_bytes());
            table.extend((hash * 10).to_le_bytes());
            let mut writer = PackageWriter::new();
            let key = Tgi {
                type_id: oh_formats::name_guid_map::TYPE_ID,
                group: 0,
                instance: hash,
            };
            writer.add(key, &table, false)?;
            let path = root.path().join(file);
            std::fs::create_dir_all(path.parent().expect("a folder"))?;
            std::fs::write(&path, writer.finish()?)?;
            Ok(path)
        };
        let game = table("game/GameData/a.package", 1)?;
        let store = table("user/DCCache/a.dbc", 2)?;
        table("user/Library/a.package", 3)?;
        let install = oh_vfs::GameInstall::discover(&root.path().join("game"))?
            .with_user_content(&root.path().join("user"))?;
        let index = root.path().join("index");
        let vfs = oh_vfs::Vfs::with_cache(install.sources().to_vec(), &index)?;
        let mut lock = std::fs::OpenOptions::new();
        lock.read(true).write(true).share_mode(0);

        let cell = OnceLock::new();
        let held = lock.open(&game)?;
        assert!(NameGuidLookup::cached(&cell, &vfs).is_none());
        drop(held);

        let _held = lock.open(&store)?;
        let lookup = NameGuidLookup::cached(&cell, &vfs).expect("the names of the game");
        assert_eq!([1, 2, 3].map(|hash| lookup.by_hash(hash)), [10, 0, 30]);
        Ok(())
    }
}
