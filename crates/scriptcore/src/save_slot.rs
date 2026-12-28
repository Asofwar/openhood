//! Read-only indexing of DBPF containers in one explicitly selected save slot.

#[cfg(any(native_stubs, test))]
use std::borrow::Cow;
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{ensure, Context, Result};
use oh_dbpf::{Package, Tgi};
use oh_formats::{lot, save_metadata, types};
#[cfg(any(native_stubs, test))]
use oh_formats::{save_native, save_objects};

pub(crate) const WORLD_MARKER: &str = "1a5tf1l3.dat";
const SAVE_METADATA_FILE: &str = "Meta.data";
const MAX_WORLD_MARKER_BYTES: usize = 1024;
const MAX_HOUSEHOLD_METADATA_BYTES: u32 = 1024 * 1024;
#[cfg(any(native_stubs, test))]
pub(crate) const SAVE_OBJECTS_KEY: Tgi = Tgi {
    type_id: save_objects::RESOURCE_TYPE,
    group: 0,
    instance: 1,
};

pub(crate) struct IndexedSaveSlot {
    #[cfg(native_stubs)]
    installed_base: std::sync::OnceLock<std::result::Result<Arc<Package>, String>>,
    worlds: Vec<SlotPackage>,
    #[cfg(any(native_stubs, test))]
    companions: Vec<SlotPackage>,
    active_world: usize,
    metadata: Option<PathBuf>,
}

struct SlotPackage {
    path: PathBuf,
    package: Arc<Package>,
}

/// Writes the UTF-16 path of the file that a request for the named installed
/// world loads, and returns its length, or 0 when there is none.
pub type InstalledWorldPathV1 = unsafe extern "system" fn(*const u16, u32, *mut u16, u32) -> u32;
/// The export with the ABI of [`InstalledWorldPathV1`].
pub const INSTALLED_WORLD_PATH_V1: &[u8] = b"oh_installed_world_path_v1";
/// Writes in UTF-16 one part of what the scripts asked to load last, and
/// returns its length, or 0 when there is none: 0 the file name of an installed
/// world, 1 the folder of a saved game, 2 the name of that game for the player.
pub type RequestedWorldV1 = unsafe extern "system" fn(u32, *mut u16, u32) -> u32;
/// The export with the ABI of [`RequestedWorldV1`].
pub const REQUESTED_WORLD_V1: &[u8] = b"oh_requested_world_v1";

/// The lot a session starts with and the world containing its geometry.
pub struct SavedLotSelection {
    /// Path to the `.nhd` in the selected save slot, or to an installed `.world`.
    pub world: PathBuf,
    /// Exact LDES resource key in the selected world.
    pub key: Tgi,
}

impl SavedLotSelection {
    /// Resolves the lot from the slot's world marker and active household metadata.
    pub fn open(path: &Path) -> Result<Self> {
        let slot = IndexedSaveSlot::open(path)?;
        let key = slot.start_lot(slot.active_household()?)?;
        Ok(Self {
            world: slot.worlds[slot.active_world].path.clone(),
            key,
        })
    }

    /// Selects the lot of a new game in an installed `.world`. No household is
    /// active yet, so the session starts with the first lot of the file.
    pub fn first_lot(world: PathBuf) -> Result<Self> {
        let package = Package::open(&world).context("open the installed world")?;
        let key = first_lot_key(&package).context("the installed world has no lot")?;
        Ok(Self { world, key })
    }

    /// Lists the ordinary lot managers available from the active saved world.
    ///
    /// Save loading registers only the LDES/LOT_LOCATION pairs in this NHD.
    /// The installed base world backs other resources, such as terrain.
    pub fn world_lots(&self) -> Result<Vec<Tgi>> {
        let world = Package::open(&self.world).context("open the selected NHD")?;
        world
            .entries()
            .iter()
            .filter(|entry| entry.tgi.type_id == types::LDES)
            .map(|entry| {
                lot_key(&world, entry.tgi.instance)
                    .with_context(|| format!("missing or ambiguous saved lot {}", entry.tgi))
            })
            .collect()
    }
}

