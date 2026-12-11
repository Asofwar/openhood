//! Read-only world package indexing for the managed bootstrap.

#[cfg(native_stubs)]
use std::collections::HashSet;
use std::env;
use std::io::{self, Write};
use std::panic::catch_unwind;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use anyhow::{ensure, Context, Result};
use oh_dbpf::Package;
use oh_formats::{lot, types};
use oh_vfs::GameInstall;

#[cfg(native_stubs)]
use crate::save_slot::IndexedSaveSlot;

struct IndexedWorld {
    path: PathBuf,
    entries: usize,
    lots: WorldLots,
}

pub(crate) struct WorldLots {
    pub(crate) lot_locations: usize,
    pub(crate) lot_descriptions: usize,
}

enum LoadRequest {
    InstalledWorld,
    SelectedSave,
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
    let selected_save = crate::save_handles::configured_slot_matches(name);
    #[cfg(not(native_stubs))]
    let selected_save = false;
    if selected_save {
        store(Some(Ok(LoadRequest::SelectedSave)));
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
                world.entries,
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
    store(Some(outcome.map(|_| LoadRequest::InstalledWorld)));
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
        Some(Ok(LoadRequest::InstalledWorld)) => 1,
        Some(Ok(LoadRequest::SelectedSave)) => 2,
        Some(Err(_)) => -1,
    }
}

fn index_world(name: &str) -> Result<IndexedWorld> {
    let root = env::var_os("OPENHOOD_GAME_DIR")
        .filter(|path| !path.is_empty())
        .context("set OPENHOOD_GAME_DIR")?;
    let root = PathBuf::from(root).canonicalize()?;
    let install = GameInstall::discover(&root)?;
    let world = select_world(name, install.sources().iter().map(|source| source.path()))?;
    let path = world.canonicalize()?;
    ensure!(
        path.starts_with(root),
        "world source is outside the installation"
    );
    let package =
        Package::open(&path).with_context(|| format!("open world package {}", path.display()))?;
    let lots = index_lots(&package)?;
    Ok(IndexedWorld {
        path,
        entries: package.entries().len(),
        lots,
    })
}

/// Opens the installed counterpart of a save after confirming shared lot keys.
#[cfg(native_stubs)]
pub(crate) fn open_saved_world_base(slot: &IndexedSaveSlot) -> Result<Package> {
    let name = slot
        .active_world_name()
        .context("save world file has no installed-world name")?;
    let root = env::var_os("OPENHOOD_GAME_DIR")
        .filter(|path| !path.is_empty())
        .context("set OPENHOOD_GAME_DIR")?;
    let root = PathBuf::from(root).canonicalize()?;
    let user_dir = env::var_os("OPENHOOD_USER_DIR")
        .filter(|path| !path.is_empty())
        .map(|path| PathBuf::from(path).canonicalize())
        .transpose()?;
    let user_worlds = user_dir.as_ref().map(|path| path.join("InstalledWorlds"));
    let install = GameInstall::discover_with_user_content(&root, user_dir.as_deref())?;
    let paths = install.sources().iter().map(|source| source.path());
    let path = select_world(
        name,
        paths.filter(|path| {
            path.starts_with(&root)
                || user_worlds
                    .as_ref()
                    .is_some_and(|dir| path.starts_with(dir))
        }),
    )?
    .canonicalize()?;
    ensure!(
        path.starts_with(&root) || user_worlds.is_some_and(|dir| path.starts_with(dir)),
        "saved world source is outside the configured world directories"
    );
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

fn select_world<'a>(name: &str, sources: impl Iterator<Item = &'a Path>) -> Result<&'a Path> {
    let requested = Path::new(name);
    crate::validate_world_selection(requested)?;
    let absolute = requested.is_absolute();
    let key = absolute.then(|| absolute_key(requested));
    let matches = |path: &&Path| {
        path.extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("world"))
            && if let Some(key) = &key {
                absolute_key(path) == *key
            } else {
                [path.file_name(), path.file_stem()]
                    .into_iter()
                    .flatten()
                    .any(|component| component.eq_ignore_ascii_case(name))
            }
    };
    let mut matches = sources.filter(matches);
    let world = matches
        .next()
        .with_context(|| format!("world {name:?} was not found in the installation"))?;
    ensure!(matches.next().is_none(), "world name {name:?} is ambiguous");
    Ok(world)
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

    #[test]
    fn a_later_request_replaces_the_previous_outcome() {
        store(Some(Ok(LoadRequest::InstalledWorld)));
        assert_eq!(oh_world_load_status(), 1);
        store(Some(Ok(LoadRequest::SelectedSave)));
        assert_eq!(oh_world_load_status(), 2);
        // An invalid selection fails before any filesystem access.
        request(std::ffi::OsStr::new(""));
        assert_eq!(oh_world_load_status(), -1);
        store(None);
        assert_eq!(oh_world_load_status(), 0);
    }

    // The fixtures use Windows path semantics (drive letters, verbatim prefixes).
    #[cfg(windows)]
    #[test]
    fn selects_only_one_discovered_world_without_following_requested_paths() {
        let first = Path::new(r"\\?\D:\Game\Base\Sample.world");
        let duplicate = Path::new(r"\\?\D:\Game\Addon\Sample.world");
        let package = Path::new(r"D:\Game\Base\Sample.package");
        assert_eq!(
            select_world("sAmPlE", [first, package].into_iter()).unwrap(),
            first
        );
        assert_eq!(
            select_world("d:/game/addon/sample.WORLD", [first, duplicate].into_iter()).unwrap(),
            duplicate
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
