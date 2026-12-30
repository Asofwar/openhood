//! Read-only world package indexing for the managed bootstrap.

#[cfg(native_stubs)]
pub(crate) mod metadata;

#[cfg(native_stubs)]
use std::collections::HashSet;
use std::env;
use std::io::{self, Write};
use std::panic::catch_unwind;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use anyhow::{ensure, Context, Result};
use oh_dbpf::Package;
use oh_formats::{lot, save_metadata, types};
use oh_vfs::{GameInstall, Source};

#[cfg(native_stubs)]
use crate::save_slot::IndexedSaveSlot;

struct IndexedWorld {
    path: PathBuf,
    package: Package,
    lots: WorldLots,
}

pub(crate) struct WorldLots {
    pub(crate) lot_locations: usize,
    pub(crate) lot_descriptions: usize,
}

enum LoadRequest {
    InstalledWorld(PathBuf),
    SelectedSave(Slot),
}

/// A saved game that the scripts opened.
struct Slot {
    /// The folder that holds it now.
    path: PathBuf,
    /// The name it has for the player.
    name: String,
}

/// The outcome of the most recent world request. Each request replaces it,
/// so a later transition (travel, returning to the menu) resolves its own world.
static WORLD_LOAD: Mutex<Option<Result<LoadRequest>>> = Mutex::new(None);

/// Resolves a world transition: the configured save slot, or an installed
/// world whose package is indexed.
pub(crate) fn request(name: &std::ffi::OsStr) {
    // Clear the previous outcome first so status polling never reports a
    // finished stale world while this request is still resolving.
    store(None);
    #[cfg(native_stubs)]
    if let Some(slot) = selected_save(name) {
        if let Err(error) = &slot {
            let _ = writeln!(io::stderr().lock(), "Cannot open the save: {error:#}");
        }
        store(Some(slot.map(LoadRequest::SelectedSave)));
        return;
    }
    let outcome = catch_unwind(|| index_world(name.to_str().unwrap_or_default()))
        .unwrap_or_else(|_| Err(anyhow::anyhow!("world indexing panicked")));
    match &outcome {
        Ok(world) => {
            let name = world.path.file_name().unwrap_or(world.path.as_os_str());
            let _ = writeln!(
                io::stdout().lock(),
                "BOOT_STAGE\tIndexed installed world {} ({} resources, {} lot locations, {} lot descriptions)",
                name.to_string_lossy(),
                world.package.entries().len(),
                world.lots.lot_locations,
                world.lots.lot_descriptions
            );
        }
        Err(error) => {
            let _ = writeln!(
                io::stderr().lock(),
                "Cannot index requested world: {error:#}"
            );
        }
    }
    #[cfg(native_stubs)]
    if outcome.is_ok() && !waits_for_a_world(configured) {
        let _ = writeln!(
            io::stderr().lock(),
            "Cannot start a new game: a running session does not start installed worlds yet"
        );
    }
    store(Some(
        outcome.map(|world| LoadRequest::InstalledWorld(world.path)),
    ));
}

/// Only the start of the program and its main menu open an installed world. A
/// game that asks for one, for a journey, stays where it is.
#[cfg(any(native_stubs, test))]
fn waits_for_a_world(configured: impl Fn(&str) -> bool) -> bool {
    let menu = configured("OPENHOOD_BOOT_CHAIN") && !configured("OPENHOOD_BOOT_SAVE");
    menu || configured("OPENHOOD_BOOT_WORLD")
}

#[cfg(native_stubs)]
fn configured(name: &str) -> bool {
    env::var_os(name).is_some_and(|value| !value.is_empty())
}

#[cfg(native_stubs)]
fn selected_save(name: &std::ffi::OsStr) -> Option<Result<Slot>> {
    let is_slot = Path::new(name)
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("sims3"));
    let path = is_slot.then(|| crate::save_changes::resolve(name))??;
    Some(crate::save_changes::modernize(path).map(|path| Slot {
        path,
        name: crate::save_changes::slot_name(name).map_or_else(String::new, Into::into),
    }))
}