impl IndexedSaveSlot {
    /// Opens the direct world and companion containers and resolves the active world.
    pub(crate) fn open(path: &Path) -> Result<Self> {
        #[cfg(native_stubs)]
        let private_revision = crate::save_changes::old_revision(path);
        #[cfg(not(native_stubs))]
        let private_revision = false;
        ensure!(
            private_revision
                || path
                    .extension()
                    .is_some_and(|extension| extension.eq_ignore_ascii_case("sims3")),
            "expected a .sims3 save directory"
        );
        let mut worlds = Vec::new();
        let mut companions = Vec::new();
        let mut marker = None;
        let mut metadata = None;
        let open_package = |file: &Path| {
            // A live CurrentGame loader must not hold a FILE_SHARE_READ
            // mapping on the directory that the next travel save rotates.
            #[cfg(native_stubs)]
            if path
                .file_name()
                .is_some_and(|n| n.eq_ignore_ascii_case(crate::save_changes::CURRENT))
            {
                return Package::from_bytes(fs::read(file)?);
            }
            Package::open(file)
        };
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
            if entry.file_name().eq_ignore_ascii_case(SAVE_METADATA_FILE) {
                ensure!(file_type.is_file(), "save metadata must be a regular file");
                ensure!(metadata.is_none(), "multiple save metadata files");
                metadata = Some(file);
                continue;
            }
            if !file_type.is_file() {
                continue;
            }
            let Some(extension) = file.extension() else {
                continue;
            };
            if extension.eq_ignore_ascii_case("nhd") {
                let world = open_package(&file).context("open save world container")?;
                ensure!(!world.entries().is_empty(), "save world container is empty");
                worlds.push(SlotPackage {
                    path: file,
                    package: Arc::new(world),
                });
            } else if extension.eq_ignore_ascii_case("package") {
                let package = open_package(&file).context("open save companion container")?;
                companions.push(SlotPackage {
                    path: file,
                    package: Arc::new(package),
                });
            }
        }
        ensure!(!worlds.is_empty(), "save directory contains no .nhd worlds");
        let active_world = select_world(&worlds, marker.as_deref())?;
        Ok(Self {
            #[cfg(native_stubs)]
            installed_base: std::sync::OnceLock::new(),
            worlds,
            #[cfg(any(native_stubs, test))]
            companions,
            active_world,
            metadata,
        })
    }

    pub(crate) fn active_world(&self) -> &Package {
        &self.worlds[self.active_world].package
    }

    #[cfg(native_stubs)]
    pub(crate) fn installed_base(&self) -> Result<&Package> {
        self.installed_base_package().map(Arc::as_ref)
    }

    #[cfg(native_stubs)]
    pub(crate) fn installed_base_package(&self) -> Result<&Arc<Package>> {
        self.installed_base
            .get_or_init(|| {
                crate::world_load::open_saved_world_base(self)
                    .map(Arc::new)
                    .map_err(|error| format!("{error:#}"))
            })
            .as_ref()
            .map_err(|error| anyhow::anyhow!("{error}"))
    }

    #[cfg(native_stubs)]
    pub(crate) fn active_world_name(&self) -> Option<&str> {
        let stem = self.worlds[self.active_world].path.file_stem()?.to_str()?;
        let (name, token) = stem.rsplit_once("_0x")?;
        (!name.is_empty() && token.len() == 8 && token.bytes().all(|b| b.is_ascii_hexdigit()))
            .then_some(name)
    }

    /// File name of the active `.nhd`, without its directory.
    #[cfg(native_stubs)]
    pub(crate) fn active_world_file_name(&self) -> Option<String> {
        Some(
            self.worlds[self.active_world]
                .path
                .file_name()?
                .to_str()?
                .to_owned(),
        )
    }

    #[cfg(any(native_stubs, test))]
    pub(crate) fn active_world_package(&self) -> Arc<Package> {
        Arc::clone(&self.worlds[self.active_world].package)
    }

    #[cfg(native_stubs)]
    pub(crate) fn game_guid(&self) -> Result<Option<u64>> {
        match self.active_world_resource(save_metadata::WORLD_FILE_KEY, "saved world header")? {
            Some(bytes) => Ok(save_metadata::parse_game_guid(&bytes)?),
            None => Ok(None),
        }
    }

    #[cfg(any(native_stubs, test))]
    pub(crate) fn active_world_objects(&self) -> Result<Cow<'_, [u8]>> {
        self.active_world_resource(SAVE_OBJECTS_KEY, "saved script object graph")?
            .context("missing saved script object graph")
    }

    #[cfg(any(native_stubs, test))]
    pub(crate) fn active_world_native_payloads(&self) -> Result<Option<Cow<'_, [u8]>>> {
        self.active_world_resource(
            save_native::NATIVE_PAYLOAD_KEY,
            "saved native payload table",
        )
    }

    #[cfg(any(native_stubs, test))]
    fn active_world_resource(&self, key: Tgi, label: &str) -> Result<Option<Cow<'_, [u8]>>> {
        let world = self.active_world();
        let mut matches = world.entries().iter().filter(|entry| entry.tgi == key);
        let Some(entry) = matches.next() else {
            return Ok(None);
        };
        ensure!(matches.next().is_none(), "duplicate {label}");
        let bytes = world.read(entry).with_context(|| format!("read {label}"))?;
        ensure!(
            bytes.len() == entry.mem_size as usize,
            "incorrect {label} size"
        );
        Ok(Some(bytes))
    }

    pub(crate) fn active_household(&self) -> Result<save_metadata::ActiveHousehold> {
        self.read_metadata(
            |key| key.type_id == save_metadata::RESOURCE_TYPE,
            save_metadata::parse_active_household,
        )
    }

    #[cfg(native_stubs)]
    pub(crate) fn household_metadata(&self) -> Result<save_metadata::HouseholdMetadata> {
        Ok(self.menu_metadata()?.0.household)
    }

    #[cfg(native_stubs)]
    pub(crate) fn menu_metadata(&self) -> Result<(save_metadata::MenuMetadata, &Path)> {
        let info = self.read_metadata(Self::menu_key, save_metadata::parse_menu_metadata)?;
        Ok((
            info,
            self.metadata.as_deref().context("save has no Meta.data")?,
        ))
    }

    #[cfg(native_stubs)]
    fn menu_key(key: &Tgi) -> bool {
        *key == Tgi {
            type_id: save_metadata::RESOURCE_TYPE,
            group: 0,
            instance: 1,
        }
    }

    fn read_metadata<T>(
        &self,
        matches: impl Fn(&Tgi) -> bool,
        parse: impl FnOnce(&[u8]) -> std::result::Result<T, save_metadata::Error>,
    ) -> Result<T> {
        let path = self.metadata.as_deref().context("save has no Meta.data")?;
        let package = Package::open(path).context("open save metadata package")?;
        let mut entries = package.entries().iter().filter(|entry| matches(&entry.tgi));
        let entry = entries
            .next()
            .context("missing active household metadata")?;
        ensure!(
            entries.next().is_none(),
            "multiple active household resources"
        );
        // Reject oversized index records before using the DBPF reader's RefPack bound.
        ensure!(
            entry.file_size <= MAX_HOUSEHOLD_METADATA_BYTES
                && entry.mem_size <= MAX_HOUSEHOLD_METADATA_BYTES,
            "save index declares oversized active household metadata"
        );
        let bytes = package
            .read(entry)
            .context("read active household metadata")?;
        parse(&bytes).context("parse active household metadata")
    }

    pub(crate) fn active_lot_key(&self, lot_id: u64) -> Option<Tgi> {
        lot_key(self.active_world(), lot_id)
    }

    /// The lot that a session starts with: the home of the played household.
    /// The game also saves while no household is played, or one without a home.
    /// Such a session starts like a new game, with the first lot of the world.
    pub(crate) fn start_lot(&self, household: save_metadata::ActiveHousehold) -> Result<Tgi> {
        if household.household_id == 0 || household.lot_id == 0 {
            return first_lot_key(self.active_world()).context("the saved world has no lot");
        }
        self.active_lot_key(household.lot_id)
            .context("the saved world has no lot of the active household")
    }

    #[cfg(native_stubs)]
    pub(crate) fn companion_packages(
        &self,
    ) -> impl Iterator<Item = (std::ffi::OsString, Arc<Package>)> + '_ {
        self.companions
            .iter()
            .filter_map(|item| Some((item.path.file_name()?.to_owned(), Arc::clone(&item.package))))
    }

    #[cfg(native_stubs)]
    pub(crate) fn travel_database(&self) -> Option<Arc<Package>> {
        let entry = self.companions.iter().find(|entry| {
            entry
                .path
                .file_name()
                .is_some_and(|name| name.eq_ignore_ascii_case("TravelDB.package"))
        })?;
        Some(Arc::clone(&entry.package))
    }

    #[cfg(any(native_stubs, test))]
    pub(crate) fn entry_count(&self) -> usize {
        self.worlds
            .iter()
            .chain(&self.companions)
            .map(|entry| entry.package.entries().len())
            .sum()
    }

    #[cfg(any(native_stubs, test))]
    pub(crate) fn world_count(&self) -> usize {
        self.worlds.len()
    }

    #[cfg(any(native_stubs, test))]
    pub(crate) fn package_count(&self) -> usize {
        self.worlds.len() + self.companions.len()
    }
}

