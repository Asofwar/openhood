//! Read-only world package indexing for the managed bootstrap.

use std::env;
use std::io::{self, Write};
use std::panic::catch_unwind;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use anyhow::{ensure, Context, Result};
use oh_dbpf::Package;
use oh_formats::{lot, types};
use oh_vfs::GameInstall;

struct IndexedWorld {
    path: PathBuf,
    entries: usize,
    lot_locations: usize,
    lot_descriptions: usize,
}

/// The outcome of the most recent world request. Each request replaces it,
/// so a later transition (travel, returning to the menu) indexes its own world.
static WORLD_LOAD: Mutex<Option<Result<IndexedWorld>>> = Mutex::new(None);

/// Resolves an installed world request and indexes the selected package.
pub(crate) fn request(name: &str) {
    // Clear the previous outcome first so status polling never reports a
    // finished stale world while this request is still indexing.
    store(None);
    let outcome = catch_unwind(|| index_world(name))
        .unwrap_or_else(|_| Err(anyhow::anyhow!("world indexing panicked")));
    match &outcome {
        Ok(world) => {
            let name = world.path.file_name().unwrap_or(world.path.as_os_str());
            let _ = writeln!(
                io::stdout().lock(),
                "BOOT_STAGE\tIndexed installed world {} ({} resources, {} lot locations, {} lot descriptions)",
                name.to_string_lossy(),
                world.entries,
                world.lot_locations,
                world.lot_descriptions
            );
        }
        Err(error) => {
            let _ = writeln!(
                io::stderr().lock(),
                "Cannot index requested world: {error:#}"
            );
        }
    }
    store(Some(outcome));
}

fn store(outcome: Option<Result<IndexedWorld>>) {
    // A poisoned lock only means an earlier writer panicked; the slot is
    // overwritten wholesale, so its previous contents are irrelevant.
    *WORLD_LOAD.lock().unwrap_or_else(PoisonError::into_inner) = outcome;
}

/// Returns 0 while no request has finished, 1 when the latest request indexed
/// its package, or -1 when it failed.
#[no_mangle]
pub extern "system" fn oh_world_load_status() -> i32 {
    match &*WORLD_LOAD.lock().unwrap_or_else(PoisonError::into_inner) {
        None => 0,
        Some(Ok(_)) => 1,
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
    Ok(IndexedWorld {
        path,
        entries: package.entries().len(),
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
        store(Some(Ok(IndexedWorld {
            path: PathBuf::from("Earlier.world"),
            entries: 1,
            lot_locations: 0,
            lot_descriptions: 0,
        })));
        assert_eq!(oh_world_load_status(), 1);
        // An invalid selection fails before any filesystem access.
        request("");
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