impl LoadRequest {
    /// What another process needs to open the same world, see [`crate::RequestedWorldV1`].
    fn part(&self, part: u32) -> Option<&str> {
        match (self, part) {
            (Self::InstalledWorld(path), 0) => path.file_name()?.to_str(),
            (Self::SelectedSave(slot), 1) => slot.path.to_str(),
            (Self::SelectedSave(slot), 2) => Some(&slot.name),
            _ => None,
        }
    }
}

/// Names the world or the save that the scripts requested last.
/// See [`crate::RequestedWorldV1`].
///
/// # Safety
///
/// `text` must point to `capacity` writable units for the duration of the call.
#[cfg(native_stubs)]
#[no_mangle]
pub unsafe extern "system" fn oh_requested_world_v1(
    part: u32,
    text: *mut u16,
    capacity: u32,
) -> u32 {
    let units: Vec<u16> = match &*WORLD_LOAD.lock().unwrap_or_else(PoisonError::into_inner) {
        Some(Ok(request)) => request
            .part(part)
            .unwrap_or_default()
            .encode_utf16()
            .collect(),
        _ => return 0,
    };
    if text.is_null() || units.len() > capacity as usize {
        return 0;
    }
    // SAFETY: the caller provides `capacity` writable units, and the new
    // vector overlaps nothing.
    unsafe { std::ptr::copy_nonoverlapping(units.as_ptr(), text, units.len()) };
    units.len() as u32
}

/// The lot whose frames a game asks for while no home is played, or 0.
/// The renderer selects the same one from the same path.
#[cfg(native_stubs)]
#[no_mangle]
pub extern "system" fn oh_world_start_lot() -> u64 {
    let (path, saved) = match &*WORLD_LOAD.lock().unwrap_or_else(PoisonError::into_inner) {
        Some(Ok(LoadRequest::InstalledWorld(path))) => (path.clone(), false),
        Some(Ok(LoadRequest::SelectedSave(slot))) => (slot.path.clone(), true),
        _ => return 0,
    };
    let select = || match saved {
        true => crate::SavedLotSelection::open(&path),
        false => crate::SavedLotSelection::first_lot(path),
    };
    catch_unwind(select)
        .ok()
        .and_then(Result::ok)
        .map_or(0, |lot| lot.key.instance)
}

/// Finds the world of a new game before the scripts request it.
/// See [`crate::InstalledWorldPathV1`].
///
/// # Safety
///
/// `name` must point to `name_len` readable units and `path` to `capacity`
/// writable ones, both for the duration of the call.
#[cfg(native_stubs)]
#[no_mangle]
pub unsafe extern "system" fn oh_installed_world_path_v1(
    name: *const u16,
    name_len: u32,
    path: *mut u16,
    capacity: u32,
) -> u32 {
    if name.is_null() || path.is_null() {
        return 0;
    }
    // SAFETY: the caller provides `name_len` readable units.
    let name = unsafe { std::slice::from_raw_parts(name, name_len as usize) };
    let found = catch_unwind(|| -> Result<Vec<u16>> {
        let world = index_world(&String::from_utf16(name)?)?;
        let path = world.path.to_str().context("the path is not Unicode")?;
        Ok(path.encode_utf16().collect())
    })
    .unwrap_or_else(|_| Err(anyhow::anyhow!("the search for the world panicked")));
    match found {
        Ok(units) if units.len() <= capacity as usize => {
            // SAFETY: the caller provides `capacity` writable units, and the
            // new vector overlaps nothing.
            unsafe { std::ptr::copy_nonoverlapping(units.as_ptr(), path, units.len()) };
            units.len() as u32
        }
        Ok(_) => 0,
        Err(error) => {
            let _ = writeln!(io::stderr().lock(), "Cannot find the world: {error:#}");
            0
        }
    }
}