fn first_lot_key(world: &Package) -> Option<Tgi> {
    world
        .entries()
        .iter()
        .filter(|entry| entry.tgi.type_id == types::LDES)
        .find_map(|entry| lot_key(world, entry.tgi.instance))
}

fn lot_key(world: &Package, lot_id: u64) -> Option<Tgi> {
    if lot_id == 0 {
        return None;
    }
    let entries = world.entries();
    let mut descriptors = entries
        .iter()
        .filter(|entry| entry.tgi.type_id == types::LDES && entry.tgi.instance == lot_id);
    let descriptor = descriptors.next()?;
    let mut locations = entries
        .iter()
        .filter(|entry| entry.tgi.type_id == types::LOT_LOCATION && entry.tgi.instance == lot_id);
    let expected = lot::companion_key(descriptor.tgi, types::LOT_LOCATION);
    let location = locations.next()?;
    (descriptors.next().is_none()
        && location.tgi == expected
        && locations.next().is_none()
        && descriptor.mem_size != u32::MAX
        && location.mem_size != u32::MAX)
        .then_some(descriptor.tgi)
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

fn select_world(worlds: &[SlotPackage], marker: Option<&str>) -> Result<usize> {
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
            .path
            .file_stem()
            .and_then(|stem| stem.to_str())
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
    use oh_dbpf::PackageWriter;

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
    fn selects_active_household_lot_from_the_marked_world() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let slot_path = dir.path().join("Fixture.sims3");
        fs::create_dir(&slot_path)?;
        fs::write(slot_path.join(WORLD_MARKER), b"Home_0x00000001\0\n")?;

        let meta = Tgi {
            type_id: save_metadata::RESOURCE_TYPE,
            group: 0,
            instance: 1,
        };
        let mut payload = 3_u32.to_le_bytes().to_vec();
        payload.extend([0; 12]);
        payload.extend(20_u64.to_le_bytes());
        payload.extend(40_u64.to_le_bytes());
        payload.extend([0; 16]);
        let mut writer = PackageWriter::new();
        writer.add(meta, &payload, false)?;
        fs::write(slot_path.join(SAVE_METADATA_FILE), writer.finish()?)?;

        let lot = Tgi {
            type_id: types::LDES,
            group: 7,
            instance: 40,
        };
        let home = slot_path.join("Home_0x00000001.NHD");
        let travel = slot_path.join("Travel_0x00000002.nhd");
        let mut writer = PackageWriter::new();
        writer.add(lot, b"lot", false)?;
        fs::write(&travel, writer.finish()?)?;
        let mut writer = PackageWriter::new();
        writer.add(lot, b"lot", false)?;
        writer.add(
            lot::companion_key(lot, types::LOT_LOCATION),
            b"location",
            false,
        )?;
        writer.add(
            Tgi {
                instance: 41,
                ..lot
            },
            b"another lot",
            false,
        )?;
        fs::write(&home, writer.finish()?)?;

        // A new game starts with the first lot that has both of its records.
        let selected = SavedLotSelection::first_lot(home.clone())?;
        assert_eq!((selected.world, selected.key), (home.clone(), lot));
        assert!(SavedLotSelection::first_lot(travel).is_err());

        let selected = SavedLotSelection::open(&slot_path)?;
        assert_eq!(selected.world, home);
        assert_eq!(selected.key, lot);
        assert!(selected.world_lots().is_err());

        // A save without a household or without its home starts like a new game.
        let slot = IndexedSaveSlot::open(&slot_path)?;
        let start = |household_id, lot_id| {
            slot.start_lot(save_metadata::ActiveHousehold {
                household_id,
                lot_id,
            })
        };
        assert_eq!(start(20, 0)?, lot);
        assert_eq!(start(0, 0)?, lot);
        assert!(start(20, 41).is_err(), "a lot with half of its records");
        drop(slot);

        fs::write(slot_path.join(WORLD_MARKER), b"Travel_0x00000002")?;
        assert!(SavedLotSelection::open(&slot_path).is_err());
        Ok(())
    }

    #[test]
    fn reads_save_world_resources_by_exact_key_from_selected_world_only() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let slot_path = dir.path().join("Fixture.sims3");
        fs::create_dir(&slot_path)?;
        fs::write(slot_path.join(WORLD_MARKER), b"Chosen\0\n")?;
        let mut other = PackageWriter::new();
        other.add(SAVE_OBJECTS_KEY, b"other world", false)?;
        other.add(save_native::NATIVE_PAYLOAD_KEY, b"other payloads", false)?;
        fs::write(slot_path.join("Other.nhd"), other.finish()?)?;

        let chosen = slot_path.join("Chosen.nhd");
        let mut writer = PackageWriter::new();
        let wrong_group = Tgi {
            group: 1,
            ..SAVE_OBJECTS_KEY
        };
        let wrong_payload_group = Tgi {
            group: 1,
            ..save_native::NATIVE_PAYLOAD_KEY
        };
        writer.add(wrong_group, b"other group", false)?;
        writer.add(wrong_payload_group, b"other group payloads", false)?;
        fs::write(&chosen, writer.finish()?)?;
        assert!(IndexedSaveSlot::open(&slot_path)?
            .active_world_objects()
            .is_err());
        assert!(IndexedSaveSlot::open(&slot_path)?
            .active_world_native_payloads()?
            .is_none());

        for compress in [false, true] {
            let mut writer = PackageWriter::new();
            writer.add(wrong_group, b"other group", false)?;
            writer.add(SAVE_OBJECTS_KEY, b"selected graph", compress)?;
            writer.add(wrong_payload_group, b"other group payloads", false)?;
            writer.add(
                save_native::NATIVE_PAYLOAD_KEY,
                b"selected payloads",
                compress,
            )?;
            fs::write(&chosen, writer.finish()?)?;
            assert_eq!(
                IndexedSaveSlot::open(&slot_path)?.active_world_objects()?,
                b"selected graph".as_slice()
            );
            assert_eq!(
                IndexedSaveSlot::open(&slot_path)?
                    .active_world_native_payloads()?
                    .as_deref(),
                Some(b"selected payloads".as_slice())
            );
        }
        Ok(())
    }

    #[test]
    fn reads_only_the_unique_household_resource_from_meta_data() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let slot_path = dir.path().join("Fixture.sims3");
        fs::create_dir(&slot_path)?;
        write_fixture(&slot_path.join("World.nhd"), 1)?;
        assert!(IndexedSaveSlot::open(&slot_path)?
            .active_household()
            .is_err());

        let meta_path = slot_path.join("META.DATA");
        fs::write(&meta_path, b"not a DBPF package")?;
        let slot = IndexedSaveSlot::open(&slot_path)?;
        assert!(slot.active_household().is_err());

        let mut payload = 3_u32.to_le_bytes().to_vec();
        payload.extend([0; 12]);
        payload.extend(20_u64.to_le_bytes());
        payload.extend(40_u64.to_le_bytes());
        payload.extend([0; 16]);
        let key = Tgi {
            type_id: save_metadata::RESOURCE_TYPE,
            group: 0,
            instance: 0,
        };
        let write_metadata = |resource_count: u64| -> Result<()> {
            let mut writer = PackageWriter::new();
            for instance in 0..resource_count {
                writer.add(Tgi { instance, ..key }, &payload, true)?;
            }
            writer.add(Tgi { type_id: 1, ..key }, b"ignored", false)?;
            fs::write(&meta_path, writer.finish()?)?;
            Ok(())
        };
        write_metadata(1)?;
        let household = slot.active_household()?;
        assert_eq!((household.household_id, household.lot_id), (20, 40));
        #[cfg(native_stubs)]
        assert!(slot.household_metadata().is_err());
        write_metadata(2)?;
        assert!(slot.active_household().is_err());
        #[cfg(native_stubs)]
        {
            assert_eq!(slot.household_metadata()?.active_household, household);
            let (menu, path) = slot.menu_metadata()?;
            assert_eq!(path, meta_path.as_path());
            assert!(menu.versions.iter().all(String::is_empty));
            assert!(menu.home_world.is_empty());
            let mut truncated = PackageWriter::new();
            truncated.add(
                Tgi { instance: 1, ..key },
                &payload[..payload.len() - 1],
                true,
            )?;
            fs::write(&meta_path, truncated.finish()?)?;
            assert!(slot.household_metadata().is_err());
            assert_eq!(slot.active_household()?, household);
        }
        Ok(())
    }

    #[test]
    fn requires_unique_same_group_lot_description_and_location() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let slot_path = dir.path().join("Fixture.sims3");
        fs::create_dir(&slot_path)?;
        let world_path = slot_path.join("World.nhd");
        let description = Tgi {
            type_id: types::LDES,
            group: 7,
            instance: 40,
        };
        let location = lot::companion_key(description, types::LOT_LOCATION);
        let write_world = |groups: &[u32]| -> Result<()> {
            let mut writer = PackageWriter::new();
            writer.add(description, b"fixture", false)?;
            for &group in groups {
                writer.add(Tgi { group, ..location }, b"fixture", false)?;
            }
            fs::write(&world_path, writer.finish()?)?;
            Ok(())
        };
        write_world(&[7])?;
        let slot = IndexedSaveSlot::open(&slot_path)?;
        assert_eq!(slot.active_lot_key(40), Some(description));
        assert_eq!(slot.active_lot_key(41), None);
        let selection = SavedLotSelection {
            world: world_path.clone(),
            key: description,
        };
        assert_eq!(selection.world_lots()?, [description]);
        drop(slot);

        write_world(&[7, 9])?;
        assert_eq!(IndexedSaveSlot::open(&slot_path)?.active_lot_key(40), None);
        assert!(selection.world_lots().is_err());

        write_world(&[9])?;
        assert_eq!(IndexedSaveSlot::open(&slot_path)?.active_lot_key(40), None);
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
        let world = slot.active_world_package();
        drop(slot);
        assert_eq!(world.entries().len(), 1);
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
                Ok(SlotPackage {
                    path: dir.path().join(format!("{stem}.nhd")),
                    package: Arc::new(Package::open(&world_path)?),
                })
            })
            .collect::<Result<Vec<_>>>()?;
        assert!(select_world(&worlds, Some("WORLD")).is_err());
        Ok(())
    }
}
