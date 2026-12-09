//! Read-only indexing of DBPF containers in one explicitly selected save slot.

use std::fs;
use std::path::Path;

use anyhow::{ensure, Context, Result};
use oh_dbpf::Package;

pub(crate) struct IndexedSaveSlot {
    worlds: Vec<Package>,
    companions: Vec<Package>,
}

impl IndexedSaveSlot {
    /// Opens the direct world and companion containers without selecting an active world.
    pub(crate) fn open(path: &Path) -> Result<Self> {
        ensure!(
            path.extension()
                .is_some_and(|extension| extension.eq_ignore_ascii_case("sims3")),
            "expected a .sims3 save directory"
        );
        let mut worlds = Vec::new();
        let mut companions = Vec::new();
        for entry in fs::read_dir(path).context("open save directory")? {
            let entry = entry.context("list save directory")?;
            if !entry
                .file_type()
                .context("inspect save directory entry")?
                .is_file()
            {
                continue;
            }
            let file = entry.path();
            let Some(extension) = file.extension() else {
                continue;
            };
            if extension.eq_ignore_ascii_case("nhd") {
                let world = Package::open(&file).context("open save world container")?;
                ensure!(!world.entries().is_empty(), "save world container is empty");
                worlds.push(world);
            } else if extension.eq_ignore_ascii_case("package") {
                companions.push(Package::open(&file).context("open save companion container")?);
            }
        }
        ensure!(!worlds.is_empty(), "save directory contains no .nhd worlds");
        Ok(Self { worlds, companions })
    }

    pub(crate) fn entry_count(&self) -> usize {
        self.worlds
            .iter()
            .chain(&self.companions)
            .map(|package| package.entries().len())
            .sum()
    }

    pub(crate) fn world_count(&self) -> usize {
        self.worlds.len()
    }

    pub(crate) fn package_count(&self) -> usize {
        self.worlds.len() + self.companions.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use oh_dbpf::{PackageWriter, Tgi};

    fn write_fixture(path: &Path, entries: u64) -> Result<()> {
        let mut writer = PackageWriter::new();
        for instance in 0..entries {
            writer.add(
                Tgi {
                    type_id: 1,
                    group: 0,
                    instance,
                },
                b"fixture",
                false,
            )?;
        }
        fs::write(path, writer.finish()?)?;
        Ok(())
    }

    #[test]
    fn indexes_only_direct_dbpf_containers_and_keeps_each_world_separate() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let slot_path = dir.path().join("Fixture.SIMS3");
        fs::create_dir(&slot_path)?;
        let nested = slot_path.join("Other.NHD");
        fs::create_dir(&nested)?;
        write_fixture(&nested.join("Nested.nhd"), 1)?;
        fs::write(slot_path.join("Metadata.data"), b"not DBPF")?;
        write_fixture(&slot_path.join("First.NHD"), 2)?;

        let single = IndexedSaveSlot::open(&slot_path)?;
        assert_eq!(single.world_count(), 1);
        assert_eq!(single.package_count(), 1);
        assert_eq!(single.entry_count(), 2);
        drop(single);

        write_fixture(&slot_path.join("Second.nhd"), 1)?;
        write_fixture(&slot_path.join("Companion.PACKAGE"), 3)?;
        let slot = IndexedSaveSlot::open(&slot_path)?;
        assert_eq!(slot.world_count(), 2);
        assert_eq!(slot.package_count(), 3);
        assert_eq!(slot.entry_count(), 6);
        Ok(())
    }

    #[test]
    fn rejects_missing_worlds_empty_worlds_and_invalid_companions() -> Result<()> {
        let dir = tempfile::tempdir()?;
        assert!(IndexedSaveSlot::open(dir.path()).is_err());

        let slot_path = dir.path().join("Fixture.sims3");
        fs::create_dir(&slot_path)?;
        write_fixture(&slot_path.join("Companion.package"), 1)?;
        assert!(IndexedSaveSlot::open(&slot_path).is_err());

        let world = slot_path.join("World.nhd");
        write_fixture(&world, 0)?;
        assert!(IndexedSaveSlot::open(&slot_path).is_err());

        write_fixture(&world, 1)?;
        fs::write(slot_path.join("Companion.package"), b"not DBPF")?;
        assert!(IndexedSaveSlot::open(&slot_path).is_err());
        Ok(())
    }
}