/// Starts a game in the installed world that was requested last. Answers 1 once
/// its scripts run and 0 after a refusal, which the error output names.
#[cfg(native_stubs)]
#[no_mangle]
pub extern "system" fn oh_world_start_new_game() -> i32 {
    let path = match &*WORLD_LOAD.lock().unwrap_or_else(PoisonError::into_inner) {
        Some(Ok(LoadRequest::InstalledWorld(path))) => path.clone(),
        _ => return 0,
    };
    let outcome = catch_unwind(|| crate::world_source::start(&path))
        .unwrap_or_else(|_| Err(anyhow::anyhow!("the start of the world panicked")));
    if let Err(error) = &outcome {
        let _ = writeln!(
            io::stderr().lock(),
            "Cannot start a new game in {}: {error:#}",
            path.file_name().unwrap_or_default().to_string_lossy()
        );
    }
    i32::from(outcome.is_ok())
}

fn store(outcome: Option<Result<LoadRequest>>) {
    // A poisoned lock only means an earlier writer panicked; the slot is
    // overwritten wholesale, so its previous contents are irrelevant.
    *WORLD_LOAD.lock().unwrap_or_else(PoisonError::into_inner) = outcome;
}

/// Returns 0 while no request has finished, 1 when the latest request indexed
/// an installed world, 2 for the selected save, or -1 when it failed.
#[no_mangle]
pub extern "system" fn oh_world_load_status() -> i32 {
    #[cfg(feature = "tracy")]
    let _profile = crate::profile::native_call("oh-scriptcore::oh_world_load_status");
    match &*WORLD_LOAD.lock().unwrap_or_else(PoisonError::into_inner) {
        None => 0,
        Some(Ok(LoadRequest::InstalledWorld(_))) => 1,
        Some(Ok(LoadRequest::SelectedSave(_))) => 2,
        Some(Err(_)) => -1,
    }
}

/// Forgets a request whose world did not open, so that the scripts can ask for
/// the same one again.
#[no_mangle]
pub extern "system" fn oh_world_load_forget_v1() {
    store(None);
}

fn current_file_name() -> Result<Option<String>> {
    let load = WORLD_LOAD.lock().unwrap_or_else(PoisonError::into_inner);
    match &*load {
        Some(Ok(LoadRequest::InstalledWorld(path))) => {
            let name = path
                .file_name()
                .and_then(|name| name.to_str())
                .context("invalid world file name")?;
            Ok(Some(name.to_owned()))
        }
        Some(Ok(LoadRequest::SelectedSave(_))) => {
            drop(load);
            let name = crate::save_resource_scope::with_resource(
                &save_metadata::WORLD_FILE_KEY,
                |bytes| Ok(save_metadata::parse_world_file_name(bytes)?),
            )?;
            // A selection may precede the mount or survive its release.
            #[cfg(native_stubs)]
            ensure!(
                name.is_some() || crate::save_resource_scope::active_package()?.is_none(),
                "missing base world file record"
            );
            Ok(name)
        }
        _ => Ok(None),
    }
}

/// The base world name is a fresh LPWStr for each managed call.
#[cfg(native_stubs)]
pub(crate) fn file_name() -> *mut std::ffi::c_void {
    let read = || -> Result<_> {
        let Some(name) = current_file_name()? else {
            return Ok(std::ptr::null_mut());
        };
        let units: Vec<_> = name.encode_utf16().collect();
        Ok(crate::resources::task_string(&units, 0u16)?.cast())
    };
    read().unwrap_or_else(|_| {
        crate::saved_native_reader::record_unimplemented("World_GetWorldFileName");
        std::ptr::null_mut()
    })
}

fn index_world(name: &str) -> Result<IndexedWorld> {
    let root = env::var_os("OPENHOOD_GAME_DIR")
        .filter(|path| !path.is_empty())
        .context("set OPENHOOD_GAME_DIR")?;
    let root = PathBuf::from(root).canonicalize()?;
    let install = GameInstall::discover(&root)?;
    let world = find_world(name, install.sources().iter())?;
    // A world from the store lies in the player's folder.
    #[cfg(native_stubs)]
    if world.is_none() {
        return open_world(installed_world_path(name)?);
    }
    let path = world.with_context(|| not_found(name))?.canonicalize()?;
    ensure!(
        path.starts_with(root),
        "world source is outside the installation"
    );
    #[cfg(native_stubs)]
    let path = crate::save_changes::edited_world(&path)?;
    open_world(path)
}

