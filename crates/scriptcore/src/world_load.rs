//! Read-only world package indexing for the managed bootstrap.

use std::env;
use std::io::{self, Write};
use std::panic::catch_unwind;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use anyhow::{ensure, Context, Result};
use oh_dbpf::Package;
use oh_formats::{lot, types};
use oh_vfs::GameInstall;

struct IndexedWorld {
    path: PathBuf,
    entries: usize,
    lots: WorldLots,
}

pub(crate) struct WorldLots {
    pub(crate) lot_locations: usize,
    pub(crate) lot_descriptions: usize,
}

static WORLD_LOAD: OnceLock<Result<IndexedWorld>> = OnceLock::new();

/// Resolves one installed world request and indexes the selected package.
pub(crate) fn request(name: &str) {
    let _ = WORLD_LOAD.get_or_init(|| {
        let outcome = catch_unwind(|| index_world(name))
            .unwrap_or_else(|_| Err(anyhow::anyhow!("world indexing panicked")));
        match outcome {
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
                Ok(world)
            }
            Err(error) => {
                let _ = writeln!(io::stderr().lock(), "Cannot index requested world: {error:#}");
                Err(error)
            }
        }
    });
}

/// Returns 0 before a request finishes, 1 for an indexed package, or -1 on failure.
#[no_mangle]
pub extern "system" fn oh_world_load_status() -> i32 {
    #[cfg(feature = "tracy")]
    let _profile = crate::profile::native_call("oh-scriptcore::oh_world_load_status");
    match WORLD_LOAD.get() {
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
    let lots = index_lots(&package)?;
    Ok(IndexedWorld {
        path,
        entries: package.entries().len(),
        lots,
    })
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
