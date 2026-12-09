//! Read-only indexing of DBPF containers in one explicitly selected save slot.

use std::ffi::OsString;
use std::fs::{self, File};
use std::io::Read;
use std::path::Path;

use anyhow::{ensure, Context, Result};
use oh_dbpf::Package;

const WORLD_MARKER: &str = "1a5tf1l3.dat";
const MAX_WORLD_MARKER_BYTES: usize = 1024;

pub(crate) struct IndexedSaveSlot {
    worlds: Vec<SaveWorld>,
    companions: Vec<Package>,
    active_world: usize,
}

struct SaveWorld {
    stem: OsString,
    package: Package,
}

impl IndexedSaveSlot {
    /// Opens the direct world and companion containers and resolves the active world.
    pub(crate) fn open(path: &Path) -> Result<Self> {
        ensure!(
            path.extension()
                .is_some_and(|extension| extension.eq_ignore_ascii_case("sims3")),
            "expected a .sims3 save directory"
        );
        let mut worlds = Vec::new();
        let mut companions = Vec::new();
        let mut marker = None;
        for entry in fs::read_dir(path).context("open save directory")? {
            let entry = entry.context("list save directory")?;
            let file_type = entry.file_type().context("inspect save directory entry")?;
            let file = entry.path();
            if entry.file_name().eq_ignore_ascii_case(WORLD_MARKER) {
                ensure!(
                    file_type.is_file(),
                    "active world marker must be a regular file"
                );
                ensure!(marker.is_none(), "multiple active world markers");
                marker = Some(read_world_marker(&file)?);
                continue;
            }
            if !file_type.is_file() {
                continue;
            }
            let Some(extension) = file.extension() else {
                continue;
            };
            if extension.eq_ignore_ascii_case("nhd") {
                let world = Package::open(&file).context("open save world container")?;
                ensure!(!world.entries().is_empty(), "save world container is empty");
                let stem = file.file_stem().context("save world has no file stem")?;
                worlds.push(SaveWorld {
                    stem: stem.to_os_string(),
                    package: world,
                });
            } else if extension.eq_ignore_ascii_case("package") {
                companions.push(Package::open(&file).context("open save companion container")?);
            }
        }
        ensure!(!worlds.is_empty(), "save directory contains no .nhd worlds");
        let active_world = select_world(&worlds, marker.as_deref())?;
        Ok(Self {
            worlds,
            companions,
            active_world,
        })
    }

    pub(crate) fn active_world(&self) -> &Package {
        &self.worlds[self.active_world].package
    }

    pub(crate) fn entry_count(&self) -> usize {
        self.worlds
            .iter()
            .map(|world| &world.package)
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

fn read_world_marker(path: &Path) -> Result<String> {
    let mut bytes = Vec::new();
    File::open(path)
        .context("open active world marker")?
        .take((MAX_WORLD_MARKER_BYTES + 1) as u64)
        .read_to_end(&mut bytes)
        .context("read active world marker")?;
    ensure!(
        bytes.len() <= MAX_WORLD_MARKER_BYTES,
        "active world marker is too large"
    );
    let marker = std::str::from_utf8(&bytes).context("active world marker is not UTF-8")?;
    let marker = marker
        .strip_suffix("\r\n")
        .or_else(|| marker.strip_suffix('\n'))
        .unwrap_or(marker);
    let stem = marker.strip_suffix('\0').unwrap_or(marker);
    ensure!(
        !stem.trim().is_empty()
            && !matches!(stem, "." | "..")
            && !stem.contains(['/', '\\', ':'])
            && !stem.chars().any(char::is_control),
        "active world marker must contain a world basename"
    );
    Ok(stem.to_owned())
}

fn select_world(worlds: &[SaveWorld], marker: Option<&str>) -> Result<usize> {
    let Some(marker) = marker else {
        ensure!(
            worlds.len() == 1,
            "multiple save worlds and no active world marker"
        );
        return Ok(0);
    };
    let normalized = marker.to_lowercase();
    let mut matching_worlds = worlds.iter().enumerate().filter(|(_, world)| {
        world
            .stem
            .to_str()
            .is_some_and(|stem| stem.to_lowercase() == normalized)
    });
    let (index, _) = matching_worlds
        .next()
        .context("active world marker does not match a save world")?;
    ensure!(
        matching_worlds.next().is_none(),
        "active world marker matches multiple save worlds"
    );
    Ok(index)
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
        assert_eq!(single.active_world().entries().len(), 2);
        drop(single);

        write_fixture(&slot_path.join("Second.nhd"), 1)?;
        write_fixture(&slot_path.join("Companion.PACKAGE"), 3)?;
        fs::write(slot_path.join(WORLD_MARKER), b"second\0\n")?;
        let slot = IndexedSaveSlot::open(&slot_path)?;
        assert_eq!(slot.world_count(), 2);
        assert_eq!(slot.package_count(), 3);
        assert_eq!(slot.entry_count(), 6);
        assert_eq!(slot.active_world().entries().len(), 1);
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

    #[test]
    fn rejects_invalid_or_unmatched_active_world_markers() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let slot_path = dir.path().join("Fixture.sims3");
        fs::create_dir(&slot_path)?;
        write_fixture(&slot_path.join("First.nhd"), 1)?;
        write_fixture(&slot_path.join("Second.nhd"), 2)?;
        assert!(IndexedSaveSlot::open(&slot_path).is_err());

        let marker_path = slot_path.join(WORLD_MARKER);
        for marker in [
            b"missing".as_slice(),
            b"..\\First",
            b"../First",
            b"C:First",
            b"First\0Second\n",
            b"First\nSecond",
            b"\xff",
            b"\n",
            &[b'X'; MAX_WORLD_MARKER_BYTES + 1],
        ] {
            fs::write(&marker_path, marker)?;
            assert!(IndexedSaveSlot::open(&slot_path).is_err());
        }

        for marker in [b"FIRST".as_slice(), b"FIRST\r\n", b"FIRST\0"] {
            fs::write(&marker_path, marker)?;
            let slot = IndexedSaveSlot::open(&slot_path)?;
            assert_eq!(slot.active_world().entries().len(), 1);
        }
        Ok(())
    }

    #[test]
    fn rejects_ambiguous_case_insensitive_matches() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let world_path = dir.path().join("World.nhd");
        write_fixture(&world_path, 1)?;
        let worlds = ["World", "world"]
            .into_iter()
            .map(|stem| {
                Ok(SaveWorld {
                    stem: stem.into(),
                    package: Package::open(&world_path)?,
                })
            })
            .collect::<Result<Vec<_>>>()?;
        assert!(select_world(&worlds, Some("WORLD")).is_err());
        Ok(())
    }
}