fn open_world(path: PathBuf) -> Result<IndexedWorld> {
    let package =
        Package::open(&path).with_context(|| format!("open world package {}", path.display()))?;
    let lots = index_lots(&package)?;
    Ok(IndexedWorld {
        path,
        package,
        lots,
    })
}

/// Opens the installed counterpart of a save after confirming shared lot keys.
#[cfg(native_stubs)]
pub(crate) fn open_saved_world_base(slot: &IndexedSaveSlot) -> Result<Package> {
    let name = slot
        .active_world_name()
        .context("save world file has no installed-world name")?;
    let path = installed_world_path(name)?;
    let package = Package::open(&path).context("open the save's installed world")?;
    let installed: HashSet<_> = package
        .entries()
        .iter()
        .filter(|entry| entry.tgi.type_id == types::LDES)
        .map(|entry| entry.tgi)
        .collect();
    ensure!(
        slot.active_world()
            .entries()
            .iter()
            .any(|entry| installed.contains(&entry.tgi)),
        "the save and installed world share no lot descriptors"
    );
    Ok(package)
}

/// Resolve a player-selected world through configured installation sources only.
#[cfg(native_stubs)]
pub(crate) fn installed_world_path(name: &str) -> Result<PathBuf> {
    let root = env::var_os("OPENHOOD_GAME_DIR")
        .filter(|path| !path.is_empty())
        .context("set OPENHOOD_GAME_DIR")?;
    let root = PathBuf::from(root).canonicalize()?;
    let user_dir = env::var_os("OPENHOOD_USER_DIR")
        .filter(|path| !path.is_empty())
        .map(|path| PathBuf::from(path).canonicalize())
        .transpose()?;
    crate::save_changes::edited_world(&locate_world(name, &root, user_dir.as_deref())?)
}

/// Finds a world by its name. Both directories are canonical.
#[cfg(native_stubs)]
fn locate_world(name: &str, root: &Path, user_dir: Option<&Path>) -> Result<PathBuf> {
    let user_worlds = user_dir.map(|path| path.join("InstalledWorlds"));
    let install = GameInstall::discover_with_user_content(root, user_dir)?;
    let path = select_world(
        name,
        install.sources().iter().filter(|source| {
            source.path().starts_with(root)
                || user_worlds
                    .as_ref()
                    .is_some_and(|dir| source.path().starts_with(dir))
        }),
    )?
    .canonicalize()?;
    ensure!(
        path.starts_with(root) || user_worlds.is_some_and(|dir| path.starts_with(dir)),
        "saved world source is outside the configured world directories"
    );
    Ok(path)
}

/// Counts lot locations and validates each lot descriptor in a world package.
pub(crate) fn index_lots(package: &Package) -> Result<WorldLots> {
    let mut lot_locations = 0;
    let mut lot_descriptions = 0;
    for entry in package.entries() {
        match entry.tgi.type_id {
            types::LOT_LOCATION => lot_locations += 1,
            types::LDES => {
                let bytes = package
                    .read(entry)
                    .with_context(|| format!("read world lot descriptor {}", entry.tgi))?;
                lot::parse_description(&bytes)
                    .with_context(|| format!("parse world lot descriptor {}", entry.tgi))?;
                lot_descriptions += 1;
            }
            _ => {}
        }
    }
    Ok(WorldLots {
        lot_locations,
        lot_descriptions,
    })
}

fn not_found(name: &str) -> String {
    format!("world {name:?} was not found in the installation")
}

#[cfg(any(native_stubs, all(test, windows)))]
fn select_world<'a>(
    name: &str,
    sources: impl Iterator<Item = &'a Source> + Clone,
) -> Result<&'a Path> {
    find_world(name, sources)?.with_context(|| not_found(name))
}

fn find_world<'a>(
    name: &str,
    sources: impl Iterator<Item = &'a Source> + Clone,
) -> Result<Option<&'a Path>> {
    let requested = Path::new(name);
    crate::validate_world_selection(requested)?;
    let absolute = requested.is_absolute();
    let key = absolute.then(|| absolute_key(requested));
    oh_vfs::find_world(sources, |path| {
        if let Some(key) = &key {
            absolute_key(path) == *key
        } else {
            [path.file_name(), path.file_stem()]
                .into_iter()
                .flatten()
                .any(|component| component.eq_ignore_ascii_case(name))
        }
    })
    .with_context(|| format!("find world {name:?}"))
}

fn absolute_key(path: &Path) -> String {
    let path = path.to_string_lossy().replace('/', "\\").to_lowercase();
    if let Some(unc) = path.strip_prefix("\\\\?\\unc\\") {
        return format!("\\\\{unc}");
    }
    path.strip_prefix("\\\\?\\").unwrap_or(&path).to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn slot() -> Slot {
        Slot {
            path: "store/version-7/data.sims3".into(),
            name: "Моя семья.sims3".to_owned(),
        }
    }

    #[test]
    fn a_saved_game_refuses_a_world_even_when_the_main_menu_opened_it() {
        for (set, waits) in [
            (&["OPENHOOD_BOOT_CHAIN"][..], true),
            (&["OPENHOOD_BOOT_CHAIN", "OPENHOOD_BOOT_WORLD"], true),
            (&["OPENHOOD_BOOT_WORLD"], true),
            (&["OPENHOOD_BOOT_CHAIN", "OPENHOOD_BOOT_SAVE"], false),
            (&["OPENHOOD_BOOT_SAVE"], false),
        ] {
            assert_eq!(
                waits_for_a_world(|name| set.contains(&name)),
                waits,
                "{set:?}"
            );
        }
    }

    /// The program starts again for the requested world, with these names.
    #[test]
    fn a_request_names_what_the_next_start_opens() {
        let world = LoadRequest::InstalledWorld("folder/Sunset Valley.world".into());
        let parts = |request: &LoadRequest| {
            [0, 1, 2, 3].map(|part| request.part(part).map(ToOwned::to_owned))
        };
        assert_eq!(
            parts(&world),
            [Some("Sunset Valley.world".to_owned()), None, None, None]
        );
        // The folder of a revision does not carry the name of the save.
        let slot = slot();
        let (path, name) = (slot.path.display().to_string(), slot.name.clone());
        assert_eq!(
            parts(&LoadRequest::SelectedSave(slot)),
            [None, Some(path), Some(name), None]
        );
    }

    #[test]
    fn a_later_request_replaces_the_previous_outcome() -> Result<()> {
        let _guard = crate::saved_native_reader::TEST_WORLD
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        store(Some(Ok(LoadRequest::InstalledWorld(
            "folder/First.World".into(),
        ))));
        assert_eq!(oh_world_load_status(), 1);
        assert_eq!(current_file_name()?.as_deref(), Some("First.World"));
        store(Some(Ok(LoadRequest::SelectedSave(slot()))));
        assert_eq!(oh_world_load_status(), 2);
        assert_eq!(current_file_name()?, None);
        // An invalid selection fails before any filesystem access.
        request(std::ffi::OsStr::new(""));
        assert_eq!(oh_world_load_status(), -1);
        assert_eq!(current_file_name()?, None);
        oh_world_load_forget_v1();
        assert_eq!(oh_world_load_status(), 0);
        assert_eq!(current_file_name()?, None);
        Ok(())
    }

    /// Only the player's folder has Aurora Skies.
    #[cfg(native_stubs)]
    #[test]
    #[ignore = "requires OPENHOOD_GAME_DIR and OPENHOOD_USER_DIR with Aurora Skies"]
    fn a_world_of_the_store_is_found_by_its_name() -> Result<()> {
        let world = index_world("Aurora Skies.world")?;
        assert!(world.path.ends_with("Aurora Skies.world"));
        let error = index_world("No Such World.world")
            .err()
            .context("a world without a file")?;
        assert!(format!("{error:#}").contains("was not found in the installation"));
        Ok(())
    }

    #[cfg(native_stubs)]
    #[test]
    fn saved_world_uses_the_active_header_and_returns_a_mono_owned_copy() -> Result<()> {
        use crate::save_resource_scope::{mount_saved_world, set_file_name};
        use oh_dbpf::PackageWriter;
        extern "system" {
            fn CoTaskMemFree(block: *mut std::ffi::c_void);
        }

        let _guard = crate::saved_native_reader::TEST_WORLD
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        store(Some(Ok(LoadRequest::SelectedSave(slot()))));
        let name = "Тест 🌐.world";
        let units: Vec<_> = name.encode_utf16().chain([0]).collect();
        let mut header = vec![1, b'S', b'3', 0, 4, 0, 0, 0, 0];
        header.extend([0; 8]);
        header.extend(((units.len() - 1) as u32).to_le_bytes());
        header.extend(name.encode_utf16().flat_map(u16::to_le_bytes));
        let key = save_metadata::WORLD_FILE_KEY;
        let mut package = PackageWriter::new();
        package.add(oh_dbpf::Tgi { group: 0, ..key }, b"other", false)?;
        package.add(key, &header, true)?;
        let mount = mount_saved_world(Package::from_bytes(package.finish()?)?.into(), None, None)?;
        set_file_name(Some("Other_0x12345678.nhd".into()));
        let buffer = file_name();
        drop(mount);
        assert!(file_name().is_null());
        assert!(!buffer.is_null());
        // The marshaler owns the UTF-16 buffer even after the world is gone.
        unsafe {
            assert_eq!(
                std::slice::from_raw_parts(buffer.cast::<u16>(), units.len()),
                units
            );
            CoTaskMemFree(buffer);
        }

        let mut package = PackageWriter::new();
        package.add(oh_dbpf::Tgi { group: 0, ..key }, &header, false)?;
        let _mount = mount_saved_world(Package::from_bytes(package.finish()?)?.into(), None, None)?;
        assert!(current_file_name().is_err());
        store(None);
        Ok(())
    }

    #[cfg(native_stubs)]
    #[test]
    fn a_town_installed_twice_opens_from_the_installation() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let base = tmp.path().canonicalize()?;
        let (root, user) = (base.join("game"), base.join("user"));
        let installed = root.join("EP7/GameData/Shared/NonPackaged/Worlds");
        let store = user.join("InstalledWorlds");
        for folder in [&root.join("GameData"), &installed, &store] {
            std::fs::create_dir_all(folder)?;
        }
        std::fs::write(installed.join("Town.world"), b"game")?;
        std::fs::write(store.join("Town.world"), b"player")?;
        std::fs::write(store.join("Store.world"), b"player")?;
        let open = |name: &str| -> Result<Vec<u8>> {
            Ok(std::fs::read(locate_world(name, &root, Some(&user))?)?)
        };
        assert_eq!(open("Town")?, b"game");
        assert_eq!(open("town.world")?, b"game");
        assert_eq!(open("Store.world")?, b"player");
        // A full path still names the copy that it points to.
        let copy = store.join("Town.world");
        assert_eq!(open(copy.to_str().context("path")?)?, b"player");
        Ok(())
    }

    // The fixtures use Windows path semantics (drive letters, verbatim prefixes).
    #[cfg(windows)]
    #[test]
    fn selects_only_one_discovered_world_without_following_requested_paths() {
        let first = &Source::new(r"\\?\D:\Game\Base\Sample.world", 0);
        let duplicate = &Source::new(r"\\?\D:\Game\Addon\Sample.world", 0);
        let package = &Source::new(r"D:\Game\Base\Sample.package", 0);
        assert_eq!(
            select_world("sAmPlE", [first, package].into_iter()).unwrap(),
            first.path()
        );
        assert_eq!(
            select_world("d:/game/addon/sample.WORLD", [first, duplicate].into_iter()).unwrap(),
            duplicate.path()
        );
        for name in [
            "sample.world",
            r"D:\Game\Base\..\Base\sample.world",
            r"C:\sample.world",
            "",
        ] {
            assert!(select_world(name, [first, duplicate].into_iter()).is_err());
        }
    }
}
